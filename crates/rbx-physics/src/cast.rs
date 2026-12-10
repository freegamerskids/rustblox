//! Swept shape casts against one target shape.
//!
//! A cast shape translates along a unit direction, optionally growing or
//! shrinking with `SizeGradient` and uniformly expanded by `Margin`. The
//! first contact is found by conservative advancement using the exact convex
//! separation distance, with a bisection refinement when the advancing shape
//! can overshoot because it grew.

use rbx_math::{CFrame, Vector3};

use crate::aabb::Aabb;
use crate::convex::{Convex, separation};
use crate::shape::PartShape;
use crate::solid::CollisionShape;

/// The distance below which two shapes count as touching.
pub(crate) const CONTACT_EPSILON: f32 = 1e-5;

/// A shape swept along a straight line.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CastShape {
    /// The frame the sweep starts from.
    pub cframe: CFrame,
    /// The base physical size of the swept solid.
    pub size: Vector3,
    /// The primitive solid being swept.
    pub shape: PartShape,
    /// Uniform expansion of the solid in every direction.
    pub margin: f32,
    /// Linear scale added to the solid's own size over the whole cast; `-1`
    /// shrinks it to nothing.
    pub gradient: f32,
    /// How far the sweep travels.
    pub travel: f32,
    /// Unit direction of the sweep.
    pub direction: Vector3,
}

/// The first contact of a cast with a part.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CastContact {
    /// Distance the cast shape travels before contact.
    pub distance: f32,
    /// Contact point on the hit part's surface.
    pub position: Vector3,
    /// Outward normal of the hit part's surface at the contact.
    pub normal: Vector3,
}

impl CastShape {
    /// The size scale at travel distance `t`.
    fn scale_at(&self, t: f32) -> f32 {
        if self.travel <= 0.0 {
            return 1.0;
        }
        (1.0 + self.gradient * (t / self.travel)).max(0.0)
    }

    /// The convex solid at travel distance `t`.
    fn convex_at(&self, t: f32) -> Swept<'_> {
        Swept {
            cast: self,
            travel: t,
        }
    }

    /// The support-feature centroid of the expanded solid at travel `t`.
    fn support_centroid_at(&self, t: f32, direction: Vector3) -> Vector3 {
        let scale = self.scale_at(t);
        let local = self.cframe.vector_to_object_space(direction);
        let base = self.cframe * self.shape.support_centroid(self.size * scale, local);
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            base + self.direction * t
        } else {
            base + self.direction * t + direction / length * self.margin
        }
    }

    /// The world box that contains the whole sweep.
    pub(crate) fn swept_aabb(&self) -> Aabb {
        let scale = 1.0 + self.gradient.max(0.0);
        let size = self.size * scale;
        let start = CollisionShape::new(self.cframe, size, self.shape).world_aabb();
        let end = CollisionShape::new(self.cframe + self.direction * self.travel, size, self.shape)
            .world_aabb();
        start.union(end).expanded(self.margin)
    }
}

/// The swept solid at one instant.
struct Swept<'a> {
    cast: &'a CastShape,
    travel: f32,
}

impl Convex for Swept<'_> {
    fn support(&self, direction: Vector3) -> Vector3 {
        let offset = self.cast.direction * self.travel;
        let scale = self.cast.scale_at(self.travel);
        let local = self.cast.cframe.vector_to_object_space(direction);
        let base = self.cast.cframe * self.cast.shape.support(self.cast.size * scale, local);
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            base + offset
        } else {
            base + offset + direction / length * self.cast.margin
        }
    }

    fn center(&self) -> Vector3 {
        self.cast.cframe.position() + self.cast.direction * self.travel
    }
}

/// Finds the first contact of `cast` with `target`.
///
/// A target that already intersects the cast at travel zero is ignored for
/// the whole cast, as shape casts require.
pub(crate) fn cast_against(cast: &CastShape, target: &CollisionShape) -> Option<CastContact> {
    let initial = separation(&cast.convex_at(0.0), target);
    if initial.distance <= CONTACT_EPSILON {
        return None;
    }
    let mut travelled = 0.0;
    let mut distance = initial.distance;
    for _ in 0..64 {
        if travelled + distance > cast.travel {
            return None;
        }
        let next = travelled + distance;
        let next_separation = separation(&cast.convex_at(next), target);
        if next_separation.distance <= CONTACT_EPSILON {
            let contact_travel = refine(cast, target, travelled, next);
            return Some(contact(cast, target, contact_travel));
        }
        if next_separation.distance >= distance * (1.0 - 1e-6) {
            return None;
        }
        travelled = next;
        distance = next_separation.distance;
    }
    None
}

/// Narrows a separated/contacting bracket to the first contact.
fn refine(cast: &CastShape, target: &CollisionShape, mut low: f32, mut high: f32) -> f32 {
    for _ in 0..40 {
        let middle = (low + high) * 0.5;
        if separation(&cast.convex_at(middle), target).distance <= CONTACT_EPSILON {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

/// Builds the observable contact from the travel distance.
fn contact(cast: &CastShape, target: &CollisionShape, travel: f32) -> CastContact {
    let center = cast.convex_at(travel).center();
    let nearest = target.closest_surface_point(center);
    let normal = if (nearest - center).magnitude() > CONTACT_EPSILON {
        target.surface_normal(nearest)
    } else {
        // The cast centre sits on the target's surface, so the target has no
        // preferred side; fall back to the last separation direction.
        let fallback = separation(&cast.convex_at(travel), target).normal;
        if fallback.magnitude() > 0.5 {
            fallback
        } else {
            target.surface_normal(nearest)
        }
    };
    let position = target.closest_surface_point(cast.support_centroid_at(travel, -normal));
    CastContact {
        distance: travel,
        position,
        normal,
    }
}

#[cfg(test)]
mod tests {
    use super::{CastShape, cast_against};
    use crate::shape::{PartShape, physical_size};
    use crate::solid::CollisionShape;
    use rbx_math::{CFrame, Vector3};

    fn floor() -> CollisionShape {
        CollisionShape::new(
            CFrame::new(0.0, -0.5, 0.0),
            physical_size(Vector3::new(20.0, 1.0, 20.0)),
            PartShape::Block,
        )
    }

    fn block_cast(y: f32, size: Vector3, gradient: f32) -> CastShape {
        CastShape {
            cframe: CFrame::new(0.0, y, 0.0),
            size: physical_size(size),
            shape: PartShape::Block,
            margin: 0.0,
            gradient,
            travel: 20.0,
            direction: -Vector3::Y_AXIS,
        }
    }

    #[test]
    fn blockcast_hits_floor() {
        let contact = cast_against(
            &block_cast(10.0, Vector3::new(2.0, 2.0, 2.0), 0.0),
            &floor(),
        )
        .expect("the box reaches the floor");
        assert!(
            (contact.distance - 9.0).abs() <= 1e-3,
            "{}",
            contact.distance
        );
        assert!((contact.position - Vector3::ZERO).magnitude() <= 1e-3);
        assert!(contact.normal.dot(Vector3::Y_AXIS) > 0.999);
    }

    #[test]
    fn blockcast_ignores_initial_overlap() {
        let cast = block_cast(0.5, Vector3::new(2.0, 2.0, 2.0), 0.0);
        assert!(cast_against(&cast, &floor()).is_none());
    }

    #[test]
    fn growing_blockcast_stops_at_first_contact() {
        let cast = block_cast(10.0, Vector3::new(2.0, 2.0, 2.0), 1.0);
        let contact = cast_against(&cast, &floor()).expect("growing box reaches the floor");
        let expected = 60.0 / 7.0;
        assert!(
            (contact.distance - expected).abs() <= 1e-3,
            "{}",
            contact.distance
        );
    }

    #[test]
    fn spherecast_stops_by_radius() {
        for (radius, expected) in [(1.0, 9.0), (2.0, 8.0)] {
            let cast = CastShape {
                cframe: CFrame::new(0.0, 10.0, 0.0),
                size: physical_size(Vector3::new(radius * 2.0, radius * 2.0, radius * 2.0)),
                shape: PartShape::Ball,
                margin: 0.0,
                gradient: 0.0,
                travel: 20.0,
                direction: -Vector3::Y_AXIS,
            };
            let contact = cast_against(&cast, &floor()).expect("sphere reaches the floor");
            assert!(
                (contact.distance - expected).abs() <= 1e-3,
                "{radius}: {}",
                contact.distance
            );
            assert!((contact.position - Vector3::ZERO).magnitude() <= 1e-3);
        }
    }

    #[test]
    fn cast_that_stops_short_misses() {
        let mut cast = block_cast(10.0, Vector3::new(2.0, 2.0, 2.0), 0.0);
        cast.travel = 5.0;
        assert!(cast_against(&cast, &floor()).is_none());
    }
}
