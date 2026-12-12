//! Physics-backed implementation of the script host's world queries and
//! simulation.
//!
//! [`PhysicsWorldProvider`] mirrors every `BasePart` under `Workspace` into an
//! [`rbx_physics::World`], mirrors the rigid joints, attachments, constraints
//! and no-collision pairs that connect them, and answers [`WorldQueries`] from
//! that world. At the frame's physics row it also runs [`PhysicsStep`]: the
//! world advances by the frame's simulation delta and the resulting poses and
//! assembly velocities are written back to the tree.
//!
//! The mirror is reconciled lazily: every query, derived-property read and
//! physics step walks the instance tree first. That sees every change made
//! through the tree, whether from Luau or from host tooling, without requiring
//! a second emission observer (the script host already owns the tree's
//! observer). The walk only applies fields that differ from the previous
//! DOM-derived snapshot, so an assembly pose computed by the physics layer is
//! not overwritten on the next read.
//!
//! Write-back updates the snapshot as it produces each write. A later frame
//! therefore compares the tree against the pose the simulation itself wrote,
//! not the pre-step pose, so a simulated move is never mistaken for a script
//! teleport. A script write that lands after the step is preserved: the host
//! skips a physics write whose previous value no longer matches the tree.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use rbx_dom::{Dom, Instance};
use rbx_effects::{BlastEvent, JointKind as BlastJointKind, JointSnapshot, PartSnapshot};
use rbx_math::{CFrame, Vector3};
use rbx_physics::{
    ActuatorType, AlignMode, AlignOrientation, AlignPosition, AlignType, AngularVelocity,
    AttachmentId, BallSocket, CollisionFidelity, ConstraintDesc, ConstraintId, ConstraintKind,
    ForceLimitMode, Hinge, JointDesc, JointId, JointKind, LinearVelocity as PhysicsLinearVelocity,
    Material, NoCollisionId, OverlapParams as PhysicsOverlapParams, PartCollision, PartId,
    PartKind, PartShape, PhysicalProperties as PhysicsProperties, Prismatic, QueryError,
    QueryFilter as PhysicsQueryFilter, RaycastParams as PhysicsRaycastParams, RelativeTo, Rod,
    Rope, Spring, TerrainQueryParams as PhysicsTerrainQueryParams, Torque as PhysicsTorque,
    VectorForce, VelocityConstraintMode, World,
};
use rbx_script::{
    AssemblyVelocity, CollisionSummary, ConstraintBody, EventArg, IkChain, IkGoal, IkKind, IkPose,
    NetworkOwnershipCheck, OverlapQuery, PhysicsStep, PhysicsStepOutput, PhysicsWrite, QueryFilter,
    RaycastQuery, ScriptMetadata, SignalEmission, SignalTarget, TouchKind, TouchTransition,
    WorldQueries, WorldQueryError, WorldRaycastResult,
};
use rbx_variant::{Content, Ref, Variant};

use super::SharedContentHost;
use super::terrain::TerrainEngine;

/// The physics world mirror the host's `Workspace` methods consult.
pub struct PhysicsWorldProvider {
    dom: Rc<Dom>,
    metadata: Rc<dyn ScriptMetadata>,
    world: World,
    parts: BTreeMap<Ref, MirroredPart>,
    by_id: BTreeMap<PartId, Ref>,
    joints: BTreeMap<Ref, MirroredJoint>,
    attachments: BTreeMap<Ref, MirroredAttachment>,
    constraints: BTreeMap<Ref, MirroredConstraint>,
    /// The `IKControl` instances under the mirrored tree, in ascending `Ref`
    /// order.
    ik_controls: Vec<Ref>,
    no_collisions: BTreeMap<Ref, MirroredNoCollision>,
    /// Explicit network-owner assignments per part. An entry exists only
    /// after `SetNetworkOwner`; every part of the assembly receives one.
    network_owners: BTreeMap<Ref, Option<Ref>>,
    /// Automatic-ownership flags per part. A missing entry means automatic.
    network_auto: BTreeMap<Ref, bool>,
    terrain: Option<Rc<RefCell<TerrainEngine>>>,
    terrain_revision: Option<u64>,
    effects: Option<Rc<RefCell<super::effects::EffectsHost>>>,
    frame_delta: f64,
    content: Option<SharedContentHost>,
    /// Tree revision the mirror was last reconciled with.
    synced_revision: Option<u64>,
    /// The distinct instance classes currently mirrored.
    mirror_classes: Vec<&'static str>,
}

impl fmt::Debug for PhysicsWorldProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhysicsWorldProvider")
            .field("parts", &self.parts.len())
            .field("joints", &self.joints.len())
            .field("attachments", &self.attachments.len())
            .field("constraints", &self.constraints.len())
            .finish_non_exhaustive()
    }
}

/// One `BasePart` mirrored into the physics world.
struct MirroredPart {
    instance: Instance,
    id: PartId,
    state: PartState,
}

/// One rigid joint mirrored into the physics world.
struct MirroredJoint {
    id: JointId,
    signature: JointSignature,
}

/// One attachment mirrored into the physics world.
struct MirroredAttachment {
    id: AttachmentId,
    part: PartId,
    cframe: CFrame,
}

/// One constraint mirrored into the physics world.
struct MirroredConstraint {
    id: ConstraintId,
    desc: ConstraintDesc,
}

/// One no-collision exception mirrored into the physics world.
struct MirroredNoCollision {
    id: NoCollisionId,
    part0: PartId,
    part1: PartId,
}

/// The DOM-derived physical state of one part.
///
/// Comparing the previous snapshot with the new one applies only real
/// changes, which keeps physics-owned assembly poses stable.
#[derive(Debug, Clone)]
struct PartState {
    shape: PartShape,
    cframe: CFrame,
    size: Vector3,
    material: Material,
    kind: PartKind,
    name: String,
    anchored: bool,
    can_collide: bool,
    can_query: bool,
    can_touch: bool,
    massless: bool,
    root_priority: i32,
    custom_physical_properties: Option<PhysicsProperties>,
    /// The `(mesh, size, fidelity)` key the collision body was built for.
    collision_key: Option<String>,
    /// The mesh collision body, when the mesh had already loaded.
    collision: Option<Arc<PartCollision>>,
    collision_group: String,
    linear_velocity: Vector3,
    angular_velocity: Vector3,
}

impl PartialEq for PartState {
    fn eq(&self, other: &Self) -> bool {
        let collision_equal = match (&self.collision, &other.collision) {
            (None, None) => true,
            (Some(first), Some(second)) => Arc::ptr_eq(first, second),
            _ => false,
        };
        self.shape == other.shape
            && self.cframe == other.cframe
            && self.size == other.size
            && self.material == other.material
            && self.kind == other.kind
            && self.name == other.name
            && self.anchored == other.anchored
            && self.can_collide == other.can_collide
            && self.can_query == other.can_query
            && self.can_touch == other.can_touch
            && self.massless == other.massless
            && self.root_priority == other.root_priority
            && self.custom_physical_properties == other.custom_physical_properties
            && self.collision_key == other.collision_key
            && collision_equal
            && self.collision_group == other.collision_group
            && self.linear_velocity == other.linear_velocity
            && self.angular_velocity == other.angular_velocity
    }
}

impl PartState {
    fn to_desc(&self) -> rbx_physics::PartDesc {
        rbx_physics::PartDesc {
            shape: self.shape,
            cframe: self.cframe,
            size: self.size,
            material: self.material,
            kind: self.kind,
            name: self.name.clone(),
            anchored: self.anchored,
            can_collide: self.can_collide,
            can_query: self.can_query,
            can_touch: self.can_touch,
            massless: self.massless,
            root_priority: self.root_priority.clamp(-127, 127) as i8,
            custom_physical_properties: self.custom_physical_properties,
            collision: self.collision.clone(),
            collision_group: self.collision_group.clone(),
            assembly_linear_velocity: self.linear_velocity,
            assembly_angular_velocity: self.angular_velocity,
        }
    }
}

/// The fields that decide whether a joint must be rebuilt.
#[derive(Debug, Clone, PartialEq)]
struct JointSignature {
    kind: JointKind,
    part0: PartId,
    part1: PartId,
    enabled: bool,
    c0: CFrame,
    c1: CFrame,
    transform: CFrame,
}

/// A joint reconstructed from one instance.
struct JointCandidate {
    referent: Ref,
    signature: JointSignature,
    desc: JointDesc,
}

/// The instance categories one reconciliation walk collects.
#[derive(Default)]
struct Collected {
    parts: Vec<Instance>,
    joints: Vec<Instance>,
    attachments: Vec<Instance>,
    constraints: Vec<Instance>,
    no_collisions: Vec<Instance>,
    ik_controls: Vec<Instance>,
}

impl PhysicsWorldProvider {
    /// Creates a provider over the same tree the script host uses.
    pub fn new(dom: Rc<Dom>, metadata: Rc<dyn ScriptMetadata>) -> Self {
        Self {
            dom,
            metadata,
            world: World::new(),
            parts: BTreeMap::new(),
            by_id: BTreeMap::new(),
            joints: BTreeMap::new(),
            attachments: BTreeMap::new(),
            constraints: BTreeMap::new(),
            ik_controls: Vec::new(),
            no_collisions: BTreeMap::new(),
            network_owners: BTreeMap::new(),
            network_auto: BTreeMap::new(),
            terrain: None,
            terrain_revision: None,
            effects: None,
            frame_delta: 0.0,
            content: None,
            synced_revision: None,
            mirror_classes: Vec::new(),
        }
    }

    /// Installs the shared content host used to build mesh collision bodies.
    pub fn set_content(&mut self, content: SharedContentHost) {
        self.content = Some(content);
    }

    /// The live physics world, for integration tests and later systems.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The live physics world, mutably.
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Reconciles the mirror with the instance tree.
    ///
    /// Integration code that mutates the world directly between steps calls
    /// this first so the mutation starts from the tree's current state. It is
    /// not safe to call after a step but before the host applies that step's
    /// writes: the tree then still holds the pre-step poses.
    pub fn sync_tree(&mut self) {
        self.sync();
    }

    /// Installs the terrain value the provider mirrors into its world.
    pub fn set_terrain(&mut self, terrain: Rc<RefCell<TerrainEngine>>) {
        self.terrain = Some(terrain);
        self.terrain_revision = None;
    }

    /// Installs the effects host that runs the row-5 blast phase.
    pub fn set_effects(&mut self, effects: Rc<RefCell<super::effects::EffectsHost>>) {
        self.effects = Some(effects);
    }

    /// Records the frame's wall-clock delta for the blast cleanup timer.
    ///
    /// The physics step receives `simDelta`; the effects spec uses
    /// `frameDelta` for the explosion timer, so the engine sets this before
    /// the frame advances.
    pub fn set_frame_delta(&mut self, seconds: f64) {
        self.frame_delta = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.0
        };
    }

    /// The parent assembly's linear velocity at a world position.
    ///
    /// This is the `VelocityInheritance` input of the effects spec: the
    /// assembly linear velocity plus the angular term about the centre of
    /// mass. An anchored or unknown part returns zero.
    pub fn assembly_velocity_at(&mut self, part: Ref, position: Vector3) -> Option<Vector3> {
        let id = self.part_id(part)?;
        let (linear, angular) = {
            let part = self.world.part(id)?;
            (
                part.assembly_linear_velocity(),
                part.assembly_angular_velocity(),
            )
        };
        let Some(center) = self.world.assembly_center_of_mass(id) else {
            return Some(linear);
        };
        if self.world.part(id).is_some_and(|part| part.anchored()) {
            return Some(Vector3::ZERO);
        }
        Some(linear + angular.cross(position - center))
    }

    /// The physics part id mirrored for a tree part.
    pub fn part_id(&self, part: Ref) -> Option<PartId> {
        self.parts.get(&part).map(|mirrored| mirrored.id)
    }

    /// Casts a ray against the current world without reconciling the tree.
    ///
    /// This is the post-step query a character controller uses before the
    /// host has written the simulated poses back to the tree.
    pub fn raycast_current(
        &self,
        origin: Vector3,
        direction: Vector3,
        filter: &QueryFilter,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError> {
        let params = PhysicsRaycastParams {
            filter: self.physics_filter(filter),
            margin: 0.0,
            size_gradient: 0.0,
            ignore_water: false,
            terrain: self.terrain_query(filter),
        };
        let result = self
            .world
            .raycast(origin, direction, &params)
            .map_err(backend_error)?;
        Ok(self.convert_result(result))
    }

    /// Sweeps an oriented box against the current world without reconciling
    /// the tree.
    pub fn blockcast_current(
        &self,
        cframe: CFrame,
        size: Vector3,
        direction: Vector3,
        filter: &QueryFilter,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError> {
        let params = PhysicsRaycastParams {
            filter: self.physics_filter(filter),
            margin: 0.0,
            size_gradient: 0.0,
            ignore_water: false,
            terrain: self.terrain_query(filter),
        };
        let result = self
            .world
            .blockcast(cframe, size, direction, &params)
            .map_err(backend_error)?;
        Ok(self.convert_result(result))
    }

    /// The current world frame of a part, without reconciling the tree.
    pub fn part_cframe(&self, part: Ref) -> Option<CFrame> {
        self.world
            .part(self.part_id(part)?)
            .map(|part| part.cframe())
    }

    /// The current assembly linear velocity of a part, without reconciling
    /// the tree.
    pub fn assembly_linear_velocity(&self, part: Ref) -> Option<Vector3> {
        self.world
            .part(self.part_id(part)?)
            .map(|part| part.assembly_linear_velocity())
    }

    /// Moves the assembly containing `part` so `part` lands on `cframe`.
    pub fn set_part_cframe(&mut self, part: Ref, cframe: CFrame) -> bool {
        let Some(id) = self.part_id(part) else {
            return false;
        };
        self.world.set_cframe(id, cframe)
    }

    /// Sets the assembly linear velocity of the assembly containing `part`.
    pub fn set_assembly_linear_velocity(&mut self, part: Ref, velocity: Vector3) -> bool {
        let Some(id) = self.part_id(part) else {
            return false;
        };
        self.world.set_assembly_linear_velocity(id, velocity)
    }

    /// Queues every pose and velocity the world changed since the last
    /// write-back.
    ///
    /// A controller that moves an assembly after the step calls this so the
    /// host applies the correction in the same frame.
    pub fn flush_writes(&mut self, output: &mut PhysicsStepOutput) {
        self.write_back(output);
    }

    /// Reconciles the mirror with the instance tree.
    fn sync(&mut self) {
        let revision = self.tree_revision();
        if self.synced_revision != Some(revision) {
            self.sync_tree_walk();
            self.mirror_classes = self.collect_mirror_classes();
            self.synced_revision = Some(self.tree_revision());
        }
        self.sync_terrain();
    }

    /// A tag combining every tree change the physics mirror consumes.
    ///
    /// Parenting changes move whole parts and joint subtrees, so they always
    /// count; property changes count only for the classes currently mirrored
    /// (a new class appears through a parenting change first).
    fn tree_revision(&self) -> u64 {
        let mut revision = self
            .dom
            .structure_epoch()
            .max(self.dom.class_change_epoch("Workspace"))
            .max(self.dom.interface_change_epoch("BasePart"))
            .max(self.dom.interface_change_epoch("Attachment"))
            .max(self.dom.interface_change_epoch("JointInstance"))
            .max(self.dom.interface_change_epoch("Constraint"));
        for class in &self.mirror_classes {
            revision = revision.max(self.dom.class_change_epoch(class));
        }
        revision
    }

    /// The distinct classes of the mirrored parts, joints, attachments,
    /// constraints and no-collision pairs.
    fn collect_mirror_classes(&self) -> Vec<&'static str> {
        let mut classes: Vec<&'static str> = self
            .parts
            .values()
            .map(|mirrored| mirrored.instance.class_name())
            .collect();
        for referent in self
            .joints
            .keys()
            .chain(self.attachments.keys())
            .chain(self.constraints.keys())
            .chain(self.no_collisions.keys())
        {
            if let Some(instance) = self.dom.instance(*referent) {
                classes.push(instance.class_name());
            }
        }
        classes.sort_unstable();
        classes.dedup();
        classes
    }

    /// Forces the next `sync` to walk the tree.
    pub fn invalidate_sync(&mut self) {
        self.synced_revision = None;
    }

    /// Walks `Workspace` and reconciles the mirror with the tree.
    ///
    /// Reconciliation is skipped while the tree's change tag is unchanged:
    /// the previous mirror then already matches every observable property.
    fn sync_tree_walk(&mut self) {
        let mut collected = Collected::default();
        let workspace = self.dom.root().find_service("Workspace").ok().flatten();
        if let Some(workspace) = workspace {
            self.collect(&workspace, &mut collected);
            self.sync_workspace(&workspace);
        }

        self.ik_controls = collected
            .ik_controls
            .iter()
            .map(Instance::referent)
            .collect();
        self.ik_controls.sort_unstable();
        self.ik_controls.dedup();
        let mut states: Vec<(Ref, Instance, PartState)> = Vec::with_capacity(collected.parts.len());
        for instance in collected.parts {
            let state = self.part_state(&instance);
            states.push((instance.referent(), instance, state));
        }

        let frames_changed = states.iter().any(|(referent, _, state)| {
            self.parts
                .get(referent)
                .is_some_and(|mirrored| mirrored.state.cframe != state.cframe)
        });
        if frames_changed {
            // A CFrame write moves the whole assembly in the DOM. Dropping the
            // joints first keeps every `set_cframe` a single-part move, so
            // each mirrored part lands exactly on its DOM frame.
            let joints: Vec<JointId> = self.joints.values().map(|joint| joint.id).collect();
            for joint in joints {
                self.world.remove_joint(joint);
            }
        }

        let mut alive = HashSet::new();
        for (referent, instance, state) in states {
            alive.insert(referent);
            if self.parts.contains_key(&referent) {
                let (id, old_cframe, old_state) = {
                    let mirrored = &self.parts[&referent];
                    (mirrored.id, mirrored.state.cframe, mirrored.state.clone())
                };
                if old_cframe != state.cframe {
                    self.world.set_cframe(id, state.cframe);
                }
                self.apply_changes(id, &old_state, &state);
                if let Some(mirrored) = self.parts.get_mut(&referent) {
                    mirrored.state = state;
                    mirrored.instance = instance;
                }
            } else {
                let id = self.world.add_part(&state.to_desc());
                self.by_id.insert(id, referent);
                self.parts.insert(
                    referent,
                    MirroredPart {
                        instance,
                        id,
                        state,
                    },
                );
            }
        }

        let stale: Vec<Ref> = self
            .parts
            .keys()
            .filter(|referent| !alive.contains(referent))
            .copied()
            .collect();
        for referent in stale {
            if let Some(mirrored) = self.parts.remove(&referent) {
                self.world.remove_part(mirrored.id);
                self.by_id.remove(&mirrored.id);
            }
        }

        self.sync_attachments(&collected.attachments);
        self.sync_joints(&collected.joints);
        self.sync_no_collisions(&collected.no_collisions);
        self.sync_constraints(&collected.constraints);
    }

    /// Applies the non-frame property changes from `old` to `new`.
    fn apply_changes(&mut self, id: PartId, old: &PartState, new: &PartState) {
        if old.shape != new.shape {
            self.world.set_shape(id, new.shape);
        }
        if old.size != new.size {
            self.world.set_size(id, new.size);
        }
        let collision_changed = match (&old.collision, &new.collision) {
            (None, None) => false,
            (Some(first), Some(second)) => !Arc::ptr_eq(first, second),
            _ => true,
        };
        if collision_changed {
            self.world.set_collision(id, new.collision.clone());
        }
        if old.material != new.material {
            self.world.set_material(id, new.material);
        }
        if old.custom_physical_properties != new.custom_physical_properties {
            self.world
                .set_custom_physical_properties(id, new.custom_physical_properties);
        }
        if old.anchored != new.anchored {
            self.world.set_anchored(id, new.anchored);
        }
        if old.can_collide != new.can_collide {
            self.world.set_can_collide(id, new.can_collide);
        }
        if old.can_query != new.can_query {
            self.world.set_can_query(id, new.can_query);
        }
        if old.can_touch != new.can_touch {
            self.world.set_can_touch(id, new.can_touch);
        }
        if old.massless != new.massless {
            self.world.set_massless(id, new.massless);
        }
        if old.root_priority != new.root_priority {
            self.world.set_root_priority(id, new.root_priority);
        }
        if old.collision_group != new.collision_group {
            self.world
                .set_collision_group(id, new.collision_group.clone());
        }
        if old.name != new.name {
            self.world.set_name(id, new.name.clone());
        }
        if old.kind != new.kind {
            self.world.set_kind(id, new.kind);
        }
        if old.linear_velocity != new.linear_velocity {
            self.world
                .set_assembly_linear_velocity(id, new.linear_velocity);
        }
        if old.angular_velocity != new.angular_velocity {
            self.world
                .set_assembly_angular_velocity(id, new.angular_velocity);
        }
    }

    /// Runs one frame of simulation and fills the host's step output.
    fn step_frame(&mut self, sim_delta: f64, output: &mut PhysicsStepOutput) {
        output.clear();
        self.sync();
        self.apply_buoyancy();
        let delta = if sim_delta.is_finite() && sim_delta > 0.0 {
            sim_delta as f32
        } else {
            0.0
        };
        let report = self.world.step(delta);
        self.write_back(output);
        self.remove_fallen(&report.fell, output);
        self.run_blast(output);
        // Write-back updated the mirror in step with the tree's writes, so the
        // next frame can skip reconciliation until a script or host changes
        // the tree again.
        self.synced_revision = Some(self.tree_revision());
        for event in &report.touch_events {
            let Some(part) = self.by_id.get(&event.part).copied() else {
                continue;
            };
            let other = if event.other == rbx_physics::TERRAIN_PART_ID {
                let Some(terrain) = self.terrain.as_ref() else {
                    continue;
                };
                terrain.borrow().instance_ref()
            } else {
                let Some(other) = self.by_id.get(&event.other).copied() else {
                    continue;
                };
                other
            };
            let kind = match event.kind {
                rbx_physics::TouchKind::Touched => TouchKind::Touched,
                rbx_physics::TouchKind::TouchEnded => TouchKind::TouchEnded,
            };
            output.touches.push(TouchTransition { part, other, kind });
        }
    }

    /// Runs the row-5 blast phase for a client host.
    ///
    /// A client does not advance the world, so the mirror is reconciled from
    /// the replicated tree before the blast query. The returned events still
    /// drive `Explosion.Hit` and the local visual burst.
    pub(crate) fn client_blast(&mut self, output: &mut PhysicsStepOutput) {
        self.sync();
        self.run_blast(output);
    }

    /// Runs the row-5 blast phase and applies its records.
    ///
    /// Impulses are applied to the world at the assembly centre of mass,
    /// joints are removed from the tree, craters are cut from terrain, and
    /// `Explosion.Hit` emissions are queued for the host to fire before the
    /// frame's touch transitions.
    fn run_blast(&mut self, output: &mut PhysicsStepOutput) {
        let Some(effects) = self.effects.clone() else {
            return;
        };
        let parts = self.blast_parts();
        let joints = self.blast_joints();
        let frame = {
            let mut effects = effects.borrow_mut();
            effects.blast_phase(self.frame_delta, &parts, &joints)
        };
        for event in frame.events {
            match event {
                BlastEvent::Impulse {
                    part,
                    delta_velocity,
                    ..
                } => {
                    let Some(referent) = Ref::new(part) else {
                        continue;
                    };
                    let Some(mirrored) = self.parts.get(&referent) else {
                        continue;
                    };
                    let id = mirrored.id;
                    let Some(mass) = self.world.assembly_mass(id) else {
                        continue;
                    };
                    self.world.apply_impulse(id, delta_velocity * mass);
                }
                BlastEvent::Hit {
                    explosion,
                    part,
                    distance,
                } => {
                    let (Some(explosion), Some(part)) = (Ref::new(explosion.get()), Ref::new(part))
                    else {
                        continue;
                    };
                    output.blast_signals.push(SignalEmission {
                        instance: explosion,
                        target: SignalTarget::Named("Hit".to_owned()),
                        args: vec![
                            EventArg::Instance(Some(part)),
                            EventArg::Value(Variant::Float64(f64::from(distance))),
                        ],
                    });
                }
                BlastEvent::JointBroken { joint, .. } => {
                    let Some(referent) = Ref::new(joint) else {
                        continue;
                    };
                    if let Some(mirrored) = self.joints.remove(&referent) {
                        self.world.remove_joint(mirrored.id);
                    }
                    if let Some(instance) = self.dom.instance(referent) {
                        let _ = instance.destroy();
                    }
                }
                BlastEvent::Crater { center, radius, .. } => {
                    if let Some(terrain) = &self.terrain {
                        let _ = terrain.borrow_mut().crater_sphere(center, radius);
                    }
                }
                BlastEvent::Unparent { explosion } => {
                    if let Some(referent) = Ref::new(explosion.get()) {
                        output.removed.push(referent);
                    }
                }
                BlastEvent::Detonated { .. } | BlastEvent::BurstQueued { .. } => {}
            }
        }
        // Publish the impulses as property writes before the host dispatches
        // `Hit`, so an immediate handler observes the post-blast velocity.
        self.write_back(output);
    }

    /// The Workspace snapshot the blast query sees, in depth-first order.
    fn blast_parts(&mut self) -> Vec<PartSnapshot> {
        let mut parts = Vec::new();
        for instance in self.workspace_descendants() {
            let class = instance.class_name();
            if class == "Terrain" || !self.is_a(class, "BasePart") {
                continue;
            }
            let Some(id) = self.part_id(instance.referent()) else {
                continue;
            };
            let Some(part) = self.world.part(id) else {
                continue;
            };
            let (cframe, size, anchored, part_mass) =
                (part.cframe(), part.size(), part.anchored(), part.mass());
            let mass = self.world.assembly_mass(id).unwrap_or(part_mass);
            parts.push(PartSnapshot {
                id: instance.referent().get(),
                cframe,
                size,
                mass,
                anchored,
                assembly: None,
            });
        }
        parts
    }

    /// Every `JointInstance` and `WeldConstraint` in Workspace order.
    fn blast_joints(&mut self) -> Vec<JointSnapshot> {
        let mut joints = Vec::new();
        for instance in self.workspace_descendants() {
            let class = instance.class_name();
            let id = instance.referent().get();
            if class == "WeldConstraint" {
                let (Some(part0), Some(part1)) = (
                    self.referent_property(&instance, "Part0"),
                    self.referent_property(&instance, "Part1"),
                ) else {
                    continue;
                };
                let (Some(a), Some(b)) = (self.part_position(part0), self.part_position(part1))
                else {
                    continue;
                };
                joints.push(JointSnapshot::new(
                    id,
                    BlastJointKind::WeldConstraint,
                    (a + b) * 0.5,
                ));
            } else if class == "JointInstance" || self.is_a(class, "JointInstance") {
                let Some(part0) = self.referent_property(&instance, "Part0") else {
                    continue;
                };
                let Some(id0) = self.part_id(part0) else {
                    continue;
                };
                let Some(part) = self.world.part(id0) else {
                    continue;
                };
                let c0 = self.cframe_property(&instance, "C0");
                let point = part.cframe() * c0.position();
                joints.push(JointSnapshot::new(id, BlastJointKind::JointInstance, point));
            }
        }
        joints
    }

    fn part_position(&self, referent: Ref) -> Option<Vector3> {
        let id = self.part_id(referent)?;
        self.world.part(id).map(|part| part.cframe().position())
    }

    fn workspace_descendants(&self) -> Vec<Instance> {
        self.dom
            .root()
            .find_service("Workspace")
            .ok()
            .flatten()
            .map(|workspace| workspace.descendants())
            .unwrap_or_default()
    }

    /// Queues every pose and velocity the world changed since the last
    /// write-back, and records the new values in the DOM-derived snapshot.
    fn write_back(&mut self, output: &mut PhysicsStepOutput) {
        for id in self.world.parts().map(|part| part.id()).collect::<Vec<_>>() {
            let Some(referent) = self.by_id.get(&id).copied() else {
                continue;
            };
            let Some(part) = self.world.part(id) else {
                continue;
            };
            let cframe = part.cframe();
            let linear = part.assembly_linear_velocity();
            let angular = part.assembly_angular_velocity();
            let Some(mirrored) = self.parts.get_mut(&referent) else {
                continue;
            };
            if mirrored.state.cframe != cframe {
                output.writes.push(PhysicsWrite::CFrame {
                    part: referent,
                    previous: mirrored.state.cframe,
                    value: cframe,
                });
                mirrored.state.cframe = cframe;
            }
            if mirrored.state.linear_velocity != linear {
                output.writes.push(PhysicsWrite::LinearVelocity {
                    part: referent,
                    previous: mirrored.state.linear_velocity,
                    value: linear,
                });
                mirrored.state.linear_velocity = linear;
            }
            if mirrored.state.angular_velocity != angular {
                output.writes.push(PhysicsWrite::AngularVelocity {
                    part: referent,
                    previous: mirrored.state.angular_velocity,
                    value: angular,
                });
                mirrored.state.angular_velocity = angular;
            }
        }
    }

    /// Removes parts the fall plane dropped, and the models they emptied.
    fn remove_fallen(&mut self, fell: &[PartId], output: &mut PhysicsStepOutput) {
        let mut fallen = Vec::with_capacity(fell.len());
        for id in fell {
            let Some(referent) = self.by_id.get(id).copied() else {
                continue;
            };
            if let Some(mirrored) = self.parts.remove(&referent) {
                self.by_id.remove(&mirrored.id);
            }
            self.attachments
                .retain(|_, attachment| attachment.part != *id);
            self.joints
                .retain(|_, joint| joint.signature.part0 != *id && joint.signature.part1 != *id);
            fallen.push(referent);
        }
        output.removed.extend(fallen.iter().copied());

        let fallen_set: HashSet<Ref> = fallen.iter().copied().collect();
        let mut models: Vec<Ref> = Vec::new();
        for referent in &fallen {
            let Some(instance) = self.dom.instance(*referent) else {
                continue;
            };
            let mut current = instance.parent();
            while let Some(ancestor) = current {
                if self.is_a(ancestor.class_name(), "Model")
                    && !models.contains(&ancestor.referent())
                    && self.model_has_no_remaining_parts(&ancestor, &fallen_set)
                {
                    models.push(ancestor.referent());
                }
                current = ancestor.parent();
            }
        }
        output.removed.extend(models);
    }

    /// Whether every `BasePart` below `model` is one of the fallen parts.
    fn model_has_no_remaining_parts(&self, model: &Instance, fallen: &HashSet<Ref>) -> bool {
        model.descendants().iter().all(|descendant| {
            !self.is_a(descendant.class_name(), "BasePart")
                || fallen.contains(&descendant.referent())
        })
    }

    /// The mirrored assembly velocity of a part.
    fn assembly_velocity(&self, id: PartId) -> Option<AssemblyVelocity> {
        let part = self.world.part(id)?;
        Some(AssemblyVelocity {
            linear: part.assembly_linear_velocity(),
            angular: part.assembly_angular_velocity(),
        })
    }

    /// The mirrored part ids of the assembly containing `id`.
    ///
    /// A part with no assembly of its own answers just itself, matching the
    /// one-part assembly the physics world would build for it.
    fn assembly_members(&mut self, id: PartId) -> Vec<PartId> {
        self.world
            .assembly_of(id)
            .map_or_else(|| vec![id], |assembly| assembly.parts().to_vec())
    }

    /// Whether the assembly containing `id` is anchored.
    fn assembly_anchored(&mut self, id: PartId) -> bool {
        self.world
            .assembly_of(id)
            .is_some_and(|assembly| assembly.anchored())
    }

    /// The network owner recorded for `id`'s assembly.
    fn owner_of(&self, members: &[PartId]) -> Option<Ref> {
        for member in members {
            let Some(referent) = self.by_id.get(member) else {
                continue;
            };
            if let Some(owner) = self.network_owners.get(referent) {
                return *owner;
            }
        }
        None
    }

    /// Whether any part of `members` is in automatic ownership mode.
    fn auto_of(&self, members: &[PartId]) -> bool {
        !members.iter().any(|member| {
            self.by_id
                .get(member)
                .and_then(|referent| self.network_auto.get(referent))
                .is_some_and(|automatic| !*automatic)
        })
    }

    /// Records an ownership mode for every part of an assembly.
    fn record_ownership(&mut self, members: &[PartId], owner: Option<Option<Ref>>) {
        for member in members {
            let Some(referent) = self.by_id.get(member).copied() else {
                continue;
            };
            match owner {
                Some(owner) => {
                    self.network_owners.insert(referent, owner);
                    self.network_auto.insert(referent, false);
                }
                None => {
                    self.network_owners.remove(&referent);
                    self.network_auto.insert(referent, true);
                }
            }
        }
    }

    /// Walks `instance`'s children, collecting the mirrored instances.
    fn collect(&self, instance: &Instance, collected: &mut Collected) {
        for child in instance.children() {
            let class = child.class_name();
            if self.is_a(class, "WorldModel") {
                continue;
            }
            if class != "Terrain" && self.is_a(class, "BasePart") {
                collected.parts.push(child.clone());
            }
            if joint_kind(&self.metadata, class).is_some() {
                collected.joints.push(child.clone());
            }
            if self.is_a(class, "Attachment") {
                collected.attachments.push(child.clone());
            }
            if self.is_a(class, "Constraint") {
                collected.constraints.push(child.clone());
            }
            if self.is_a(class, "NoCollisionConstraint") {
                collected.no_collisions.push(child.clone());
            }
            if class == "IKControl" {
                collected.ik_controls.push(child.clone());
            }
            self.collect(&child, collected);
        }
    }

    fn sync_joints(&mut self, instances: &[Instance]) {
        let candidates: Vec<JointCandidate> = instances
            .iter()
            .filter_map(|instance| self.joint_candidate(instance))
            .collect();
        let mut seen = HashSet::new();
        for candidate in candidates {
            seen.insert(candidate.referent);
            let rebuild = match self.joints.get(&candidate.referent) {
                Some(existing) => {
                    existing.signature != candidate.signature
                        || self.world.joint(existing.id).is_none()
                }
                None => true,
            };
            if !rebuild {
                continue;
            }
            if let Some(existing) = self.joints.get(&candidate.referent) {
                self.world.remove_joint(existing.id);
            }
            if let Some(id) = self.world.add_joint(&candidate.desc) {
                self.joints.insert(
                    candidate.referent,
                    MirroredJoint {
                        id,
                        signature: candidate.signature,
                    },
                );
            } else {
                self.joints.remove(&candidate.referent);
            }
        }
        let stale: Vec<Ref> = self
            .joints
            .keys()
            .filter(|referent| !seen.contains(referent))
            .copied()
            .collect();
        for referent in stale {
            if let Some(joint) = self.joints.remove(&referent) {
                self.world.remove_joint(joint.id);
            }
        }
    }

    /// Mirrors the `Workspace` physical settings the provider owns.
    ///
    /// Properties that are absent from the tree keep the world's documented
    /// defaults; `TouchesUseCollisionGroups` and `PhysicsSteppingMethod` are
    /// not script-readable and therefore stay at those defaults.
    fn sync_workspace(&mut self, workspace: &Instance) {
        if let Some(gravity) = self.number_property(workspace, "Gravity")
            && gravity != self.world.gravity()
        {
            let _ = self.world.set_gravity(gravity);
        }
        if let Some(height) = self.number_property(workspace, "FallenPartsDestroyHeight") {
            let clamped = height.clamp(
                -rbx_physics::FALL_HEIGHT_LIMIT,
                rbx_physics::FALL_HEIGHT_LIMIT,
            );
            if clamped != self.world.fallen_parts_destroy_height() {
                let _ = self.world.set_fallen_parts_destroy_height(height);
            }
        }
        if let Some(enabled) = self.bool_property_optional(workspace, "FallHeightEnabled")
            && enabled != self.world.fall_height_enabled()
        {
            self.world.set_fall_height_enabled(enabled);
        }
    }

    /// Mirrors the `Attachment` instances under mirrored parts.
    fn sync_attachments(&mut self, instances: &[Instance]) {
        let mut seen = HashSet::new();
        for instance in instances {
            let Some(parent) = instance.parent() else {
                continue;
            };
            if !self.is_a(parent.class_name(), "BasePart") {
                continue;
            }
            let Some(part) = self.part_id(parent.referent()) else {
                continue;
            };
            let referent = instance.referent();
            seen.insert(referent);
            let cframe = self.cframe_property(instance, "CFrame");
            let rebuild = match self.attachments.get(&referent) {
                Some(existing) => {
                    existing.part != part || self.world.attachment(existing.id).is_none()
                }
                None => true,
            };
            if rebuild {
                if let Some(existing) = self.attachments.remove(&referent) {
                    self.world.remove_attachment(existing.id);
                }
                if let Some(id) = self.world.add_attachment(part, cframe) {
                    self.attachments
                        .insert(referent, MirroredAttachment { id, part, cframe });
                }
            } else if let Some(existing) = self.attachments.get_mut(&referent)
                && existing.cframe != cframe
            {
                self.world.set_attachment_cframe(existing.id, cframe);
                existing.cframe = cframe;
            }
        }
        let stale: Vec<Ref> = self
            .attachments
            .keys()
            .filter(|referent| !seen.contains(referent))
            .copied()
            .collect();
        for referent in stale {
            if let Some(attachment) = self.attachments.remove(&referent) {
                self.world.remove_attachment(attachment.id);
            }
        }
    }

    /// Mirrors the no-collision exceptions.
    fn sync_no_collisions(&mut self, instances: &[Instance]) {
        let mut seen = HashSet::new();
        for instance in instances {
            let referent = instance.referent();
            let candidate = self
                .referent_property(instance, "Part0")
                .and_then(|part| self.part_id(part))
                .zip(
                    self.referent_property(instance, "Part1")
                        .and_then(|part| self.part_id(part)),
                )
                .filter(|_| self.bool_or(instance, "Enabled", true));
            let Some((part0, part1)) = candidate else {
                continue;
            };
            seen.insert(referent);
            let rebuild = match self.no_collisions.get(&referent) {
                Some(existing) => {
                    existing.part0 != part0
                        || existing.part1 != part1
                        || self.world.no_collision(existing.id).is_none()
                }
                None => true,
            };
            if !rebuild {
                continue;
            }
            if let Some(existing) = self.no_collisions.remove(&referent) {
                self.world.remove_no_collision(existing.id);
            }
            if let Some(id) = self.world.add_no_collision(part0, part1) {
                self.no_collisions
                    .insert(referent, MirroredNoCollision { id, part0, part1 });
            }
        }
        let stale: Vec<Ref> = self
            .no_collisions
            .keys()
            .filter(|referent| !seen.contains(referent))
            .copied()
            .collect();
        for referent in stale {
            if let Some(existing) = self.no_collisions.remove(&referent) {
                self.world.remove_no_collision(existing.id);
            }
        }
    }

    /// Mirrors the mechanical constraints and movers.
    fn sync_constraints(&mut self, instances: &[Instance]) {
        let mut seen = HashSet::new();
        for instance in instances {
            let referent = instance.referent();
            let Some(desc) = self.constraint_desc(instance) else {
                continue;
            };
            seen.insert(referent);
            let rebuild = match self.constraints.get(&referent) {
                Some(existing) => {
                    existing.desc != desc || self.world.constraint(existing.id).is_none()
                }
                None => true,
            };
            if !rebuild {
                continue;
            }
            if let Some(existing) = self.constraints.remove(&referent) {
                self.world.remove_constraint(existing.id);
            }
            if let Some(id) = self.world.add_constraint(&desc) {
                self.constraints
                    .insert(referent, MirroredConstraint { id, desc });
            }
        }
        let stale: Vec<Ref> = self
            .constraints
            .keys()
            .filter(|referent| !seen.contains(referent))
            .copied()
            .collect();
        for referent in stale {
            if let Some(constraint) = self.constraints.remove(&referent) {
                self.world.remove_constraint(constraint.id);
            }
        }
    }

    /// Reads one constraint instance into a physics description.
    fn constraint_desc(&self, instance: &Instance) -> Option<ConstraintDesc> {
        let class = instance.class_name();
        let kind = self.constraint_kind(instance, class)?;
        Some(ConstraintDesc {
            kind,
            attachment0: self
                .referent_property(instance, "Attachment0")
                .and_then(|attachment| self.attachment_id(attachment)),
            attachment1: self
                .referent_property(instance, "Attachment1")
                .and_then(|attachment| self.attachment_id(attachment)),
            enabled: self.bool_or(instance, "Enabled", true),
        })
    }

    /// Maps one constraint or mover class to its parameters.
    fn constraint_kind(&self, instance: &Instance, class: &str) -> Option<ConstraintKind> {
        if self.is_a(class, "HingeConstraint") {
            let mut hinge = Hinge::default();
            hinge.limits_enabled = self.bool_or(instance, "LimitsEnabled", hinge.limits_enabled);
            hinge.lower_angle = self.number_or(instance, "LowerAngle", hinge.lower_angle);
            hinge.upper_angle = self.number_or(instance, "UpperAngle", hinge.upper_angle);
            hinge.restitution = self.number_or(instance, "Restitution", hinge.restitution);
            hinge.actuator_type = self.actuator_type(instance, hinge.actuator_type);
            hinge.angular_velocity =
                self.number_or(instance, "AngularVelocity", hinge.angular_velocity);
            hinge.motor_max_torque =
                self.number_or(instance, "MotorMaxTorque", hinge.motor_max_torque);
            hinge.motor_max_acceleration = self.number_or(
                instance,
                "MotorMaxAcceleration",
                hinge.motor_max_acceleration,
            );
            hinge.target_angle = self.number_or(instance, "TargetAngle", hinge.target_angle);
            hinge.angular_speed = self.number_or(instance, "AngularSpeed", hinge.angular_speed);
            hinge.servo_max_torque =
                self.number_or(instance, "ServoMaxTorque", hinge.servo_max_torque);
            hinge.angular_responsiveness = self.number_or(
                instance,
                "AngularResponsiveness",
                hinge.angular_responsiveness,
            );
            return Some(ConstraintKind::Hinge(hinge));
        }
        if self.is_a(class, "BallSocketConstraint") {
            let mut ball = BallSocket::default();
            ball.limits_enabled = self.bool_or(instance, "LimitsEnabled", ball.limits_enabled);
            ball.upper_angle = self.number_or(instance, "UpperAngle", ball.upper_angle);
            ball.twist_limits_enabled =
                self.bool_or(instance, "TwistLimitsEnabled", ball.twist_limits_enabled);
            ball.twist_lower_angle =
                self.number_or(instance, "TwistLowerAngle", ball.twist_lower_angle);
            ball.twist_upper_angle =
                self.number_or(instance, "TwistUpperAngle", ball.twist_upper_angle);
            ball.restitution = self.number_or(instance, "Restitution", ball.restitution);
            ball.max_friction_torque =
                self.number_or(instance, "MaxFrictionTorque", ball.max_friction_torque);
            return Some(ConstraintKind::BallSocket(ball));
        }
        if self.is_a(class, "PrismaticConstraint") {
            let mut prismatic = Prismatic::default();
            prismatic.limits_enabled =
                self.bool_or(instance, "LimitsEnabled", prismatic.limits_enabled);
            prismatic.lower_limit = self.number_or(instance, "LowerLimit", prismatic.lower_limit);
            prismatic.upper_limit = self.number_or(instance, "UpperLimit", prismatic.upper_limit);
            prismatic.restitution = self.number_or(instance, "Restitution", prismatic.restitution);
            prismatic.actuator_type = self.actuator_type(instance, prismatic.actuator_type);
            prismatic.velocity = self.number_or(instance, "Velocity", prismatic.velocity);
            prismatic.motor_max_force =
                self.number_or(instance, "MotorMaxForce", prismatic.motor_max_force);
            prismatic.motor_max_acceleration = self.number_or(
                instance,
                "MotorMaxAcceleration",
                prismatic.motor_max_acceleration,
            );
            prismatic.target_position =
                self.number_or(instance, "TargetPosition", prismatic.target_position);
            prismatic.speed = self.number_or(instance, "Speed", prismatic.speed);
            prismatic.servo_max_force =
                self.number_or(instance, "ServoMaxForce", prismatic.servo_max_force);
            prismatic.linear_responsiveness = self.number_or(
                instance,
                "LinearResponsiveness",
                prismatic.linear_responsiveness,
            );
            return Some(ConstraintKind::Prismatic(prismatic));
        }
        if self.is_a(class, "RopeConstraint") {
            let mut rope = Rope::default();
            rope.length = self.number_or(instance, "Length", rope.length);
            rope.restitution = self.number_or(instance, "Restitution", rope.restitution);
            rope.winch_enabled = self.bool_or(instance, "WinchEnabled", rope.winch_enabled);
            rope.winch_target = self.number_or(instance, "WinchTarget", rope.winch_target);
            rope.winch_speed = self.number_or(instance, "WinchSpeed", rope.winch_speed);
            rope.winch_responsiveness =
                self.number_or(instance, "WinchResponsiveness", rope.winch_responsiveness);
            rope.winch_force = self.number_or(instance, "WinchForce", rope.winch_force);
            return Some(ConstraintKind::Rope(rope));
        }
        if self.is_a(class, "RodConstraint") {
            let mut rod = Rod::default();
            rod.length = self.number_or(instance, "Length", rod.length);
            rod.limits_enabled = self.bool_or(instance, "LimitsEnabled", rod.limits_enabled);
            rod.limit_angle0 = self.number_or(instance, "LimitAngle0", rod.limit_angle0);
            rod.limit_angle1 = self.number_or(instance, "LimitAngle1", rod.limit_angle1);
            return Some(ConstraintKind::Rod(rod));
        }
        if self.is_a(class, "SpringConstraint") {
            let mut spring = Spring::default();
            spring.free_length = self.number_or(instance, "FreeLength", spring.free_length);
            spring.stiffness = self.number_or(instance, "Stiffness", spring.stiffness);
            spring.damping = self.number_or(instance, "Damping", spring.damping);
            spring.max_force = self.number_or(instance, "MaxForce", spring.max_force);
            spring.limits_enabled = self.bool_or(instance, "LimitsEnabled", spring.limits_enabled);
            spring.min_length = self.number_or(instance, "MinLength", spring.min_length);
            spring.max_length = self.number_or(instance, "MaxLength", spring.max_length);
            return Some(ConstraintKind::Spring(spring));
        }
        if self.is_a(class, "AlignPosition") {
            let mut align = AlignPosition::default();
            align.mode = self.align_mode(instance, align.mode);
            align.position = self.vector_property(instance, "Position");
            align.max_force = self.number_or(instance, "MaxForce", align.max_force);
            align.max_velocity = self.number_or(instance, "MaxVelocity", align.max_velocity);
            align.responsiveness = self.number_or(instance, "Responsiveness", align.responsiveness);
            align.rigidity_enabled =
                self.bool_or(instance, "RigidityEnabled", align.rigidity_enabled);
            align.force_limit_mode = self.force_limit_mode(instance, align.force_limit_mode);
            align.max_axes_force = self.vector_or(instance, "MaxAxesForce", align.max_axes_force);
            align.force_relative_to =
                self.relative_to(instance, "ForceRelativeTo", align.force_relative_to);
            align.apply_at_center_of_mass = self.bool_or(
                instance,
                "ApplyAtCenterOfMass",
                align.apply_at_center_of_mass,
            );
            align.reaction_force_enabled = self.bool_or(
                instance,
                "ReactionForceEnabled",
                align.reaction_force_enabled,
            );
            return Some(ConstraintKind::AlignPosition(align));
        }
        if self.is_a(class, "AlignOrientation") {
            let mut align = AlignOrientation::default();
            align.mode = self.align_mode(instance, align.mode);
            align.align_type = self.align_type(instance, align.align_type);
            align.cframe = self.cframe_property(instance, "CFrame");
            align.primary_axis = self.vector_or(instance, "PrimaryAxis", align.primary_axis);
            align.secondary_axis = self.vector_or(instance, "SecondaryAxis", align.secondary_axis);
            align.look_at_position =
                self.vector_or(instance, "LookAtPosition", align.look_at_position);
            align.max_torque = self.number_or(instance, "MaxTorque", align.max_torque);
            align.max_angular_velocity =
                self.number_or(instance, "MaxAngularVelocity", align.max_angular_velocity);
            align.responsiveness = self.number_or(instance, "Responsiveness", align.responsiveness);
            align.rigidity_enabled =
                self.bool_or(instance, "RigidityEnabled", align.rigidity_enabled);
            align.reaction_torque_enabled = self.bool_or(
                instance,
                "ReactionTorqueEnabled",
                align.reaction_torque_enabled,
            );
            return Some(ConstraintKind::AlignOrientation(align));
        }
        if self.is_a(class, "LinearVelocity") {
            let mut velocity = PhysicsLinearVelocity::default();
            velocity.velocity_constraint_mode =
                self.velocity_constraint_mode(instance, velocity.velocity_constraint_mode);
            velocity.line_direction =
                self.vector_or(instance, "LineDirection", velocity.line_direction);
            velocity.line_velocity =
                self.number_or(instance, "LineVelocity", velocity.line_velocity);
            velocity.plane_velocity = self
                .vector2_property(instance, "PlaneVelocity")
                .unwrap_or(velocity.plane_velocity);
            velocity.primary_tangent_axis = self.vector_or(
                instance,
                "PrimaryTangentAxis",
                velocity.primary_tangent_axis,
            );
            velocity.secondary_tangent_axis = self.vector_or(
                instance,
                "SecondaryTangentAxis",
                velocity.secondary_tangent_axis,
            );
            velocity.vector_velocity =
                self.vector_or(instance, "VectorVelocity", velocity.vector_velocity);
            velocity.relative_to = self.relative_to(instance, "RelativeTo", velocity.relative_to);
            velocity.force_limits_enabled = self.bool_or(
                instance,
                "ForceLimitsEnabled",
                velocity.force_limits_enabled,
            );
            velocity.force_limit_mode = self.force_limit_mode(instance, velocity.force_limit_mode);
            velocity.max_force = self.number_or(instance, "MaxForce", velocity.max_force);
            velocity.max_axes_force =
                self.vector_or(instance, "MaxAxesForce", velocity.max_axes_force);
            velocity.max_planar_axes_force = self
                .vector2_property(instance, "MaxPlanarAxesForce")
                .unwrap_or(velocity.max_planar_axes_force);
            velocity.reaction_force_enabled = self.bool_or(
                instance,
                "ReactionForceEnabled",
                velocity.reaction_force_enabled,
            );
            return Some(ConstraintKind::LinearVelocity(velocity));
        }
        if self.is_a(class, "AngularVelocity") {
            let mut velocity = AngularVelocity::default();
            velocity.angular_velocity =
                self.vector_or(instance, "AngularVelocity", velocity.angular_velocity);
            velocity.max_torque = self.number_or(instance, "MaxTorque", velocity.max_torque);
            velocity.relative_to = self.relative_to(instance, "RelativeTo", velocity.relative_to);
            velocity.reaction_torque_enabled = self.bool_or(
                instance,
                "ReactionTorqueEnabled",
                velocity.reaction_torque_enabled,
            );
            return Some(ConstraintKind::AngularVelocity(velocity));
        }
        if self.is_a(class, "VectorForce") {
            let mut force = VectorForce::default();
            force.force = self.vector_or(instance, "Force", force.force);
            force.relative_to = self.relative_to(instance, "RelativeTo", force.relative_to);
            force.apply_at_center_of_mass = self.bool_or(
                instance,
                "ApplyAtCenterOfMass",
                force.apply_at_center_of_mass,
            );
            return Some(ConstraintKind::VectorForce(force));
        }
        if self.is_a(class, "Torque") {
            let mut torque = PhysicsTorque::default();
            torque.torque = self.vector_or(instance, "Torque", torque.torque);
            torque.relative_to = self.relative_to(instance, "RelativeTo", torque.relative_to);
            return Some(ConstraintKind::Torque(torque));
        }
        None
    }

    /// The mirrored attachment id of an `Attachment` instance.
    fn attachment_id(&self, referent: Ref) -> Option<AttachmentId> {
        self.attachments
            .get(&referent)
            .map(|attachment| attachment.id)
    }

    fn actuator_type(&self, instance: &Instance, fallback: ActuatorType) -> ActuatorType {
        match self.enum_property(instance, "ActuatorType") {
            Some(0) => ActuatorType::None,
            Some(1) => ActuatorType::Motor,
            Some(2) => ActuatorType::Servo,
            _ => fallback,
        }
    }

    fn align_mode(&self, instance: &Instance, fallback: AlignMode) -> AlignMode {
        match self.enum_property(instance, "Mode") {
            Some(0) => AlignMode::OneAttachment,
            Some(1) => AlignMode::TwoAttachment,
            _ => fallback,
        }
    }

    fn align_type(&self, instance: &Instance, fallback: AlignType) -> AlignType {
        match self.enum_property(instance, "AlignType") {
            Some(0) => AlignType::Parallel,
            Some(1) => AlignType::Perpendicular,
            Some(2) => AlignType::PrimaryAxisParallel,
            Some(3) => AlignType::PrimaryAxisPerpendicular,
            Some(4) => AlignType::PrimaryAxisLookAt,
            Some(5) => AlignType::AllAxes,
            _ => fallback,
        }
    }

    fn force_limit_mode(&self, instance: &Instance, fallback: ForceLimitMode) -> ForceLimitMode {
        match self.enum_property(instance, "ForceLimitMode") {
            Some(0) => ForceLimitMode::Magnitude,
            Some(1) => ForceLimitMode::PerAxis,
            _ => fallback,
        }
    }

    fn velocity_constraint_mode(
        &self,
        instance: &Instance,
        fallback: VelocityConstraintMode,
    ) -> VelocityConstraintMode {
        match self.enum_property(instance, "VelocityConstraintMode") {
            Some(0) => VelocityConstraintMode::Line,
            Some(1) => VelocityConstraintMode::Plane,
            Some(2) => VelocityConstraintMode::Vector,
            _ => fallback,
        }
    }

    fn relative_to(&self, instance: &Instance, property: &str, fallback: RelativeTo) -> RelativeTo {
        match self.enum_property(instance, property) {
            Some(0) => RelativeTo::Attachment0,
            Some(1) => RelativeTo::Attachment1,
            Some(2) => RelativeTo::World,
            _ => fallback,
        }
    }

    /// Reads one rigid joint's endpoints and frames.
    fn joint_candidate(&self, instance: &Instance) -> Option<JointCandidate> {
        let class = instance.class_name();
        let kind = joint_kind(&self.metadata, class)?;
        let (part0, part1) = if kind == JointKind::RigidConstraint {
            (
                self.attachment_part(instance, "Attachment0")?,
                self.attachment_part(instance, "Attachment1")?,
            )
        } else {
            (
                self.referent_property(instance, "Part0")?,
                self.referent_property(instance, "Part1")?,
            )
        };
        let part0 = self.part_id(part0)?;
        let part1 = self.part_id(part1)?;
        let c0 = self.cframe_property(instance, "C0");
        let c1 = self.cframe_property(instance, "C1");
        let transform = self.cframe_property(instance, "Transform");
        let enabled = self.bool_property(instance, "Enabled");
        let mut desc = JointDesc::new(kind, part0, part1);
        desc.enabled = enabled;
        desc.c0 = c0;
        desc.c1 = c1;
        desc.transform = transform;
        Some(JointCandidate {
            referent: instance.referent(),
            signature: JointSignature {
                kind,
                part0,
                part1,
                enabled,
                c0,
                c1,
                transform,
            },
            desc,
        })
    }

    /// Resolves an `Attachment0`/`Attachment1` reference to its parent part.
    fn attachment_part(&self, instance: &Instance, property: &str) -> Option<Ref> {
        let attachment = self.referent_property(instance, property)?;
        let attachment = self.dom.instance(attachment)?;
        let parent = attachment.parent()?;
        self.is_a(parent.class_name(), "BasePart")
            .then(|| parent.referent())
    }

    fn referent_property(&self, instance: &Instance, property: &str) -> Option<Ref> {
        match self.variant(instance, property) {
            Some(Variant::Ref(referent)) => referent,
            _ => None,
        }
    }

    /// Reads one part's physical state from the tree.
    fn part_state(&mut self, instance: &Instance) -> PartState {
        let class = instance.class_name();
        let size = self.vector_property(instance, "Size");
        let (collision_key, collision) = self.part_collision(instance, class, size);
        PartState {
            shape: self.part_shape(instance, class),
            cframe: self.cframe_property(instance, "CFrame"),
            size,
            material: self.material_property(instance),
            kind: self.part_kind(class),
            name: instance.name(),
            anchored: self.bool_property(instance, "Anchored"),
            can_collide: self.bool_property(instance, "CanCollide"),
            can_query: self.bool_property(instance, "CanQuery"),
            can_touch: self.bool_property(instance, "CanTouch"),
            massless: self.bool_property(instance, "Massless"),
            root_priority: self.integer_property(instance, "RootPriority"),
            custom_physical_properties: self.custom_properties(instance),
            collision_key,
            collision,
            collision_group: self
                .string_property(instance, "CollisionGroup")
                .unwrap_or_default(),
            linear_velocity: self.vector_property(instance, "AssemblyLinearVelocity"),
            angular_velocity: self.vector_property(instance, "AssemblyAngularVelocity"),
        }
    }

    /// Builds or reuses the mesh collision body of a `TriangleMeshPart`.
    ///
    /// `Box` fidelity, a missing mesh reference and a failed load leave the
    /// body `None`, which keeps the primitive box fallback. The returned key
    /// changes when the mesh, size or fidelity changes, so the world rebuilds
    /// the body exactly once per change.
    fn part_collision(
        &mut self,
        instance: &Instance,
        class: &str,
        size: Vector3,
    ) -> (Option<String>, Option<Arc<PartCollision>>) {
        if !self.is_a(class, "MeshPart") && !self.is_a(class, "PartOperation") {
            return (None, None);
        }
        let Some(mesh) = self.content_ref(instance, &["MeshContent", "MeshId"]) else {
            return (None, None);
        };
        let fidelity = self
            .enum_property(instance, "CollisionFidelity")
            .and_then(CollisionFidelity::from_enum_value)
            .unwrap_or_default();
        if fidelity == CollisionFidelity::Box {
            return (None, None);
        }
        let key = format!(
            "{mesh}|{}|{:08x}|{:08x}|{:08x}",
            fidelity.enum_value(),
            size.x.to_bits(),
            size.y.to_bits(),
            size.z.to_bits()
        );
        let collision = self
            .content
            .clone()
            .and_then(|content| content.borrow_mut().mesh_collision(&mesh, size, fidelity));
        (Some(key), collision)
    }

    /// The first non-empty content reference among `properties`.
    fn content_ref(&self, instance: &Instance, properties: &[&str]) -> Option<String> {
        for property in properties {
            let Some(value) = self.variant(instance, property) else {
                continue;
            };
            match value {
                Variant::Content(Content::None) => continue,
                Variant::Content(Content::Object(_)) => return None,
                Variant::Content(Content::Uri(uri)) if uri.is_empty() => continue,
                Variant::Content(Content::Uri(uri)) => return Some(uri),
                Variant::ContentId(content) if content.0.is_empty() => continue,
                Variant::ContentId(content) => return Some(content.0),
                Variant::String(text) if text.is_empty() => continue,
                Variant::String(text) => return Some(text),
                _ => continue,
            }
        }
        None
    }

    fn part_shape(&self, instance: &Instance, class: &str) -> PartShape {
        if self.is_a(class, "CornerWedgePart") {
            return PartShape::CornerWedge;
        }
        if self.is_a(class, "WedgePart") {
            return PartShape::Wedge;
        }
        if !self.is_a(class, "Part") {
            return PartShape::Block;
        }
        match self.enum_property(instance, "Shape") {
            Some(0) => PartShape::Ball,
            Some(2) => PartShape::Cylinder,
            Some(3) => PartShape::Wedge,
            Some(4) => PartShape::CornerWedge,
            Some(5) => PartShape::Capsule,
            _ => PartShape::Block,
        }
    }

    fn part_kind(&self, class: &str) -> PartKind {
        if self.is_a(class, "VehicleSeat") {
            PartKind::VehicleSeat
        } else if self.is_a(class, "Seat") {
            PartKind::Seat
        } else {
            PartKind::Part
        }
    }

    fn material_property(&self, instance: &Instance) -> Material {
        let Some(value) = self.enum_property(instance, "Material") else {
            return Material::default();
        };
        let name = self.metadata.enum_items("Material").and_then(|items| {
            items
                .into_iter()
                .find(|(_, item_value)| *item_value == value)
                .map(|(name, _)| name)
        });
        name.and_then(|name| Material::from_name(&name))
            .unwrap_or_default()
    }

    fn material_enum_value(&self, material: Material) -> u32 {
        self.metadata
            .enum_items("Material")
            .and_then(|items| {
                items
                    .into_iter()
                    .find(|(name, _)| name == material.name())
                    .map(|(_, value)| value)
            })
            .unwrap_or(256)
    }

    fn custom_properties(&self, instance: &Instance) -> Option<PhysicsProperties> {
        match self.variant(instance, "CustomPhysicalProperties") {
            Some(Variant::PhysicalProperties(Some(value))) => Some(PhysicsProperties::new(
                value.density,
                value.friction,
                value.elasticity,
                value.friction_weight,
                value.elasticity_weight,
            )),
            _ => None,
        }
    }

    /// A stored or default property value.
    fn variant(&self, instance: &Instance, property: &str) -> Option<Variant> {
        instance.get_property(property).or_else(|| {
            self.metadata
                .default_property(instance.class_name(), property)
        })
    }

    fn cframe_property(&self, instance: &Instance, property: &str) -> CFrame {
        match self.variant(instance, property) {
            Some(Variant::CFrame(cframe)) => cframe,
            Some(Variant::OptionalCFrame(Some(cframe))) => cframe,
            _ => CFrame::IDENTITY,
        }
    }

    fn vector_property(&self, instance: &Instance, property: &str) -> Vector3 {
        match self.variant(instance, property) {
            Some(Variant::Vector3(vector)) => vector,
            _ => Vector3::ZERO,
        }
    }

    fn vector_or(&self, instance: &Instance, property: &str, fallback: Vector3) -> Vector3 {
        match self.variant(instance, property) {
            Some(Variant::Vector3(vector)) => vector,
            _ => fallback,
        }
    }

    /// Reads a two-component vector as `(x, y, 0)`.
    fn vector2_property(&self, instance: &Instance, property: &str) -> Option<Vector3> {
        match self.variant(instance, property) {
            Some(Variant::Vector2(vector)) => Some(Vector3::new(vector.x, vector.y, 0.0)),
            _ => None,
        }
    }

    fn bool_property(&self, instance: &Instance, property: &str) -> bool {
        matches!(self.variant(instance, property), Some(Variant::Bool(true)))
    }

    /// Reads a boolean only when the tree or a reflected default supplies one.
    fn bool_property_optional(&self, instance: &Instance, property: &str) -> Option<bool> {
        match self.variant(instance, property) {
            Some(Variant::Bool(value)) => Some(value),
            _ => None,
        }
    }

    fn bool_or(&self, instance: &Instance, property: &str, fallback: bool) -> bool {
        self.bool_property_optional(instance, property)
            .unwrap_or(fallback)
    }

    /// Reads a numeric property, when one is stored or defaulted.
    fn number_property(&self, instance: &Instance, property: &str) -> Option<f32> {
        match self.variant(instance, property) {
            Some(Variant::Float32(value)) => Some(value),
            Some(Variant::Float64(value)) => Some(value as f32),
            Some(Variant::Int32(value)) => Some(value as f32),
            Some(Variant::Int64(value)) => Some(value as f32),
            _ => None,
        }
    }

    fn number_or(&self, instance: &Instance, property: &str, fallback: f32) -> f32 {
        self.number_property(instance, property).unwrap_or(fallback)
    }

    fn integer_property(&self, instance: &Instance, property: &str) -> i32 {
        match self.variant(instance, property) {
            Some(Variant::Int32(value)) => value,
            Some(Variant::Int64(value)) => value as i32,
            Some(Variant::Float64(value)) => value as i32,
            Some(Variant::Enum(value)) => value.0 as i32,
            _ => 0,
        }
    }

    fn enum_property(&self, instance: &Instance, property: &str) -> Option<u32> {
        match self.variant(instance, property) {
            Some(Variant::Enum(value)) => Some(value.0),
            Some(Variant::Int32(value)) => Some(value as u32),
            Some(Variant::Int64(value)) => Some(value as u32),
            _ => None,
        }
    }

    fn string_property(&self, instance: &Instance, property: &str) -> Option<String> {
        match self.variant(instance, property) {
            Some(Variant::String(value)) => Some(value.clone()),
            _ => None,
        }
    }

    fn is_a(&self, class: &str, base: &str) -> bool {
        class == base || self.metadata.inherits(class, base)
    }

    /// Whether `class` is one of the nodes an inverse-kinematics chain can
    /// pass through.
    fn ik_is_node(&self, class: &str) -> bool {
        self.is_a(class, "BasePart") || self.is_a(class, "Attachment") || class == "Motor6D"
    }

    /// The node a chain node hangs from.
    ///
    /// A part follows the rigid joint that names it as `Part1`, which is how an
    /// R15-style rig links its sibling parts; without one it follows a part
    /// ancestor in the tree. A joint hangs from its `Part0`. An attachment or
    /// bone hangs from the nearest ancestor that is itself a chain node.
    fn ik_node_parent(&self, instance: &Instance) -> Option<Instance> {
        let class = instance.class_name();
        if self.is_a(class, "BasePart") {
            let parent = self.part_parent(instance.referent())?;
            return self.dom.instance(parent);
        }
        if class == "Motor6D"
            && let Some(referent) = self.referent_property(instance, "Part0")
            && let Some(part) = self.dom.instance(referent)
        {
            return Some(part);
        }
        self.nearest_node_ancestor(instance)
    }

    /// The nearest ancestor instance that is a chain node.
    fn nearest_node_ancestor(&self, instance: &Instance) -> Option<Instance> {
        let mut current = instance.parent();
        let mut depth = 0;
        while let Some(candidate) = current {
            if self.ik_is_node(candidate.class_name()) {
                return Some(candidate);
            }
            current = candidate.parent();
            depth += 1;
            if depth >= 64 {
                break;
            }
        }
        None
    }

    /// The part a mirrored part hangs from.
    fn part_parent(&self, part: Ref) -> Option<Ref> {
        let id = self.parts.get(&part)?.id;
        let mut best: Option<(Ref, Ref)> = None;
        for (referent, joint) in &self.joints {
            if !joint.signature.enabled
                || joint.signature.part1 != id
                || joint.signature.part0 == id
            {
                continue;
            }
            let Some(parent) = self.by_id.get(&joint.signature.part0).copied() else {
                continue;
            };
            match best {
                Some((current, _)) if *referent >= current => {}
                _ => best = Some((*referent, parent)),
            }
        }
        if let Some((_, parent)) = best {
            return Some(parent);
        }
        let instance = self.parts.get(&part)?.instance.clone();
        let mut current = instance.parent();
        let mut depth = 0;
        while let Some(candidate) = current {
            if self.is_a(candidate.class_name(), "BasePart") {
                return Some(candidate.referent());
            }
            current = candidate.parent();
            depth += 1;
            if depth >= 64 {
                break;
            }
        }
        None
    }

    /// The world frame of one chain node.
    fn node_world_frame(&self, instance: &Instance, depth: u32) -> Option<CFrame> {
        if depth >= 64 {
            return None;
        }
        let class = instance.class_name();
        if self.is_a(class, "BasePart") {
            return Some(self.cframe_property(instance, "CFrame"));
        }
        if class == "Motor6D" {
            let part0 = self
                .referent_property(instance, "Part0")
                .and_then(|referent| self.dom.instance(referent))
                .or_else(|| self.nearest_node_ancestor(instance))?;
            let frame = self.cframe_property(instance, "C0");
            return Some(self.node_world_frame(&part0, depth + 1)? * frame);
        }
        if self.is_a(class, "Bone") {
            let parent = self.nearest_node_ancestor(instance)?;
            let local = self.cframe_property(instance, "CFrame")
                * self.cframe_property(instance, "Transform");
            return Some(self.node_world_frame(&parent, depth + 1)? * local);
        }
        if self.is_a(class, "Attachment") {
            let parent = self.nearest_node_ancestor(instance)?;
            let local = self.cframe_property(instance, "CFrame");
            return Some(self.node_world_frame(&parent, depth + 1)? * local);
        }
        None
    }

    fn physics_filter(&self, filter: &QueryFilter) -> PhysicsQueryFilter {
        PhysicsQueryFilter {
            include: filter
                .include
                .as_ref()
                .map(|roots| self.resolve_roots(roots)),
            exclude: self.resolve_roots(&filter.exclude),
            collision_group: filter.collision_group.clone(),
            respect_can_collide: filter.respect_can_collide,
            brute_force_all_slow: filter.brute_force_all_slow,
        }
    }

    /// Resolves descendant-or-self roots to the mirrored part ids under them.
    fn resolve_roots(&self, roots: &[Ref]) -> Vec<PartId> {
        let mut ids = Vec::new();
        for mirrored in self.parts.values() {
            if roots
                .iter()
                .any(|root| descendant_or_self(&mirrored.instance, *root))
            {
                ids.push(mirrored.id);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    fn raycast_params(&self, params: &RaycastQuery) -> PhysicsRaycastParams {
        PhysicsRaycastParams {
            filter: self.physics_filter(&params.filter),
            margin: params.margin,
            size_gradient: params.size_gradient,
            ignore_water: params.ignore_water,
            terrain: self.terrain_query(&params.filter),
        }
    }

    /// The terrain values a query snapshot carries.
    fn terrain_query(&self, filter: &QueryFilter) -> PhysicsTerrainQueryParams {
        let Some(engine) = self.terrain.as_ref() else {
            return PhysicsTerrainQueryParams::default();
        };
        let engine = engine.borrow();
        let eligibility = engine.eligibility();
        let instance = engine.instance().clone();
        let included = filter.include.as_ref().is_none_or(|roots| {
            roots.iter().any(|root| {
                self.dom
                    .instance(*root)
                    .is_some_and(|root| descendant_or_self(&instance, root.referent()))
            })
        }) && !filter.exclude.iter().any(|root| {
            self.dom
                .instance(*root)
                .is_some_and(|root| descendant_or_self(&instance, root.referent()))
        });
        PhysicsTerrainQueryParams {
            included,
            can_query: eligibility.can_query,
            can_collide: eligibility.can_collide,
            collision_group: eligibility.collision_group,
        }
    }

    /// Reconciles the static terrain collider and its eligibility flags.
    fn sync_terrain(&mut self) {
        let Some(engine) = self.terrain.clone() else {
            return;
        };
        let (revision, collider, eligibility) = {
            let mut engine = engine.borrow_mut();
            (engine.revision(), engine.collider(), engine.eligibility())
        };
        if self.terrain_revision != Some(revision) {
            self.world.set_terrain_collider((*collider).clone());
            self.terrain_revision = Some(revision);
        }
        if let Some(collider) = self.world.terrain_collider_mut() {
            collider.can_query = eligibility.can_query;
            collider.can_collide = eligibility.can_collide;
            collider.can_touch = eligibility.can_touch;
            collider.collision_group = eligibility.collision_group;
        }
    }

    /// Recomputes the terrain buoyancy force on every mirrored part.
    fn apply_buoyancy(&mut self) {
        let Some(engine) = self.terrain.clone() else {
            return;
        };
        let gravity = self.world.gravity();
        let eligibility = engine.borrow().eligibility();
        self.world.clear_buoyancy_forces();
        let parts: Vec<(PartId, CFrame, Vector3, PartShape, String, bool, bool)> = self
            .world
            .parts()
            .map(|part| {
                (
                    part.id(),
                    part.cframe(),
                    part.physical_size(),
                    part.shape(),
                    part.collision_group().to_owned(),
                    part.can_collide(),
                    part.anchored(),
                )
            })
            .collect();
        for (id, cframe, size, shape, group, can_collide, anchored) in parts {
            if anchored {
                continue;
            }
            let collides_with_terrain = self
                .world
                .collision_groups()
                .are_collidable(&group, &eligibility.collision_group);
            if !can_collide || !collides_with_terrain {
                continue;
            }
            let (buoyancy, submerged) = {
                let mut engine = engine.borrow_mut();
                let buoyancy = engine.buoyancy(gravity, cframe, size, shape, true, true);
                let submerged = engine.submerged_fraction(cframe, size, shape);
                (buoyancy, submerged)
            };
            self.world.set_water_damping(id, submerged);
            if let Some(buoyancy) = buoyancy {
                self.world
                    .set_buoyancy_force(id, buoyancy.force, buoyancy.center);
            }
        }
    }

    fn overlap_params(&self, params: &OverlapQuery) -> PhysicsOverlapParams {
        PhysicsOverlapParams {
            filter: self.physics_filter(&params.filter),
            max_parts: params.max_parts,
            tolerance: params.tolerance,
        }
    }

    fn convert_result(
        &self,
        result: Option<rbx_physics::RaycastResult>,
    ) -> Option<WorldRaycastResult> {
        let hit = result?;
        let instance = if hit.terrain {
            self.terrain.as_ref()?.borrow().instance_ref()
        } else {
            *self.by_id.get(&hit.instance)?
        };
        Some(WorldRaycastResult {
            instance,
            position: hit.position,
            normal: hit.normal,
            distance: hit.distance,
            material: self.material_enum_value(hit.material),
        })
    }

    fn convert_parts(&self, parts: Vec<PartId>) -> Vec<Ref> {
        parts
            .into_iter()
            .filter_map(|part| self.by_id.get(&part).copied())
            .collect()
    }

    fn part_or_error(&self, part: Ref, member: &str) -> Result<PartId, WorldQueryError> {
        self.part_id(part).ok_or_else(|| {
            WorldQueryError::InvalidArgument(format!(
                "{member} requires a BasePart that is in the workspace"
            ))
        })
    }
}

/// Estimates the area of a contact patch: the polygon of its points projected
/// onto the plane through the patch, triangulated as a fan. A patch of fewer
/// than three points has no area.
fn patch_area(points: &[rbx_physics::ContactPoint], normal: Vector3) -> f32 {
    if points.len() < 3 {
        return 0.0;
    }
    // Two tangents spanning the contact plane.
    let reference = if normal.y.abs() < 0.9 {
        Vector3::Y_AXIS
    } else {
        Vector3::X_AXIS
    };
    let tangent = normal.cross(reference).unit();
    let bitangent = normal.cross(tangent);
    let projected: Vec<(f32, f32)> = points
        .iter()
        .map(|point| (point.position.dot(tangent), point.position.dot(bitangent)))
        .collect();
    let mut area = 0.0;
    for index in 1..projected.len() - 1 {
        let (x0, y0) = projected[0];
        let (x1, y1) = projected[index];
        let (x2, y2) = projected[index + 1];
        area += ((x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0)).abs() * 0.5;
    }
    area
}

/// Whether `instance` is `root` or descends from it.
fn descendant_or_self(instance: &Instance, root: Ref) -> bool {
    let mut current = Some(instance.clone());
    while let Some(node) = current {
        if node.referent() == root {
            return true;
        }
        current = node.parent();
    }
    false
}

/// The rigid-joint kind of a class, when it forms an assembly link.
fn joint_kind(metadata: &Rc<dyn ScriptMetadata>, class: &str) -> Option<JointKind> {
    if class == "Motor6D" {
        return Some(JointKind::Motor6D);
    }
    if class == "Motor" {
        return Some(JointKind::Motor);
    }
    if class == "WeldConstraint" {
        return Some(JointKind::WeldConstraint);
    }
    if class == "RigidConstraint" {
        return Some(JointKind::RigidConstraint);
    }
    if class == "Snap" {
        return Some(JointKind::Snap);
    }
    if class == "Glue" {
        return Some(JointKind::Glue);
    }
    if class == "Weld" || metadata.inherits(class, "Weld") {
        return Some(JointKind::Weld);
    }
    None
}

/// Maps a collision-group registry failure onto the script-visible error.
fn collision_group_error(error: rbx_physics::CollisionGroupError) -> WorldQueryError {
    WorldQueryError::InvalidArgument(error.to_string())
}

fn backend_error(error: QueryError) -> WorldQueryError {
    match error {
        QueryError::PartNotInWorld => WorldQueryError::InvalidArgument(
            "the query part is not in this physics world".to_owned(),
        ),
        other => WorldQueryError::Backend(other.to_string()),
    }
}

/// The documented `SetNetworkOwner`/`SetNetworkOwnershipAuto` refusal for an
/// anchored assembly.
const NETWORK_ANCHORED_ERROR: &str =
    "Network Ownership API cannot be called on Anchored parts or parts welded to Anchored parts";

/// The documented network-ownership refusal for a part outside the world.
const NETWORK_NOT_IN_WORLD_ERROR: &str =
    "Network Ownership API cannot be called on parts that are not in the Workspace";

impl WorldQueries for PhysicsWorldProvider {
    fn raycast(
        &mut self,
        origin: Vector3,
        direction: Vector3,
        params: &RaycastQuery,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError> {
        self.sync();
        let params = self.raycast_params(params);
        let result = self
            .world
            .raycast(origin, direction, &params)
            .map_err(backend_error)?;
        Ok(self.convert_result(result))
    }

    fn blockcast(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        direction: Vector3,
        params: &RaycastQuery,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError> {
        self.sync();
        let params = self.raycast_params(params);
        let result = self
            .world
            .blockcast(cframe, size, direction, &params)
            .map_err(backend_error)?;
        Ok(self.convert_result(result))
    }

    fn spherecast(
        &mut self,
        position: Vector3,
        radius: f32,
        direction: Vector3,
        params: &RaycastQuery,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError> {
        self.sync();
        let params = self.raycast_params(params);
        let result = self
            .world
            .spherecast(position, radius, direction, &params)
            .map_err(backend_error)?;
        Ok(self.convert_result(result))
    }

    fn shapecast(
        &mut self,
        part: Ref,
        direction: Vector3,
        params: &RaycastQuery,
        cframe_override: Option<CFrame>,
        size_override: Option<Vector3>,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError> {
        self.sync();
        let part = self.part_or_error(part, "Shapecast")?;
        let params = self.raycast_params(params);
        let result = self
            .world
            .shapecast(part, direction, &params, cframe_override, size_override)
            .map_err(backend_error)?;
        Ok(self.convert_result(result))
    }

    fn parts_in_part(
        &mut self,
        part: Ref,
        params: &OverlapQuery,
    ) -> Result<Vec<Ref>, WorldQueryError> {
        self.sync();
        let part = self.part_or_error(part, "GetPartsInPart")?;
        let params = self.overlap_params(params);
        let parts = self
            .world
            .parts_in_part(part, &params)
            .map_err(backend_error)?;
        Ok(self.convert_parts(parts))
    }

    fn part_bounds_in_box(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        params: &OverlapQuery,
    ) -> Result<Vec<Ref>, WorldQueryError> {
        self.sync();
        let params = self.overlap_params(params);
        let parts = self
            .world
            .part_bounds_in_box(cframe, size, &params)
            .map_err(backend_error)?;
        Ok(self.convert_parts(parts))
    }

    fn part_bounds_in_radius(
        &mut self,
        position: Vector3,
        radius: f32,
        params: &OverlapQuery,
    ) -> Result<Vec<Ref>, WorldQueryError> {
        self.sync();
        let params = self.overlap_params(params);
        let parts = self
            .world
            .part_bounds_in_radius(position, radius, &params)
            .map_err(backend_error)?;
        Ok(self.convert_parts(parts))
    }

    fn assembly_mass(&mut self, part: Ref) -> Option<f32> {
        self.sync();
        let part = self.part_id(part)?;
        self.world.assembly_mass(part)
    }

    fn assembly_center_of_mass(&mut self, part: Ref) -> Option<Vector3> {
        self.sync();
        let part = self.part_id(part)?;
        self.world.assembly_center_of_mass(part)
    }

    fn assembly_root_part(&mut self, part: Ref) -> Option<Ref> {
        self.sync();
        let part = self.part_id(part)?;
        let root = self.world.assembly_root(part)?;
        self.by_id.get(&root).copied()
    }

    fn part_mass(&mut self, part: Ref) -> Option<f32> {
        self.sync();
        let part = self.part_id(part)?;
        self.world.part(part).map(rbx_physics::Part::mass)
    }

    fn touching_parts(&mut self, part: Ref) -> Result<Vec<Ref>, WorldQueryError> {
        self.sync();
        let Some(id) = self.part_id(part) else {
            return Ok(Vec::new());
        };
        if !self.world.part(id).is_some_and(|part| part.can_collide()) {
            return Ok(Vec::new());
        }
        let members = self.assembly_members(id);
        let params = PhysicsOverlapParams {
            filter: PhysicsQueryFilter {
                respect_can_collide: true,
                ..PhysicsQueryFilter::default()
            },
            max_parts: 0,
            tolerance: 0.0,
        };
        let candidates = self
            .world
            .parts_in_part(id, &params)
            .map_err(backend_error)?;
        let excluded: Vec<(PartId, PartId)> = self
            .world
            .no_collision_constraints()
            .filter(|constraint| constraint.enabled())
            .filter(|constraint| constraint.part0() == id || constraint.part1() == id)
            .map(|constraint| (constraint.part0(), constraint.part1()))
            .collect();
        let touching: Vec<PartId> = candidates
            .into_iter()
            .filter(|other| !members.contains(other))
            .filter(|other| {
                !excluded.iter().any(|(first, second)| {
                    (*first == id && *second == *other) || (*second == id && *first == *other)
                })
            })
            .collect();
        Ok(self.convert_parts(touching))
    }

    fn connected_parts(&mut self, part: Ref, recursive: bool) -> Result<Vec<Ref>, WorldQueryError> {
        self.sync();
        let Some(id) = self.part_id(part) else {
            return Ok(Vec::new());
        };
        self.world.refresh_assemblies();
        let mut found = BTreeSet::new();
        if recursive {
            if let Some(assembly) = self.world.assembly_of(id) {
                for member in assembly.parts() {
                    if *member != id {
                        found.insert(*member);
                    }
                }
            }
        } else {
            let neighbours: Vec<PartId> = self
                .world
                .joints()
                .filter(|joint| joint.enabled() && joint.active() && joint.kind().is_rigid())
                .filter_map(|joint| joint.other(id))
                .collect();
            found.extend(neighbours);
        }
        Ok(self.convert_parts(found.into_iter().collect()))
    }

    fn velocity_at_position(&mut self, part: Ref, position: Vector3) -> Option<Vector3> {
        self.sync();
        self.assembly_velocity_at(part, position)
    }

    fn network_owner(&mut self, part: Ref) -> Option<Ref> {
        self.sync();
        let id = self.part_id(part)?;
        if self.assembly_anchored(id) {
            return None;
        }
        let members = self.assembly_members(id);
        self.owner_of(&members)
    }

    fn network_ownership_auto(&mut self, part: Ref) -> bool {
        self.sync();
        let Some(id) = self.part_id(part) else {
            return true;
        };
        if self.assembly_anchored(id) {
            return true;
        }
        let members = self.assembly_members(id);
        self.auto_of(&members)
    }

    fn can_set_network_ownership(&mut self, part: Ref) -> NetworkOwnershipCheck {
        self.sync();
        let Some(id) = self.part_id(part) else {
            return NetworkOwnershipCheck::refused(NETWORK_NOT_IN_WORLD_ERROR);
        };
        if self.assembly_anchored(id) {
            return NetworkOwnershipCheck::refused(NETWORK_ANCHORED_ERROR);
        }
        NetworkOwnershipCheck::allowed()
    }

    fn set_network_owner(&mut self, part: Ref, owner: Option<Ref>) -> Result<(), WorldQueryError> {
        self.sync();
        let Some(id) = self.part_id(part) else {
            return Err(WorldQueryError::InvalidArgument(
                NETWORK_NOT_IN_WORLD_ERROR.to_owned(),
            ));
        };
        if self.assembly_anchored(id) {
            return Err(WorldQueryError::InvalidArgument(
                NETWORK_ANCHORED_ERROR.to_owned(),
            ));
        }
        let members = self.assembly_members(id);
        self.record_ownership(&members, Some(owner));
        Ok(())
    }

    fn set_network_ownership_auto(&mut self, part: Ref) -> Result<(), WorldQueryError> {
        self.sync();
        let Some(id) = self.part_id(part) else {
            return Err(WorldQueryError::InvalidArgument(
                NETWORK_NOT_IN_WORLD_ERROR.to_owned(),
            ));
        };
        if self.assembly_anchored(id) {
            return Err(WorldQueryError::InvalidArgument(
                NETWORK_ANCHORED_ERROR.to_owned(),
            ));
        }
        let members = self.assembly_members(id);
        self.record_ownership(&members, None);
        Ok(())
    }

    fn awake_part_count(&mut self) -> usize {
        self.sync();
        self.world.num_awake_parts()
    }

    fn register_collision_group(&mut self, name: &str) -> Result<(), WorldQueryError> {
        self.sync();
        self.world
            .register_collision_group(name)
            .map_err(collision_group_error)
    }

    fn unregister_collision_group(&mut self, name: &str) -> Result<(), WorldQueryError> {
        self.sync();
        self.world
            .unregister_collision_group(name)
            .map_err(collision_group_error)
    }

    fn rename_collision_group(&mut self, from: &str, to: &str) -> Result<(), WorldQueryError> {
        self.sync();
        self.world
            .rename_collision_group(from, to)
            .map_err(collision_group_error)
    }

    fn registered_collision_groups(&mut self) -> Vec<String> {
        self.sync();
        self.world
            .collision_groups()
            .registered_names()
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    fn max_collision_groups(&mut self) -> usize {
        self.sync();
        self.world.collision_groups().max_groups()
    }

    fn is_collision_group_registered(&mut self, name: &str) -> bool {
        self.sync();
        self.world.is_collision_group_registered(name)
    }

    fn collision_groups_are_collidable(&mut self, first: &str, second: &str) -> bool {
        self.sync();
        self.world.collision_groups_are_collidable(first, second)
    }

    fn set_collision_groups_collidable(
        &mut self,
        first: &str,
        second: &str,
        collidable: bool,
    ) -> Result<(), WorldQueryError> {
        self.sync();
        self.world
            .collision_groups_set_collidable(first, second, collidable)
            .map_err(collision_group_error)
    }

    fn apply_impulse(
        &mut self,
        part: Ref,
        impulse: Vector3,
    ) -> Result<AssemblyVelocity, WorldQueryError> {
        self.sync();
        let id = self.part_or_error(part, "ApplyImpulse")?;
        self.world.apply_impulse(id, impulse);
        self.assembly_velocity(id).ok_or_else(|| {
            WorldQueryError::InvalidArgument(
                "ApplyImpulse requires a BasePart that is in the workspace".to_owned(),
            )
        })
    }

    fn apply_impulse_at_position(
        &mut self,
        part: Ref,
        impulse: Vector3,
        position: Vector3,
    ) -> Result<AssemblyVelocity, WorldQueryError> {
        self.sync();
        let id = self.part_or_error(part, "ApplyImpulseAtPosition")?;
        self.world.apply_impulse_at_position(id, impulse, position);
        self.assembly_velocity(id).ok_or_else(|| {
            WorldQueryError::InvalidArgument(
                "ApplyImpulseAtPosition requires a BasePart that is in the workspace".to_owned(),
            )
        })
    }

    fn apply_angular_impulse(
        &mut self,
        part: Ref,
        impulse: Vector3,
    ) -> Result<AssemblyVelocity, WorldQueryError> {
        self.sync();
        let id = self.part_or_error(part, "ApplyAngularImpulse")?;
        self.world.apply_angular_impulse(id, impulse);
        self.assembly_velocity(id).ok_or_else(|| {
            WorldQueryError::InvalidArgument(
                "ApplyAngularImpulse requires a BasePart that is in the workspace".to_owned(),
            )
        })
    }

    fn assembly_inertia(&mut self, part: Ref) -> Option<[[f32; 3]; 3]> {
        self.sync();
        let id = self.part_id(part)?;
        let inertia = self.world.assembly_inertia(id)?;
        let mut rows = [[0.0; 3]; 3];
        for (row, values) in rows.iter_mut().enumerate() {
            for (column, value) in values.iter_mut().enumerate() {
                *value = inertia.at(row, column);
            }
        }
        Some(rows)
    }

    fn assembly_anchored(&mut self, part: Ref) -> Option<bool> {
        self.sync();
        let id = self.part_id(part)?;
        Some(PhysicsWorldProvider::assembly_anchored(self, id))
    }

    fn closest_point_on_surface(&mut self, part: Ref, position: Vector3) -> Option<Vector3> {
        self.sync();
        let id = self.part_id(part)?;
        let shape = self.world.part(id)?.collision_shape();
        if shape.contains_point_strict(position) {
            return Some(position);
        }
        Some(shape.closest_surface_point(position))
    }

    fn can_collide_with(&mut self, first: Ref, second: Ref) -> Result<bool, WorldQueryError> {
        self.sync();
        let (Some(first), Some(second)) = (self.part_id(first), self.part_id(second)) else {
            return Ok(false);
        };
        Ok(self.world.can_collide_with(first, second))
    }

    fn collision_summaries(&mut self, part: Ref, time: f64) -> Vec<CollisionSummary> {
        self.sync();
        let Some(id) = self.part_id(part) else {
            return Vec::new();
        };
        let Some((can_collide, first_shape)) = self
            .world
            .part(id)
            .map(|mirrored| (mirrored.can_collide(), mirrored.collision_shape()))
        else {
            return Vec::new();
        };
        if !can_collide {
            return Vec::new();
        }
        let params = PhysicsOverlapParams {
            filter: PhysicsQueryFilter {
                respect_can_collide: true,
                ..PhysicsQueryFilter::default()
            },
            max_parts: 0,
            tolerance: rbx_physics::CONTACT_TOLERANCE,
        };
        let Ok(candidates) = self.world.parts_in_part(id, &params) else {
            return Vec::new();
        };
        let members = self.assembly_members(id);
        let mut summaries = Vec::new();
        for other in candidates {
            if other == id || members.contains(&other) {
                continue;
            }
            let Some(other_part) = self.world.part(other) else {
                continue;
            };
            if !other_part.can_collide() {
                continue;
            }
            let second_shape = other_part.collision_shape();
            let Some(manifold) = rbx_physics::contact_manifold(
                &first_shape,
                &second_shape,
                rbx_physics::CONTACT_TOLERANCE,
            ) else {
                continue;
            };
            let points = manifold.points();
            if points.is_empty() {
                continue;
            }
            let mut centre = Vector3::ZERO;
            for point in points {
                centre = centre + point.position;
            }
            centre = centre / points.len() as f32;
            let relative = self
                .world
                .velocity_at_position(other, centre)
                .unwrap_or(Vector3::ZERO)
                - self
                    .world
                    .velocity_at_position(id, centre)
                    .unwrap_or(Vector3::ZERO);
            summaries.push(CollisionSummary {
                time,
                part0: part,
                part1: match self.by_id.get(&other) {
                    Some(referent) => *referent,
                    None => continue,
                },
                point: centre,
                normal: manifold.normal,
                relative_velocity: relative,
                area: patch_area(points, manifold.normal),
            });
        }
        summaries
    }

    fn constraint_force(&mut self, constraint: Ref, body: ConstraintBody) -> Vector3 {
        self.sync();
        let Some(mirrored) = self.constraints.get(&constraint) else {
            return Vector3::ZERO;
        };
        let second = matches!(body, ConstraintBody::Attachment1);
        self.world
            .constraint_impulse(mirrored.id)
            .map_or(Vector3::ZERO, |impulse| impulse.force(second))
    }

    fn constraint_torque(&mut self, constraint: Ref, body: ConstraintBody) -> Vector3 {
        self.sync();
        let Some(mirrored) = self.constraints.get(&constraint) else {
            return Vector3::ZERO;
        };
        let second = matches!(body, ConstraintBody::Attachment1);
        self.world
            .constraint_impulse(mirrored.id)
            .map_or(Vector3::ZERO, |impulse| impulse.torque(second))
    }

    fn world_frame(&mut self, instance: Ref) -> Option<CFrame> {
        self.sync();
        let instance = self.dom.instance(instance)?;
        self.node_world_frame(&instance, 0)
    }

    fn ik_chain(&mut self, control: Ref) -> Option<IkChain> {
        self.sync();
        let control = self.dom.instance(control)?;
        if !self.is_a(control.class_name(), "IKControl") {
            return None;
        }
        let root = self
            .referent_property(&control, "ChainRoot")
            .and_then(|referent| self.dom.instance(referent))?;
        let end = self
            .referent_property(&control, "EndEffector")
            .and_then(|referent| self.dom.instance(referent))?;
        if !self.ik_is_node(root.class_name()) || !self.ik_is_node(end.class_name()) {
            return None;
        }
        // A part or joint end effector is its own chain node. An attachment
        // or bone hangs from the node that owns it.
        let mut current =
            if self.is_a(end.class_name(), "BasePart") || end.class_name() == "Motor6D" {
                end.clone()
            } else {
                self.ik_node_parent(&end)?
            };
        let mut path = Vec::new();
        let mut depth = 0;
        loop {
            path.push(current.clone());
            if current.referent() == root.referent() {
                break;
            }
            current = self.ik_node_parent(&current)?;
            depth += 1;
            if depth > 64 {
                return None;
            }
        }
        path.reverse();
        let nodes = path
            .iter()
            .map(|node| self.node_world_frame(node, 0))
            .collect::<Option<Vec<_>>>()?;
        let effector_world = self.node_world_frame(&end, 0)?;
        let effector = nodes.last()?.inverse() * effector_world;
        let parent = path
            .first()
            .and_then(|root| self.ik_node_parent(root))
            .and_then(|parent| self.node_world_frame(&parent, 0))
            .unwrap_or(CFrame::IDENTITY);
        Some(IkChain {
            parent,
            nodes,
            effector,
        })
    }

    fn solve_ik(&mut self, chain: &IkChain, goal: &IkGoal) -> IkPose {
        let kind = match goal.kind {
            IkKind::Transform => rbx_physics::IkKind::Transform,
            IkKind::Position => rbx_physics::IkKind::Position,
            IkKind::Rotation => rbx_physics::IkKind::Rotation,
            IkKind::LookAt => rbx_physics::IkKind::LookAt,
        };
        let solution = rbx_physics::solve_ik(&rbx_physics::IkRequest {
            nodes: &chain.nodes,
            effector: chain.effector,
            target: goal.target,
            kind,
            pole: goal.pole,
            weight: goal.weight,
        });
        IkPose {
            nodes: solution.nodes,
            iterations: solution.iterations,
            error: solution.error,
        }
    }

    fn ik_controls(&mut self) -> Vec<Ref> {
        self.sync();
        self.ik_controls.clone()
    }
}

impl PhysicsStep for PhysicsWorldProvider {
    fn step(&mut self, sim_delta: f64, output: &mut PhysicsStepOutput) {
        self.step_frame(sim_delta, output);
    }
}
