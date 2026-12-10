//! Axis-aligned bounding boxes.

use rbx_math::Vector3;

/// An axis-aligned box given by its minimum and maximum corners.
///
/// The corners are stored exactly as supplied. A box built with a minimum
/// component greater than the matching maximum component contains no points,
/// but this type does not reject it: callers construct boxes from part data.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    /// Corner with the smallest coordinate on every axis.
    pub min: Vector3,
    /// Corner with the largest coordinate on every axis.
    pub max: Vector3,
}

impl Aabb {
    /// A box with the supplied corners.
    pub const fn new(min: Vector3, max: Vector3) -> Self {
        Self { min, max }
    }

    /// The box that contains exactly one point.
    pub const fn point(point: Vector3) -> Self {
        Self {
            min: point,
            max: point,
        }
    }

    /// The box with the given centre and half extents.
    pub fn from_center_half_extents(center: Vector3, half_extents: Vector3) -> Self {
        Self {
            min: center - half_extents,
            max: center + half_extents,
        }
    }

    /// The box that contains both inputs.
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// The box grown by `padding` on every side. Negative padding shrinks it.
    pub fn expanded(self, padding: f32) -> Self {
        Self {
            min: self.min - Vector3::ONE * padding,
            max: self.max + Vector3::ONE * padding,
        }
    }

    /// The centre of the box.
    pub fn center(self) -> Vector3 {
        (self.min + self.max) * 0.5
    }

    /// Half the size of the box on each axis.
    pub fn half_extents(self) -> Vector3 {
        (self.max - self.min) * 0.5
    }

    /// Whether `point` lies in the box, boundary included.
    pub fn contains_point(self, point: Vector3) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
            && point.z >= self.min.z
            && point.z <= self.max.z
    }

    /// Whether two boxes overlap or touch.
    pub fn intersects(self, other: Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }

    /// The entry and exit distances of a ray against the box.
    ///
    /// `direction` must have unit length. The result is `None` when the ray
    /// misses the box. A box behind the origin yields a negative exit
    /// distance.
    pub fn ray_interval(&self, origin: Vector3, direction: Vector3) -> Option<(f32, f32)> {
        let mut enter = f32::NEG_INFINITY;
        let mut exit = f32::INFINITY;
        for axis in 0..3 {
            let (position, dir, low, high) = match axis {
                0 => (origin.x, direction.x, self.min.x, self.max.x),
                1 => (origin.y, direction.y, self.min.y, self.max.y),
                _ => (origin.z, direction.z, self.min.z, self.max.z),
            };
            if dir.abs() <= f32::EPSILON {
                if position < low || position > high {
                    return None;
                }
                continue;
            }
            let inverse = 1.0 / dir;
            let mut near = (low - position) * inverse;
            let mut far = (high - position) * inverse;
            if near > far {
                std::mem::swap(&mut near, &mut far);
            }
            enter = enter.max(near);
            exit = exit.min(far);
            if enter > exit {
                return None;
            }
        }
        Some((enter, exit))
    }
}

impl Default for Aabb {
    fn default() -> Self {
        Self::point(Vector3::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::Aabb;
    use rbx_math::Vector3;

    #[test]
    fn union_and_intersection_are_closed() {
        let a = Aabb::new(Vector3::new(-1.0, -1.0, -1.0), Vector3::new(0.0, 0.0, 0.0));
        let b = Aabb::new(Vector3::ZERO, Vector3::ONE);
        assert!(a.intersects(b));
        assert!(b.intersects(a));
        let c = Aabb::new(Vector3::new(0.001, 0.0, 0.0), Vector3::ONE);
        assert!(!a.intersects(c));
        assert_eq!(a.union(b).min, Vector3::new(-1.0, -1.0, -1.0));
        assert_eq!(a.union(b).max, Vector3::ONE);
    }

    #[test]
    fn ray_hits_box() {
        let boxed = Aabb::new(Vector3::new(-2.0, -1.0, -1.0), Vector3::new(2.0, 1.0, 1.0));
        let (enter, exit) = boxed
            .ray_interval(Vector3::new(0.0, 10.0, 0.0), -Vector3::Y_AXIS)
            .expect("ray points at the box");
        assert!((enter - 9.0).abs() <= 1e-6);
        assert!((exit - 11.0).abs() <= 1e-6);
        let (_, behind_exit) = boxed
            .ray_interval(Vector3::new(10.0, 0.0, 0.0), Vector3::X_AXIS)
            .expect("the ray's line crosses the box behind the origin");
        assert!(behind_exit < 0.0);
    }
}
