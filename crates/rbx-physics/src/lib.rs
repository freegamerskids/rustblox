//! Rigid-body physics: part mass properties, assemblies, collision grouping
//! and spatial queries.
//!
//! This crate implements the non-solver half of `docs/spec/physics.md`:
//!
//! - the material physical-property table and pairwise blending
//!   ([`Material`], [`PhysicalProperties`], [`blended_friction`],
//!   [`blended_elasticity`]);
//! - per-shape volume, centre of mass, mass and inertia for the six primitive
//!   solids ([`PartShape`], [`CollisionShape`]);
//! - rigid joints, assembly activation, root selection and assembly mass,
//!   centre of mass and inertia ([`World`], [`Assembly`], [`Joint`]);
//! - collision groups and no-collision pair filtering ([`CollisionGroups`]);
//! - raycasts, shape casts and overlap queries over a [`World`] with a lazy
//!   bounding-volume broadphase ([`World::raycast`] and friends).
//!
//! The constraint solver, gravity, sleep and touch simulation are a later
//! task. Parts are plain records with ids: this crate does not depend on the
//! instance tree, and the `rbx-dom` integration maps `BasePart` instances to
//! [`PartId`]s.

mod aabb;
mod assembly;
mod bvh;
mod cast;
mod collision;
mod convex;
mod joint;
mod mat3;
mod material;
mod part;
mod query;
mod shape;
mod solid;
mod world;

pub use aabb::Aabb;
pub use assembly::Assembly;
pub use collision::{
    CollisionGroupError, CollisionGroups, DEFAULT_GROUP, MAX_COLLISION_GROUPS,
    NoCollisionConstraint, NoCollisionId,
};
pub use joint::{Joint, JointDesc, JointId, JointKind};
pub use mat3::Mat3;
pub use material::{
    MAX_DENSITY, MAX_ELASTICITY, MAX_FRICTION, MAX_WEIGHT, MIN_DENSITY, MIN_ELASTICITY,
    MIN_FRICTION, MIN_WEIGHT, Material, PhysicalProperties, blended_elasticity, blended_friction,
    resolve_physical_properties,
};
pub use part::{Part, PartDesc, PartId, PartKind};
pub use query::{
    MAX_CAST_RADIUS, MAX_CAST_SIDE, MAX_OVERLAP_TOLERANCE, OverlapParams, QueryError, QueryFilter,
    RAYCAST_MAX_DISTANCE, RaycastParams, RaycastResult, SHAPE_CAST_MAX_DISTANCE,
};
pub use shape::{
    LocalRayHit, MAX_SIZE_COMPONENT, MIN_PHYSICAL_SIZE_COMPONENT, MIN_SIZE_COMPONENT, PartShape,
    clamp_size, clamp_size_component, physical_size,
};
pub use solid::CollisionShape;
pub use world::World;
