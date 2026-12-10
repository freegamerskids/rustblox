use crate::{CFrame, Vector3, Vector3int16};

/// A half-line from `origin` along `direction`; `direction` is not normalized.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ray {
    /// Start point.
    pub origin: Vector3,
    /// Direction and length.
    pub direction: Vector3,
}

impl Ray {
    /// Builds a ray from its origin and direction.
    pub const fn new(origin: Vector3, direction: Vector3) -> Self {
        Self { origin, direction }
    }

    /// A copy of the ray whose direction has length one.
    ///
    /// This is the engine's `Ray.Unit` property. A zero-length direction has
    /// no unit vector, so every component of the result is `NaN`.
    pub fn unit(self) -> Self {
        Self {
            origin: self.origin,
            direction: self.direction.unit(),
        }
    }

    /// The point on the ray nearest to `point`.
    ///
    /// The point is projected onto the infinite line through the origin and
    /// clamped to the forward half-line, so a point behind the origin maps to
    /// the origin. The direction does not need to be a unit vector: its
    /// length is accounted for in the projection. A zero direction leaves the
    /// result undefined.
    pub fn closest_point(self, point: Vector3) -> Vector3 {
        let offset = point - self.origin;
        let length_squared = self.direction.dot(self.direction);
        let distance_along = offset.dot(self.direction) / length_squared;
        self.origin + self.direction * distance_along.max(0.0)
    }

    /// The distance from `point` to [`Ray::closest_point`] of the ray.
    ///
    /// A point behind the origin is measured from the origin. A zero
    /// direction leaves the result undefined.
    pub fn distance(self, point: Vector3) -> f32 {
        (point - self.closest_point(point)).magnitude()
    }
}

/// An axis-aligned box given by its minimum and maximum corners.
///
/// The corners are stored exactly as supplied. A component of [`Region3::size`]
/// is negative when the corresponding minimum exceeds the maximum.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Region3 {
    /// Minimum corner.
    pub min: Vector3,
    /// Maximum corner.
    pub max: Vector3,
}

impl Region3 {
    /// Builds a region from its corners, stored as given.
    pub const fn new(min: Vector3, max: Vector3) -> Self {
        Self { min, max }
    }

    /// The frame at the center of the region, with no rotation.
    ///
    /// The position is `(min + max) / 2`; the rotation is always the identity
    /// because a region is axis-aligned.
    pub fn cframe(self) -> CFrame {
        CFrame::from_position((self.min + self.max) / 2.0)
    }

    /// The size of the region, `max - min`.
    ///
    /// Components may be negative when the bounds were supplied in the
    /// opposite order.
    pub fn size(self) -> Vector3 {
        self.max - self.min
    }

    /// Expands the region outward onto a grid with the given cell size.
    ///
    /// Each minimum component is rounded down to a multiple of `resolution`
    /// and each maximum component is rounded up, so the result contains the
    /// original region and is aligned to a `resolution` grid. `resolution`
    /// must be positive; zero or negative resolutions are undefined.
    pub fn expand_to_grid(self, resolution: f32) -> Self {
        Self {
            min: Vector3::new(
                (self.min.x / resolution).floor() * resolution,
                (self.min.y / resolution).floor() * resolution,
                (self.min.z / resolution).floor() * resolution,
            ),
            max: Vector3::new(
                (self.max.x / resolution).ceil() * resolution,
                (self.max.y / resolution).ceil() * resolution,
                (self.max.z / resolution).ceil() * resolution,
            ),
        }
    }
}

/// An axis-aligned integer box given by its minimum and maximum corners.
///
/// The public engine documentation defines only the two stored bounds and the
/// constructor; center and size are computed by callers from the bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Region3int16 {
    /// Minimum corner.
    pub min: Vector3int16,
    /// Maximum corner.
    pub max: Vector3int16,
}

impl Region3int16 {
    /// Builds a region from its corners, stored as given.
    pub const fn new(min: Vector3int16, max: Vector3int16) -> Self {
        Self { min, max }
    }
}

/// One face of a box, standing in for the engine's `NormalId` enum.
///
/// The reflection enum database is not wired into `rbx-math` yet, so this
/// crate defines the six values locally with the same names and directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NormalId {
    /// The face whose normal points along `+X`.
    Right,
    /// The face whose normal points along `+Y`.
    Top,
    /// The face whose normal points along `+Z`.
    Back,
    /// The face whose normal points along `-X`.
    Left,
    /// The face whose normal points along `-Y`.
    Bottom,
    /// The face whose normal points along `-Z`.
    Front,
}

impl NormalId {
    /// The coordinate axis that this face's normal lies along.
    pub const fn axis(self) -> Axis {
        match self {
            Self::Right | Self::Left => Axis::X,
            Self::Top | Self::Bottom => Axis::Y,
            Self::Back | Self::Front => Axis::Z,
        }
    }
}

/// One coordinate axis, standing in for the engine's `Axis` enum.
///
/// The reflection enum database is not wired into `rbx-math` yet, so this
/// crate defines the three values locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// The X axis.
    X,
    /// The Y axis.
    Y,
    /// The Z axis.
    Z,
}

/// A set of the six faces of a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Faces {
    /// +X face.
    pub right: bool,
    /// +Y face.
    pub top: bool,
    /// +Z face.
    pub back: bool,
    /// -X face.
    pub left: bool,
    /// -Y face.
    pub bottom: bool,
    /// -Z face.
    pub front: bool,
}

impl Faces {
    /// Builds a face set from the listed faces.
    ///
    /// Every other face is `false`. Repeated faces are harmless, and an empty
    /// list produces the all-`false` set, matching `Faces.new()` with no
    /// arguments.
    pub fn new(normal_ids: impl IntoIterator<Item = NormalId>) -> Self {
        let mut faces = Self::default();
        for normal_id in normal_ids {
            match normal_id {
                NormalId::Right => faces.right = true,
                NormalId::Top => faces.top = true,
                NormalId::Back => faces.back = true,
                NormalId::Left => faces.left = true,
                NormalId::Bottom => faces.bottom = true,
                NormalId::Front => faces.front = true,
            }
        }
        faces
    }
}

/// A set of the three coordinate axes.
///
/// Each enabled axis stands for both of its faces: `X` covers `Left` and
/// `Right`, `Y` covers `Bottom` and `Top`, and `Z` covers `Front` and `Back`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Axes {
    /// X axis.
    pub x: bool,
    /// Y axis.
    pub y: bool,
    /// Z axis.
    pub z: bool,
}

impl Axes {
    /// Builds an axis set from the listed axes.
    ///
    /// Every other axis is `false`. Repeated axes are harmless, and an empty
    /// list produces the all-`false` set, matching `Axes.new()` with no
    /// arguments.
    pub fn new(axes: impl IntoIterator<Item = Axis>) -> Self {
        let mut result = Self::default();
        for axis in axes {
            match axis {
                Axis::X => result.x = true,
                Axis::Y => result.y = true,
                Axis::Z => result.z = true,
            }
        }
        result
    }

    /// Builds an axis set from face identifiers.
    ///
    /// Each face enables the axis of its normal, so opposite faces enable the
    /// same axis. This is the `Axes.new` form that accepts `NormalId` values
    /// in addition to `Axis` values.
    pub fn from_normal_ids(normal_ids: impl IntoIterator<Item = NormalId>) -> Self {
        Self::new(normal_ids.into_iter().map(NormalId::axis))
    }
}

#[cfg(test)]
mod tests {
    use super::{Axes, Axis, Faces, NormalId, Ray, Region3, Region3int16};
    use crate::{Vector3, Vector3int16};

    const TOLERANCE: f32 = 1e-5;

    #[track_caller]
    fn assert_approx(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= TOLERANCE,
            "expected {expected}, got {actual}"
        );
    }

    #[track_caller]
    fn assert_vector_approx(actual: Vector3, expected: Vector3) {
        assert_approx(actual.x, expected.x);
        assert_approx(actual.y, expected.y);
        assert_approx(actual.z, expected.z);
    }

    #[test]
    fn ray_unit_normalizes_only_the_direction() {
        let ray = Ray::new(Vector3::new(1.0, 2.0, 3.0), Vector3::new(10.0, 0.0, 0.0));
        let unit = ray.unit();
        assert_eq!(unit.origin, ray.origin);
        assert_vector_approx(unit.direction, Vector3::X_AXIS);
        assert_approx(unit.direction.magnitude(), 1.0);

        let undefined = Ray::new(Vector3::new(1.0, 2.0, 3.0), Vector3::ZERO).unit();
        assert!(undefined.direction.x.is_nan());
        assert!(undefined.direction.y.is_nan());
        assert!(undefined.direction.z.is_nan());
    }

    #[test]
    fn ray_closest_point_projects_onto_the_forward_half_line() {
        let ray = Ray::new(Vector3::ZERO, Vector3::new(10.0, 0.0, 0.0));
        assert_vector_approx(
            ray.closest_point(Vector3::new(4.0, 3.0, 0.0)),
            Vector3::new(4.0, 0.0, 0.0),
        );
        assert_eq!(
            ray.closest_point(Vector3::new(-5.0, 2.0, 0.0)),
            Vector3::ZERO
        );

        let unit = ray.unit();
        assert_vector_approx(
            unit.closest_point(Vector3::new(-5.0, 2.0, 0.0)),
            Vector3::ZERO,
        );
        assert_vector_approx(
            unit.closest_point(Vector3::new(4.0, 3.0, 0.0)),
            Vector3::new(4.0, 0.0, 0.0),
        );
    }

    #[test]
    fn ray_distance_measures_to_the_closest_point() {
        let ray = Ray::new(Vector3::ZERO, Vector3::new(10.0, 0.0, 0.0));
        assert_approx(ray.distance(Vector3::new(4.0, 3.0, 0.0)), 3.0);
        assert_approx(ray.distance(Vector3::new(4.0, 0.0, 0.0)), 0.0);
        assert_approx(ray.distance(Vector3::new(-5.0, 2.0, 0.0)), 29.0_f32.sqrt());
    }

    #[test]
    fn region3_exposes_center_size_and_negative_extents() {
        assert_eq!(Region3::default().size(), Vector3::ZERO);

        let region = Region3::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(4.0, 2.0, 6.0));
        assert_eq!(region.size(), Vector3::new(4.0, 2.0, 6.0));
        let center = region.cframe();
        assert_eq!(center.position(), Vector3::new(2.0, 1.0, 3.0));
        assert_eq!(center.right_vector(), Vector3::X_AXIS);
        assert_eq!(center.up_vector(), Vector3::Y_AXIS);
        assert_eq!(center.look_vector(), -Vector3::Z_AXIS);

        let reversed = Region3::new(Vector3::new(4.0, 2.0, 6.0), Vector3::ZERO);
        assert_eq!(reversed.size(), Vector3::new(-4.0, -2.0, -6.0));
        assert_eq!(reversed.cframe().position(), center.position());
    }

    #[test]
    fn region3_expands_outward_onto_the_grid() {
        let region = Region3::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(4.0, 2.0, 6.0));
        assert_eq!(
            region.expand_to_grid(2.0),
            Region3::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(4.0, 2.0, 6.0))
        );
        assert_eq!(
            region.expand_to_grid(4.0),
            Region3::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(4.0, 4.0, 8.0))
        );

        let region = Region3::new(Vector3::new(-1.5, 2.2, -0.1), Vector3::new(3.1, 4.0, 5.5));
        let expanded = region.expand_to_grid(2.0);
        assert_vector_approx(expanded.min, Vector3::new(-2.0, 2.0, -2.0));
        assert_vector_approx(expanded.max, Vector3::new(4.0, 4.0, 6.0));
    }

    #[test]
    fn region3int16_keeps_the_bounds_as_supplied() {
        let region = Region3int16::new(Vector3int16::new(0, 0, -3), Vector3int16::new(4, 4, 4));
        assert_eq!(region.min, Vector3int16::new(0, 0, -3));
        assert_eq!(region.max, Vector3int16::new(4, 4, 4));
        assert_eq!(
            Region3int16::default(),
            Region3int16::new(Vector3int16::new(0, 0, 0), Vector3int16::new(0, 0, 0),)
        );
    }

    #[test]
    fn faces_new_sets_only_the_listed_faces() {
        let faces = Faces::new([NormalId::Top, NormalId::Left]);
        assert!(faces.top);
        assert!(faces.left);
        assert!(!faces.right);
        assert!(!faces.bottom);
        assert!(!faces.back);
        assert!(!faces.front);

        let none: [NormalId; 0] = [];
        assert_eq!(Faces::new(none), Faces::default());
        assert_eq!(
            Faces::new([NormalId::Front, NormalId::Front]),
            Faces::new([NormalId::Front])
        );
    }

    #[test]
    fn normal_id_axis_mapping_pairs_opposite_faces() {
        assert_eq!(NormalId::Right.axis(), Axis::X);
        assert_eq!(NormalId::Left.axis(), Axis::X);
        assert_eq!(NormalId::Top.axis(), Axis::Y);
        assert_eq!(NormalId::Bottom.axis(), Axis::Y);
        assert_eq!(NormalId::Back.axis(), Axis::Z);
        assert_eq!(NormalId::Front.axis(), Axis::Z);
    }

    #[test]
    fn axes_new_accepts_axes_and_normal_ids() {
        let axes = Axes::new([Axis::X, Axis::Z]);
        assert!(axes.x);
        assert!(!axes.y);
        assert!(axes.z);

        let none: [Axis; 0] = [];
        assert_eq!(Axes::new(none), Axes::default());

        let axes = Axes::from_normal_ids([NormalId::Top, NormalId::Right]);
        assert_eq!(
            axes,
            Axes {
                x: true,
                y: true,
                z: false,
            }
        );
    }
}
