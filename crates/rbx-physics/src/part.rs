//! Part records, sizes and derived physical values.
//!
//! This crate is independent of the instance tree: a [`Part`] is a plain
//! record keyed by a [`PartId`]. The later `rbx-dom` integration maps
//! `BasePart` instances to these ids.

use std::sync::Arc;

use rbx_math::{CFrame, Vector3};

use crate::aabb::Aabb;
use crate::mat3::Mat3;
use crate::material::{Material, PhysicalProperties, resolve_physical_properties};
use crate::mesh::PartCollision;
use crate::shape::{PartShape, clamp_size, physical_size};
use crate::solid::CollisionShape;

/// A stable part identifier.
///
/// Ids are allocated by a [`crate::World`] in creation order, so comparing
/// them gives the engine's `Ref` order. They are never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PartId(u32);

impl PartId {
    /// Wraps a raw id. Intended for integration code that mirrors its own
    /// instance ids; the world allocates ids itself.
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw numeric id.
    pub const fn raw(self) -> u32 {
        self.0
    }

    pub(crate) fn slot(self) -> usize {
        self.0 as usize
    }
}

/// The class-like role of a part that affects root selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PartKind {
    /// An ordinary `Part`, `WedgePart` or `CornerWedgePart`.
    #[default]
    Part,
    /// A `Seat`.
    Seat,
    /// A `VehicleSeat`.
    VehicleSeat,
}

impl PartKind {
    /// The root-score multiplier from section 3.5.3.
    pub fn root_score_factor(self) -> f32 {
        match self {
            PartKind::Seat | PartKind::VehicleSeat => 2.0,
            PartKind::Part => 1.0,
        }
    }
}

/// A description of a part to add to a world.
///
/// `Default` matches the documented `Part` defaults. `Size` is clamped when
/// the part is created, exactly as a property assignment would be.
#[derive(Debug, Clone)]
pub struct PartDesc {
    /// Primitive shape.
    pub shape: PartShape,
    /// Position and orientation.
    pub cframe: CFrame,
    /// Assigned size; clamped to `[0.001, 2048]` per component on creation.
    pub size: Vector3,
    /// Material, which supplies the default physical properties.
    pub material: Material,
    /// Class-like role used by root selection.
    pub kind: PartKind,
    /// Instance name used by root selection (`HumanoidRootPart`, `Torso`).
    pub name: String,
    /// Immovable when true.
    pub anchored: bool,
    /// Whether the part can generate contacts.
    pub can_collide: bool,
    /// Whether queries may return the part.
    pub can_query: bool,
    /// Whether the part can generate touch events.
    pub can_touch: bool,
    /// Excluded from its assembly's mass when it is not the root.
    pub massless: bool,
    /// Root priority in `[-127, 127]`.
    pub root_priority: i8,
    /// Per-part physical properties overriding the material row.
    pub custom_physical_properties: Option<PhysicalProperties>,
    /// Mesh collision body for a `MeshPart` or `PartOperation` (3.4.3).
    ///
    /// When present it replaces `shape` and supplies the volume, centre of
    /// mass, inertia and exact query geometry. Its coordinates are
    /// part-local and already scaled to the physical size.
    pub collision: Option<Arc<PartCollision>>,
    /// Collision-group name.
    pub collision_group: String,
    /// Linear velocity of the assembly's centre of mass.
    pub assembly_linear_velocity: Vector3,
    /// Angular velocity of the assembly.
    pub assembly_angular_velocity: Vector3,
}

impl Default for PartDesc {
    fn default() -> Self {
        Self {
            shape: PartShape::Block,
            cframe: CFrame::IDENTITY,
            size: Vector3::new(4.0, 1.0, 2.0),
            material: Material::Plastic,
            kind: PartKind::Part,
            name: String::new(),
            anchored: false,
            can_collide: true,
            can_query: true,
            can_touch: true,
            massless: false,
            root_priority: 0,
            custom_physical_properties: None,
            collision: None,
            collision_group: crate::collision::DEFAULT_GROUP.to_string(),
            assembly_linear_velocity: Vector3::ZERO,
            assembly_angular_velocity: Vector3::ZERO,
        }
    }
}

/// A part in a world.
#[derive(Debug, Clone)]
pub struct Part {
    pub(crate) id: PartId,
    pub(crate) shape: PartShape,
    pub(crate) cframe: CFrame,
    pub(crate) size: Vector3,
    pub(crate) material: Material,
    pub(crate) kind: PartKind,
    pub(crate) name: String,
    pub(crate) anchored: bool,
    pub(crate) can_collide: bool,
    pub(crate) can_query: bool,
    pub(crate) can_touch: bool,
    pub(crate) massless: bool,
    pub(crate) root_priority: i8,
    pub(crate) custom_physical_properties: Option<PhysicalProperties>,
    pub(crate) collision: Option<Arc<PartCollision>>,
    pub(crate) collision_group: String,
    pub(crate) linear_velocity: Vector3,
    pub(crate) angular_velocity: Vector3,
    /// The constant force the integration layer recomputes each frame.
    pub(crate) buoyancy_force: Vector3,
    /// The world-space point the constant force acts at.
    pub(crate) buoyancy_center: Vector3,
    /// The submerged fraction that scales water drag.
    pub(crate) water_damping: f32,
}

impl Part {
    pub(crate) fn from_desc(id: PartId, desc: &PartDesc) -> Self {
        let anchored = desc.anchored;
        Self {
            id,
            shape: desc.shape,
            cframe: desc.cframe,
            size: clamp_size(desc.size),
            material: desc.material,
            kind: desc.kind,
            name: desc.name.clone(),
            anchored,
            can_collide: desc.can_collide,
            can_query: desc.can_query,
            can_touch: desc.can_touch,
            massless: desc.massless,
            root_priority: desc.root_priority.clamp(-127, 127),
            custom_physical_properties: desc.custom_physical_properties.map(|p| p.clamped()),
            collision: desc.collision.clone(),
            collision_group: desc.collision_group.clone(),
            linear_velocity: if anchored {
                Vector3::ZERO
            } else {
                desc.assembly_linear_velocity
            },
            angular_velocity: if anchored {
                Vector3::ZERO
            } else {
                desc.assembly_angular_velocity
            },
            buoyancy_force: Vector3::ZERO,
            buoyancy_center: Vector3::ZERO,
            water_damping: 0.0,
        }
    }

    /// The part's id.
    pub fn id(&self) -> PartId {
        self.id
    }

    /// The primitive shape.
    pub fn shape(&self) -> PartShape {
        self.shape
    }

    /// The part's frame.
    pub fn cframe(&self) -> CFrame {
        self.cframe
    }

    /// The assigned size after the `[0.001, 2048]` clamp.
    pub fn size(&self) -> Vector3 {
        self.size
    }

    /// The physical size: [`Part::size`] with each component at least `0.05`.
    pub fn physical_size(&self) -> Vector3 {
        physical_size(self.size)
    }

    /// `ExtentsSize`: the physical size for the primitive shapes of this
    /// crate.
    pub fn extents_size(&self) -> Vector3 {
        self.physical_size()
    }

    /// `ExtentsCFrame`: the physical centre frame; it equals `CFrame` for the
    /// primitive shapes.
    pub fn extents_cframe(&self) -> CFrame {
        self.cframe
    }

    /// The material.
    pub fn material(&self) -> Material {
        self.material
    }

    /// The class-like role.
    pub fn kind(&self) -> PartKind {
        self.kind
    }

    /// The instance name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the part is anchored.
    pub fn anchored(&self) -> bool {
        self.anchored
    }

    /// Whether the part can generate contacts.
    pub fn can_collide(&self) -> bool {
        self.can_collide
    }

    /// Whether queries may return the part.
    pub fn can_query(&self) -> bool {
        self.can_query
    }

    /// Whether the part can generate touch events.
    pub fn can_touch(&self) -> bool {
        self.can_touch
    }

    /// Whether the part is excluded from its assembly's mass when it is not
    /// the root.
    pub fn massless(&self) -> bool {
        self.massless
    }

    /// The root priority in `[-127, 127]`.
    pub fn root_priority(&self) -> i8 {
        self.root_priority
    }

    /// The per-part physical-properties override, clamped.
    pub fn custom_physical_properties(&self) -> Option<PhysicalProperties> {
        self.custom_physical_properties
    }

    /// The collision-group name.
    pub fn collision_group(&self) -> &str {
        &self.collision_group
    }

    /// The assembly's linear velocity as stored on this part.
    pub fn assembly_linear_velocity(&self) -> Vector3 {
        self.linear_velocity
    }

    /// The assembly's angular velocity as stored on this part.
    pub fn assembly_angular_velocity(&self) -> Vector3 {
        self.angular_velocity
    }

    /// The resolved physical properties (custom override or material row).
    pub fn resolved_physical_properties(&self) -> PhysicalProperties {
        resolve_physical_properties(self.custom_physical_properties, self.material)
    }

    /// The mesh collision body, when the part has one.
    pub fn collision(&self) -> Option<&Arc<PartCollision>> {
        self.collision.as_ref()
    }

    /// The solid volume in studs³.
    ///
    /// A part with a collision body uses the body's volume (3.4.3.1);
    /// otherwise the primitive volume of the physical size.
    pub fn volume(&self) -> f32 {
        match &self.collision {
            Some(collision) => collision.volume(),
            None => self.shape.volume(self.physical_size()),
        }
    }

    /// The part's own mass in RMU: resolved density times volume.
    pub fn mass(&self) -> f32 {
        self.resolved_physical_properties().density * self.volume()
    }

    /// The local centre of mass.
    pub fn center_of_mass(&self) -> Vector3 {
        match &self.collision {
            Some(collision) => collision.center_of_mass(),
            None => self.shape.center_of_mass(self.physical_size()),
        }
    }

    /// The world centre of mass.
    pub fn world_center_of_mass(&self) -> Vector3 {
        self.cframe * self.center_of_mass()
    }

    /// The inertia tensor about the local centre of mass, in the part frame.
    pub fn inertia(&self) -> Mat3 {
        match &self.collision {
            Some(collision) => collision.inertia(self.mass()),
            None => self.shape.inertia(self.physical_size(), self.mass()),
        }
    }

    /// The collision body in the world.
    pub fn collision_shape(&self) -> CollisionShape {
        match &self.collision {
            Some(collision) => CollisionShape::from_collision(
                self.cframe,
                self.physical_size(),
                Arc::clone(collision),
            ),
            None => CollisionShape::new(self.cframe, self.physical_size(), self.shape),
        }
    }

    /// The world box of the full physical size, which bounds the exact shape.
    pub fn world_aabb(&self) -> Aabb {
        self.collision_shape().world_aabb()
    }

    /// The root score from section 3.5.3: largest bounding-box face area times
    /// the class/name factor.
    pub(crate) fn root_score(&self) -> f32 {
        let size = self.physical_size();
        let largest_face = (size.x * size.y).max(size.y * size.z).max(size.x * size.z);
        let name_factor = if self.name == "HumanoidRootPart" {
            1.5
        } else if self.name == "Torso" {
            1.25
        } else {
            1.0
        };
        largest_face * self.kind.root_score_factor() * name_factor
    }
}
