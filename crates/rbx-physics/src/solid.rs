//! A part's collision body placed in the world.
//!
//! [`Solid`] is either a primitive shape, a single convex hull or the
//! multi-piece body of a mesh part. [`CollisionShape`] pairs a solid with its
//! frame and physical size and answers the geometry queries the rest of the
//! crate builds on: support points, surface points, containment and rays.
//! Contacts, casts and exact overlaps that need a convex solid iterate
//! [`CollisionShape::convex_pieces`], so a decomposition is tested piece by
//! piece.

use std::sync::Arc;

use rbx_math::{CFrame, Vector3};

use crate::aabb::Aabb;
use crate::convex::Convex;
use crate::hull::ConvexHull;
use crate::mesh::PartCollision;
use crate::shape::{LocalRayHit, PartShape};

/// The local solid of a part.
#[derive(Debug, Clone)]
pub enum Solid {
    /// One of the primitive part shapes.
    Primitive(PartShape),
    /// A single convex hull in part-local coordinates.
    Hull(Arc<ConvexHull>),
    /// A mesh collision body with one or more convex pieces and, for the
    /// precise fidelities, exact triangles.
    Compound(Arc<PartCollision>),
}

impl Solid {
    /// The primitive shape when this solid is a primitive.
    pub fn primitive(&self) -> Option<PartShape> {
        match self {
            Solid::Primitive(shape) => Some(*shape),
            Solid::Hull(_) | Solid::Compound(_) => None,
        }
    }

    /// Whether the solid is a multi-piece or exact-triangle mesh body.
    pub fn is_compound(&self) -> bool {
        matches!(self, Solid::Compound(_))
    }
}

/// A solid with a world transform and a physical size.
///
/// The size is the part's **physical size** (see
/// [`crate::shape::physical_size`]). A hull already holds part-local
/// coordinates, so a shape's size only describes its bounding box.
#[derive(Debug, Clone)]
pub struct CollisionShape {
    /// The shape's frame: maps local shape coordinates to world space.
    pub cframe: CFrame,
    /// The physical extent of the shape along its local axes.
    pub size: Vector3,
    /// The local solid.
    pub solid: Solid,
}

impl CollisionShape {
    /// A primitive shape at `cframe` with physical `size`.
    pub const fn new(cframe: CFrame, size: Vector3, shape: PartShape) -> Self {
        Self {
            cframe,
            size,
            solid: Solid::Primitive(shape),
        }
    }

    /// A single convex hull at `cframe` with physical `size`.
    pub fn hull(cframe: CFrame, size: Vector3, hull: Arc<ConvexHull>) -> Self {
        Self {
            cframe,
            size,
            solid: Solid::Hull(hull),
        }
    }

    /// A mesh collision body at `cframe` with physical `size`.
    ///
    /// A body with one piece and no exact mesh becomes a [`Solid::Hull`], so
    /// the single-hull fidelities use the fast convex path.
    pub fn from_collision(cframe: CFrame, size: Vector3, collision: Arc<PartCollision>) -> Self {
        let solid = if collision.hulls().len() == 1 && collision.triangle_mesh().is_none() {
            Solid::Hull(Arc::clone(&collision.hulls()[0]))
        } else {
            Solid::Compound(collision)
        };
        Self {
            cframe,
            size,
            solid,
        }
    }

    /// The primitive shape when the solid is a primitive.
    pub fn primitive(&self) -> Option<PartShape> {
        self.solid.primitive()
    }

    /// Whether the shape is a multi-piece or exact-triangle mesh body.
    pub fn is_compound(&self) -> bool {
        self.solid.is_compound()
    }

    /// The mesh collision body when the solid is a compound.
    pub fn collision(&self) -> Option<&Arc<PartCollision>> {
        match &self.solid {
            Solid::Compound(collision) => Some(collision),
            Solid::Primitive(_) | Solid::Hull(_) => None,
        }
    }

    /// The world axis-aligned box that contains the shape.
    ///
    /// Primitive shapes use the full physical size, so a ball or cylinder
    /// keeps the assigned box. A hull uses its own bounds and a compound the
    /// union of its piece bounds, both of which lie inside the `Size` box for
    /// a normalised mesh.
    pub fn world_aabb(&self) -> Aabb {
        let local = match &self.solid {
            Solid::Primitive(_) => {
                return Aabb::from_center_half_extents(
                    self.cframe.position(),
                    self.world_half_extents(self.size * 0.5),
                );
            }
            Solid::Hull(hull) => hull.local_bounds(),
            Solid::Compound(collision) => collision.bounds(),
        };
        Aabb::from_center_half_extents(
            self.cframe * local.center(),
            self.world_half_extents(local.half_extents()),
        )
    }

    /// The support point of the solid in world `direction`.
    pub fn support(&self, direction: Vector3) -> Vector3 {
        let local_direction = self.cframe.vector_to_object_space(direction);
        match &self.solid {
            Solid::Primitive(shape) => self.cframe * shape.support(self.size, local_direction),
            Solid::Hull(hull) => self.cframe * hull.support(local_direction),
            Solid::Compound(collision) => {
                let mut best = Vector3::ZERO;
                let mut best_dot = f32::NEG_INFINITY;
                for hull in collision.hulls() {
                    let point = hull.support(local_direction);
                    let projection = point.dot(local_direction);
                    if projection > best_dot {
                        best_dot = projection;
                        best = point;
                    }
                }
                self.cframe * best
            }
        }
    }

    /// The centroid of the support feature in world `direction`.
    pub fn support_centroid(&self, direction: Vector3) -> Vector3 {
        let local_direction = self.cframe.vector_to_object_space(direction);
        match &self.solid {
            Solid::Primitive(shape) => {
                self.cframe * shape.support_centroid(self.size, local_direction)
            }
            Solid::Hull(hull) => {
                let feature = hull.support_feature(local_direction);
                self.cframe * centroid_or_zero(&feature)
            }
            Solid::Compound(collision) => {
                let mut best = Vector3::ZERO;
                let mut best_dot = f32::NEG_INFINITY;
                for hull in collision.hulls() {
                    let feature = hull.support_feature(local_direction);
                    let point = centroid_or_zero(&feature);
                    let projection = point.dot(local_direction);
                    if projection > best_dot {
                        best_dot = projection;
                        best = point;
                    }
                }
                self.cframe * best
            }
        }
    }

    /// The point of the shape's surface closest to a world point.
    pub fn closest_surface_point(&self, point: Vector3) -> Vector3 {
        let local = self.cframe.point_to_object_space(point);
        match &self.solid {
            Solid::Primitive(shape) => self.cframe * shape.closest_surface_point(self.size, local),
            Solid::Hull(hull) => self.cframe * hull.closest_surface_point(local),
            Solid::Compound(collision) => {
                let mut best = local;
                let mut best_distance = f32::INFINITY;
                for hull in collision.hulls() {
                    let candidate = hull.closest_surface_point(local);
                    let distance = (candidate - local).magnitude();
                    if distance < best_distance {
                        best_distance = distance;
                        best = candidate;
                    }
                }
                self.cframe * best
            }
        }
    }

    /// The outward unit normal of the shape's surface nearest a world point.
    pub fn surface_normal(&self, point: Vector3) -> Vector3 {
        let local = self.cframe.point_to_object_space(point);
        let normal = match &self.solid {
            Solid::Primitive(shape) => shape.surface_normal(self.size, local),
            Solid::Hull(hull) => hull.surface_normal(local),
            Solid::Compound(collision) => {
                let mut best = Vector3::Y_AXIS;
                let mut best_distance = f32::INFINITY;
                for hull in collision.hulls() {
                    let candidate = hull.closest_surface_point(local);
                    let distance = (candidate - local).magnitude();
                    if distance < best_distance {
                        best_distance = distance;
                        best = hull.surface_normal(local);
                    }
                }
                best
            }
        };
        self.cframe.vector_to_world_space(normal).unit()
    }

    /// Whether a world point lies strictly inside the solid.
    pub fn contains_point_strict(&self, point: Vector3) -> bool {
        let local = self.cframe.point_to_object_space(point);
        match &self.solid {
            Solid::Primitive(shape) => shape.contains_point_strict(self.size, local),
            Solid::Hull(hull) => hull.contains_point_strict(local),
            Solid::Compound(collision) => collision
                .hulls()
                .iter()
                .any(|hull| hull.contains_point_strict(local)),
        }
    }

    /// Casts a ray against the collision body.
    ///
    /// `direction` must have unit length. The returned distance is measured
    /// in world studs. A ray that starts strictly inside the body has no hit,
    /// following the initial-overlap rule of section 3.11.2. The precise
    /// fidelities use the exact triangle mesh; every other body uses its
    /// convex pieces.
    pub fn ray_intersection(&self, origin: Vector3, direction: Vector3) -> Option<LocalRayHit> {
        if self.contains_point_strict(origin) {
            return None;
        }
        let local_origin = self.cframe.point_to_object_space(origin);
        let local_direction = self.cframe.vector_to_object_space(direction);
        let hit = match &self.solid {
            Solid::Primitive(shape) => {
                shape.ray_intersection(self.size, local_origin, local_direction)
            }
            Solid::Hull(hull) => hull.ray_intersection(local_origin, local_direction),
            Solid::Compound(collision) => {
                if let Some(mesh) = collision.triangle_mesh() {
                    mesh.ray_intersection(local_origin, local_direction)
                } else {
                    let mut best: Option<LocalRayHit> = None;
                    for hull in collision.hulls() {
                        let candidate = hull.ray_intersection(local_origin, local_direction);
                        if candidate
                            .is_some_and(|hit| best.is_none_or(|best| hit.distance < best.distance))
                        {
                            best = candidate;
                        }
                    }
                    best
                }
            }
        }?;
        Some(LocalRayHit {
            distance: hit.distance,
            point: self.cframe * hit.point,
            normal: self.cframe.vector_to_world_space(hit.normal).unit(),
        })
    }

    /// The world half extents of a local box under the frame's rotation.
    fn world_half_extents(&self, half: Vector3) -> Vector3 {
        self.cframe.right_vector().abs() * half.x
            + self.cframe.up_vector().abs() * half.y
            + self.cframe.look_vector().abs() * half.z
    }

    /// The convex pieces of the solid.
    ///
    /// A primitive or single hull returns itself. A compound returns one
    /// transient hull shape per piece; the transient shapes share the part
    /// frame and size.
    pub(crate) fn convex_pieces(&self) -> Vec<CollisionShape> {
        match &self.solid {
            Solid::Primitive(_) | Solid::Hull(_) => vec![self.clone()],
            Solid::Compound(collision) => collision
                .hulls()
                .iter()
                .map(|hull| CollisionShape {
                    cframe: self.cframe,
                    size: self.size,
                    solid: Solid::Hull(Arc::clone(hull)),
                })
                .collect(),
        }
    }
}

/// The centroid of a support feature, or the origin for an empty feature.
fn centroid_or_zero(points: &[Vector3]) -> Vector3 {
    if points.is_empty() {
        return Vector3::ZERO;
    }
    let mut sum = Vector3::ZERO;
    for point in points {
        sum = sum + *point;
    }
    sum / points.len() as f32
}

impl Convex for CollisionShape {
    fn support(&self, direction: Vector3) -> Vector3 {
        CollisionShape::support(self, direction)
    }

    fn center(&self) -> Vector3 {
        self.cframe.position()
    }
}

#[cfg(test)]
mod tests {
    use super::CollisionShape;
    use crate::shape::PartShape;
    use rbx_math::{CFrame, Vector3};

    #[test]
    fn aabb_of_rotated_block() {
        let shape = CollisionShape::new(
            CFrame::angles(0.0, std::f32::consts::FRAC_PI_2, 0.0),
            Vector3::new(4.0, 2.0, 2.0),
            PartShape::Block,
        );
        let bounds = shape.world_aabb();
        assert!((bounds.min.x + 1.0).abs() <= 1e-5);
        assert!((bounds.max.x - 1.0).abs() <= 1e-5);
        assert!((bounds.max.y - 1.0).abs() <= 1e-5);
        assert!((bounds.max.z - 2.0).abs() <= 1e-5);
    }

    #[test]
    fn ray_uses_the_world_frame() {
        let shape = CollisionShape::new(
            CFrame::angles(0.0, 0.0, std::f32::consts::FRAC_PI_2),
            Vector3::new(4.0, 2.0, 2.0),
            PartShape::Cylinder,
        );
        let hit = shape
            .ray_intersection(Vector3::new(0.0, 10.0, 0.0), -Vector3::Y_AXIS)
            .expect("ray hits the rotated cap");
        assert!((hit.distance - 8.0).abs() <= 1e-4);
        assert!((hit.point.y - 2.0).abs() <= 1e-4);
    }
}
