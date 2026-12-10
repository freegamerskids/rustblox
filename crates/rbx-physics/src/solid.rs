//! A part's collision shape placed in the world.

use rbx_math::{CFrame, Vector3};

use crate::aabb::Aabb;
use crate::convex::Convex;
use crate::shape::{LocalRayHit, PartShape};

/// A primitive shape with a world transform and a physical size.
///
/// The size is the part's **physical size** (see [`crate::shape::physical_size`]);
/// the world queries build these values from the part records.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionShape {
    /// The shape's frame: maps local shape coordinates to world space.
    pub cframe: CFrame,
    /// The physical extent of the shape along its local axes.
    pub size: Vector3,
    /// The primitive solid.
    pub shape: PartShape,
}

impl CollisionShape {
    /// A shape at `cframe` with physical `size` and primitive `shape`.
    pub const fn new(cframe: CFrame, size: Vector3, shape: PartShape) -> Self {
        Self {
            cframe,
            size,
            shape,
        }
    }

    /// The world axis-aligned box that contains the shape.
    ///
    /// The box is computed from the full physical size, so it also bounds
    /// balls and cylinders whose tight geometry is smaller than their
    /// assigned size.
    pub fn world_aabb(&self) -> Aabb {
        let half = self.size * 0.5;
        let right = self.cframe.right_vector().abs();
        let up = self.cframe.up_vector().abs();
        let back = self.cframe.look_vector().abs();
        let world_half = right * half.x + up * half.y + back * half.z;
        Aabb::from_center_half_extents(self.cframe.position(), world_half)
    }

    /// The support point of the solid in world `direction`.
    pub fn support(&self, direction: Vector3) -> Vector3 {
        let local_direction = self.cframe.vector_to_object_space(direction);
        self.cframe * self.shape.support(self.size, local_direction)
    }

    /// The centroid of the support feature in world `direction`.
    pub fn support_centroid(&self, direction: Vector3) -> Vector3 {
        let local_direction = self.cframe.vector_to_object_space(direction);
        self.cframe * self.shape.support_centroid(self.size, local_direction)
    }

    /// The point of the shape's surface closest to a world point.
    pub fn closest_surface_point(&self, point: Vector3) -> Vector3 {
        let local = self.cframe.point_to_object_space(point);
        self.cframe * self.shape.closest_surface_point(self.size, local)
    }

    /// The outward unit normal of the shape's surface nearest a world point.
    pub fn surface_normal(&self, point: Vector3) -> Vector3 {
        let local = self.cframe.point_to_object_space(point);
        self.cframe
            .vector_to_world_space(self.shape.surface_normal(self.size, local))
    }

    /// Whether a world point lies strictly inside the solid.
    pub fn contains_point_strict(&self, point: Vector3) -> bool {
        let local = self.cframe.point_to_object_space(point);
        self.shape.contains_point_strict(self.size, local)
    }

    /// Casts a ray against the exact solid.
    ///
    /// `direction` must have unit length. The returned distance is measured
    /// in world studs.
    pub fn ray_intersection(&self, origin: Vector3, direction: Vector3) -> Option<LocalRayHit> {
        let local_origin = self.cframe.point_to_object_space(origin);
        let local_direction = self.cframe.vector_to_object_space(direction);
        let hit = self
            .shape
            .ray_intersection(self.size, local_origin, local_direction)?;
        Some(LocalRayHit {
            distance: hit.distance,
            point: self.cframe * hit.point,
            normal: self.cframe.vector_to_world_space(hit.normal).unit(),
        })
    }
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
