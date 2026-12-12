//! Rigid-body physics: part mass properties, assemblies, collision grouping,
//! spatial queries and the simulation pipeline.
//!
//! This crate implements `docs/spec/physics.md`:
//!
//! - the material physical-property table and pairwise blending
//!   ([`Material`], [`PhysicalProperties`], [`blended_friction`],
//!   [`blended_elasticity`]);
//! - per-shape volume, centre of mass, mass and inertia for the six primitive
//!   solids ([`PartShape`], [`CollisionShape`]);
//! - `MeshPart` and `PartOperation` collision bodies: a convex hull, an
//!   approximate convex decomposition and exact triangle raycasts, selected by
//!   [`CollisionFidelity`] ([`PartCollision`], [`ConvexHull`],
//!   [`TriangleMesh`]);
//! - rigid joints, assembly activation, root selection and assembly mass,
//!   centre of mass and inertia ([`World`], [`Assembly`], [`Joint`]);
//! - collision groups and no-collision pair filtering ([`CollisionGroups`]);
//! - raycasts, shape casts and overlap queries over a [`World`] with a lazy
//!   bounding-volume broadphase ([`World::raycast`] and friends);
//! - the static terrain collider: triangle casts, contacts, touch and the
//!   buoyancy force hook ([`TerrainCollider`]);
//! - the fixed-timestep simulation: gravity, the fall plane, contact response,
//!   the sleep state machine, touch tracking and the constraint catalogue
//!   ([`World::step`], [`StepReport`], [`SleepState`], [`TouchEvent`],
//!   [`ConstraintKind`]).
//!
//! Parts are plain records with ids: this crate does not depend on the
//! instance tree, and the `rbx-dom` integration maps `BasePart` instances to
//! [`PartId`]s.

mod aabb;
mod assembly;
mod attachment;
mod bvh;
mod cast;
mod collision;
mod constraint;
mod contact;
mod convex;
mod hull;
mod ik;
mod joint;
mod mass;
mod mat3;
mod material;
mod mesh;
mod part;
mod query;
mod shape;
mod simulation;
mod solid;
mod solver;
mod terrain;
mod world;

pub use aabb::Aabb;
pub use assembly::Assembly;
pub use attachment::{Attachment, AttachmentId};
pub use collision::{
    CollisionGroupError, CollisionGroups, DEFAULT_GROUP, MAX_COLLISION_GROUPS,
    NoCollisionConstraint, NoCollisionId,
};
pub use constraint::{
    ActuatorType, AlignMode, AlignOrientation, AlignPosition, AlignType, AngularVelocity,
    BallSocket, Constraint, ConstraintDesc, ConstraintId, ConstraintKind, ForceLimitMode, Hinge,
    LinearVelocity, Prismatic, RelativeTo, Rod, Rope, Spring, Torque, VectorForce,
    VelocityConstraintMode,
};
pub use contact::{CONTACT_TOLERANCE, ContactPoint, MAX_CONTACT_POINTS, Manifold};

/// Builds the contact manifold of two shapes; a convenience re-export used by
/// integration code and tests.
pub fn contact_manifold(
    first: &CollisionShape,
    second: &CollisionShape,
    tolerance: f32,
) -> Option<Manifold> {
    contact::manifold(first, second, tolerance)
}
pub use hull::{ConvexHull, HullFace, MAX_HULL_VERTICES};
pub use ik::{IK_MAX_ITERATIONS, IK_TOLERANCE, IkKind, IkRequest, IkSolution, solve as solve_ik};
pub use joint::{Joint, JointDesc, JointId, JointKind};
pub use mat3::Mat3;
pub use material::{
    MAX_DENSITY, MAX_ELASTICITY, MAX_FRICTION, MAX_WEIGHT, MIN_DENSITY, MIN_ELASTICITY,
    MIN_FRICTION, MIN_WEIGHT, Material, PhysicalProperties, blended_elasticity, blended_friction,
    resolve_physical_properties,
};
pub use mesh::{CollisionFidelity, PartCollision, TriangleMesh};
pub use part::{Part, PartDesc, PartId, PartKind};
pub use query::{
    MAX_CAST_RADIUS, MAX_CAST_SIDE, MAX_OVERLAP_TOLERANCE, OverlapParams, QueryError, QueryFilter,
    RAYCAST_MAX_DISTANCE, RaycastParams, RaycastResult, SHAPE_CAST_MAX_DISTANCE,
    TerrainQueryParams,
};
pub use shape::{
    LocalRayHit, MAX_SIZE_COMPONENT, MIN_PHYSICAL_SIZE_COMPONENT, MIN_SIZE_COMPONENT, PartShape,
    clamp_size, clamp_size_component, physical_size,
};
pub use simulation::{
    DEFAULT_AIR_DENSITY, DEFAULT_FALLEN_PARTS_DESTROY_HEIGHT, DEFAULT_GRAVITY, FALL_HEIGHT_LIMIT,
    PhysicsError, PhysicsSteppingMethod, SolverRate, StepReport, TouchEvent, TouchKind,
    hinge_angle_degrees,
};
pub use solid::{CollisionShape, Solid};
pub use solver::{
    BASE_TIMESTEP, ConstraintImpulse, MAX_WORLDSTEPS_PER_FRAME, RESTITUTION_VELOCITY_THRESHOLD,
    SLEEP_DWELL_SECONDS, SLEEP_LINEAR_ACCELERATION, SLEEP_LINEAR_VELOCITY,
    SLEEP_NEIGHBOUR_LINEAR_VELOCITY, SLEEP_NEIGHBOUR_ROTATIONAL_VELOCITY,
    SLEEP_ROTATIONAL_ACCELERATION, SLEEP_ROTATIONAL_VELOCITY, SleepState, WAKE_ACCELERATION,
    WAKE_CONTACT_SPEED,
};
pub use terrain::{TERRAIN_PART_ID, TerrainCollider, TerrainHit, TerrainTriangle};
pub use world::World;
