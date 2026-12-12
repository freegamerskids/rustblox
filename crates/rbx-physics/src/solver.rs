//! The sequential-impulse rigid-body solver.
//!
//! Each [`Body`](crate::simulation) is one rigid assembly: a world centre of
//! mass, an orientation, linear and angular velocity, an inverse mass and an
//! inverse inertia tensor, plus the local frame of every part it contains.
//! The solver is velocity-level: forces and movers adjust velocities, contact
//! and mechanical constraints run a fixed number of sequential-impulse
//! iterations, positions integrate from the resolved velocities, and a final
//! projection pass removes accumulated position drift from the hard
//! constraints.
//!
//! Everything here is deterministic: bodies, contact pairs and constraints
//! are visited in ascending id order, and no hash-based container decides an
//! order.

use std::collections::BTreeSet;
use std::sync::Arc;

use rbx_math::{CFrame, Vector3};

use crate::assembly::Assembly;
use crate::attachment::{Attachment, AttachmentId};
use crate::collision::CollisionGroups;
use crate::constraint::{
    ActuatorType, AlignMode, AlignType, Constraint, ConstraintId, ConstraintKind, ForceLimitMode,
    RelativeTo, VelocityConstraintMode,
};
use crate::contact::{self, CONTACT_TOLERANCE, Manifold};
use crate::mat3::Mat3;
use crate::mesh::PartCollision;
use crate::part::{Part, PartId};
use crate::shape::{PartShape, physical_size};
use crate::solid::CollisionShape;

/// The base worldstep duration in seconds.
pub const BASE_TIMESTEP: f32 = 1.0 / 240.0;

/// The maximum number of worldsteps one scheduler frame may run.
pub const MAX_WORLDSTEPS_PER_FRAME: u32 = 16;

/// Linear speed below which an assembly may sleep, in studs per second.
pub const SLEEP_LINEAR_VELOCITY: f32 = 0.33;

/// Rotational point speed below which an assembly may sleep, in studs per
/// second.
pub const SLEEP_ROTATIONAL_VELOCITY: f32 = 0.42;

/// Linear acceleration below which an assembly may sleep, in studs per
/// second squared.
pub const SLEEP_LINEAR_ACCELERATION: f32 = 0.24;

/// Rotational point acceleration below which an assembly may sleep, in studs
/// per second squared.
pub const SLEEP_ROTATIONAL_ACCELERATION: f32 = 0.24;

/// Linear speed of a constrained awake neighbour that wakes a sleep-checking
/// assembly, in studs per second.
pub const SLEEP_NEIGHBOUR_LINEAR_VELOCITY: f32 = 0.48;

/// Rotational point speed of a constrained awake neighbour that wakes a
/// sleep-checking assembly, in studs per second.
pub const SLEEP_NEIGHBOUR_ROTATIONAL_VELOCITY: f32 = 0.59;

/// Acceleration at which a sleep-checking assembly wakes, in studs per second
/// squared.
pub const WAKE_ACCELERATION: f32 = 16.9;

/// The stationary dwell time before an assembly sleeps, in seconds.
pub const SLEEP_DWELL_SECONDS: f32 = 0.5;

/// Speed of a contacting assembly that wakes a sleeping one, in studs per
/// second.
pub const WAKE_CONTACT_SPEED: f32 = 1.0;

/// Approach speed below which a contact does not bounce, in studs per second.
pub const RESTITUTION_VELOCITY_THRESHOLD: f32 = 1.0;

/// Penetration left in place by the position-correction pass, in studs.
pub const CONTACT_SLOP: f32 = 5e-4;

/// Sequential-impulse iterations per worldstep.
const SOLVER_ITERATIONS: usize = 12;

/// Position-projection iterations per worldstep.
const PROJECTION_ITERATIONS: usize = 3;

/// Fraction of the remaining constraint error removed per projection pass.
const PROJECTION_FACTOR: f32 = 0.8;

/// Water drag rate at full submersion, in reciprocal seconds.
///
/// `docs/spec/terrain.md` 3.8.3 leaves the coefficient to `rbx-physics`; this
/// value damps a fully submerged assembly's velocity by about 18% per 1/240 s
/// worldstep, which settles a floating part without a visible spring.
const WATER_DRAG_RATE: f32 = 48.0;

/// The sleep state of an assembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SleepState {
    /// Simulated normally.
    #[default]
    Awake,
    /// Not simulated, but watching a constrained awake neighbour.
    SleepChecking,
    /// At rest and not simulated.
    Sleeping,
}

/// One part inside a solver body.
#[derive(Debug, Clone)]
pub(crate) struct PartSlot {
    pub id: PartId,
    /// The part frame relative to the body frame (centre of mass and root
    /// rotation).
    pub offset: CFrame,
    pub shape: PartShape,
    pub size: Vector3,
    /// The mesh collision body, when the part has one.
    pub collision: Option<Arc<PartCollision>>,
    pub can_touch: bool,
    pub can_collide: bool,
    pub anchored: bool,
    pub group_slot: usize,
    pub properties: crate::material::PhysicalProperties,
}

/// A rigid body: one assembly.
#[derive(Debug, Clone)]
pub(crate) struct Body {
    pub parts: Vec<PartSlot>,
    pub com: Vector3,
    /// The body orientation; a rotation-only frame.
    pub rotation: CFrame,
    pub linear: Vector3,
    pub angular: Vector3,
    pub inv_mass: f32,
    pub inv_inertia: Mat3,
    pub radius: f32,
    pub anchored: bool,
    pub state: SleepState,
    pub active: bool,
    pub still_time: f32,
    pub previous_linear: Vector3,
    pub previous_angular: Vector3,
    pub initialized: bool,
    /// The constant world force of the assembly's parts, summed.
    pub external_force: Vector3,
    /// The torque of the constant forces about the centre of mass.
    pub external_torque: Vector3,
    /// The largest submerged fraction of the body's parts, for water drag.
    pub water_damping: f32,
}

impl Body {
    /// The body frame: the centre of mass with the body orientation.
    pub fn body_frame(&self) -> CFrame {
        let components = self.rotation.get_components();
        CFrame::from_components(
            self.com.x,
            self.com.y,
            self.com.z,
            components[3],
            components[4],
            components[5],
            components[6],
            components[7],
            components[8],
            components[9],
            components[10],
            components[11],
        )
    }

    /// Whether the body responds to impulses this worldstep.
    pub fn dynamic(&self) -> bool {
        !self.anchored && self.state == SleepState::Awake && self.active
    }

    /// The fastest point speed of the body, used by the wake rules.
    pub fn motion_speed(&self) -> f32 {
        self.linear_speed().max(self.point_speed())
    }

    /// The world frame of a part.
    pub fn part_frame(&self, slot: usize) -> CFrame {
        self.body_frame() * self.parts[slot].offset
    }

    /// The world collision shape of a part.
    pub fn part_shape(&self, slot: usize) -> CollisionShape {
        let part = &self.parts[slot];
        match &part.collision {
            Some(collision) => CollisionShape::from_collision(
                self.part_frame(slot),
                part.size,
                Arc::clone(collision),
            ),
            None => CollisionShape::new(self.part_frame(slot), part.size, part.shape),
        }
    }

    /// The velocity of the body at a world point.
    pub fn velocity_at(&self, point: Vector3) -> Vector3 {
        if self.dynamic() {
            self.linear + self.angular.cross(point - self.com)
        } else {
            Vector3::ZERO
        }
    }

    /// Adds an impulse at a world point.
    pub fn apply_impulse_at(&mut self, impulse: Vector3, point: Vector3) {
        if !self.dynamic() {
            return;
        }
        self.linear = self.linear + impulse * self.inv_mass;
        self.angular = self.angular + self.inv_inertia * (point - self.com).cross(impulse);
    }

    /// Adds an angular impulse about the centre of mass.
    pub fn apply_angular_impulse(&mut self, impulse: Vector3) {
        if !self.dynamic() {
            return;
        }
        self.angular = self.angular + self.inv_inertia * impulse;
    }

    /// Moves the centre of mass if the body is dynamic.
    pub fn translate(&mut self, delta: Vector3) {
        if self.dynamic() {
            self.com = self.com + delta;
        }
    }

    /// Rotates the body about a world axis if it is dynamic.
    pub fn rotate_world(&mut self, axis: Vector3, angle: f32) {
        if !self.dynamic() || angle == 0.0 {
            return;
        }
        let delta = CFrame::from_axis_angle(axis, angle);
        self.rotation = (delta * self.rotation).orthonormalize();
    }

    /// `|v|`, used by the sleep thresholds.
    pub fn linear_speed(&self) -> f32 {
        self.linear.magnitude()
    }

    /// The speed of the fastest point on the bounding sphere.
    pub fn point_speed(&self) -> f32 {
        self.angular.magnitude() * self.radius
    }

    /// The inverse mass the solver uses this step.
    pub fn dynamic_inv_mass(&self) -> f32 {
        if self.dynamic() { self.inv_mass } else { 0.0 }
    }
}

/// A sleep record keyed by an assembly's part set.
#[derive(Debug, Clone, Default)]
pub(crate) struct SleepRecord {
    pub state: SleepState,
    pub still_time: f32,
    pub previous_linear: Vector3,
    pub previous_angular: Vector3,
    pub initialized: bool,
}

/// Builds the solver bodies from the current assemblies.
pub(crate) fn build_bodies(
    parts: &[Option<Part>],
    assemblies: &[Assembly],
    records: &std::collections::BTreeMap<Box<[PartId]>, SleepRecord>,
    woken: &BTreeSet<PartId>,
    groups: &CollisionGroups,
) -> Vec<Body> {
    let mut bodies = Vec::with_capacity(assemblies.len());
    for assembly in assemblies {
        let root = parts[assembly.root().slot()].as_ref();
        let rotation = root
            .map_or(CFrame::IDENTITY, |part| part.cframe.rotation())
            .orthonormalize();
        let com = assembly.center_of_mass();
        let anchored = assembly.anchored();
        let mass = if anchored { 0.0 } else { assembly.mass() };
        let inv_mass = if anchored || !(mass.is_finite() && mass > 0.0) {
            0.0
        } else {
            1.0 / mass
        };
        let inv_inertia = if anchored {
            Mat3::ZERO
        } else {
            assembly.inertia().inverse().unwrap_or(Mat3::ZERO)
        };
        let key: Box<[PartId]> = assembly.parts().into();
        let record = records.get(&key);
        let still_time = record.map_or(0.0, |record| record.still_time);
        let initialized = record.is_some_and(|record| record.initialized);
        let previous_linear = record.map_or(linear_from_parts(parts, assembly), |record| {
            record.previous_linear
        });
        let previous_angular = record.map_or(angular_from_parts(parts, assembly), |record| {
            record.previous_angular
        });
        let state = if anchored {
            SleepState::Sleeping
        } else if assembly.parts().iter().any(|part| woken.contains(part)) {
            SleepState::Awake
        } else {
            record.map_or(SleepState::Awake, |record| record.state)
        };
        let (linear, angular) = if anchored {
            (Vector3::ZERO, Vector3::ZERO)
        } else {
            assembly
                .parts()
                .first()
                .map_or((Vector3::ZERO, Vector3::ZERO), |id| {
                    let part = parts[id.slot()].as_ref().expect("assembly member exists");
                    (part.linear_velocity, part.angular_velocity)
                })
        };
        let body_frame = {
            let components = rotation.get_components();
            CFrame::from_components(
                com.x,
                com.y,
                com.z,
                components[3],
                components[4],
                components[5],
                components[6],
                components[7],
                components[8],
                components[9],
                components[10],
                components[11],
            )
        };
        let inverse_body = body_frame.inverse();
        let mut slots = Vec::with_capacity(assembly.parts().len());
        let mut radius: f32 = 0.0;
        let mut external_force = Vector3::ZERO;
        let mut external_torque = Vector3::ZERO;
        let mut water_damping = 0.0_f32;
        for id in assembly.parts() {
            let Some(part) = parts[id.slot()].as_ref() else {
                continue;
            };
            let offset = (inverse_body * part.cframe).orthonormalize();
            let size = physical_size(part.size);
            let half = size * 0.5;
            for x in [-half.x, half.x] {
                for y in [-half.y, half.y] {
                    for z in [-half.z, half.z] {
                        let corner = offset * Vector3::new(x, y, z);
                        radius = radius.max(corner.magnitude());
                    }
                }
            }
            water_damping = water_damping.max(part.water_damping.clamp(0.0, 1.0));
            if part.buoyancy_force.dot(part.buoyancy_force) > 0.0 {
                external_force = external_force + part.buoyancy_force;
                let point = if part.buoyancy_center.dot(part.buoyancy_center) > 0.0 {
                    part.buoyancy_center
                } else {
                    offset.position() + com
                };
                external_torque = external_torque + (point - com).cross(part.buoyancy_force);
            }
            slots.push(PartSlot {
                id: *id,
                offset,
                shape: part.shape,
                size,
                collision: part.collision.clone(),
                can_touch: part.can_touch,
                can_collide: part.can_collide,
                anchored: part.anchored,
                group_slot: groups.slot_of(&part.collision_group),
                properties: part.resolved_physical_properties(),
            });
        }
        bodies.push(Body {
            parts: slots,
            com,
            rotation,
            linear,
            angular,
            inv_mass,
            inv_inertia,
            radius,
            anchored,
            state,
            active: true,
            still_time,
            previous_linear,
            previous_angular,
            initialized,
            external_force,
            external_torque,
            water_damping,
        });
    }
    bodies
}

/// A solver body that represents the static terrain collider.
///
/// It has no parts, so the broadphase and the write-back loop skip it; only
/// the contact constraints use its zero velocity and inverse mass.
pub(crate) fn static_terrain_body() -> Body {
    Body {
        parts: Vec::new(),
        com: Vector3::ZERO,
        rotation: CFrame::IDENTITY,
        linear: Vector3::ZERO,
        angular: Vector3::ZERO,
        inv_mass: 0.0,
        inv_inertia: Mat3::ZERO,
        radius: 0.0,
        anchored: true,
        state: SleepState::Sleeping,
        active: false,
        still_time: 0.0,
        previous_linear: Vector3::ZERO,
        previous_angular: Vector3::ZERO,
        initialized: true,
        external_force: Vector3::ZERO,
        external_torque: Vector3::ZERO,
        water_damping: 0.0,
    }
}

/// Builds one contact constraint between a body part and the static terrain.
pub(crate) fn build_static_contact(
    bodies: &[Body],
    dynamic_body: usize,
    static_body: usize,
    friction: f32,
    restitution: f32,
    manifold: &Manifold,
) -> ContactConstraint {
    ContactConstraint::new(
        dynamic_body,
        static_body,
        manifold.normal,
        friction,
        restitution,
        manifold,
        bodies,
    )
}

fn linear_from_parts(parts: &[Option<Part>], assembly: &Assembly) -> Vector3 {
    assembly
        .parts()
        .first()
        .and_then(|id| parts[id.slot()].as_ref())
        .map_or(Vector3::ZERO, |part| part.linear_velocity)
}

fn angular_from_parts(parts: &[Option<Part>], assembly: &Assembly) -> Vector3 {
    assembly
        .parts()
        .first()
        .and_then(|id| parts[id.slot()].as_ref())
        .map_or(Vector3::ZERO, |part| part.angular_velocity)
}

/// Writes body poses and velocities back into the part records.
pub(crate) fn write_bodies(bodies: &[Body], parts: &mut [Option<Part>]) {
    for body in bodies {
        let frame = body.body_frame();
        for slot in &body.parts {
            if let Some(part) = parts[slot.id.slot()].as_mut() {
                part.cframe = frame * slot.offset;
                part.linear_velocity = body.linear;
                part.angular_velocity = body.angular;
            }
        }
    }
}

/// Integrates the awake dynamic bodies by their per-body timestep.
pub(crate) fn integrate(bodies: &mut [Body], delta: &[f32]) {
    for (index, body) in bodies.iter_mut().enumerate() {
        if !body.dynamic() || delta[index] <= 0.0 {
            continue;
        }
        let dt = delta[index];
        body.com = body.com + body.linear * dt;
        let speed = body.angular.magnitude();
        if speed > 1e-9 {
            let axis = body.angular / speed;
            let rotation = CFrame::from_axis_angle(axis, speed * dt);
            body.rotation = (rotation * body.rotation).orthonormalize();
        }
    }
}

fn effective_mass(
    first: &Body,
    second: Option<&Body>,
    first_arm: Vector3,
    second_arm: Vector3,
    axis: Vector3,
) -> f32 {
    let mut inverse = 0.0;
    if first.dynamic() {
        inverse += first.inv_mass;
        let torque = first_arm.cross(axis);
        inverse += torque.dot(first.inv_inertia * torque);
    }
    if let Some(second) = second
        && second.dynamic()
    {
        inverse += second.inv_mass;
        let torque = second_arm.cross(axis);
        inverse += torque.dot(second.inv_inertia * torque);
    }
    if inverse > 1e-12 {
        inverse
    } else {
        1.0 / 1e-12
    }
}

fn angular_effective_mass(first: &Body, second: Option<&Body>, axis: Vector3) -> f32 {
    let mut inverse = 0.0;
    if first.dynamic() {
        inverse += axis.dot(first.inv_inertia * axis);
    }
    if let Some(second) = second
        && second.dynamic()
    {
        inverse += axis.dot(second.inv_inertia * axis);
    }
    if inverse > 1e-12 {
        inverse
    } else {
        1.0 / 1e-12
    }
}

fn relative_velocity(
    bodies: &[Body],
    first: usize,
    second: Option<usize>,
    first_point: Vector3,
    second_point: Vector3,
) -> Vector3 {
    let mut velocity = bodies[first].velocity_at(first_point);
    if let Some(second) = second {
        velocity = velocity - bodies[second].velocity_at(second_point);
    }
    velocity
}

/// The impulse one constraint applied to its linked assemblies during one
/// worldstep, in world space.
///
/// The linear fields accumulate every linear impulse the constraint applied
/// to that assembly, including the moment of the impulses about the centre of
/// mass in the angular fields. `delta` is the worldstep duration the impulses
/// were applied over, so [`ConstraintImpulse::force`] recovers the average
/// force of the step.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ConstraintImpulse {
    /// The linear impulse applied to `Attachment0`'s assembly.
    pub linear0: Vector3,
    /// The angular impulse applied to `Attachment0`'s assembly about its
    /// centre of mass.
    pub angular0: Vector3,
    /// The linear impulse applied to `Attachment1`'s assembly.
    pub linear1: Vector3,
    /// The angular impulse applied to `Attachment1`'s assembly about its
    /// centre of mass.
    pub angular1: Vector3,
    /// The worldstep duration the impulses were applied over, in seconds.
    pub delta: f32,
}

impl ConstraintImpulse {
    /// The force applied to one of the constraint's assemblies, in newtons.
    ///
    /// `second` selects `Attachment1`'s assembly; `false` selects the one that
    /// owns `Attachment0`. A zero-duration step reports the zero vector.
    pub fn force(&self, second: bool) -> Vector3 {
        if self.delta > 0.0 {
            let impulse = if second { self.linear1 } else { self.linear0 };
            impulse * (1.0 / self.delta)
        } else {
            Vector3::ZERO
        }
    }

    /// The torque applied to one of the constraint's assemblies about its
    /// centre of mass, in newton-metres.
    pub fn torque(&self, second: bool) -> Vector3 {
        if self.delta > 0.0 {
            let impulse = if second { self.angular1 } else { self.angular0 };
            impulse * (1.0 / self.delta)
        } else {
            Vector3::ZERO
        }
    }
}

/// Accumulates the impulse a single constraint applies to its two bodies.
struct ImpulseRecorder<'a> {
    record: &'a mut ConstraintImpulse,
    first: usize,
    second: Option<usize>,
}

impl<'a> ImpulseRecorder<'a> {
    fn new(record: &'a mut ConstraintImpulse, constraint: &PreparedConstraint) -> Self {
        Self {
            record,
            first: constraint.body0,
            second: constraint.body1,
        }
    }

    /// Records a linear impulse at a world point on `body`.
    fn linear(&mut self, bodies: &[Body], body: usize, point: Vector3, impulse: Vector3) {
        let moment = (point - bodies[body].com).cross(impulse);
        if body == self.first {
            self.record.linear0 = self.record.linear0 + impulse;
            self.record.angular0 = self.record.angular0 + moment;
        } else if Some(body) == self.second {
            self.record.linear1 = self.record.linear1 + impulse;
            self.record.angular1 = self.record.angular1 + moment;
        }
    }

    /// Records an angular impulse on `body`.
    fn angular(&mut self, body: usize, impulse: Vector3) {
        if body == self.first {
            self.record.angular0 = self.record.angular0 + impulse;
        } else if Some(body) == self.second {
            self.record.angular1 = self.record.angular1 + impulse;
        }
    }
}

fn apply_pair_impulse(
    bodies: &mut [Body],
    first: usize,
    second: Option<usize>,
    first_point: Vector3,
    second_point: Vector3,
    impulse: Vector3,
    recorder: Option<&mut ImpulseRecorder<'_>>,
) {
    bodies[first].apply_impulse_at(impulse, first_point);
    if let Some(second) = second
        && second != first
    {
        bodies[second].apply_impulse_at(-impulse, second_point);
    }
    if let Some(recorder) = recorder {
        recorder.linear(bodies, first, first_point, impulse);
        if let Some(second) = second
            && second != first
        {
            recorder.linear(bodies, second, second_point, -impulse);
        }
    }
}

fn point_coupling(axis_measured: Vector3, axis_applied: Vector3, arm: Vector3, body: &Body) -> f32 {
    if !body.dynamic() {
        return 0.0;
    }
    let mut value = axis_measured.dot(axis_applied) * body.inv_mass;
    let angular = body.inv_inertia * arm.cross(axis_applied);
    value += angular.cross(arm).dot(axis_measured);
    value
}

/// Solves an equality-constrained point velocity: every `axis · (v_first -
/// v_second)` reaches its target with a simultaneous impulse.
///
/// A point constraint couples its axes strongly through the body rotation, so
/// the axes are solved as one small linear system rather than one by one.
// The body pair, its two world points, the axis set and the impulse sink are
// the natural parameters of this solver helper; grouping them would only add a
// temporary at every call site.
#[allow(clippy::too_many_arguments)]
fn solve_point_axes(
    bodies: &mut [Body],
    first: usize,
    second: Option<usize>,
    first_point: Vector3,
    second_point: Vector3,
    axes: &[Vector3],
    targets: &[f32],
    recorder: &mut ImpulseRecorder<'_>,
) {
    let count = axes.len().min(4);
    if count == 0 {
        return;
    }
    let first_arm = first_point - bodies[first].com;
    let second_arm = second.map_or(Vector3::ZERO, |index| second_point - bodies[index].com);
    let velocity = relative_velocity(bodies, first, second, first_point, second_point);
    let mut matrix = [[0.0_f32; 4]; 4];
    let mut rhs = [0.0_f32; 4];
    for row in 0..count {
        rhs[row] = targets.get(row).copied().unwrap_or(0.0) - velocity.dot(axes[row]);
        for column in 0..count {
            let mut coupling = point_coupling(axes[row], axes[column], first_arm, &bodies[first]);
            if let Some(second) = second {
                coupling += point_coupling(axes[row], axes[column], second_arm, &bodies[second]);
            }
            matrix[row][column] = coupling;
        }
    }
    let Some(solution) = solve_system(&matrix, &rhs, count) else {
        return;
    };
    let mut impulse = Vector3::ZERO;
    for (axis, magnitude) in axes.iter().zip(solution.iter()) {
        impulse = impulse + *axis * *magnitude;
    }
    apply_pair_impulse(
        bodies,
        first,
        second,
        first_point,
        second_point,
        impulse,
        Some(recorder),
    );
}

/// Solves one scalar velocity constraint `axis · (v_first - v_second) = target`.
// Same parameter shape as `solve_point_axes`: a body pair, its contact points,
// the axis and the impulse sink.
#[allow(clippy::too_many_arguments)]
fn solve_velocity_axis(
    bodies: &mut [Body],
    first: usize,
    second: Option<usize>,
    first_point: Vector3,
    second_point: Vector3,
    axis: Vector3,
    target: f32,
    recorder: &mut ImpulseRecorder<'_>,
) {
    let velocity = relative_velocity(bodies, first, second, first_point, second_point).dot(axis);
    let error = target - velocity;
    if error == 0.0 {
        return;
    }
    let first_arm = first_point - bodies[first].com;
    let second_arm = second.map_or(Vector3::ZERO, |index| second_point - bodies[index].com);
    let mass = effective_mass(
        &bodies[first],
        second.map(|index| &bodies[index]),
        first_arm,
        second_arm,
        axis,
    );
    apply_pair_impulse(
        bodies,
        first,
        second,
        first_point,
        second_point,
        axis * (error / mass),
        Some(recorder),
    );
}

fn solve_angular_axis(
    bodies: &mut [Body],
    first: usize,
    second: Option<usize>,
    axis: Vector3,
    target: f32,
    recorder: &mut ImpulseRecorder<'_>,
) {
    let mut velocity = bodies[first].angular.dot(axis);
    if let Some(second) = second {
        velocity -= bodies[second].angular.dot(axis);
    }
    let error = target - velocity;
    if error == 0.0 {
        return;
    }
    let mass = angular_effective_mass(&bodies[first], second.map(|index| &bodies[index]), axis);
    let impulse = axis * (error / mass);
    bodies[first].apply_angular_impulse(impulse);
    recorder.angular(first, impulse);
    if let Some(second) = second
        && second != first
    {
        bodies[second].apply_angular_impulse(-impulse);
        recorder.angular(second, -impulse);
    }
}

/// Spherical coordinate helpers for angle-based constraints.
fn perpendicular_axes(axis: Vector3) -> (Vector3, Vector3) {
    let reference = if axis.y.abs() < 0.9 {
        Vector3::Y_AXIS
    } else {
        Vector3::X_AXIS
    };
    let first = axis.cross(reference).unit();
    (first, axis.cross(first).unit())
}

/// A unit quaternion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    pub fn from_rotation(frame: CFrame) -> Self {
        let m = Mat3::from_cframe(frame.rotation());
        let trace = m.at(0, 0) + m.at(1, 1) + m.at(2, 2);
        let (x, y, z, w) = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            (
                (m.at(2, 1) - m.at(1, 2)) / s,
                (m.at(0, 2) - m.at(2, 0)) / s,
                (m.at(1, 0) - m.at(0, 1)) / s,
                0.25 * s,
            )
        } else if m.at(0, 0) > m.at(1, 1) && m.at(0, 0) > m.at(2, 2) {
            let s = (1.0 + m.at(0, 0) - m.at(1, 1) - m.at(2, 2)).sqrt() * 2.0;
            (
                0.25 * s,
                (m.at(0, 1) + m.at(1, 0)) / s,
                (m.at(0, 2) + m.at(2, 0)) / s,
                (m.at(2, 1) - m.at(1, 2)) / s,
            )
        } else if m.at(1, 1) > m.at(2, 2) {
            let s = (1.0 + m.at(1, 1) - m.at(0, 0) - m.at(2, 2)).sqrt() * 2.0;
            (
                (m.at(0, 1) + m.at(1, 0)) / s,
                0.25 * s,
                (m.at(1, 2) + m.at(2, 1)) / s,
                (m.at(0, 2) - m.at(2, 0)) / s,
            )
        } else {
            let s = (1.0 + m.at(2, 2) - m.at(0, 0) - m.at(1, 1)).sqrt() * 2.0;
            (
                (m.at(0, 2) + m.at(2, 0)) / s,
                (m.at(1, 2) + m.at(2, 1)) / s,
                0.25 * s,
                (m.at(1, 0) - m.at(0, 1)) / s,
            )
        };
        Self::normalized(x, y, z, w)
    }

    fn normalized(x: f32, y: f32, z: f32, w: f32) -> Self {
        let length = (x * x + y * y + z * z + w * w).sqrt();
        if length <= 1e-12 {
            Self {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            }
        } else {
            Self {
                x: x / length,
                y: y / length,
                z: z / length,
                w: w / length,
            }
        }
    }

    fn conjugate(self) -> Self {
        Self {
            x: -self.x,
            y: -self.y,
            z: -self.z,
            w: self.w,
        }
    }

    fn multiply(self, other: Self) -> Self {
        Self {
            x: self.w * other.x + self.x * other.w + self.y * other.z - self.z * other.y,
            y: self.w * other.y - self.x * other.z + self.y * other.w + self.z * other.x,
            z: self.w * other.z + self.x * other.y - self.y * other.x + self.z * other.w,
            w: self.w * other.w - self.x * other.x - self.y * other.y - self.z * other.z,
        }
    }

    /// The axis-angle of a unit quaternion. The axis is arbitrary when the
    /// angle is zero.
    fn axis_angle(self) -> (Vector3, f32) {
        let mut quaternion = self;
        if quaternion.w < 0.0 {
            quaternion = Self {
                x: -quaternion.x,
                y: -quaternion.y,
                z: -quaternion.z,
                w: -quaternion.w,
            };
        }
        let sin_half = (quaternion.x * quaternion.x
            + quaternion.y * quaternion.y
            + quaternion.z * quaternion.z)
            .sqrt();
        let angle = 2.0 * sin_half.atan2(quaternion.w);
        if sin_half <= 1e-9 {
            (Vector3::X_AXIS, 0.0)
        } else {
            (
                Vector3::new(
                    quaternion.x / sin_half,
                    quaternion.y / sin_half,
                    quaternion.z / sin_half,
                ),
                angle,
            )
        }
    }

    /// The twist about the local X axis and the remaining swing.
    fn twist_about_x(self) -> (f32, Self) {
        let mut twist = Self::normalized(self.x, 0.0, 0.0, self.w);
        if twist.w < 0.0 {
            twist = Self {
                x: -twist.x,
                y: 0.0,
                z: 0.0,
                w: -twist.w,
            };
        }
        let angle = 2.0 * twist.x.atan2(twist.w);
        let swing = self.multiply(twist.conjugate());
        (angle, swing)
    }
}

/// The relative rotation of two attachment frames: `first⁻¹ * second`.
pub(crate) fn relative_rotation_frames(first: CFrame, second: CFrame) -> CFrame {
    first.rotation().inverse() * second.rotation()
}

/// The hinge angle in radians from a relative rotation.
pub(crate) fn hinge_angle(relative: CFrame) -> f32 {
    Quat::from_rotation(relative).twist_about_x().0
}

/// Extracts the swing (the rotation that is not twist about local X) as a
/// world axis and angle in the frame of `first`.
fn swing_axis_angle(first: CFrame, relative: CFrame) -> Option<(Vector3, f32)> {
    let (_, swing) = Quat::from_rotation(relative).twist_about_x();
    let (axis, angle) = swing.axis_angle();
    if angle.abs() <= 1e-7 {
        None
    } else {
        Some((first.vector_to_world_space(axis), angle))
    }
}

fn weighted_share(first: &Body, second: Option<&Body>) -> (f32, f32) {
    let inverse_first = first.dynamic_inv_mass();
    let inverse_second = second.map_or(0.0, Body::dynamic_inv_mass);
    let total = inverse_first + inverse_second;
    if total <= 0.0 {
        (0.0, 0.0)
    } else {
        (inverse_first / total, inverse_second / total)
    }
}

/// Moves two bodies toward each other by `correction` along the first body's
/// direction.
fn move_pair(bodies: &mut [Body], first: usize, second: Option<usize>, correction: Vector3) {
    let (first_share, second_share) = match second {
        Some(second) => {
            let (a, b) = weighted_share(&bodies[first], Some(&bodies[second]));
            (a, b)
        }
        None => {
            let share = if bodies[first].dynamic() { 1.0 } else { 0.0 };
            (share, 0.0)
        }
    };
    bodies[first].translate(correction * first_share);
    if let Some(second) = second
        && second != first
    {
        bodies[second].translate(-correction * second_share);
    }
}

/// Rotates a pair by an angle about a world axis, split by inverse mass.
fn rotate_pair(
    bodies: &mut [Body],
    first: usize,
    second: Option<usize>,
    axis: Vector3,
    angle: f32,
) {
    let (first_share, second_share) = match second {
        Some(second) => {
            let (a, b) = weighted_share(&bodies[first], Some(&bodies[second]));
            (a, b)
        }
        None => {
            let share = if bodies[first].dynamic() { 1.0 } else { 0.0 };
            (share, 0.0)
        }
    };
    bodies[first].rotate_world(axis, angle * first_share);
    if let Some(second) = second
        && second != first
    {
        bodies[second].rotate_world(axis, -angle * second_share);
    }
}

/// A prepared, active constraint with its body links and attachment frames.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PreparedConstraint {
    pub id: ConstraintId,
    pub kind: ConstraintKind,
    pub body0: usize,
    pub body1: Option<usize>,
    pub local0: CFrame,
    pub local1: Option<CFrame>,
    pub actuated: bool,
}

impl PreparedConstraint {
    pub fn frame0(&self, bodies: &[Body]) -> CFrame {
        bodies[self.body0].body_frame() * self.local0
    }

    pub fn frame1(&self, bodies: &[Body]) -> Option<CFrame> {
        self.body1
            .map(|body| bodies[body].body_frame() * self.local1.expect("two-attachment link"))
    }

    pub fn anchors(&self, bodies: &[Body]) -> (Vector3, Option<Vector3>) {
        let first = self.frame0(bodies).position();
        (first, self.frame1(bodies).map(|frame| frame.position()))
    }
}

/// Builds the prepared constraints for the current bodies.
pub(crate) fn prepare_constraints(
    constraints: &[Option<Constraint>],
    attachments: &[Option<Attachment>],
    bodies: &[Body],
    part_body: &[Option<usize>],
) -> Vec<PreparedConstraint> {
    let mut prepared = Vec::new();
    for constraint in constraints.iter().flatten() {
        if !constraint.enabled {
            continue;
        }
        let Some((body0, local0)) =
            link_body(attachments, bodies, part_body, constraint.attachment0)
        else {
            continue;
        };
        let second = constraint
            .attachment1
            .and_then(|id| link_body(attachments, bodies, part_body, Some(id)));
        if constraint.kind.needs_second_attachment() && second.is_none() {
            continue;
        }
        if let Some((body1, _)) = second
            && body1 == body0
        {
            continue;
        }
        prepared.push(PreparedConstraint {
            id: constraint.id,
            kind: constraint.kind,
            body0,
            body1: second.map(|(body, _)| body),
            local0,
            local1: second.map(|(_, local)| local),
            actuated: is_actuated(constraint.kind),
        });
    }
    prepared
}

fn link_body(
    attachments: &[Option<Attachment>],
    bodies: &[Body],
    part_body: &[Option<usize>],
    attachment: Option<AttachmentId>,
) -> Option<(usize, CFrame)> {
    let attachment = attachment?;
    let attachment = attachments.get(attachment.raw() as usize)?.as_ref()?;
    let body = *part_body.get(attachment.part.slot())?.as_ref()?;
    let slot = bodies[body]
        .parts
        .iter()
        .position(|slot| slot.id == attachment.part)?;
    let body_frame = bodies[body].body_frame();
    let world = bodies[body].part_frame(slot) * attachment.cframe;
    Some((body, body_frame.inverse() * world))
}

fn is_actuated(kind: ConstraintKind) -> bool {
    match kind {
        ConstraintKind::Hinge(hinge) => match hinge.actuator_type {
            ActuatorType::None => false,
            ActuatorType::Motor => hinge.angular_velocity != 0.0,
            ActuatorType::Servo => true,
        },
        ConstraintKind::Prismatic(prismatic) => match prismatic.actuator_type {
            ActuatorType::None => false,
            ActuatorType::Motor => prismatic.velocity != 0.0,
            ActuatorType::Servo => true,
        },
        ConstraintKind::AlignPosition(_)
        | ConstraintKind::AlignOrientation(_)
        | ConstraintKind::LinearVelocity(_)
        | ConstraintKind::AngularVelocity(_) => true,
        ConstraintKind::VectorForce(force) => force.force.magnitude() > 0.0,
        ConstraintKind::Torque(torque) => torque.torque.magnitude() > 0.0,
        ConstraintKind::Spring(spring) => spring.stiffness > 0.0,
        ConstraintKind::Rope(rope) => rope.winch_enabled && rope.winch_speed > 0.0,
        _ => false,
    }
}

/// Installs the per-step contact points into a manifold-backed constraint.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ContactPointState {
    pub position: Vector3,
    pub depth: f32,
    pub normal_impulse: f32,
    pub tangent_impulse: [f32; 2],
    pub tangent: [Vector3; 2],
    pub target_normal_velocity: f32,
}

/// A contact constraint between two bodies for one pair of parts.
#[derive(Debug, Clone)]
pub(crate) struct ContactConstraint {
    pub body0: usize,
    pub body1: usize,
    pub normal: Vector3,
    pub friction: f32,
    pub points: [ContactPointState; 4],
    pub count: usize,
}

impl ContactConstraint {
    fn new(
        body0: usize,
        body1: usize,
        normal: Vector3,
        friction: f32,
        restitution: f32,
        manifold: &Manifold,
        bodies: &[Body],
    ) -> Self {
        let mut constraint = Self {
            body0,
            body1,
            normal,
            friction,
            points: [ContactPointState {
                position: Vector3::ZERO,
                depth: 0.0,
                normal_impulse: 0.0,
                tangent_impulse: [0.0; 2],
                tangent: [Vector3::X_AXIS, Vector3::Y_AXIS],
                target_normal_velocity: 0.0,
            }; 4],
            count: 0,
        };
        let (first_tangent, second_tangent) = perpendicular_axes(normal);
        for (index, point) in manifold.points().iter().enumerate() {
            if index >= 4 {
                break;
            }
            let velocity = relative_velocity_from_points(bodies, body0, body1, point.position);
            let approach = velocity.dot(normal);
            let target = if approach < -RESTITUTION_VELOCITY_THRESHOLD {
                -restitution * approach
            } else {
                0.0
            };
            constraint.points[index] = ContactPointState {
                position: point.position,
                depth: point.depth,
                normal_impulse: 0.0,
                tangent_impulse: [0.0; 2],
                tangent: [first_tangent, second_tangent],
                target_normal_velocity: target.max(0.0),
            };
            constraint.count += 1;
        }
        constraint
    }

    fn max_depth(&self) -> f32 {
        self.points[..self.count]
            .iter()
            .map(|point| point.depth)
            .fold(0.0, f32::max)
    }
}

fn relative_velocity_from_points(
    bodies: &[Body],
    first: usize,
    second: usize,
    point: Vector3,
) -> Vector3 {
    bodies[first].velocity_at(point) - bodies[second].velocity_at(point)
}

/// Builds contact constraints for all eligible part pairs.
///
/// `pairs` is the sorted list of part pairs whose bounds overlap; the body
/// index of each part is resolved through `part_body`.
/// One bounds-overlapping part pair with its contact geometry and filtering.
#[derive(Debug, Clone)]
pub(crate) struct PairContact {
    /// The lower part id.
    pub first: PartId,
    /// The higher part id.
    pub second: PartId,
    pub body0: usize,
    pub body1: usize,
    pub slot0: usize,
    pub slot1: usize,
    /// Whether the pair can produce a collision response.
    pub collision: bool,
    /// Whether the pair can produce touch events.
    pub touch: bool,
    /// The exact contact manifold, when the shapes are within tolerance.
    pub manifold: Option<Manifold>,
}

/// Evaluates every bounds-overlapping part pair for collisions and touches.
pub(crate) fn evaluate_pairs(
    bodies: &[Body],
    part_body: &[Option<usize>],
    pairs: &[(PartId, PartId)],
    groups: &CollisionGroups,
    no_collision: &BTreeSet<(PartId, PartId)>,
    touches_use_collision_groups: bool,
) -> Vec<PairContact> {
    let mut evaluated = Vec::with_capacity(pairs.len());
    for (first, second) in pairs {
        let (Some(body0), Some(body1)) = (part_body[first.slot()], part_body[second.slot()]) else {
            continue;
        };
        let (Some(slot0), Some(slot1)) = (
            slot_of(bodies, body0, *first),
            slot_of(bodies, body1, *second),
        ) else {
            continue;
        };
        let first_part = &bodies[body0].parts[slot0];
        let second_part = &bodies[body1].parts[slot1];
        let same_body = body0 == body1;
        let filtered = no_collision.contains(&(*first, *second));
        let group_collidable =
            groups.slots_collidable(first_part.group_slot, second_part.group_slot);
        let collision = !same_body
            && !filtered
            && first_part.can_collide
            && second_part.can_collide
            && group_collidable;
        let touch = !same_body
            && !filtered
            && first_part.can_touch
            && second_part.can_touch
            && (!first_part.anchored || !second_part.anchored)
            && (!touches_use_collision_groups || group_collidable);
        let manifold = if collision || touch {
            part_manifold(bodies, body0, slot0, body1, slot1)
        } else {
            None
        };
        evaluated.push(PairContact {
            first: *first,
            second: *second,
            body0,
            body1,
            slot0,
            slot1,
            collision,
            touch,
            manifold,
        });
    }
    evaluated
}

/// Builds contact constraints from evaluated part pairs.
pub(crate) fn build_contacts(bodies: &[Body], pairs: &[PairContact]) -> Vec<ContactConstraint> {
    let mut contacts = Vec::new();
    for pair in pairs {
        if !pair.collision || pair.body0 == pair.body1 {
            continue;
        }
        let Some(manifold) = pair.manifold else {
            continue;
        };
        if manifold.is_empty() {
            continue;
        }
        let first = &bodies[pair.body0].parts[pair.slot0];
        let second = &bodies[pair.body1].parts[pair.slot1];
        let friction = crate::material::blended_friction(&first.properties, &second.properties);
        let restitution =
            crate::material::blended_elasticity(&first.properties, &second.properties);
        contacts.push(ContactConstraint::new(
            pair.body0,
            pair.body1,
            manifold.normal,
            friction,
            restitution,
            &manifold,
            bodies,
        ));
    }
    contacts
}

fn slot_of(bodies: &[Body], body: usize, part: PartId) -> Option<usize> {
    bodies[body].parts.iter().position(|slot| slot.id == part)
}

/// Solves all contact constraints for one iteration.
///
/// The normal impulses of a manifold are solved together: four corner
/// contacts of a resting box are strongly coupled through the body's
/// rotation, and a per-point Gauss-Seidel sweep converges too slowly there.
/// The block solve computes the exact normal-impulse vector for the manifold
/// and resolves the non-penetration clamp with an active set. Friction is
/// solved per point against the normal impulse.
pub(crate) fn solve_contacts(bodies: &mut [Body], contacts: &mut [ContactConstraint]) {
    for contact in contacts.iter_mut() {
        solve_contact_normals(bodies, contact);
        solve_contact_friction(bodies, contact);
    }
}

fn contact_arm(bodies: &[Body], body: usize, point: Vector3) -> Vector3 {
    point - bodies[body].com
}

/// The coupling of the normal impulse at point `apply` with the normal
/// velocity at point `measure`.
fn normal_coupling(
    first: &Body,
    second: &Body,
    measure_first: Vector3,
    measure_second: Vector3,
    apply_first: Vector3,
    apply_second: Vector3,
    normal: Vector3,
) -> f32 {
    let mut value = 0.0;
    if first.dynamic() {
        value += first.inv_mass;
        let angular = first.inv_inertia * apply_first.cross(normal);
        value += angular.cross(measure_first).dot(normal);
    }
    if second.dynamic() {
        value += second.inv_mass;
        let angular = second.inv_inertia * apply_second.cross(normal);
        value += angular.cross(measure_second).dot(normal);
    }
    value
}

fn solve_system(matrix: &[[f32; 4]; 4], rhs: &[f32; 4], count: usize) -> Option<[f32; 4]> {
    let mut augmented = [[0.0_f64; 5]; 4];
    for row in 0..count {
        for column in 0..count {
            augmented[row][column] = f64::from(matrix[row][column]);
        }
        augmented[row][count] = f64::from(rhs[row]);
    }
    for column in 0..count {
        let mut pivot = column;
        for row in column + 1..count {
            if augmented[row][column].abs() > augmented[pivot][column].abs() {
                pivot = row;
            }
        }
        if augmented[pivot][column].abs() <= 1e-12 {
            return None;
        }
        if pivot != column {
            augmented.swap(pivot, column);
        }
        let divisor = augmented[column][column];
        for value in &mut augmented[column][column..=count] {
            *value /= divisor;
        }
        for row in 0..count {
            if row == column {
                continue;
            }
            let factor = augmented[row][column];
            if factor == 0.0 {
                continue;
            }
            for value in column..=count {
                augmented[row][value] -= factor * augmented[column][value];
            }
        }
    }
    let mut solution = [0.0_f32; 4];
    for row in 0..count {
        solution[row] = augmented[row][count] as f32;
    }
    Some(solution)
}

fn solve_contact_normals(bodies: &mut [Body], contact: &mut ContactConstraint) {
    let count = contact.count;
    if count == 0 {
        return;
    }
    let normal = contact.normal;
    let first = contact.body0;
    let second = contact.body1;
    let mut arms_first = [Vector3::ZERO; 4];
    let mut arms_second = [Vector3::ZERO; 4];
    let mut velocities = [0.0_f32; 4];
    let mut targets = [0.0_f32; 4];
    let mut matrix = [[0.0_f32; 4]; 4];
    for index in 0..count {
        let point = contact.points[index];
        arms_first[index] = contact_arm(bodies, first, point.position);
        arms_second[index] = contact_arm(bodies, second, point.position);
        velocities[index] =
            relative_velocity(bodies, first, Some(second), point.position, point.position)
                .dot(normal);
        targets[index] = point.target_normal_velocity;
        for other in 0..count {
            matrix[index][other] = normal_coupling(
                &bodies[first],
                &bodies[second],
                arms_first[index],
                arms_second[index],
                arms_first[other],
                arms_second[other],
                normal,
            );
        }
    }
    let mut previous = [0.0_f32; 4];
    for index in 0..count {
        previous[index] = contact.points[index].normal_impulse;
    }
    let mut rhs = [0.0_f32; 4];
    for index in 0..count {
        let mut value = targets[index] - velocities[index];
        for other in 0..count {
            value += matrix[index][other] * previous[other];
        }
        rhs[index] = value;
    }
    let mut active = [true; 4];
    let mut solution = [0.0_f32; 4];
    let mut solved = false;
    for _ in 0..count {
        let mut active_indices = [0_usize; 4];
        let mut active_count = 0;
        for (index, is_active) in active.iter().enumerate().take(count) {
            if *is_active {
                active_indices[active_count] = index;
                active_count += 1;
            }
        }
        if active_count == 0 {
            solution = [0.0; 4];
            solved = true;
            break;
        }
        let mut reduced_matrix = [[0.0_f32; 4]; 4];
        let mut reduced_rhs = [0.0_f32; 4];
        for row in 0..active_count {
            for column in 0..active_count {
                reduced_matrix[row][column] = matrix[active_indices[row]][active_indices[column]];
            }
            reduced_rhs[row] = rhs[active_indices[row]];
        }
        let Some(reduced) = solve_system(&reduced_matrix, &reduced_rhs, active_count) else {
            break;
        };
        let mut candidate = [0.0_f32; 4];
        let mut most_negative = None;
        for row in 0..active_count {
            let index = active_indices[row];
            candidate[index] = reduced[row];
            if candidate[index] < 0.0 {
                most_negative = Some(index);
            }
        }
        if let Some(index) = most_negative {
            active[index] = false;
            continue;
        }
        solution = candidate;
        solved = true;
        break;
    }
    if !solved {
        // A singular manifold falls back to the scalar projection.
        for index in 0..count {
            let point = contact.points[index];
            let velocity =
                relative_velocity(bodies, first, Some(second), point.position, point.position)
                    .dot(normal);
            if velocity < point.target_normal_velocity {
                let mass = effective_mass(
                    &bodies[first],
                    Some(&bodies[second]),
                    arms_first[index],
                    arms_second[index],
                    normal,
                );
                let applied = (point.target_normal_velocity - velocity) / mass;
                let accumulated = (point.normal_impulse + applied).max(0.0);
                let delta = accumulated - point.normal_impulse;
                contact.points[index].normal_impulse = accumulated;
                apply_pair_impulse(
                    bodies,
                    first,
                    Some(second),
                    point.position,
                    point.position,
                    normal * delta,
                    None,
                );
            }
        }
        return;
    }
    for index in 0..count {
        let delta = solution[index] - previous[index];
        contact.points[index].normal_impulse = solution[index].max(0.0);
        if delta != 0.0 {
            apply_pair_impulse(
                bodies,
                first,
                Some(second),
                contact.points[index].position,
                contact.points[index].position,
                normal * delta,
                None,
            );
        }
    }
}

fn solve_contact_friction(bodies: &mut [Body], contact: &mut ContactConstraint) {
    let friction = contact.friction;
    for index in 0..contact.count {
        let point = contact.points[index];
        let first_arm = contact_arm(bodies, contact.body0, point.position);
        let second_arm = contact_arm(bodies, contact.body1, point.position);
        let limit = friction * contact.points[index].normal_impulse;
        for axis_index in 0..2 {
            let tangent = contact.points[index].tangent[axis_index];
            let velocity = relative_velocity(
                bodies,
                contact.body0,
                Some(contact.body1),
                point.position,
                point.position,
            )
            .dot(tangent);
            let mass = effective_mass(
                &bodies[contact.body0],
                Some(&bodies[contact.body1]),
                first_arm,
                second_arm,
                tangent,
            );
            let applied = -velocity / mass;
            let accumulated =
                (contact.points[index].tangent_impulse[axis_index] + applied).clamp(-limit, limit);
            let delta = accumulated - contact.points[index].tangent_impulse[axis_index];
            contact.points[index].tangent_impulse[axis_index] = accumulated;
            apply_pair_impulse(
                bodies,
                contact.body0,
                Some(contact.body1),
                point.position,
                point.position,
                tangent * delta,
                None,
            );
        }
    }
}

/// Removes penetration left by the velocity solve.
pub(crate) fn correct_contacts(bodies: &mut [Body], contacts: &[ContactConstraint]) {
    for contact in contacts {
        let depth = contact.max_depth() - CONTACT_SLOP;
        if depth <= 0.0 {
            continue;
        }
        let inverse_first = bodies[contact.body0].dynamic_inv_mass();
        let inverse_second = bodies[contact.body1].dynamic_inv_mass();
        let total = inverse_first + inverse_second;
        if total <= 0.0 {
            continue;
        }
        let correction = contact.normal * (depth * PROJECTION_FACTOR / total);
        bodies[contact.body0].translate(correction * inverse_first);
        bodies[contact.body1].translate(-correction * inverse_second);
    }
}

/// Runs the velocity iterations for contacts and constraints.
pub(crate) fn solve_iterations(
    bodies: &mut [Body],
    contacts: &mut [ContactConstraint],
    constraints: &[PreparedConstraint],
    impulses: &mut [ConstraintImpulse],
) {
    for _ in 0..SOLVER_ITERATIONS {
        solve_contacts(bodies, contacts);
        solve_constraint_velocities(bodies, constraints, impulses);
    }
}

/// Solves the velocity-level part of the mechanical constraints.
fn solve_constraint_velocities(
    bodies: &mut [Body],
    constraints: &[PreparedConstraint],
    impulses: &mut [ConstraintImpulse],
) {
    for (index, constraint) in constraints.iter().enumerate() {
        let record = &mut impulses[index];
        match constraint.kind {
            ConstraintKind::BallSocket(_) => solve_ball_socket(bodies, constraint, record),
            ConstraintKind::Hinge(hinge) => solve_hinge(bodies, constraint, &hinge, record),
            ConstraintKind::Prismatic(prismatic) => {
                solve_prismatic(bodies, constraint, &prismatic, record);
            }
            ConstraintKind::Rope(rope) => solve_rope(bodies, constraint, rope.length, record),
            ConstraintKind::Rod(rod) => solve_rod(bodies, constraint, rod.length, record),
            ConstraintKind::Spring(spring) if spring.limits_enabled => {
                solve_spring_limits(bodies, constraint, &spring, record);
            }
            _ => {}
        }
    }
}

fn solve_ball_socket(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    record: &mut ConstraintImpulse,
) {
    let (first, second) = constraint.anchors(bodies);
    let Some(second) = second else {
        return;
    };
    let mut recorder = ImpulseRecorder::new(record, constraint);
    solve_point_axes(
        bodies,
        constraint.body0,
        constraint.body1,
        first,
        second,
        &[Vector3::X_AXIS, Vector3::Y_AXIS, Vector3::Z_AXIS],
        &[0.0, 0.0, 0.0],
        &mut recorder,
    );
}

fn solve_hinge(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    hinge: &crate::constraint::Hinge,
    record: &mut ConstraintImpulse,
) {
    let mut recorder = ImpulseRecorder::new(record, constraint);
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let first = first_frame.position();
    let second = second_frame.position();
    solve_point_axes(
        bodies,
        constraint.body0,
        constraint.body1,
        first,
        second,
        &[Vector3::X_AXIS, Vector3::Y_AXIS, Vector3::Z_AXIS],
        &[0.0, 0.0, 0.0],
        &mut recorder,
    );
    let hinge_axis = first_frame.right_vector();
    let (first_perpendicular, second_perpendicular) = perpendicular_axes(hinge_axis);
    solve_angular_axis(
        bodies,
        constraint.body0,
        constraint.body1,
        first_perpendicular,
        0.0,
        &mut recorder,
    );
    solve_angular_axis(
        bodies,
        constraint.body0,
        constraint.body1,
        second_perpendicular,
        0.0,
        &mut recorder,
    );

    if hinge.limits_enabled {
        let relative = relative_rotation_frames(first_frame, second_frame);
        let angle = hinge_angle(relative);
        let lower = hinge.lower_angle.to_radians();
        let upper = hinge.upper_angle.to_radians();
        let second_body = constraint.body1.expect("two links");
        let angular_velocity = bodies[second_body].angular.dot(hinge_axis)
            - bodies[constraint.body0].angular.dot(hinge_axis);
        let target = if (angle < lower && angular_velocity <= 0.0)
            || (angle > upper && angular_velocity >= 0.0)
        {
            Some(0.0)
        } else {
            None
        };
        if let Some(target) = target {
            solve_angular_axis(
                bodies,
                second_body,
                Some(constraint.body0),
                hinge_axis,
                target,
                &mut recorder,
            );
        }
    }
}

fn solve_prismatic(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    prismatic: &crate::constraint::Prismatic,
    record: &mut ConstraintImpulse,
) {
    let mut recorder = ImpulseRecorder::new(record, constraint);
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let first = first_frame.position();
    let second = second_frame.position();
    let axis = first_frame.right_vector();
    let (first_perpendicular, second_perpendicular) = perpendicular_axes(axis);
    // Positive relative velocity is body1 minus body0.
    let second_body = constraint.body1.expect("prismatic has two links");
    solve_point_axes(
        bodies,
        second_body,
        Some(constraint.body0),
        second,
        first,
        &[first_perpendicular, second_perpendicular],
        &[0.0, 0.0],
        &mut recorder,
    );
    for angular in [Vector3::X_AXIS, Vector3::Y_AXIS, Vector3::Z_AXIS] {
        solve_angular_axis(
            bodies,
            constraint.body0,
            constraint.body1,
            angular,
            0.0,
            &mut recorder,
        );
    }
    if prismatic.limits_enabled {
        let position = (second - first).dot(axis);
        let relative_velocity = bodies[second_body].velocity_at(second).dot(axis)
            - bodies[constraint.body0].velocity_at(first).dot(axis);
        let target = if (position < prismatic.lower_limit && relative_velocity <= 0.0)
            || (position > prismatic.upper_limit && relative_velocity >= 0.0)
        {
            Some(0.0)
        } else {
            None
        };
        if let Some(target) = target {
            solve_velocity_axis(
                bodies,
                second_body,
                Some(constraint.body0),
                second,
                first,
                axis,
                target,
                &mut recorder,
            );
        }
    }
}

fn solve_rod(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    length: f32,
    record: &mut ConstraintImpulse,
) {
    let (first, Some(second)) = constraint.anchors(bodies) else {
        return;
    };
    let delta = second - first;
    let distance = delta.magnitude();
    if distance <= 1e-6 {
        return;
    }
    let normal = delta / distance;
    let _ = length;
    let mut recorder = ImpulseRecorder::new(record, constraint);
    solve_velocity_axis(
        bodies,
        constraint.body1.expect("two links"),
        Some(constraint.body0),
        second,
        first,
        normal,
        0.0,
        &mut recorder,
    );
}

fn solve_rope(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    length: f32,
    record: &mut ConstraintImpulse,
) {
    let (first, Some(second)) = constraint.anchors(bodies) else {
        return;
    };
    let delta = second - first;
    let distance = delta.magnitude();
    if distance <= length + CONTACT_TOLERANCE || distance <= 1e-6 {
        return;
    }
    let normal = delta / distance;
    let second_body = constraint.body1.expect("two links");
    let relative = bodies[second_body].velocity_at(second).dot(normal)
        - bodies[constraint.body0].velocity_at(first).dot(normal);
    let _ = length;
    let target = 0.0;
    if relative <= target {
        return;
    }
    let first_arm = first - bodies[constraint.body0].com;
    let second_arm = second - bodies[second_body].com;
    let mass = effective_mass(
        &bodies[second_body],
        Some(&bodies[constraint.body0]),
        second_arm,
        first_arm,
        normal,
    );
    // A rope only pulls: the impulse on the second attachment is along -normal.
    let impulse = -(relative - target) / mass;
    if impulse >= 0.0 {
        return;
    }
    bodies[second_body].apply_impulse_at(normal * impulse, second);
    bodies[constraint.body0].apply_impulse_at(-normal * impulse, first);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.linear(bodies, second_body, second, normal * impulse);
    recorder.linear(bodies, constraint.body0, first, -normal * impulse);
}

fn solve_spring_limits(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    spring: &crate::constraint::Spring,
    record: &mut ConstraintImpulse,
) {
    let (first, Some(second)) = constraint.anchors(bodies) else {
        return;
    };
    let delta = second - first;
    let distance = delta.magnitude();
    if distance <= 1e-6 {
        return;
    }
    let normal = delta / distance;
    if distance < spring.min_length || distance > spring.max_length {
        let mut recorder = ImpulseRecorder::new(record, constraint);
        solve_velocity_axis(
            bodies,
            constraint.body1.expect("two links"),
            Some(constraint.body0),
            second,
            first,
            normal,
            0.0,
            &mut recorder,
        );
    }
}

/// Runs the position projection for the hard constraints.
pub(crate) fn project_constraints(bodies: &mut [Body], constraints: &[PreparedConstraint]) {
    for _ in 0..PROJECTION_ITERATIONS {
        for constraint in constraints {
            match constraint.kind {
                ConstraintKind::BallSocket(_) => project_ball_socket(bodies, constraint),
                ConstraintKind::Hinge(hinge) => project_hinge(bodies, constraint, &hinge),
                ConstraintKind::Prismatic(prismatic) => {
                    project_prismatic(bodies, constraint, &prismatic);
                }
                ConstraintKind::Rope(rope) => {
                    project_distance(bodies, constraint, Some(rope.length), false)
                }
                ConstraintKind::Rod(rod) => {
                    project_distance(bodies, constraint, Some(rod.length), true)
                }
                ConstraintKind::Spring(spring) => {
                    if spring.limits_enabled {
                        project_spring_limits(bodies, constraint, &spring);
                    }
                }
                ConstraintKind::AlignPosition(align) => {
                    if align.rigidity_enabled {
                        project_align_position(bodies, constraint, &align);
                    }
                }
                ConstraintKind::AlignOrientation(align) if align.rigidity_enabled => {
                    project_align_orientation(bodies, constraint, &align);
                }
                _ => {}
            }
        }
    }
}

fn project_ball_socket(bodies: &mut [Body], constraint: &PreparedConstraint) {
    let ball_socket = match constraint.kind {
        ConstraintKind::BallSocket(ball_socket) => ball_socket,
        _ => return,
    };
    let (first, Some(second)) = constraint.anchors(bodies) else {
        return;
    };
    let error = first - second;
    if error.magnitude() > 1e-6 {
        move_pair(
            bodies,
            constraint.body0,
            constraint.body1,
            -error * PROJECTION_FACTOR,
        );
    }
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let first_axis = first_frame.right_vector();
    let second_axis = second_frame.right_vector();
    if ball_socket.limits_enabled {
        let tilt = first_axis.angle(second_axis);
        let limit = ball_socket.upper_angle.to_radians();
        if tilt > limit {
            let correction = CFrame::from_rotation_between_vectors(second_axis, first_axis);
            let (axis, angle) = Quat::from_rotation(correction).axis_angle();
            let amount = (tilt - limit) / tilt.max(1e-6);
            // `rotate_pair(a)` turns the second frame by `-a`, so the sign is
            // inverted to pull the second axis back into the cone.
            rotate_pair(
                bodies,
                constraint.body0,
                constraint.body1,
                axis,
                -angle * amount * PROJECTION_FACTOR,
            );
        }
    }
    if ball_socket.twist_limits_enabled {
        let first_frame = constraint.frame0(bodies);
        let Some(second_frame) = constraint.frame1(bodies) else {
            return;
        };
        let relative = relative_rotation_frames(first_frame, second_frame);
        let angle = hinge_angle(relative);
        let lower = ball_socket.twist_lower_angle.to_radians();
        let upper = ball_socket.twist_upper_angle.to_radians();
        let target = angle.clamp(lower, upper);
        if (target - angle).abs() > 1e-6 {
            rotate_pair(
                bodies,
                constraint.body0,
                constraint.body1,
                first_frame.right_vector(),
                (angle - target) * PROJECTION_FACTOR,
            );
        }
    }
}

fn project_hinge(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    hinge: &crate::constraint::Hinge,
) {
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let error = first_frame.position() - second_frame.position();
    if error.magnitude() > 1e-6 {
        move_pair(
            bodies,
            constraint.body0,
            constraint.body1,
            -error * PROJECTION_FACTOR,
        );
    }
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let relative = relative_rotation_frames(first_frame, second_frame);
    if let Some((axis, angle)) = swing_axis_angle(first_frame, relative) {
        rotate_pair(
            bodies,
            constraint.body0,
            constraint.body1,
            axis,
            angle * PROJECTION_FACTOR,
        );
    }
    if hinge.limits_enabled {
        let first_frame = constraint.frame0(bodies);
        let Some(second_frame) = constraint.frame1(bodies) else {
            return;
        };
        let relative = relative_rotation_frames(first_frame, second_frame);
        let angle = hinge_angle(relative);
        let lower = hinge.lower_angle.to_radians();
        let upper = hinge.upper_angle.to_radians();
        let target = angle.clamp(lower, upper);
        if (target - angle).abs() > 1e-6 {
            rotate_pair(
                bodies,
                constraint.body0,
                constraint.body1,
                first_frame.right_vector(),
                (angle - target) * PROJECTION_FACTOR,
            );
        }
    }
}

fn project_prismatic(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    prismatic: &crate::constraint::Prismatic,
) {
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let first = first_frame.position();
    let second = second_frame.position();
    let axis = first_frame.right_vector();
    let offset = second - first;
    let along = offset.dot(axis);
    let perpendicular = offset - axis * along;
    if perpendicular.magnitude() > 1e-6 {
        move_pair(
            bodies,
            constraint.body0,
            constraint.body1,
            perpendicular * PROJECTION_FACTOR,
        );
    }
    // Align the second frame's rotation with the first.
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let relative = relative_rotation_frames(first_frame, second_frame);
    let (swing_axis, swing_angle) = Quat::from_rotation(relative).axis_angle();
    if swing_angle.abs() > 1e-7 {
        rotate_pair(
            bodies,
            constraint.body0,
            constraint.body1,
            first_frame.vector_to_world_space(swing_axis),
            swing_angle * PROJECTION_FACTOR,
        );
    }
    if prismatic.limits_enabled {
        let first_frame = constraint.frame0(bodies);
        let Some(second_frame) = constraint.frame1(bodies) else {
            return;
        };
        let axis = first_frame.right_vector();
        let position = (second_frame.position() - first_frame.position()).dot(axis);
        let target = position.clamp(prismatic.lower_limit, prismatic.upper_limit);
        if (target - position).abs() > 1e-7 {
            move_pair(
                bodies,
                constraint.body0,
                constraint.body1,
                axis * ((position - target) * PROJECTION_FACTOR),
            );
        }
    }
}

fn project_distance(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    length: Option<f32>,
    equality: bool,
) {
    let (first, Some(second)) = constraint.anchors(bodies) else {
        return;
    };
    let delta = second - first;
    let distance = delta.magnitude();
    if distance <= 1e-6 {
        return;
    }
    let Some(length) = length else {
        return;
    };
    if equality || distance > length {
        let normal = delta / distance;
        // Distance constraints clamp exactly: a rope that stays over its
        // length by a fraction of a stud is observably wrong.
        move_pair(
            bodies,
            constraint.body0,
            constraint.body1,
            normal * (distance - length),
        );
    }
}

fn project_spring_limits(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    spring: &crate::constraint::Spring,
) {
    let (first, Some(second)) = constraint.anchors(bodies) else {
        return;
    };
    let delta = second - first;
    let distance = delta.magnitude();
    if distance <= 1e-6 {
        return;
    }
    let normal = delta / distance;
    let target = distance.clamp(spring.min_length, spring.max_length);
    if (target - distance).abs() > 1e-7 {
        move_pair(
            bodies,
            constraint.body0,
            constraint.body1,
            normal * ((distance - target) * PROJECTION_FACTOR),
        );
    }
}

fn project_align_position(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    align: &crate::constraint::AlignPosition,
) {
    let first_frame = constraint.frame0(bodies);
    let Some(target) = align_target_position(bodies, constraint, align) else {
        return;
    };
    let error = target - first_frame.position();
    if error.magnitude() <= 1e-6 {
        return;
    }
    let correction = error * PROJECTION_FACTOR;
    match (align.reaction_force_enabled, constraint.body1) {
        (true, Some(second)) if second != constraint.body0 => {
            move_pair(bodies, constraint.body0, Some(second), correction);
        }
        _ => bodies[constraint.body0].translate(correction),
    }
}

fn project_align_orientation(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    align: &crate::constraint::AlignOrientation,
) {
    let current = constraint.frame0(bodies).rotation();
    let Some(target) = align_target_rotation(bodies, constraint, align) else {
        return;
    };
    let error = target * current.inverse();
    let (axis, angle) = Quat::from_rotation(error).axis_angle();
    if angle <= 1e-7 {
        return;
    }
    rotate_pair(
        bodies,
        constraint.body0,
        if align.reaction_torque_enabled {
            constraint.body1
        } else {
            None
        },
        axis,
        angle * PROJECTION_FACTOR,
    );
}

fn align_target_position(
    bodies: &[Body],
    constraint: &PreparedConstraint,
    align: &crate::constraint::AlignPosition,
) -> Option<Vector3> {
    match align.mode {
        AlignMode::TwoAttachment => constraint.frame1(bodies).map(|frame| frame.position()),
        AlignMode::OneAttachment => {
            let frame = constraint.frame0(bodies);
            Some(match align.force_relative_to {
                RelativeTo::World => align.position,
                RelativeTo::Attachment0 => frame * align.position,
                RelativeTo::Attachment1 => constraint
                    .frame1(bodies)
                    .map_or(align.position, |frame| frame * align.position),
            })
        }
    }
}

/// The target rotation of an `AlignOrientation` constraint.
fn align_target_rotation(
    bodies: &[Body],
    constraint: &PreparedConstraint,
    align: &crate::constraint::AlignOrientation,
) -> Option<CFrame> {
    let current = constraint.frame0(bodies).rotation();
    let target = match align.mode {
        AlignMode::TwoAttachment => constraint.frame1(bodies)?.rotation(),
        AlignMode::OneAttachment => align.cframe.rotation(),
    };
    match align.align_type {
        AlignType::AllAxes => Some(target),
        AlignType::Parallel | AlignType::PrimaryAxisParallel => {
            let from = current.right_vector();
            let to = target.right_vector();
            Some(CFrame::from_rotation_between_vectors(from, to) * current)
        }
        AlignType::Perpendicular | AlignType::PrimaryAxisPerpendicular => {
            let from = current.right_vector();
            let to = target.right_vector();
            let projected = (from - to * from.dot(to)).unit();
            if projected.magnitude() <= 1e-6 {
                Some(current)
            } else {
                Some(CFrame::from_rotation_between_vectors(from, projected) * current)
            }
        }
        AlignType::PrimaryAxisLookAt => {
            let from = current.right_vector();
            let origin = constraint.frame0(bodies).position();
            let to = (align.look_at_position - origin).unit();
            if to.magnitude() <= 1e-6 {
                Some(current)
            } else {
                Some(CFrame::from_rotation_between_vectors(from, to) * current)
            }
        }
    }
}

/// Applies constant forces, springs, gravity and the velocity-setting movers.
pub(crate) fn apply_forces(
    bodies: &mut [Body],
    constraints: &[PreparedConstraint],
    gravity: Vector3,
    delta: &[f32],
    impulses: &mut [ConstraintImpulse],
) {
    for (index, body) in bodies.iter_mut().enumerate() {
        if body.dynamic() {
            let acceleration = gravity + body.external_force * body.inv_mass;
            body.linear = body.linear + acceleration * delta[index];
            if body.external_torque.dot(body.external_torque) > 0.0 {
                body.angular =
                    body.angular + body.inv_inertia * body.external_torque * delta[index];
            }
            if body.water_damping > 0.0 {
                let factor = (-WATER_DRAG_RATE * body.water_damping * delta[index]).exp();
                body.linear = body.linear * factor;
                body.angular = body.angular * factor;
            }
        }
    }
    for (index, constraint) in constraints.iter().enumerate() {
        let dt = delta[constraint.body0];
        if dt <= 0.0 {
            continue;
        }
        let record = &mut impulses[index];
        match constraint.kind {
            ConstraintKind::Spring(spring) => apply_spring(bodies, constraint, &spring, dt, record),
            ConstraintKind::VectorForce(force) => {
                apply_vector_force(bodies, constraint, &force, dt, record)
            }
            ConstraintKind::Torque(torque) => apply_torque(bodies, constraint, &torque, dt, record),
            ConstraintKind::Rope(rope) => apply_rope_winch(bodies, constraint, &rope, dt, record),
            _ => {}
        }
    }
    for (index, constraint) in constraints.iter().enumerate() {
        let dt = delta[constraint.body0];
        if dt <= 0.0 {
            continue;
        }
        let record = &mut impulses[index];
        match constraint.kind {
            ConstraintKind::AlignPosition(align) => {
                apply_align_position(bodies, constraint, &align, dt, record);
            }
            ConstraintKind::AlignOrientation(align) => {
                apply_align_orientation(bodies, constraint, &align, dt, record);
            }
            ConstraintKind::LinearVelocity(linear) => {
                apply_linear_velocity(bodies, constraint, &linear, dt, record);
            }
            ConstraintKind::AngularVelocity(angular) => {
                apply_angular_velocity(bodies, constraint, &angular, dt, record);
            }
            ConstraintKind::Hinge(hinge) => {
                apply_hinge_actuator(bodies, constraint, &hinge, dt, record);
            }
            ConstraintKind::Prismatic(prismatic) => {
                apply_prismatic_actuator(bodies, constraint, &prismatic, dt, record);
            }
            _ => {}
        }
    }
}

fn apply_hinge_actuator(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    hinge: &crate::constraint::Hinge,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    if hinge.actuator_type == ActuatorType::None {
        return;
    }
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let axis = first_frame.right_vector();
    let Some(second_body) = constraint.body1 else {
        return;
    };
    let current =
        bodies[second_body].angular.dot(axis) - bodies[constraint.body0].angular.dot(axis);
    let target_velocity = match hinge.actuator_type {
        ActuatorType::None => return,
        ActuatorType::Motor => hinge.angular_velocity,
        ActuatorType::Servo => {
            let mut target = hinge.target_angle.to_radians();
            if hinge.limits_enabled {
                target = target.clamp(
                    hinge.lower_angle.to_radians(),
                    hinge.upper_angle.to_radians(),
                );
            }
            let angle = hinge_angle(relative_rotation_frames(first_frame, second_frame));
            let speed = hinge.angular_speed.to_radians();
            ((target - angle) * hinge.angular_responsiveness).clamp(-speed, speed)
        }
    };
    let error = target_velocity - current;
    if error == 0.0 {
        return;
    }
    let mass = angular_effective_mass(&bodies[second_body], Some(&bodies[constraint.body0]), axis);
    let cap = match hinge.actuator_type {
        ActuatorType::Motor => hinge.motor_max_torque,
        _ => hinge.servo_max_torque,
    } * dt;
    let mut impulse = (error / mass).clamp(-cap.abs(), cap.abs());
    if hinge.actuator_type == ActuatorType::Motor && hinge.motor_max_acceleration.is_finite() {
        let limit = hinge.motor_max_acceleration * dt / mass;
        impulse = impulse.clamp(-limit, limit);
    }
    bodies[second_body].apply_angular_impulse(axis * impulse);
    bodies[constraint.body0].apply_angular_impulse(-axis * impulse);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.angular(second_body, axis * impulse);
    recorder.angular(constraint.body0, -axis * impulse);
}

fn apply_prismatic_actuator(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    prismatic: &crate::constraint::Prismatic,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    if prismatic.actuator_type == ActuatorType::None {
        return;
    }
    let first_frame = constraint.frame0(bodies);
    let Some(second_frame) = constraint.frame1(bodies) else {
        return;
    };
    let Some(second_body) = constraint.body1 else {
        return;
    };
    let first = first_frame.position();
    let second = second_frame.position();
    let axis = first_frame.right_vector();
    let position = (second - first).dot(axis);
    let current = bodies[second_body].velocity_at(second).dot(axis)
        - bodies[constraint.body0].velocity_at(first).dot(axis);
    let target_velocity = match prismatic.actuator_type {
        ActuatorType::None => return,
        ActuatorType::Motor => prismatic.velocity,
        ActuatorType::Servo => {
            let mut target = prismatic.target_position;
            if prismatic.limits_enabled {
                target = target.clamp(prismatic.lower_limit, prismatic.upper_limit);
            }
            ((target - position) * prismatic.linear_responsiveness)
                .clamp(-prismatic.speed, prismatic.speed)
        }
    };
    let error = target_velocity - current;
    if error == 0.0 {
        return;
    }
    let mass = effective_mass(
        &bodies[second_body],
        Some(&bodies[constraint.body0]),
        second - bodies[second_body].com,
        first - bodies[constraint.body0].com,
        axis,
    );
    let cap = match prismatic.actuator_type {
        ActuatorType::Motor => prismatic.motor_max_force,
        _ => prismatic.servo_max_force,
    } * dt;
    let mut impulse = (error / mass).clamp(-cap.abs(), cap.abs());
    if prismatic.actuator_type == ActuatorType::Motor
        && prismatic.motor_max_acceleration.is_finite()
    {
        let limit = prismatic.motor_max_acceleration * dt / mass;
        impulse = impulse.clamp(-limit, limit);
    }
    bodies[second_body].apply_impulse_at(axis * impulse, second);
    bodies[constraint.body0].apply_impulse_at(-axis * impulse, first);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.linear(bodies, second_body, second, axis * impulse);
    recorder.linear(bodies, constraint.body0, first, -axis * impulse);
}

fn reference_rotation(
    bodies: &[Body],
    constraint: &PreparedConstraint,
    relative: RelativeTo,
) -> CFrame {
    match relative {
        RelativeTo::World => CFrame::IDENTITY,
        RelativeTo::Attachment0 => constraint.frame0(bodies).rotation(),
        RelativeTo::Attachment1 => constraint
            .frame1(bodies)
            .map_or(CFrame::IDENTITY, |frame| frame.rotation()),
    }
}

fn reference_point(bodies: &[Body], constraint: &PreparedConstraint) -> Vector3 {
    constraint.frame0(bodies).position()
}

fn apply_spring(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    spring: &crate::constraint::Spring,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    let (first, Some(second)) = constraint.anchors(bodies) else {
        return;
    };
    let delta = second - first;
    let distance = delta.magnitude();
    if distance <= 1e-6 {
        return;
    }
    let normal = delta / distance;
    let second_body = constraint.body1.expect("two links");
    let first_velocity = bodies[constraint.body0].velocity_at(first);
    let second_velocity = bodies[second_body].velocity_at(second);
    let velocity = (second_velocity - first_velocity).dot(normal);
    let mut force = -spring.stiffness * (distance - spring.free_length) - spring.damping * velocity;
    if force.is_finite() && spring.max_force.is_finite() {
        force = force.clamp(-spring.max_force, spring.max_force);
    }
    if !force.is_finite() {
        return;
    }
    let impulse = normal * (force * dt);
    bodies[second_body].apply_impulse_at(impulse, second);
    bodies[constraint.body0].apply_impulse_at(-impulse, first);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.linear(bodies, second_body, second, impulse);
    recorder.linear(bodies, constraint.body0, first, -impulse);
}

fn apply_rope_winch(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    rope: &crate::constraint::Rope,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    if !rope.winch_enabled || rope.winch_speed <= 0.0 {
        return;
    }
    let (first, Some(second)) = constraint.anchors(bodies) else {
        return;
    };
    let Some(second_body) = constraint.body1 else {
        return;
    };
    let delta = second - first;
    let distance = delta.magnitude();
    if distance <= 1e-6 {
        return;
    }
    let normal = delta / distance;
    let current = bodies[second_body].velocity_at(second).dot(normal)
        - bodies[constraint.body0].velocity_at(first).dot(normal);
    let target = ((rope.winch_target - distance) * rope.winch_responsiveness)
        .clamp(-rope.winch_speed.max(0.0), 0.0);
    if current <= target {
        return;
    }
    let mass = effective_mass(
        &bodies[second_body],
        Some(&bodies[constraint.body0]),
        second - bodies[second_body].com,
        first - bodies[constraint.body0].com,
        normal,
    );
    let cap = rope.winch_force * dt;
    let impulse = ((target - current) / mass).clamp(-cap.abs(), 0.0);
    bodies[second_body].apply_impulse_at(normal * impulse, second);
    bodies[constraint.body0].apply_impulse_at(-normal * impulse, first);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.linear(bodies, second_body, second, normal * impulse);
    recorder.linear(bodies, constraint.body0, first, -normal * impulse);
}

fn apply_vector_force(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    force: &crate::constraint::VectorForce,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    let rotation = reference_rotation(bodies, constraint, force.relative_to);
    let world = rotation.vector_to_world_space(force.force);
    let impulse = world * dt;
    let point = if force.apply_at_center_of_mass {
        bodies[constraint.body0].com
    } else {
        reference_point(bodies, constraint)
    };
    bodies[constraint.body0].apply_impulse_at(impulse, point);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.linear(bodies, constraint.body0, point, impulse);
    if force.reaction_force_enabled
        && let Some(second) = constraint.body1
    {
        let reaction_point = constraint
            .frame1(bodies)
            .map_or(point, |frame| frame.position());
        bodies[second].apply_impulse_at(-impulse, reaction_point);
        recorder.linear(bodies, second, reaction_point, -impulse);
    }
}

fn apply_torque(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    torque: &crate::constraint::Torque,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    let rotation = reference_rotation(bodies, constraint, torque.relative_to);
    let world = rotation.vector_to_world_space(torque.torque);
    let impulse = world * dt;
    bodies[constraint.body0].apply_angular_impulse(impulse);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.angular(constraint.body0, impulse);
    if torque.reaction_torque_enabled
        && let Some(second) = constraint.body1
    {
        bodies[second].apply_angular_impulse(-impulse);
        recorder.angular(second, -impulse);
    }
}

fn clamp_vector(vector: Vector3, maximum: f32) -> Vector3 {
    if !maximum.is_finite() {
        return vector;
    }
    let magnitude = vector.magnitude();
    if magnitude > maximum && magnitude > 0.0 {
        vector * (maximum / magnitude)
    } else {
        vector
    }
}

fn clamp_per_axis(vector: Vector3, maximum: Vector3) -> Vector3 {
    Vector3::new(
        if maximum.x.is_finite() {
            vector.x.clamp(-maximum.x, maximum.x)
        } else {
            vector.x
        },
        if maximum.y.is_finite() {
            vector.y.clamp(-maximum.y, maximum.y)
        } else {
            vector.y
        },
        if maximum.z.is_finite() {
            vector.z.clamp(-maximum.z, maximum.z)
        } else {
            vector.z
        },
    )
}

/// An impulse cap for a mover.
#[derive(Debug, Clone, Copy)]
enum ImpulseCap {
    Magnitude(f32),
    PerAxis(Vector3),
}

impl ImpulseCap {
    fn apply(self, impulse: Vector3) -> Vector3 {
        match self {
            ImpulseCap::Magnitude(maximum) => clamp_vector(impulse, maximum),
            ImpulseCap::PerAxis(maximum) => clamp_per_axis(impulse, maximum),
        }
    }
}

/// Computes the impulse that makes the velocity at `point` equal `desired`,
/// caps it and applies it. Returns the impulse.
fn servo_velocity(
    bodies: &mut [Body],
    body: usize,
    point: Vector3,
    desired: Vector3,
    cap: ImpulseCap,
    apply_at_center: bool,
    recorder: &mut ImpulseRecorder<'_>,
) -> Vector3 {
    let mut impulse = Vector3::ZERO;
    for axis in [Vector3::X_AXIS, Vector3::Y_AXIS, Vector3::Z_AXIS] {
        let current = bodies[body].velocity_at(point).dot(axis);
        let error = desired.dot(axis) - current;
        let arm = point - bodies[body].com;
        let mass = effective_mass(&bodies[body], None, arm, Vector3::ZERO, axis);
        impulse = impulse + axis * (error / mass);
    }
    impulse = cap.apply(impulse);
    let target = if apply_at_center {
        bodies[body].com
    } else {
        point
    };
    bodies[body].apply_impulse_at(impulse, target);
    recorder.linear(bodies, body, target, impulse);
    impulse
}

fn apply_align_position(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    align: &crate::constraint::AlignPosition,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    let first_frame = constraint.frame0(bodies);
    let Some(target) = align_target_position(bodies, constraint, align) else {
        return;
    };
    let error = target - first_frame.position();
    let desired = clamp_vector(error * align.responsiveness, align.max_velocity);
    let cap = match align.force_limit_mode {
        ForceLimitMode::Magnitude => ImpulseCap::Magnitude(align.max_force * dt),
        ForceLimitMode::PerAxis => ImpulseCap::PerAxis(align.max_axes_force * dt),
    };
    let mut recorder = ImpulseRecorder::new(record, constraint);
    let impulse = servo_velocity(
        bodies,
        constraint.body0,
        first_frame.position(),
        desired,
        cap,
        align.apply_at_center_of_mass,
        &mut recorder,
    );
    if align.reaction_force_enabled
        && let Some(second) = constraint.body1
        && second != constraint.body0
    {
        let point = constraint
            .frame1(bodies)
            .map_or(first_frame.position(), |frame| frame.position());
        bodies[second].apply_impulse_at(-impulse, point);
        recorder.linear(bodies, second, point, -impulse);
    }
}

fn apply_align_orientation(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    align: &crate::constraint::AlignOrientation,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    let current = constraint.frame0(bodies).rotation();
    let Some(target) = align_target_rotation(bodies, constraint, align) else {
        return;
    };
    let error = target * current.inverse();
    let (axis, angle) = Quat::from_rotation(error).axis_angle();
    if angle <= 1e-7 {
        return;
    }
    let desired = clamp_vector(
        axis * (angle * align.responsiveness),
        align.max_angular_velocity,
    );
    let current_angular = bodies[constraint.body0].angular;
    let mut impulse = bodies[constraint.body0].inv_inertia * (desired - current_angular);
    impulse = clamp_vector(impulse, align.max_torque * dt);
    bodies[constraint.body0].apply_angular_impulse(impulse);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.angular(constraint.body0, impulse);
    if align.reaction_torque_enabled
        && let Some(second) = constraint.body1
    {
        bodies[second].apply_angular_impulse(-impulse);
        recorder.angular(second, -impulse);
    }
}

fn apply_linear_velocity(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    linear: &crate::constraint::LinearVelocity,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    let body = constraint.body0;
    let rotation = reference_rotation(bodies, constraint, linear.relative_to);
    let (target, plane_normal) = match linear.velocity_constraint_mode {
        VelocityConstraintMode::Vector => {
            (rotation.vector_to_world_space(linear.vector_velocity), None)
        }
        VelocityConstraintMode::Line => (
            rotation.vector_to_world_space(linear.line_direction.unit()) * linear.line_velocity,
            None,
        ),
        VelocityConstraintMode::Plane => {
            let primary = rotation.vector_to_world_space(linear.primary_tangent_axis.unit());
            let secondary = rotation.vector_to_world_space(linear.secondary_tangent_axis.unit());
            let normal = primary.cross(secondary).unit();
            let target = rotation.vector_to_world_space(linear.plane_velocity);
            (target, Some(normal))
        }
    };
    let mut error = target - bodies[body].linear;
    if let Some(normal) = plane_normal {
        error = error - normal * error.dot(normal);
    }
    let mass = if bodies[body].dynamic() {
        1.0 / bodies[body].inv_mass
    } else {
        0.0
    };
    let mut impulse = error * mass;
    if linear.force_limits_enabled {
        impulse = match (linear.force_limit_mode, plane_normal) {
            (ForceLimitMode::Magnitude, _) => clamp_vector(impulse, linear.max_force * dt),
            (ForceLimitMode::PerAxis, None) => clamp_per_axis(impulse, linear.max_axes_force * dt),
            (ForceLimitMode::PerAxis, Some(normal)) => {
                let primary = rotation.vector_to_world_space(linear.primary_tangent_axis.unit());
                let secondary =
                    rotation.vector_to_world_space(linear.secondary_tangent_axis.unit());
                let cap = linear.max_planar_axes_force * dt;
                let first = impulse.dot(primary).clamp(-cap.x, cap.x);
                let second = impulse.dot(secondary).clamp(-cap.y, cap.y);
                let _ = normal;
                primary * first + secondary * second
            }
        };
    }
    let point = bodies[body].com;
    bodies[body].apply_impulse_at(impulse, point);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.linear(bodies, body, point, impulse);
    if linear.reaction_force_enabled
        && let Some(second) = constraint.body1
    {
        let point = bodies[second].com;
        bodies[second].apply_impulse_at(-impulse, point);
        recorder.linear(bodies, second, point, -impulse);
    }
}

fn apply_angular_velocity(
    bodies: &mut [Body],
    constraint: &PreparedConstraint,
    angular: &crate::constraint::AngularVelocity,
    dt: f32,
    record: &mut ConstraintImpulse,
) {
    let body = constraint.body0;
    let rotation = reference_rotation(bodies, constraint, angular.relative_to);
    let target = rotation.vector_to_world_space(angular.angular_velocity);
    let mut impulse = bodies[body].inv_inertia * (target - bodies[body].angular);
    impulse = clamp_vector(impulse, angular.max_torque * dt);
    bodies[body].apply_angular_impulse(impulse);
    let mut recorder = ImpulseRecorder::new(record, constraint);
    recorder.angular(body, impulse);
    if angular.reaction_torque_enabled
        && let Some(second) = constraint.body1
    {
        bodies[second].apply_angular_impulse(-impulse);
        recorder.angular(second, -impulse);
    }
}

/// The contact manifold of two part shapes, for the touch and contact passes.
pub(crate) fn part_manifold(
    bodies: &[Body],
    first_body: usize,
    first_slot: usize,
    second_body: usize,
    second_slot: usize,
) -> Option<Manifold> {
    contact::manifold(
        &bodies[first_body].part_shape(first_slot),
        &bodies[second_body].part_shape(second_slot),
        CONTACT_TOLERANCE,
    )
}

/// The world axis-aligned bounds of every part, used by the broadphase.
pub(crate) fn part_bounds(bodies: &[Body]) -> Vec<(PartId, usize, usize, crate::aabb::Aabb)> {
    let mut bounds = Vec::new();
    for (body_index, body) in bodies.iter().enumerate() {
        for slot in 0..body.parts.len() {
            let shape = body.part_shape(slot);
            bounds.push((body.parts[slot].id, body_index, slot, shape.world_aabb()));
        }
    }
    bounds
}

/// The candidate part pairs whose world bounds overlap.
pub(crate) fn bound_pairs(
    bounds: &mut [(PartId, usize, usize, crate::aabb::Aabb)],
    tolerance: f32,
) -> Vec<(PartId, PartId)> {
    bounds.sort_by(|first, second| {
        first
            .3
            .min
            .x
            .total_cmp(&second.3.min.x)
            .then_with(|| first.0.cmp(&second.0))
    });
    let mut pairs = Vec::new();
    for index in 0..bounds.len() {
        let first = bounds[index];
        for other in bounds.iter().skip(index + 1) {
            if other.3.min.x > first.3.max.x + tolerance {
                break;
            }
            if other.3.min.y > first.3.max.y + tolerance
                || first.3.min.y > other.3.max.y + tolerance
                || other.3.min.z > first.3.max.z + tolerance
                || first.3.min.z > other.3.max.z + tolerance
            {
                continue;
            }
            let (low, high) = if first.0 < other.0 {
                (first.0, other.0)
            } else {
                (other.0, first.0)
            };
            pairs.push((low, high));
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}
