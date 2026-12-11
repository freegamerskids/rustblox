//! The physics world: parts, joints, collision groups and assemblies.
//!
//! A world is a plain collection of [`Part`] records keyed by id. It owns no
//! instance tree; the `rbx-dom` integration maps instances to ids and calls
//! the setters here. Spatial queries live in [`crate::query`].
//!
//! The world is single-threaded: its broadphase cache uses interior
//! mutability so that `&self` queries can lazily rebuild it after a spatial
//! write.

use std::cell::RefCell;
use std::sync::Arc;

use rbx_math::{CFrame, Vector3};

use crate::assembly::{Assembly, AssemblySet, build};
use crate::attachment::Attachment;
use crate::bvh::Bvh;
use crate::collision::{
    CollisionGroupError, CollisionGroups, NoCollisionConstraint, NoCollisionId,
};
use crate::constraint::Constraint;
use crate::joint::{Joint, JointDesc, JointId};
use crate::mat3::Mat3;
use crate::material::{Material, PhysicalProperties};
use crate::mesh::PartCollision;
use crate::part::{Part, PartDesc, PartId, PartKind};
use crate::shape::{PartShape, clamp_size};

/// A collection of physical parts and the joints between them.
#[derive(Debug, Default)]
pub struct World {
    pub(crate) parts: Vec<Option<Part>>,
    pub(crate) joints: Vec<Option<Joint>>,
    pub(crate) no_collision: Vec<Option<NoCollisionConstraint>>,
    pub(crate) groups: CollisionGroups,
    pub(crate) attachments: Vec<Option<Attachment>>,
    pub(crate) constraints: Vec<Option<Constraint>>,
    pub(crate) assemblies: AssemblySet,
    pub(crate) assemblies_dirty: bool,
    pub(crate) simulation: crate::simulation::Simulation,
    pub(crate) terrain: Option<crate::terrain::TerrainCollider>,
    bvh: RefCell<Option<Bvh>>,
}

impl World {
    /// An empty world whose collision registry holds only `Default`.
    pub fn new() -> Self {
        Self {
            parts: Vec::new(),
            joints: Vec::new(),
            no_collision: Vec::new(),
            groups: CollisionGroups::new(),
            attachments: Vec::new(),
            constraints: Vec::new(),
            assemblies: AssemblySet::default(),
            assemblies_dirty: false,
            simulation: crate::simulation::Simulation::default(),
            terrain: None,
            bvh: RefCell::new(None),
        }
    }

    /// Adds a part and returns its id.
    ///
    /// The id is the next creation-order value, so ids compare like `Ref`
    /// values.
    pub fn add_part(&mut self, desc: &PartDesc) -> PartId {
        let id = PartId::from_raw(self.parts.len() as u32);
        self.parts.push(Some(Part::from_desc(id, desc)));
        self.invalidate();
        self.mark_silent(id);
        id
    }

    /// Removes a part, the joints linked to it and the no-collision
    /// constraints that name it. Returns whether the part existed.
    pub fn remove_part(&mut self, id: PartId) -> bool {
        let Some(slot) = self.parts.get_mut(id.slot()) else {
            return false;
        };
        if slot.take().is_none() {
            return false;
        }
        for joint in &mut self.joints {
            if let Some(removed) = joint
                .as_ref()
                .filter(|joint| joint.part0 == id || joint.part1 == id)
            {
                let other = if removed.part0 == id {
                    removed.part1
                } else {
                    removed.part0
                };
                self.simulation.woken.insert(other);
                *joint = None;
            }
        }
        for constraint in &mut self.no_collision {
            if constraint
                .as_ref()
                .is_some_and(|constraint| constraint.part0 == id || constraint.part1 == id)
            {
                *constraint = None;
            }
        }
        let removed_attachments: std::collections::BTreeSet<u32> = self
            .attachments
            .iter()
            .flatten()
            .filter(|attachment| attachment.part == id)
            .map(|attachment| attachment.id().raw())
            .collect();
        for attachment in &mut self.attachments {
            if attachment
                .as_ref()
                .is_some_and(|attachment| attachment.part == id)
            {
                *attachment = None;
            }
        }
        for constraint in &mut self.constraints {
            let remove = constraint.as_ref().is_some_and(|constraint| {
                [constraint.attachment0(), constraint.attachment1()]
                    .into_iter()
                    .flatten()
                    .any(|attachment| removed_attachments.contains(&attachment.raw()))
            });
            if remove {
                *constraint = None;
            }
        }
        self.clear_touch_for(id);
        self.simulation.woken.remove(&id);
        self.simulation.silent.remove(&id);
        self.simulation.island_rates.remove(&id);
        self.invalidate();
        true
    }

    /// The part with the given id.
    pub fn part(&self, id: PartId) -> Option<&Part> {
        self.parts.get(id.slot()).and_then(Option::as_ref)
    }

    /// Every live part, in id order.
    pub fn parts(&self) -> impl Iterator<Item = &Part> {
        self.parts.iter().filter_map(Option::as_ref)
    }

    /// The number of live parts.
    pub fn part_count(&self) -> usize {
        self.parts.iter().flatten().count()
    }

    /// Replaces a part's frame and moves its whole assembly rigidly.
    ///
    /// Every part in the assembly is transformed by
    /// `new * old⁻¹`, and the addressed part lands exactly on `new`. Writing
    /// a frame on a part with no active joint moves only that part. Returns
    /// whether the part existed.
    pub fn set_cframe(&mut self, id: PartId, cframe: CFrame) -> bool {
        self.refresh_assemblies();
        let Some(part) = self.part(id) else {
            return false;
        };
        let old = part.cframe;
        let delta = cframe * old.inverse();
        let members: Vec<PartId> = self
            .assemblies
            .of(id)
            .map_or_else(|| vec![id], |assembly| assembly.parts().to_vec());
        for member in &members {
            if let Some(part) = self.parts[member.slot()].as_mut() {
                part.cframe = delta * part.cframe;
            }
            self.mark_silent(*member);
        }
        if let Some(part) = self.parts[id.slot()].as_mut() {
            part.cframe = cframe;
        }
        self.mark_spatial();
        self.wake_part(id);
        true
    }

    /// Moves only the addressed part to `position`, keeping its rotation.
    ///
    /// Active recorded-frame joints incident to the part record the new
    /// relative pose, so the rest of the assembly stays where it was.
    pub fn set_position(&mut self, id: PartId, position: Vector3) -> bool {
        self.refresh_assemblies();
        let Some(part) = self.part(id) else {
            return false;
        };
        let components = part.cframe.get_components();
        let cframe = CFrame::from_components(
            position.x,
            position.y,
            position.z,
            components[3],
            components[4],
            components[5],
            components[6],
            components[7],
            components[8],
            components[9],
            components[10],
            components[11],
        );
        if let Some(part) = self.parts[id.slot()].as_mut() {
            part.cframe = cframe;
        }
        for index in 0..self.joints.len() {
            let Some(joint) = self.joints[index].as_ref() else {
                continue;
            };
            if !joint.active || !joint.kind.records_relative_frame() || joint.other(id).is_none() {
                continue;
            }
            let first = self
                .part(joint.part0)
                .map_or(CFrame::IDENTITY, |part| part.cframe);
            let second = self
                .part(joint.part1)
                .map_or(CFrame::IDENTITY, |part| part.cframe);
            let recorded = first.inverse() * second;
            if let Some(joint) = self.joints[index].as_mut() {
                joint.recorded_offset = recorded;
            }
        }
        self.mark_spatial();
        self.wake_part(id);
        self.mark_silent(id);
        true
    }

    /// Sets the assigned size, clamping each component to `[0.001, 2048]`.
    ///
    /// A mesh collision body is stored already scaled to its size; changing
    /// `Size` does not rescale it. The integration layer rebuilds the body and
    /// calls [`World::set_collision`] (3.4.3).
    pub fn set_size(&mut self, id: PartId, size: Vector3) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.size = clamp_size(size);
                self.mark_spatial();
                self.wake_part(id);
                self.mark_silent(id);
                true
            }
            None => false,
        }
    }

    /// Sets the primitive shape.
    pub fn set_shape(&mut self, id: PartId, shape: PartShape) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.shape = shape;
                self.mark_spatial();
                self.wake_part(id);
                self.mark_silent(id);
                true
            }
            None => false,
        }
    }

    /// Replaces a part's mesh collision body (3.4.3).
    ///
    /// `None` returns the part to its primitive shape. A new body changes the
    /// part's volume, centre of mass, inertia and bounds, so the assemblies
    /// and the broadphase are rebuilt and the part wakes.
    pub fn set_collision(&mut self, id: PartId, collision: Option<Arc<PartCollision>>) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.collision = collision;
                self.mark_spatial();
                self.wake_part(id);
                true
            }
            None => false,
        }
    }

    /// Sets the material that supplies the default physical properties.
    pub fn set_material(&mut self, id: PartId, material: Material) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.material = material;
                self.mark_derived();
                self.wake_part(id);
                true
            }
            None => false,
        }
    }

    /// Sets the per-part physical-property override, clamped.
    pub fn set_custom_physical_properties(
        &mut self,
        id: PartId,
        properties: Option<PhysicalProperties>,
    ) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.custom_physical_properties = properties.map(PhysicalProperties::clamped);
                self.mark_derived();
                self.wake_part(id);
                true
            }
            None => false,
        }
    }

    /// Sets whether the part is anchored.
    pub fn set_anchored(&mut self, id: PartId, anchored: bool) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.anchored = anchored;
                self.mark_derived();
                self.wake_part(id);
                self.mark_silent(id);
                true
            }
            None => false,
        }
    }

    /// Sets whether the part can generate contacts.
    pub fn set_can_collide(&mut self, id: PartId, can_collide: bool) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.can_collide = can_collide;
                self.wake_part(id);
                true
            }
            None => false,
        }
    }

    /// Sets whether queries may return the part.
    pub fn set_can_query(&mut self, id: PartId, can_query: bool) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.can_query = can_query;
                true
            }
            None => false,
        }
    }

    /// Sets whether the part can generate touch events.
    ///
    /// Disabling it clears the part's cached touch pairs silently, so no
    /// `TouchEnded` is synthesized.
    pub fn set_can_touch(&mut self, id: PartId, can_touch: bool) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.can_touch = can_touch;
                self.wake_part(id);
                self.mark_silent(id);
                if !can_touch {
                    self.clear_touch_for(id);
                }
                true
            }
            None => false,
        }
    }

    /// Sets whether the part is excluded from its assembly's mass when it is
    /// not the root.
    pub fn set_massless(&mut self, id: PartId, massless: bool) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.massless = massless;
                self.mark_derived();
                self.wake_part(id);
                true
            }
            None => false,
        }
    }

    /// Sets the root priority, clamped to `[-127, 127]`.
    pub fn set_root_priority(&mut self, id: PartId, priority: i32) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.root_priority = priority.clamp(-127, 127) as i8;
                self.mark_derived();
                self.wake_part(id);
                true
            }
            None => false,
        }
    }

    /// Sets the collision-group name. Any string is accepted; an
    /// unregistered name behaves as `Default`.
    pub fn set_collision_group(&mut self, id: PartId, group: impl Into<String>) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.collision_group = group.into();
                self.wake_part(id);
                self.mark_silent(id);
                true
            }
            None => false,
        }
    }

    /// Sets the instance name used by root selection.
    pub fn set_name(&mut self, id: PartId, name: impl Into<String>) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.name = name.into();
                self.mark_derived();
                self.wake_part(id);
                true
            }
            None => false,
        }
    }

    /// Sets the class-like role used by root selection.
    pub fn set_kind(&mut self, id: PartId, kind: PartKind) -> bool {
        match self.parts.get_mut(id.slot()).and_then(Option::as_mut) {
            Some(part) => {
                part.kind = kind;
                self.mark_derived();
                self.wake_part(id);
                true
            }
            None => false,
        }
    }

    /// Sets the assembly linear velocity on every part of the part's
    /// assembly.
    pub fn set_assembly_linear_velocity(&mut self, id: PartId, velocity: Vector3) -> bool {
        self.set_assembly_velocity(id, Some(velocity), None)
    }

    /// Sets the assembly angular velocity on every part of the part's
    /// assembly.
    pub fn set_assembly_angular_velocity(&mut self, id: PartId, velocity: Vector3) -> bool {
        self.set_assembly_velocity(id, None, Some(velocity))
    }

    fn set_assembly_velocity(
        &mut self,
        id: PartId,
        linear: Option<Vector3>,
        angular: Option<Vector3>,
    ) -> bool {
        self.refresh_assemblies();
        if self.part(id).is_none() {
            return false;
        }
        let members: Vec<PartId> = self
            .assemblies
            .of(id)
            .map_or_else(|| vec![id], |assembly| assembly.parts().to_vec());
        for member in members {
            if let Some(part) = self.parts[member.slot()].as_mut() {
                if let Some(linear) = linear {
                    part.linear_velocity = linear;
                }
                if let Some(angular) = angular {
                    part.angular_velocity = angular;
                }
            }
            self.simulation.woken.insert(member);
        }
        true
    }

    /// Adds an impulse at the assembly's centre of mass.
    ///
    /// Impulses on anchored assemblies, and zero impulses, are no-ops.
    /// Returns whether a velocity changed.
    pub fn apply_impulse(&mut self, id: PartId, impulse: Vector3) -> bool {
        self.apply_impulse_at_center(id, impulse, None)
    }

    /// Adds an impulse at a world position.
    ///
    /// The linear velocity gains `impulse / mass`; the angular velocity
    /// gains `I⁻¹ · ((position - centre of mass) × impulse)`.
    pub fn apply_impulse_at_position(
        &mut self,
        id: PartId,
        impulse: Vector3,
        position: Vector3,
    ) -> bool {
        self.apply_impulse_at_center(id, impulse, Some(position))
    }

    /// Adds an angular impulse about the assembly's centre of mass.
    pub fn apply_angular_impulse(&mut self, id: PartId, impulse: Vector3) -> bool {
        self.refresh_assemblies();
        let Some(assembly) = self.assemblies.of(id).cloned() else {
            return false;
        };
        if assembly.anchored() || impulse.dot(impulse) <= 0.0 {
            return false;
        }
        let Some(inverse) = assembly.inertia().inverse() else {
            return false;
        };
        let angular = inverse * impulse;
        self.add_angular_velocity(&assembly, angular);
        for part in assembly.parts() {
            self.simulation.woken.insert(*part);
        }
        true
    }

    fn apply_impulse_at_center(
        &mut self,
        id: PartId,
        impulse: Vector3,
        position: Option<Vector3>,
    ) -> bool {
        self.refresh_assemblies();
        let Some(assembly) = self.assemblies.of(id).cloned() else {
            return false;
        };
        if assembly.anchored() || impulse.dot(impulse) <= 0.0 {
            return false;
        }
        let mass = assembly.mass();
        if !(mass.is_finite() && mass > 0.0) {
            return false;
        }
        let linear = impulse / mass;
        self.add_linear_velocity(&assembly, linear);
        for part in assembly.parts() {
            self.simulation.woken.insert(*part);
        }
        if let Some(position) = position {
            let lever = position - assembly.center_of_mass();
            if let Some(inverse) = assembly.inertia().inverse() {
                let angular = inverse * lever.cross(impulse);
                self.add_angular_velocity(&assembly, angular);
            }
        }
        true
    }

    fn add_linear_velocity(&mut self, assembly: &Assembly, delta: Vector3) {
        for part in assembly.parts() {
            if let Some(part) = self.parts[part.slot()].as_mut() {
                part.linear_velocity = part.linear_velocity + delta;
            }
        }
    }

    fn add_angular_velocity(&mut self, assembly: &Assembly, delta: Vector3) {
        for part in assembly.parts() {
            if let Some(part) = self.parts[part.slot()].as_mut() {
                part.angular_velocity = part.angular_velocity + delta;
            }
        }
    }

    /// The velocity of the assembly at a world position:
    /// `v + ω × (position - centre of mass)`.
    pub fn velocity_at_position(&mut self, id: PartId, position: Vector3) -> Option<Vector3> {
        self.refresh_assemblies();
        let assembly = self.assemblies.of(id)?;
        let part = self.part(id)?;
        let linear = part.linear_velocity;
        let angular = part.angular_velocity;
        Some(linear + angular.cross(position - assembly.center_of_mass()))
    }

    /// Adds a rigid joint. Returns `None` when either part is missing.
    ///
    /// A recorded-frame joint derives its relative frame from the current
    /// poses unless `desc.recorded_offset` is supplied.
    pub fn add_joint(&mut self, desc: &JointDesc) -> Option<JointId> {
        let first = self.part(desc.part0)?.cframe;
        let second = self.part(desc.part1)?.cframe;
        let recorded_offset = if desc.kind.records_relative_frame() {
            desc.recorded_offset
                .unwrap_or_else(|| first.inverse() * second)
        } else {
            CFrame::IDENTITY
        };
        let id = JointId::from_raw(self.joints.len() as u32);
        self.joints.push(Some(Joint {
            id,
            kind: desc.kind,
            part0: desc.part0,
            part1: desc.part1,
            enabled: desc.enabled,
            c0: desc.c0,
            c1: desc.c1,
            transform: desc.transform,
            recorded_offset,
            active: false,
        }));
        self.mark_derived();
        self.simulation.woken.insert(desc.part0);
        self.simulation.woken.insert(desc.part1);
        Some(id)
    }

    /// The joint with the given id.
    pub fn joint(&self, id: JointId) -> Option<&Joint> {
        self.joints.get(id.raw() as usize).and_then(Option::as_ref)
    }

    /// Every live joint, in id order.
    pub fn joints(&self) -> impl Iterator<Item = &Joint> {
        self.joints.iter().filter_map(Option::as_ref)
    }

    /// Whether the joint is active after the latest assembly rebuild.
    pub fn joint_active(&mut self, id: JointId) -> Option<bool> {
        self.refresh_assemblies();
        self.joint(id).map(Joint::active)
    }

    /// Enables or disables a joint.
    pub fn set_joint_enabled(&mut self, id: JointId, enabled: bool) -> bool {
        match self
            .joints
            .get_mut(id.raw() as usize)
            .and_then(Option::as_mut)
        {
            Some(joint) => {
                joint.enabled = enabled;
                let first = joint.part0;
                let second = joint.part1;
                self.mark_derived();
                self.simulation.woken.insert(first);
                self.simulation.woken.insert(second);
                true
            }
            None => false,
        }
    }

    /// Sets a `Motor6D`'s animated transform.
    pub fn set_joint_transform(&mut self, id: JointId, transform: CFrame) -> bool {
        match self
            .joints
            .get_mut(id.raw() as usize)
            .and_then(Option::as_mut)
        {
            Some(joint) => {
                joint.transform = transform;
                let first = joint.part0;
                let second = joint.part1;
                self.mark_derived();
                self.simulation.woken.insert(first);
                self.simulation.woken.insert(second);
                true
            }
            None => false,
        }
    }

    /// Removes a joint.
    pub fn remove_joint(&mut self, id: JointId) -> bool {
        let Some(slot) = self.joints.get_mut(id.raw() as usize) else {
            return false;
        };
        let Some(joint) = slot.take() else {
            return false;
        };
        self.simulation.woken.insert(joint.part0);
        self.simulation.woken.insert(joint.part1);
        self.mark_derived();
        true
    }

    /// Adds a no-collision exception for an unordered pair of parts.
    pub fn add_no_collision(&mut self, part0: PartId, part1: PartId) -> Option<NoCollisionId> {
        self.part(part0)?;
        self.part(part1)?;
        let id = NoCollisionId::from_raw(self.no_collision.len() as u32);
        self.no_collision
            .push(Some(NoCollisionConstraint::new(id, part0, part1)));
        self.simulation.woken.insert(part0);
        self.simulation.woken.insert(part1);
        self.mark_derived();
        Some(id)
    }

    /// The no-collision constraint with the given id.
    pub fn no_collision(&self, id: NoCollisionId) -> Option<&NoCollisionConstraint> {
        self.no_collision
            .get(id.raw() as usize)
            .and_then(Option::as_ref)
    }

    /// Every live no-collision constraint.
    pub fn no_collision_constraints(&self) -> impl Iterator<Item = &NoCollisionConstraint> {
        self.no_collision.iter().filter_map(Option::as_ref)
    }

    /// Enables or disables a no-collision constraint.
    pub fn set_no_collision_enabled(&mut self, id: NoCollisionId, enabled: bool) -> bool {
        match self
            .no_collision
            .get_mut(id.raw() as usize)
            .and_then(Option::as_mut)
        {
            Some(constraint) => {
                constraint.enabled = enabled;
                let first = constraint.part0;
                let second = constraint.part1;
                self.simulation.woken.insert(first);
                self.simulation.woken.insert(second);
                self.mark_derived();
                true
            }
            None => false,
        }
    }

    /// Removes a no-collision constraint.
    pub fn remove_no_collision(&mut self, id: NoCollisionId) -> bool {
        let Some(slot) = self.no_collision.get_mut(id.raw() as usize) else {
            return false;
        };
        let Some(constraint) = slot.take() else {
            return false;
        };
        self.simulation.woken.insert(constraint.part0);
        self.simulation.woken.insert(constraint.part1);
        self.mark_derived();
        true
    }

    /// The collision-group registry.
    pub fn collision_groups(&self) -> &CollisionGroups {
        &self.groups
    }

    /// The collision-group registry, for the mutating registry operations.
    pub fn collision_groups_mut(&mut self) -> &mut CollisionGroups {
        &mut self.groups
    }

    /// Registers a collision group.
    pub fn register_collision_group(&mut self, name: &str) -> Result<(), CollisionGroupError> {
        let result = self.groups.register(name);
        if result.is_ok() {
            self.wake_all();
        }
        result
    }

    /// Unregisters a collision group.
    pub fn unregister_collision_group(&mut self, name: &str) -> Result<(), CollisionGroupError> {
        let result = self.groups.unregister(name);
        if result.is_ok() {
            self.wake_all();
        }
        result
    }

    /// Renames a collision group.
    pub fn rename_collision_group(
        &mut self,
        from: &str,
        to: &str,
    ) -> Result<(), CollisionGroupError> {
        let result = self.groups.rename(from, to);
        if result.is_ok() {
            self.wake_all();
        }
        result
    }

    /// Sets whether two collision groups may collide.
    pub fn collision_groups_set_collidable(
        &mut self,
        first: &str,
        second: &str,
        collidable: bool,
    ) -> Result<(), CollisionGroupError> {
        let result = self.groups.set_collidable(first, second, collidable);
        if result.is_ok() {
            self.wake_all();
        }
        result
    }

    /// Whether two collision groups are stored as collidable.
    pub fn collision_groups_are_collidable(&self, first: &str, second: &str) -> bool {
        self.groups.are_collidable(first, second)
    }

    /// Whether a collision-group name is registered.
    pub fn is_collision_group_registered(&self, name: &str) -> bool {
        self.groups.is_registered(name)
    }

    /// The collision predicate of section 3.7.1, without the geometry step.
    ///
    /// Returns whether the two parts may produce a collision response. Both
    /// must exist, be distinct, have `CanCollide`, belong to different
    /// assemblies, have collidable groups and not be filtered by an enabled
    /// no-collision constraint.
    pub fn can_collide_with(&mut self, first: PartId, second: PartId) -> bool {
        if first == second {
            return false;
        }
        self.refresh_assemblies();
        let (Some(first_part), Some(second_part)) = (self.part(first), self.part(second)) else {
            return false;
        };
        if !first_part.can_collide || !second_part.can_collide {
            return false;
        }
        let first_group = first_part.collision_group.clone();
        let second_group = second_part.collision_group.clone();
        if !self.groups.parts_collidable(&first_group, &second_group) {
            return false;
        }
        if self
            .assemblies
            .of(first)
            .zip(self.assemblies.of(second))
            .is_some_and(|(first_assembly, second_assembly)| {
                first_assembly.root() == second_assembly.root()
            })
        {
            return false;
        }
        if self
            .no_collision
            .iter()
            .flatten()
            .any(|constraint| constraint.enabled && constraint.matches(first, second))
        {
            return false;
        }
        true
    }

    /// Installs the static terrain collider, replacing any previous mesh.
    pub fn set_terrain_collider(&mut self, collider: crate::terrain::TerrainCollider) {
        self.terrain = Some(collider);
    }

    /// Removes the terrain collider.
    pub fn clear_terrain_collider(&mut self) {
        self.terrain = None;
    }

    /// The installed terrain collider, if any.
    pub fn terrain_collider(&self) -> Option<&crate::terrain::TerrainCollider> {
        self.terrain.as_ref()
    }

    /// Mutable access to the installed terrain collider.
    pub fn terrain_collider_mut(&mut self) -> Option<&mut crate::terrain::TerrainCollider> {
        self.terrain.as_mut()
    }

    /// Sets the constant force a part's assembly receives each worldstep.
    ///
    /// The integration layer calls this once per frame with the terrain
    /// buoyancy force and the centre of buoyancy. A zero force clears it; a
    /// part not in the world returns `false`.
    pub fn set_buoyancy_force(&mut self, id: PartId, force: Vector3, center: Vector3) -> bool {
        let Some(part) = self.parts.get_mut(id.slot()).and_then(Option::as_mut) else {
            return false;
        };
        part.buoyancy_force = force;
        part.buoyancy_center = center;
        self.mark_derived();
        true
    }

    /// Sets the water-drag fraction of a part, in `0..=1`.
    ///
    /// The solver damps the assembly's velocity by
    /// `1 - exp(-WATER_DRAG_RATE * fraction * dt)` each worldstep. The exact
    /// coefficient is a rustblox choice; the spec only requires drag
    /// proportional to the submerged fraction.
    pub fn set_water_damping(&mut self, id: PartId, fraction: f32) -> bool {
        let Some(part) = self.parts.get_mut(id.slot()).and_then(Option::as_mut) else {
            return false;
        };
        part.water_damping = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.mark_derived();
        true
    }

    /// Clears every stored buoyancy force.
    pub fn clear_buoyancy_forces(&mut self) {
        for part in self.parts.iter_mut().flatten() {
            part.buoyancy_force = Vector3::ZERO;
            part.buoyancy_center = Vector3::ZERO;
            part.water_damping = 0.0;
        }
        self.mark_derived();
    }

    /// Rebuilds the assembly graph if a property, part or joint changed.
    pub fn refresh_assemblies(&mut self) {
        if !self.assemblies_dirty {
            return;
        }
        self.assemblies_dirty = false;
        let previous = std::mem::take(&mut self.assemblies);
        let (assemblies, positions_changed) = build(&mut self.parts, &mut self.joints, &previous);
        self.assemblies = assemblies;
        self.blend_assembly_velocities();
        for assembly in self.assemblies.assemblies() {
            if !assembly.anchored() {
                continue;
            }
            for member in assembly.parts() {
                if let Some(part) = self.parts[member.slot()].as_mut() {
                    part.linear_velocity = Vector3::ZERO;
                    part.angular_velocity = Vector3::ZERO;
                }
            }
        }
        if positions_changed {
            self.invalidate_bvh();
        }
    }

    /// Every assembly, ordered by the lowest part id it contains.
    pub fn assemblies(&mut self) -> &[Assembly] {
        self.refresh_assemblies();
        self.assemblies.assemblies()
    }

    /// The assembly that contains `part`.
    pub fn assembly_of(&mut self, part: PartId) -> Option<&Assembly> {
        self.refresh_assemblies();
        self.assemblies.of(part)
    }

    /// The assembly mass that applies to `part`.
    pub fn assembly_mass(&mut self, part: PartId) -> Option<f32> {
        self.assembly_of(part).map(Assembly::mass)
    }

    /// The assembly centre of mass that applies to `part`.
    pub fn assembly_center_of_mass(&mut self, part: PartId) -> Option<Vector3> {
        self.assembly_of(part).map(Assembly::center_of_mass)
    }

    /// The assembly root that applies to `part`.
    pub fn assembly_root(&mut self, part: PartId) -> Option<PartId> {
        self.assembly_of(part).map(Assembly::root)
    }

    /// The inertia tensor of the part's assembly about its centre of mass.
    pub fn assembly_inertia(&mut self, part: PartId) -> Option<Mat3> {
        self.assembly_of(part).map(Assembly::inertia)
    }

    pub(crate) fn mark_spatial(&mut self) {
        self.assemblies_dirty = true;
        self.invalidate_bvh();
    }

    pub(crate) fn mark_derived(&mut self) {
        self.assemblies_dirty = true;
    }

    fn invalidate(&mut self) {
        self.assemblies_dirty = true;
        self.invalidate_bvh();
    }

    fn invalidate_bvh(&mut self) {
        self.bvh.replace(None);
    }

    /// Runs `visit` on every part whose broadphase box may intersect `query`.
    pub(crate) fn for_each_in_aabb(&self, query: crate::aabb::Aabb, visit: impl FnMut(PartId)) {
        self.ensure_bvh();
        let bvh = self.bvh.borrow();
        if let Some(bvh) = bvh.as_ref() {
            bvh.for_each_in_aabb(query, visit);
        }
    }

    /// Runs `visit` on every part whose broadphase box the ray may cross.
    pub(crate) fn for_each_in_ray(
        &self,
        origin: Vector3,
        direction: Vector3,
        max_distance: f32,
        visit: impl FnMut(PartId),
    ) {
        self.ensure_bvh();
        let bvh = self.bvh.borrow();
        if let Some(bvh) = bvh.as_ref() {
            bvh.for_each_in_ray(origin, direction, max_distance, visit);
        }
    }

    fn ensure_bvh(&self) {
        if self.bvh.borrow().is_some() {
            return;
        }
        let items: Vec<(PartId, crate::aabb::Aabb)> = self
            .parts
            .iter()
            .flatten()
            .map(|part| (part.id, part.world_aabb()))
            .collect();
        self.bvh.replace(Some(Bvh::build(items)));
    }
}
