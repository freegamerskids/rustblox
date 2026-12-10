//! Physics-backed implementation of the script host's world queries.
//!
//! [`PhysicsWorldProvider`] mirrors every `BasePart` under `Workspace` into an
//! [`rbx_physics::World`], mirrors the rigid joints that connect them, and
//! answers [`WorldQueries`] from that world.
//!
//! The mirror is reconciled lazily: every query and derived-property read
//! walks the instance tree first. That sees every change made through the
//! tree, whether from Luau or from host tooling, without requiring a second
//! emission observer (the script host already owns the tree's observer). The
//! walk only applies fields that differ from the previous DOM-derived
//! snapshot, so an assembly pose computed by the physics layer is not
//! overwritten on the next read.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_physics::{
    JointDesc, JointId, JointKind, Material, OverlapParams as PhysicsOverlapParams, PartId,
    PartKind, PartShape, PhysicalProperties as PhysicsProperties, QueryError,
    QueryFilter as PhysicsQueryFilter, RaycastParams as PhysicsRaycastParams, World,
};
use rbx_script::{
    OverlapQuery, QueryFilter, RaycastQuery, ScriptMetadata, WorldQueries, WorldQueryError,
    WorldRaycastResult,
};
use rbx_variant::{Ref, Variant};

/// The physics world mirror the host's `Workspace` methods consult.
pub struct PhysicsWorldProvider {
    dom: Rc<Dom>,
    metadata: Rc<dyn ScriptMetadata>,
    world: World,
    parts: HashMap<Ref, MirroredPart>,
    by_id: HashMap<PartId, Ref>,
    joints: HashMap<Ref, MirroredJoint>,
}

impl fmt::Debug for PhysicsWorldProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PhysicsWorldProvider")
            .field("parts", &self.parts.len())
            .field("joints", &self.joints.len())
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

/// The DOM-derived physical state of one part.
///
/// Comparing the previous snapshot with the new one applies only real
/// changes, which keeps physics-owned assembly poses stable.
#[derive(Debug, Clone, PartialEq)]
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
    collision_group: String,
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
            collision_group: self.collision_group.clone(),
            assembly_linear_velocity: Vector3::ZERO,
            assembly_angular_velocity: Vector3::ZERO,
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

impl PhysicsWorldProvider {
    /// Creates a provider over the same tree the script host uses.
    pub fn new(dom: Rc<Dom>, metadata: Rc<dyn ScriptMetadata>) -> Self {
        Self {
            dom,
            metadata,
            world: World::new(),
            parts: HashMap::new(),
            by_id: HashMap::new(),
            joints: HashMap::new(),
        }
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
    fn sync(&mut self) {
        let mut part_instances = Vec::new();
        let mut joint_instances = Vec::new();
        let workspace = self.dom.root().find_service("Workspace").ok().flatten();
        if let Some(workspace) = workspace {
            self.collect(&workspace, &mut part_instances, &mut joint_instances);
        }

        let states: Vec<(Ref, Instance, PartState)> = part_instances
            .into_iter()
            .map(|instance| {
                let state = self.part_state(&instance);
                (instance.referent(), instance, state)
            })
            .collect();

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

        self.sync_joints(&joint_instances);
    }

    /// Applies the non-frame property changes from `old` to `new`.
    fn apply_changes(&mut self, id: PartId, old: &PartState, new: &PartState) {
        if old.shape != new.shape {
            self.world.set_shape(id, new.shape);
        }
        if old.size != new.size {
            self.world.set_size(id, new.size);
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
    }

    /// Walks `instance`'s children, collecting mirrored parts and joints.
    fn collect(&self, instance: &Instance, parts: &mut Vec<Instance>, joints: &mut Vec<Instance>) {
        for child in instance.children() {
            let class = child.class_name();
            if self.is_a(&class, "WorldModel") {
                continue;
            }
            if class != "Terrain" && self.is_a(&class, "BasePart") {
                parts.push(child.clone());
            }
            if joint_kind(&self.metadata, &class).is_some() {
                joints.push(child.clone());
            }
            self.collect(&child, parts, joints);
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

    /// Reads one rigid joint's endpoints and frames.
    fn joint_candidate(&self, instance: &Instance) -> Option<JointCandidate> {
        let class = instance.class_name();
        let kind = joint_kind(&self.metadata, &class)?;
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
        let enabled = self.bool_property(instance, "Enabled", true);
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
        self.is_a(&parent.class_name(), "BasePart")
            .then(|| parent.referent())
    }

    fn referent_property(&self, instance: &Instance, property: &str) -> Option<Ref> {
        match self.variant(instance, property) {
            Some(Variant::Ref(referent)) => referent,
            _ => None,
        }
    }

    /// Reads one part's physical state from the tree.
    fn part_state(&self, instance: &Instance) -> PartState {
        let class = instance.class_name();
        PartState {
            shape: self.part_shape(instance, &class),
            cframe: self.cframe_property(instance, "CFrame"),
            size: self.vector_property(instance, "Size", Vector3::new(4.0, 1.0, 2.0)),
            material: self.material_property(instance),
            kind: self.part_kind(&class),
            name: instance.name(),
            anchored: self.bool_property(instance, "Anchored", false),
            can_collide: self.bool_property(instance, "CanCollide", true),
            can_query: self.bool_property(instance, "CanQuery", true),
            can_touch: self.bool_property(instance, "CanTouch", true),
            massless: self.bool_property(instance, "Massless", false),
            root_priority: self.integer_property(instance, "RootPriority", 0),
            custom_physical_properties: self.custom_properties(instance),
            collision_group: self
                .string_property(instance, "CollisionGroup")
                .unwrap_or_else(|| "Default".to_owned()),
        }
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
            return Material::Plastic;
        };
        let name = self.metadata.enum_items("Material").and_then(|items| {
            items
                .into_iter()
                .find(|(_, item_value)| *item_value == value)
                .map(|(name, _)| name)
        });
        name.and_then(|name| Material::from_name(&name))
            .unwrap_or(Material::Plastic)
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
                .default_property(&instance.class_name(), property)
        })
    }

    fn cframe_property(&self, instance: &Instance, property: &str) -> CFrame {
        match self.variant(instance, property) {
            Some(Variant::CFrame(cframe)) => cframe,
            Some(Variant::OptionalCFrame(Some(cframe))) => cframe,
            _ => CFrame::IDENTITY,
        }
    }

    fn vector_property(&self, instance: &Instance, property: &str, default: Vector3) -> Vector3 {
        match self.variant(instance, property) {
            Some(Variant::Vector3(vector)) => vector,
            _ => default,
        }
    }

    fn bool_property(&self, instance: &Instance, property: &str, default: bool) -> bool {
        match self.variant(instance, property) {
            Some(Variant::Bool(value)) => value,
            _ => default,
        }
    }

    fn integer_property(&self, instance: &Instance, property: &str, default: i32) -> i32 {
        match self.variant(instance, property) {
            Some(Variant::Int32(value)) => value,
            Some(Variant::Int64(value)) => value as i32,
            Some(Variant::Float64(value)) => value as i32,
            Some(Variant::Enum(value)) => value.0 as i32,
            _ => default,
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

    /// The mirrored part id for an instance, when the instance is a part.
    fn part_id(&self, referent: Ref) -> Option<PartId> {
        self.parts.get(&referent).map(|mirrored| mirrored.id)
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
        let instance = *self.by_id.get(&hit.instance)?;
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

fn backend_error(error: QueryError) -> WorldQueryError {
    match error {
        QueryError::PartNotInWorld => WorldQueryError::InvalidArgument(
            "the query part is not in this physics world".to_owned(),
        ),
        other => WorldQueryError::Backend(other.to_string()),
    }
}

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
}
