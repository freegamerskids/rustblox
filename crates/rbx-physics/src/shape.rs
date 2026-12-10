//! Primitive part shapes: volume, mass, centre of mass, inertia and local
//! geometry.
//!
//! Every shape is a solid body. The extent vectors in this module are the
//! part's **physical size** from [`physical_size`]; callers must apply the
//! clamp before asking for a volume or an inertia tensor.
//!
//! The local frame is the part frame. The cylinder and capsule axis is local
//! `X`; the wedge's tall face is at `+Z` and the corner-wedge apex is at
//! `(+X/2, +Y/2, +Z/2)`, per section 3.4 of `docs/spec/physics.md`.

use std::f32::consts::PI;

use rbx_math::Vector3;

use crate::mat3::Mat3;

/// The smallest component a part's assigned `Size` may have.
pub const MIN_SIZE_COMPONENT: f32 = 0.001;
/// The largest component a part's assigned `Size` may have.
pub const MAX_SIZE_COMPONENT: f32 = 2048.0;
/// The smallest component a part's physical size may have.
pub const MIN_PHYSICAL_SIZE_COMPONENT: f32 = 0.05;

/// A direction component below this is treated as exactly zero when a support
/// feature is reduced to its centroid.
const DIRECTION_EPSILON: f32 = 1e-6;

/// Clamps one assigned size component to `[0.001, 2048]`.
pub fn clamp_size_component(value: f32) -> f32 {
    value.clamp(MIN_SIZE_COMPONENT, MAX_SIZE_COMPONENT)
}

/// Clamps every assigned size component to `[0.001, 2048]`.
pub fn clamp_size(size: Vector3) -> Vector3 {
    Vector3::new(
        clamp_size_component(size.x),
        clamp_size_component(size.y),
        clamp_size_component(size.z),
    )
}

/// The physical size used by simulation: [`clamp_size`] with every component
/// raised to at least `0.05`.
pub fn physical_size(size: Vector3) -> Vector3 {
    let clamped = clamp_size(size);
    Vector3::new(
        clamped.x.max(MIN_PHYSICAL_SIZE_COMPONENT),
        clamped.y.max(MIN_PHYSICAL_SIZE_COMPONENT),
        clamped.z.max(MIN_PHYSICAL_SIZE_COMPONENT),
    )
}

/// A ray hit on a shape in its local frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalRayHit {
    /// Distance from the ray origin along the unit direction.
    pub distance: f32,
    /// The hit point in the shape's local frame.
    pub point: Vector3,
    /// Outward unit normal of the hit surface.
    pub normal: Vector3,
}

/// The primitive shapes a part can have.
///
/// The variants match the five public `PartType` values plus the reserved
/// `Capsule` value from the API dump.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PartShape {
    /// A sphere whose diameter is the smallest physical-size component.
    Ball,
    /// An axis-aligned box.
    #[default]
    Block,
    /// A capped cylinder around the local `X` axis.
    Cylinder,
    /// A triangular prism with the tall face at `+Z`.
    Wedge,
    /// A four-sided pyramid with its apex at `(+X/2, +Y/2, +Z/2)`.
    CornerWedge,
    /// A capsule around the local `X` axis.
    Capsule,
}

impl PartShape {
    /// Every primitive shape.
    pub const ALL: [PartShape; 6] = [
        PartShape::Ball,
        PartShape::Block,
        PartShape::Cylinder,
        PartShape::Wedge,
        PartShape::CornerWedge,
        PartShape::Capsule,
    ];

    /// The `PartType` name of the shape.
    pub fn name(self) -> &'static str {
        match self {
            PartShape::Ball => "Ball",
            PartShape::Block => "Block",
            PartShape::Cylinder => "Cylinder",
            PartShape::Wedge => "Wedge",
            PartShape::CornerWedge => "CornerWedge",
            PartShape::Capsule => "Capsule",
        }
    }

    /// The solid volume of the shape at `physical_size`, in studs³.
    pub fn volume(self, physical_size: Vector3) -> f32 {
        let (x, y, z) = (physical_size.x, physical_size.y, physical_size.z);
        match self {
            PartShape::Block => x * y * z,
            PartShape::Ball => {
                let radius = x.min(y).min(z) * 0.5;
                4.0 / 3.0 * PI * radius * radius * radius
            }
            PartShape::Cylinder => {
                let radius = y.min(z) * 0.5;
                PI * radius * radius * x
            }
            PartShape::Wedge => x * y * z * 0.5,
            PartShape::CornerWedge => x * y * z / 3.0,
            PartShape::Capsule => {
                let nominal = y.min(z) * 0.5;
                let effective = nominal.min(x * 0.5);
                let cylinder = PI * effective * effective * (x - 2.0 * effective).max(0.0);
                cylinder + 4.0 / 3.0 * PI * effective * effective * effective
            }
        }
    }

    /// The centre of mass in the part's local frame.
    pub fn center_of_mass(self, physical_size: Vector3) -> Vector3 {
        match self {
            PartShape::Wedge => Vector3::new(0.0, -physical_size.y / 6.0, physical_size.z / 6.0),
            PartShape::CornerWedge => Vector3::new(
                physical_size.x / 8.0,
                -physical_size.y / 4.0,
                physical_size.z / 8.0,
            ),
            PartShape::Ball | PartShape::Block | PartShape::Cylinder | PartShape::Capsule => {
                Vector3::ZERO
            }
        }
    }

    /// The inertia tensor about the local centre of mass, in the part frame.
    ///
    /// `mass` is the part's mass from [`PartShape::volume`] and the resolved
    /// density. The block, ball, cylinder and capsule tensors are diagonal;
    /// the wedge and corner-wedge tensors are integrated from their solids
    /// and carry off-diagonal products for unequal extents.
    pub fn inertia(self, physical_size: Vector3, mass: f32) -> Mat3 {
        let (x, y, z) = (physical_size.x, physical_size.y, physical_size.z);
        match self {
            PartShape::Block => Mat3::from_diagonal(
                mass * (y * y + z * z) / 12.0,
                mass * (x * x + z * z) / 12.0,
                mass * (x * x + y * y) / 12.0,
            ),
            PartShape::Ball => {
                let radius = x.min(y).min(z) * 0.5;
                let moment = 0.4 * mass * radius * radius;
                Mat3::from_diagonal(moment, moment, moment)
            }
            PartShape::Cylinder => {
                let radius = y.min(z) * 0.5;
                let axial = 0.5 * mass * radius * radius;
                let transverse = mass * (3.0 * radius * radius + x * x) / 12.0;
                Mat3::from_diagonal(axial, transverse, transverse)
            }
            PartShape::Wedge => Mat3::from_rows(
                [mass * (y * y + z * z) / 18.0, 0.0, 0.0],
                [
                    0.0,
                    mass * (3.0 * x * x + 2.0 * z * z) / 36.0,
                    -mass * y * z / 36.0,
                ],
                [
                    0.0,
                    -mass * y * z / 36.0,
                    mass * (3.0 * x * x + 2.0 * y * y) / 36.0,
                ],
            ),
            PartShape::CornerWedge => Mat3::from_rows(
                [
                    mass * (12.0 * y * y + 19.0 * z * z) / 320.0,
                    -3.0 * mass * x * y / 160.0,
                    -3.0 * mass * x * z / 320.0,
                ],
                [
                    -3.0 * mass * x * y / 160.0,
                    19.0 * mass * (x * x + z * z) / 320.0,
                    -3.0 * mass * y * z / 160.0,
                ],
                [
                    -3.0 * mass * x * z / 320.0,
                    -3.0 * mass * y * z / 160.0,
                    mass * (19.0 * x * x + 12.0 * y * y) / 320.0,
                ],
            ),
            PartShape::Capsule => capsule_inertia(physical_size, mass),
        }
    }

    /// Half the physical bounding box of the shape.
    ///
    /// Bounds queries use the full assigned physical size as the part's
    /// oriented box, matching the engine's bounding-box quirk for balls and
    /// cylinders; this helper is that box's half extent.
    pub fn bounds_half_extents(self, physical_size: Vector3) -> Vector3 {
        physical_size * 0.5
    }

    /// The support point of the shape in `direction`, in the local frame.
    ///
    /// A zero direction returns the shape's centre. The result is always a
    /// point on the solid.
    pub fn support(self, physical_size: Vector3, direction: Vector3) -> Vector3 {
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            return Vector3::ZERO;
        }
        let unit = direction / length;
        let (x, y, z) = (physical_size.x, physical_size.y, physical_size.z);
        match self {
            PartShape::Block => Vector3::new(
                box_axis(unit.x, x * 0.5),
                box_axis(unit.y, y * 0.5),
                box_axis(unit.z, z * 0.5),
            ),
            PartShape::Ball => {
                let radius = x.min(y).min(z) * 0.5;
                unit * radius
            }
            PartShape::Cylinder => {
                let radius = y.min(z) * 0.5;
                let radial = Vector3::new(0.0, unit.y, unit.z);
                let radial_length = radial.magnitude();
                let radial_point = if radial_length > f32::EPSILON {
                    radial / radial_length * radius
                } else {
                    Vector3::ZERO
                };
                Vector3::new(
                    if unit.x.abs() > f32::EPSILON {
                        unit.x.signum() * x * 0.5
                    } else {
                        0.0
                    },
                    radial_point.y,
                    radial_point.z,
                )
            }
            PartShape::Wedge | PartShape::CornerWedge => {
                let (vertices, count) = self.vertices(physical_size);
                let mut best_dot = f32::NEG_INFINITY;
                for vertex in vertices.iter().take(count) {
                    best_dot = best_dot.max(vertex.dot(unit));
                }
                let mut sum = Vector3::ZERO;
                let mut matched = 0.0;
                for vertex in vertices.iter().take(count) {
                    if vertex.dot(unit) == best_dot {
                        sum = sum + *vertex;
                        matched += 1.0;
                    }
                }
                sum / matched
            }
            PartShape::Capsule => {
                let radius = y.min(z) * 0.5;
                let effective = radius.min(x * 0.5);
                let half_segment = x * 0.5 - effective;
                Vector3::new(
                    unit.x.signum() * half_segment + unit.x * effective,
                    unit.y * effective,
                    unit.z * effective,
                )
            }
        }
    }

    /// The centroid of the shape's support feature in `direction`.
    ///
    /// A support feature is the set of points that maximise `direction · p`.
    /// For a box face it is the face centre, for a cylinder side it is the
    /// midpoint of the contact line, and for a corner it is the corner
    /// itself. This is the contact point a shape cast reports.
    pub fn support_centroid(self, physical_size: Vector3, direction: Vector3) -> Vector3 {
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            return Vector3::ZERO;
        }
        let unit = direction / length;
        let (x, y, z) = (physical_size.x, physical_size.y, physical_size.z);
        match self {
            PartShape::Block => {
                let axis = |component: f32, half: f32| {
                    if component.abs() > DIRECTION_EPSILON {
                        component.signum() * half
                    } else {
                        0.0
                    }
                };
                Vector3::new(
                    axis(unit.x, x * 0.5),
                    axis(unit.y, y * 0.5),
                    axis(unit.z, z * 0.5),
                )
            }
            PartShape::Ball => {
                let radius = x.min(y).min(z) * 0.5;
                unit * radius
            }
            PartShape::Cylinder => {
                let radius = y.min(z) * 0.5;
                let radial = Vector3::new(0.0, unit.y, unit.z);
                let radial_length = radial.magnitude();
                let radial_point = if radial_length > DIRECTION_EPSILON {
                    radial / radial_length * radius
                } else {
                    Vector3::ZERO
                };
                let axis = if unit.x.abs() > DIRECTION_EPSILON {
                    unit.x.signum() * x * 0.5
                } else {
                    0.0
                };
                Vector3::new(axis, radial_point.y, radial_point.z)
            }
            PartShape::Capsule => {
                let radius = y.min(z) * 0.5;
                let effective = radius.min(x * 0.5);
                let half_segment = x * 0.5 - effective;
                let axis = if unit.x.abs() > DIRECTION_EPSILON {
                    unit.x.signum() * half_segment + unit.x * effective
                } else {
                    0.0
                };
                Vector3::new(axis, unit.y * effective, unit.z * effective)
            }
            PartShape::Wedge | PartShape::CornerWedge => {
                let (vertices, count) = self.vertices(physical_size);
                let mut best_dot = f32::NEG_INFINITY;
                for vertex in vertices.iter().take(count) {
                    best_dot = best_dot.max(vertex.dot(unit));
                }
                let tolerance = 1e-5 * (best_dot.abs() + 1.0);
                let mut sum = Vector3::ZERO;
                let mut matched = 0.0;
                for vertex in vertices.iter().take(count) {
                    if vertex.dot(unit) >= best_dot - tolerance {
                        sum = sum + *vertex;
                        matched += 1.0;
                    }
                }
                sum / matched
            }
        }
    }

    /// The intersection of a ray with the shape, in the shape's local frame.
    ///
    /// `direction` must have unit length. A ray that starts strictly inside
    /// the solid has no hit, matching the initial-overlap rule of a raycast.
    /// The result is the nearest entry point with a non-negative distance.
    pub fn ray_intersection(
        self,
        physical_size: Vector3,
        origin: Vector3,
        direction: Vector3,
    ) -> Option<LocalRayHit> {
        match self {
            PartShape::Block => ray_block(physical_size, origin, direction),
            PartShape::Ball => ray_ball(physical_size, origin, direction),
            PartShape::Cylinder => ray_cylinder(physical_size, origin, direction),
            PartShape::Wedge => ray_polytope(&wedge_planes(physical_size), origin, direction),
            PartShape::CornerWedge => {
                ray_polytope(&corner_wedge_planes(physical_size), origin, direction)
            }
            PartShape::Capsule => ray_capsule(physical_size, origin, direction),
        }
    }

    /// Whether `point` (local frame) lies strictly inside the solid.
    pub fn contains_point_strict(self, physical_size: Vector3, point: Vector3) -> bool {
        let (x, y, z) = (physical_size.x, physical_size.y, physical_size.z);
        match self {
            PartShape::Block => {
                point.x.abs() < x * 0.5 && point.y.abs() < y * 0.5 && point.z.abs() < z * 0.5
            }
            PartShape::Ball => {
                let radius = x.min(y).min(z) * 0.5;
                point.dot(point) < radius * radius
            }
            PartShape::Cylinder => {
                let radius = y.min(z) * 0.5;
                point.x.abs() < x * 0.5 && point.y * point.y + point.z * point.z < radius * radius
            }
            PartShape::Capsule => {
                let radius = y.min(z) * 0.5;
                let effective = radius.min(x * 0.5);
                let half_segment = x * 0.5 - effective;
                let closest = Vector3::new(point.x.clamp(-half_segment, half_segment), 0.0, 0.0);
                (point - closest).dot(point - closest) < effective * effective
            }
            PartShape::Wedge => {
                let planes = wedge_planes(physical_size);
                planes
                    .iter()
                    .all(|plane| plane.normal.dot(point) < plane.offset)
            }
            PartShape::CornerWedge => {
                let planes = corner_wedge_planes(physical_size);
                planes
                    .iter()
                    .all(|plane| plane.normal.dot(point) < plane.offset)
            }
        }
    }

    /// The point of the shape's surface closest to `point` (local frame).
    ///
    /// A point on the surface maps to itself; a point inside the solid maps
    /// to its nearest boundary point.
    pub fn closest_surface_point(self, physical_size: Vector3, point: Vector3) -> Vector3 {
        let (x, y, z) = (physical_size.x, physical_size.y, physical_size.z);
        match self {
            PartShape::Block => closest_block_surface(Vector3::new(x, y, z) * 0.5, point),
            PartShape::Ball => {
                let radius = x.min(y).min(z) * 0.5;
                let length = point.magnitude();
                if length <= f32::EPSILON {
                    Vector3::new(0.0, radius, 0.0)
                } else {
                    point / length * radius
                }
            }
            PartShape::Cylinder => {
                let radius = y.min(z) * 0.5;
                closest_cylinder_surface(x * 0.5, radius, point)
            }
            PartShape::Capsule => {
                let radius = y.min(z) * 0.5;
                let effective = radius.min(x * 0.5);
                let half_segment = x * 0.5 - effective;
                let closest = Vector3::new(point.x.clamp(-half_segment, half_segment), 0.0, 0.0);
                let offset = point - closest;
                let length = offset.magnitude();
                if length <= f32::EPSILON {
                    Vector3::new(point.x, effective, 0.0)
                } else {
                    closest + offset / length * effective
                }
            }
            PartShape::Wedge => {
                let faces = wedge_faces(physical_size);
                closest_polytope_surface(&faces, point)
            }
            PartShape::CornerWedge => {
                let faces = corner_wedge_faces(physical_size);
                closest_polytope_surface(&faces, point)
            }
        }
    }

    /// The outward unit normal of the surface at a surface `point` (local
    /// frame).
    ///
    /// A point away from the surface is projected onto it first. This is used
    /// for cast contact normals and does not validate that the point is on
    /// the boundary.
    pub fn surface_normal(self, physical_size: Vector3, point: Vector3) -> Vector3 {
        let (x, y, z) = (physical_size.x, physical_size.y, physical_size.z);
        match self {
            PartShape::Block => {
                let half = Vector3::new(x, y, z) * 0.5;
                let distance = Vector3::new(
                    half.x - point.x.abs(),
                    half.y - point.y.abs(),
                    half.z - point.z.abs(),
                );
                if distance.x <= distance.y && distance.x <= distance.z {
                    Vector3::new(point.x.signum(), 0.0, 0.0)
                } else if distance.y <= distance.z {
                    Vector3::new(0.0, point.y.signum(), 0.0)
                } else {
                    Vector3::new(0.0, 0.0, point.z.signum())
                }
            }
            PartShape::Ball => {
                let length = point.magnitude();
                if length <= f32::EPSILON {
                    Vector3::Y_AXIS
                } else {
                    point / length
                }
            }
            PartShape::Cylinder => {
                let radius = y.min(z) * 0.5;
                let half = x * 0.5;
                let radial = (point.y * point.y + point.z * point.z).sqrt();
                let cap_distance = (half - point.x.abs()).abs();
                let side_distance = (radius - radial).abs();
                if cap_distance < side_distance {
                    Vector3::new(point.x.signum(), 0.0, 0.0)
                } else if radial > f32::EPSILON {
                    Vector3::new(0.0, point.y / radial, point.z / radial)
                } else {
                    Vector3::Y_AXIS
                }
            }
            PartShape::Capsule => {
                let radius = y.min(z) * 0.5;
                let effective = radius.min(x * 0.5);
                let half_segment = x * 0.5 - effective;
                let closest = Vector3::new(point.x.clamp(-half_segment, half_segment), 0.0, 0.0);
                let offset = point - closest;
                let length = offset.magnitude();
                if length <= f32::EPSILON {
                    Vector3::Y_AXIS
                } else {
                    offset / length
                }
            }
            PartShape::Wedge => {
                let faces = wedge_faces(physical_size);
                polytope_surface_normal(&faces, point)
            }
            PartShape::CornerWedge => {
                let faces = corner_wedge_faces(physical_size);
                polytope_surface_normal(&faces, point)
            }
        }
    }

    /// The vertices of a polyhedral shape and how many are meaningful.
    fn vertices(self, physical_size: Vector3) -> ([Vector3; 8], usize) {
        let (x, y, z) = (
            physical_size.x * 0.5,
            physical_size.y * 0.5,
            physical_size.z * 0.5,
        );
        match self {
            PartShape::Wedge => (
                [
                    Vector3::new(-x, -y, -z),
                    Vector3::new(x, -y, -z),
                    Vector3::new(-x, -y, z),
                    Vector3::new(x, -y, z),
                    Vector3::new(-x, y, z),
                    Vector3::new(x, y, z),
                    Vector3::ZERO,
                    Vector3::ZERO,
                ],
                6,
            ),
            PartShape::CornerWedge => (
                [
                    Vector3::new(-x, -y, -z),
                    Vector3::new(x, -y, -z),
                    Vector3::new(-x, -y, z),
                    Vector3::new(x, -y, z),
                    Vector3::new(x, y, z),
                    Vector3::ZERO,
                    Vector3::ZERO,
                    Vector3::ZERO,
                ],
                5,
            ),
            _ => ([Vector3::ZERO; 8], 0),
        }
    }
}

/// One half-space `normal · p <= offset` of a convex solid.
#[derive(Debug, Clone, Copy)]
struct Plane {
    normal: Vector3,
    offset: f32,
}

impl Plane {
    fn new(normal: Vector3, offset: f32) -> Self {
        Self { normal, offset }
    }
}

/// One face of a convex polyhedron: its outward normal and an ordered vertex
/// loop wound counter-clockwise when seen from outside.
#[derive(Debug, Clone, Copy)]
struct Face {
    normal: Vector3,
    offset: f32,
    vertices: [Vector3; 4],
    count: usize,
}

impl Face {
    fn new(normal: Vector3, vertices: &[Vector3]) -> Self {
        let mut stored = [Vector3::ZERO; 4];
        stored[..vertices.len()].copy_from_slice(vertices);
        Self {
            normal,
            offset: normal.dot(vertices[0]),
            vertices: stored,
            count: vertices.len(),
        }
    }
}

fn wedge_planes(physical_size: Vector3) -> [Plane; 6] {
    let (x, y, z) = (
        physical_size.x * 0.5,
        physical_size.y * 0.5,
        physical_size.z * 0.5,
    );
    let slope_normal = Vector3::new(0.0, 1.0, -y / z).unit();
    [
        Plane::new(Vector3::X_AXIS, x),
        Plane::new(-Vector3::X_AXIS, x),
        Plane::new(Vector3::Z_AXIS, z),
        Plane::new(-Vector3::Z_AXIS, z),
        Plane::new(-Vector3::Y_AXIS, y),
        Plane::new(slope_normal, 0.0),
    ]
}

fn corner_wedge_planes(physical_size: Vector3) -> [Plane; 5] {
    let (x, y, z) = (
        physical_size.x * 0.5,
        physical_size.y * 0.5,
        physical_size.z * 0.5,
    );
    let slope_z = Vector3::new(0.0, 1.0, -y / z).unit();
    let slope_x = Vector3::new(-y / x, 1.0, 0.0).unit();
    [
        Plane::new(Vector3::X_AXIS, x),
        Plane::new(Vector3::Z_AXIS, z),
        Plane::new(-Vector3::Y_AXIS, y),
        Plane::new(slope_z, 0.0),
        Plane::new(slope_x, 0.0),
    ]
}

fn wedge_faces(physical_size: Vector3) -> [Face; 5] {
    let (x, y, z) = (
        physical_size.x * 0.5,
        physical_size.y * 0.5,
        physical_size.z * 0.5,
    );
    let v0 = Vector3::new(-x, -y, -z);
    let v1 = Vector3::new(x, -y, -z);
    let v2 = Vector3::new(-x, -y, z);
    let v3 = Vector3::new(x, -y, z);
    let v4 = Vector3::new(-x, y, z);
    let v5 = Vector3::new(x, y, z);
    [
        Face::new(-Vector3::X_AXIS, &[v0, v2, v4]),
        Face::new(Vector3::X_AXIS, &[v1, v5, v3]),
        Face::new(-Vector3::Y_AXIS, &[v0, v1, v3, v2]),
        Face::new(Vector3::Z_AXIS, &[v2, v3, v5, v4]),
        Face::new(Vector3::new(0.0, z, -y).unit(), &[v0, v4, v5, v1]),
    ]
}

fn corner_wedge_faces(physical_size: Vector3) -> [Face; 5] {
    let (x, y, z) = (
        physical_size.x * 0.5,
        physical_size.y * 0.5,
        physical_size.z * 0.5,
    );
    let v0 = Vector3::new(-x, -y, -z);
    let v1 = Vector3::new(x, -y, -z);
    let v2 = Vector3::new(-x, -y, z);
    let v3 = Vector3::new(x, -y, z);
    let v4 = Vector3::new(x, y, z);
    [
        Face::new(-Vector3::Y_AXIS, &[v0, v1, v3, v2]),
        Face::new(Vector3::Z_AXIS, &[v2, v3, v4]),
        Face::new(Vector3::X_AXIS, &[v1, v4, v3]),
        Face::new(Vector3::new(0.0, z, -y).unit(), &[v0, v4, v1]),
        Face::new(Vector3::new(-y, x, 0.0).unit(), &[v0, v2, v4]),
    ]
}

/// One coordinate of a box support point.
///
/// A direction component of exactly zero selects the middle of the face,
/// which is a valid support point and keeps flat contacts convergent for the
/// GJK distance routine; a non-zero component selects the extreme face.
fn box_axis(component: f32, half_extent: f32) -> f32 {
    if component == 0.0 {
        0.0
    } else {
        component.signum() * half_extent
    }
}

fn capsule_inertia(physical_size: Vector3, mass: f32) -> Mat3 {
    let (x, y, z) = (physical_size.x, physical_size.y, physical_size.z);
    let radius = y.min(z) * 0.5;
    let effective = radius.min(x * 0.5);
    let length = (x - 2.0 * effective).max(0.0);
    let cylinder_volume = PI * effective * effective * length;
    let hemisphere_volume = 2.0 / 3.0 * PI * effective * effective * effective;
    let total = cylinder_volume + 2.0 * hemisphere_volume;
    if total <= 0.0 || length <= f32::EPSILON {
        let moment = 0.4 * mass * effective * effective;
        return Mat3::from_diagonal(moment, moment, moment);
    }
    let cylinder_mass = mass * cylinder_volume / total;
    let hemisphere_mass = mass * hemisphere_volume / total;
    let axial = 0.5 * cylinder_mass * effective * effective
        + 2.0 * 0.4 * hemisphere_mass * effective * effective;
    let hemisphere_centroid_offset = 0.375 * effective;
    let hemisphere_transverse_local = 0.4 * hemisphere_mass * effective * effective
        - hemisphere_mass * hemisphere_centroid_offset * hemisphere_centroid_offset;
    let hemisphere_arm = length * 0.5 + hemisphere_centroid_offset;
    let transverse = cylinder_mass * (3.0 * effective * effective + length * length) / 12.0
        + 2.0 * (hemisphere_transverse_local + hemisphere_mass * hemisphere_arm * hemisphere_arm);
    Mat3::from_diagonal(axial, transverse, transverse)
}

fn ray_block(physical_size: Vector3, origin: Vector3, direction: Vector3) -> Option<LocalRayHit> {
    let half = physical_size * 0.5;
    let mut enter = f32::NEG_INFINITY;
    let mut exit = f32::INFINITY;
    let mut normal = Vector3::ZERO;
    for axis in 0..3 {
        let (position, dir, half_extent, axis_vector) = match axis {
            0 => (origin.x, direction.x, half.x, Vector3::X_AXIS),
            1 => (origin.y, direction.y, half.y, Vector3::Y_AXIS),
            _ => (origin.z, direction.z, half.z, Vector3::Z_AXIS),
        };
        if dir.abs() <= f32::EPSILON {
            if position < -half_extent || position > half_extent {
                return None;
            }
            continue;
        }
        let inverse = 1.0 / dir;
        let low = (-half_extent - position) * inverse;
        let high = (half_extent - position) * inverse;
        let (near, far, axis_normal) = if low <= high {
            (low, high, -axis_vector)
        } else {
            (high, low, axis_vector)
        };
        if near > enter {
            enter = near;
            normal = axis_normal;
        }
        exit = exit.min(far);
        if enter > exit {
            return None;
        }
    }
    if enter < 0.0 || !enter.is_finite() {
        return None;
    }
    Some(LocalRayHit {
        distance: enter,
        point: origin + direction * enter,
        normal,
    })
}

fn ray_ball(physical_size: Vector3, origin: Vector3, direction: Vector3) -> Option<LocalRayHit> {
    let radius = physical_size.x.min(physical_size.y).min(physical_size.z) * 0.5;
    let offset = origin;
    let projection = offset.dot(direction);
    let constant = offset.dot(offset) - radius * radius;
    if constant < 0.0 {
        return None;
    }
    let discriminant = projection * projection - constant;
    if discriminant < 0.0 {
        return None;
    }
    let distance = -projection - discriminant.sqrt();
    if distance < 0.0 {
        return None;
    }
    let point = origin + direction * distance;
    Some(LocalRayHit {
        distance,
        point,
        normal: point / radius,
    })
}

fn ray_cylinder(
    physical_size: Vector3,
    origin: Vector3,
    direction: Vector3,
) -> Option<LocalRayHit> {
    let radius = physical_size.y.min(physical_size.z) * 0.5;
    let half = physical_size.x * 0.5;
    let inside =
        origin.x.abs() < half && origin.y * origin.y + origin.z * origin.z < radius * radius;
    if inside {
        return None;
    }
    let mut best: Option<LocalRayHit> = None;
    let quadratic = direction.y * direction.y + direction.z * direction.z;
    if quadratic > f32::EPSILON {
        let projection = origin.y * direction.y + origin.z * direction.z;
        let constant = origin.y * origin.y + origin.z * origin.z - radius * radius;
        let discriminant = projection * projection - quadratic * constant;
        if discriminant >= 0.0 {
            let root = discriminant.sqrt();
            for distance in [
                (-projection - root) / quadratic,
                (-projection + root) / quadratic,
            ] {
                if distance < 0.0 {
                    continue;
                }
                let point = origin + direction * distance;
                if point.x.abs() <= half {
                    keep_nearest(
                        &mut best,
                        LocalRayHit {
                            distance,
                            point,
                            normal: Vector3::new(0.0, point.y / radius, point.z / radius),
                        },
                    );
                }
            }
        }
    }
    for sign in [-1.0, 1.0] {
        let cap = sign * half;
        let denominator = direction.x;
        if denominator.abs() <= f32::EPSILON {
            continue;
        }
        let distance = (cap - origin.x) / denominator;
        if distance < 0.0 {
            continue;
        }
        let point = origin + direction * distance;
        if point.y * point.y + point.z * point.z <= radius * radius {
            keep_nearest(
                &mut best,
                LocalRayHit {
                    distance,
                    point,
                    normal: Vector3::new(sign, 0.0, 0.0),
                },
            );
        }
    }
    best
}

fn ray_capsule(physical_size: Vector3, origin: Vector3, direction: Vector3) -> Option<LocalRayHit> {
    let radius = physical_size.y.min(physical_size.z) * 0.5;
    let effective = radius.min(physical_size.x * 0.5);
    let half_segment = physical_size.x * 0.5 - effective;
    let segment_closest = Vector3::new(origin.x.clamp(-half_segment, half_segment), 0.0, 0.0);
    if (origin - segment_closest).dot(origin - segment_closest) < effective * effective {
        return None;
    }
    let mut best: Option<LocalRayHit> = None;
    // The lateral cylinder.
    if let Some(hit) = ray_cylinder(
        Vector3::new(half_segment * 2.0, effective * 2.0, effective * 2.0),
        origin,
        direction,
    ) {
        keep_nearest(&mut best, hit);
    }
    // The two spherical caps.
    for sign in [-1.0, 1.0] {
        let center = Vector3::new(sign * half_segment, 0.0, 0.0);
        if let Some(hit) = ray_ball(
            Vector3::new(effective * 2.0, effective * 2.0, effective * 2.0),
            origin - center,
            direction,
        ) {
            keep_nearest(
                &mut best,
                LocalRayHit {
                    distance: hit.distance,
                    point: hit.point + center,
                    normal: hit.normal,
                },
            );
        }
    }
    best
}

fn keep_nearest(best: &mut Option<LocalRayHit>, candidate: LocalRayHit) {
    if best.is_none_or(|current| candidate.distance < current.distance) {
        *best = Some(candidate);
    }
}

fn ray_polytope(planes: &[Plane], origin: Vector3, direction: Vector3) -> Option<LocalRayHit> {
    let mut enter = f32::NEG_INFINITY;
    let mut exit = f32::INFINITY;
    let mut enter_normal = Vector3::ZERO;
    for plane in planes {
        let denominator = plane.normal.dot(direction);
        let distance = plane.normal.dot(origin) - plane.offset;
        if denominator.abs() <= f32::EPSILON {
            if distance > 0.0 {
                return None;
            }
            continue;
        }
        let crossing = -distance / denominator;
        if denominator < 0.0 {
            if crossing > enter {
                enter = crossing;
                enter_normal = plane.normal;
            }
        } else {
            exit = exit.min(crossing);
        }
        if enter > exit {
            return None;
        }
    }
    if enter < 0.0 || !enter.is_finite() {
        return None;
    }
    Some(LocalRayHit {
        distance: enter,
        point: origin + direction * enter,
        normal: enter_normal,
    })
}

fn closest_block_surface(half: Vector3, point: Vector3) -> Vector3 {
    let clamped = Vector3::new(
        point.x.clamp(-half.x, half.x),
        point.y.clamp(-half.y, half.y),
        point.z.clamp(-half.z, half.z),
    );
    if clamped != point {
        return clamped;
    }
    let distance = Vector3::new(
        half.x - point.x.abs(),
        half.y - point.y.abs(),
        half.z - point.z.abs(),
    );
    let side = |value: f32, half_extent: f32| {
        if value < 0.0 {
            -half_extent
        } else {
            half_extent
        }
    };
    if distance.x <= distance.y && distance.x <= distance.z {
        Vector3::new(side(point.x, half.x), point.y, point.z)
    } else if distance.y <= distance.z {
        Vector3::new(point.x, side(point.y, half.y), point.z)
    } else {
        Vector3::new(point.x, point.y, side(point.z, half.z))
    }
}

fn closest_cylinder_surface(half: f32, radius: f32, point: Vector3) -> Vector3 {
    let radial = (point.y * point.y + point.z * point.z).sqrt();
    let inside = point.x.abs() <= half && radial <= radius;
    if inside {
        let cap_distance = half - point.x.abs();
        let side_distance = radius - radial;
        if side_distance <= cap_distance {
            if radial > f32::EPSILON {
                Vector3::new(
                    point.x,
                    point.y / radial * radius,
                    point.z / radial * radius,
                )
            } else {
                Vector3::new(point.x, radius, 0.0)
            }
        } else {
            Vector3::new(point.x.signum() * half, point.y, point.z)
        }
    } else {
        let x = point.x.clamp(-half, half);
        let (y, z) = if radial > radius {
            (point.y / radial * radius, point.z / radial * radius)
        } else {
            (point.y, point.z)
        };
        Vector3::new(x, y, z)
    }
}

fn closest_polytope_surface(faces: &[Face], point: Vector3) -> Vector3 {
    let mut best = faces[0].vertices[0];
    let mut best_distance = f32::INFINITY;
    for face in faces {
        let candidate = closest_point_on_face(face, point);
        let distance = (candidate - point).magnitude();
        if distance < best_distance {
            best = candidate;
            best_distance = distance;
        }
    }
    best
}

fn polytope_surface_normal(faces: &[Face], point: Vector3) -> Vector3 {
    let mut best_normal = faces[0].normal;
    let mut best_distance = f32::INFINITY;
    for face in faces {
        let candidate = closest_point_on_face(face, point);
        let distance = (candidate - point).magnitude();
        if distance < best_distance {
            best_normal = face.normal;
            best_distance = distance;
        }
    }
    best_normal
}

fn closest_point_on_face(face: &Face, point: Vector3) -> Vector3 {
    let signed = face.normal.dot(point) - face.offset;
    let projected = point - face.normal * signed;
    if point_in_face(face, projected) {
        return projected;
    }
    let mut best = face.vertices[0];
    let mut best_distance = f32::INFINITY;
    for index in 0..face.count {
        let start = face.vertices[index];
        let end = face.vertices[(index + 1) % face.count];
        let candidate = closest_point_on_segment(start, end, point);
        let distance = (candidate - point).magnitude();
        if distance < best_distance {
            best = candidate;
            best_distance = distance;
        }
    }
    best
}

fn point_in_face(face: &Face, point: Vector3) -> bool {
    let mut sign = 0.0_f32;
    for index in 0..face.count {
        let start = face.vertices[index];
        let end = face.vertices[(index + 1) % face.count];
        let edge = end - start;
        let to_point = point - start;
        let normal = edge.cross(to_point).dot(face.normal);
        if normal.abs() <= 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = normal.signum();
        } else if normal.signum() != sign {
            return false;
        }
    }
    true
}

fn closest_point_on_segment(start: Vector3, end: Vector3, point: Vector3) -> Vector3 {
    let segment = end - start;
    let length_squared = segment.dot(segment);
    if length_squared <= f32::EPSILON {
        return start;
    }
    let parameter = ((point - start).dot(segment) / length_squared).clamp(0.0, 1.0);
    start + segment * parameter
}

#[cfg(test)]
#[allow(clippy::excessive_precision)] // the spec's decimals are kept verbatim
mod tests {
    use super::{MAX_SIZE_COMPONENT, MIN_SIZE_COMPONENT, PartShape, clamp_size, physical_size};
    use rbx_math::Vector3;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 1e-5 * expected.abs().max(1.0),
            "{actual} is not within tolerance of {expected}"
        );
    }

    fn assert_vector_close(actual: Vector3, expected: Vector3) {
        assert_close(actual.x, expected.x);
        assert_close(actual.y, expected.y);
        assert_close(actual.z, expected.z);
    }

    #[test]
    fn size_clamps() {
        assert_eq!(
            clamp_size(Vector3::new(0.0001, 5000.0, 1.0)),
            Vector3::new(MIN_SIZE_COMPONENT, MAX_SIZE_COMPONENT, 1.0)
        );
        assert_eq!(
            physical_size(Vector3::new(0.01, 2.0, 3.0)),
            Vector3::new(0.05, 2.0, 3.0)
        );
    }

    #[test]
    fn volumes_and_masses_match_spec_vectors() {
        let block = physical_size(Vector3::new(4.0, 1.0, 2.0));
        assert_close(PartShape::Block.volume(block), 8.0);
        assert_close(0.7 * PartShape::Block.volume(block), 5.6);

        let ball = physical_size(Vector3::new(4.0, 4.0, 4.0));
        assert_close(PartShape::Ball.volume(ball), 33.510321638);
        assert_close(0.7 * PartShape::Ball.volume(ball), 23.457225147);

        let uneven_ball = physical_size(Vector3::new(4.0, 2.0, 6.0));
        assert_close(PartShape::Ball.volume(uneven_ball), 4.188790205);

        let cylinder = physical_size(Vector3::new(4.0, 2.0, 2.0));
        assert_close(PartShape::Cylinder.volume(cylinder), 12.566370614);
        let uneven_cylinder = physical_size(Vector3::new(4.0, 2.0, 6.0));
        assert_close(PartShape::Cylinder.volume(uneven_cylinder), 12.566370614);

        let wedge = physical_size(Vector3::new(4.0, 2.0, 3.0));
        assert_close(PartShape::Wedge.volume(wedge), 12.0);
        assert_close(PartShape::CornerWedge.volume(wedge), 8.0);
    }

    #[test]
    fn capsule_volume_degenerates_to_ball() {
        let ball = physical_size(Vector3::new(1.0, 4.0, 4.0));
        let capsule = PartShape::Capsule.volume(ball);
        assert_close(capsule, 4.0 / 3.0 * std::f32::consts::PI * 0.125);
        let elongated = physical_size(Vector3::new(6.0, 2.0, 2.0));
        // radius 1, cylinder length 4, two hemispheres.
        assert_close(
            PartShape::Capsule.volume(elongated),
            std::f32::consts::PI * 4.0 + 4.0 / 3.0 * std::f32::consts::PI,
        );
    }

    #[test]
    fn centers_of_mass_match_spec_vectors() {
        let wedge = physical_size(Vector3::new(4.0, 2.0, 3.0));
        assert_vector_close(
            PartShape::Wedge.center_of_mass(wedge),
            Vector3::new(0.0, -1.0 / 3.0, 0.5),
        );
        assert_vector_close(
            PartShape::CornerWedge.center_of_mass(wedge),
            Vector3::new(0.5, -0.5, 0.375),
        );
    }

    #[test]
    fn inertia_is_positive_and_symmetric() {
        for shape in PartShape::ALL {
            let size = physical_size(Vector3::new(4.0, 2.0, 3.0));
            let mass = 5.0;
            let inertia = shape.inertia(size, mass);
            for row in 0..3 {
                for column in 0..3 {
                    assert_close(inertia.at(row, column), inertia.at(column, row));
                }
                assert!(inertia.at(row, row) > 0.0, "{shape:?}");
            }
            let inverse = inertia.inverse().expect("inertia is invertible");
            let product = inertia * inverse;
            for row in 0..3 {
                for column in 0..3 {
                    let expected = if row == column { 1.0 } else { 0.0 };
                    assert_close(product.at(row, column), expected);
                }
            }
        }
    }

    #[test]
    fn block_inertia_uses_public_formula() {
        let size = physical_size(Vector3::new(4.0, 1.0, 2.0));
        let mass = 5.6;
        let inertia = PartShape::Block.inertia(size, mass);
        assert_close(inertia.at(0, 0), mass * (1.0 + 4.0) / 12.0);
        assert_close(inertia.at(1, 1), mass * (16.0 + 4.0) / 12.0);
        assert_close(inertia.at(2, 2), mass * (16.0 + 1.0) / 12.0);
    }

    #[test]
    fn wedge_inertia_is_integrated_not_the_block_formula() {
        let size = physical_size(Vector3::new(4.0, 2.0, 3.0));
        let mass = 8.4;
        let wedge = PartShape::Wedge.inertia(size, mass);
        let block = PartShape::Block.inertia(size, mass);
        assert!(wedge.at(0, 0) < block.at(0, 0));
        assert_close(wedge.at(0, 0), mass * (4.0 + 9.0) / 18.0);
        assert_close(wedge.at(1, 2), -mass * 2.0 * 3.0 / 36.0);
    }

    #[test]
    fn support_points_lie_on_the_solid() {
        let size = physical_size(Vector3::new(4.0, 2.0, 3.0));
        for shape in PartShape::ALL {
            for direction in [
                Vector3::X_AXIS,
                -Vector3::Y_AXIS,
                Vector3::Z_AXIS,
                Vector3::new(1.0, 2.0, -3.0),
            ] {
                let point = shape.support(size, direction);
                let surface = shape.closest_surface_point(size, point);
                assert!(
                    (surface - point).magnitude() <= 1e-4,
                    "{shape:?} support {point:?} is {surface:?} away from its surface"
                );
            }
        }
    }

    #[test]
    fn block_ray_hits_faces() {
        let size = physical_size(Vector3::new(4.0, 2.0, 2.0));
        let hit = PartShape::Block
            .ray_intersection(size, Vector3::new(0.0, 10.0, 0.0), -Vector3::Y_AXIS)
            .expect("ray hits the top face");
        assert_close(hit.distance, 9.0);
        assert_vector_close(hit.point, Vector3::new(0.0, 1.0, 0.0));
        assert_eq!(hit.normal, Vector3::Y_AXIS);

        let inside = PartShape::Block.ray_intersection(size, Vector3::ZERO, Vector3::X_AXIS);
        assert!(inside.is_none(), "a ray that starts inside has no hit");
    }

    #[test]
    fn wedge_and_corner_wedge_rays_use_slope_normals() {
        let size = physical_size(Vector3::new(4.0, 2.0, 2.0));
        let wedge = PartShape::Wedge
            .ray_intersection(size, Vector3::new(0.0, 10.0, 0.0), -Vector3::Y_AXIS)
            .expect("ray hits the slope");
        assert_close(wedge.distance, 10.0);
        assert_vector_close(wedge.point, Vector3::ZERO);
        let slope = Vector3::new(0.0, 1.0, -1.0).unit();
        assert_vector_close(wedge.normal, slope);

        let corner = PartShape::CornerWedge
            .ray_intersection(size, Vector3::new(0.8, 10.0, 0.2), -Vector3::Y_AXIS)
            .expect("ray hits the z slope");
        assert_close(corner.distance, 9.8);
        assert_vector_close(corner.point, Vector3::new(0.8, 0.2, 0.2));
        assert_vector_close(corner.normal, slope);
    }

    #[test]
    fn cylinder_ray_handles_caps_and_sides() {
        let size = physical_size(Vector3::new(4.0, 2.0, 2.0));
        let side = PartShape::Cylinder
            .ray_intersection(size, Vector3::new(0.0, 10.0, 0.0), -Vector3::Y_AXIS)
            .expect("ray hits the curved side");
        assert_close(side.distance, 9.0);
        assert_vector_close(side.point, Vector3::new(0.0, 1.0, 0.0));
        assert_vector_close(side.normal, Vector3::Y_AXIS);

        let cap = PartShape::Cylinder
            .ray_intersection(size, Vector3::new(-10.0, 0.0, 0.0), Vector3::X_AXIS)
            .expect("ray hits the cap");
        assert_close(cap.distance, 8.0);
        assert_vector_close(cap.point, Vector3::new(-2.0, 0.0, 0.0));
        assert_vector_close(cap.normal, -Vector3::X_AXIS);
    }

    #[test]
    fn surface_normals_are_unit_length() {
        let size = physical_size(Vector3::new(4.0, 2.0, 3.0));
        for shape in PartShape::ALL {
            for point in [
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(1.0, 2.0, -3.0),
                Vector3::new(-5.0, 0.0, 4.0),
            ] {
                let surface = shape.closest_surface_point(size, point);
                let normal = shape.surface_normal(size, surface);
                assert!(
                    (normal.magnitude() - 1.0).abs() <= 1e-4,
                    "{shape:?} normal {normal:?} is not unit length"
                );
            }
        }
    }
}
