use std::ops::{Add, Div, Mul, Neg, Sub};

/// A two-component vector of 32-bit floats, matching the engine's `Vector2` storage precision.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vector2 {
    /// X component.
    pub x: f32,
    /// Y component.
    pub y: f32,
}

impl Vector2 {
    /// `(0, 0)`.
    pub const ZERO: Self = Self::new(0.0, 0.0);
    /// `(1, 1)`.
    pub const ONE: Self = Self::new(1.0, 1.0);
    /// `(1, 0)`.
    pub const X_AXIS: Self = Self::new(1.0, 0.0);
    /// `(0, 1)`.
    pub const Y_AXIS: Self = Self::new(0.0, 1.0);

    /// The tolerance that [`Vector2::fuzzy_eq`] uses when none is supplied.
    pub const FUZZY_EPSILON: f32 = 1e-5;

    /// Builds a vector from its components.
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// Dot product.
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y
    }

    /// The two-dimensional cross product, a scalar: `x * other.y - y * other.x`.
    ///
    /// It is positive when `other` lies counter-clockwise from `self`, which
    /// is the signed magnitude of the perpendicular Z component.
    pub fn cross(self, rhs: Self) -> f32 {
        self.x * rhs.y - self.y * rhs.x
    }

    /// Euclidean length, `sqrt(x^2 + y^2)`.
    pub fn magnitude(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// A unit vector with the same direction and a magnitude of one.
    ///
    /// A zero vector has a zero magnitude, so every component of its unit
    /// vector is `NaN`; the engine documents that result for the `Unit`
    /// property.
    pub fn unit(self) -> Self {
        self / self.magnitude()
    }

    /// Component-wise absolute value.
    pub fn abs(self) -> Self {
        Self::new(self.x.abs(), self.y.abs())
    }

    /// Component-wise floor (round toward negative infinity).
    pub fn floor(self) -> Self {
        Self::new(self.x.floor(), self.y.floor())
    }

    /// Component-wise ceiling (round toward positive infinity).
    pub fn ceil(self) -> Self {
        Self::new(self.x.ceil(), self.y.ceil())
    }

    /// Component-wise sign: `-1`, `0` or `1`. A `NaN` component yields `0`.
    pub fn sign(self) -> Self {
        Self::new(sign_f32(self.x), sign_f32(self.y))
    }

    /// Angle to `other` in radians, always in `[0, pi]`.
    ///
    /// The cosine is clamped to `[-1, 1]` before `acos`, so rounding cannot
    /// turn a ratio slightly outside that range into `NaN`. A zero-length
    /// input produces `NaN`.
    pub fn angle(self, other: Self) -> f32 {
        let lengths = self.magnitude() * other.magnitude();
        (self.dot(other) / lengths).clamp(-1.0, 1.0).acos()
    }

    /// Signed angle to `other` in radians, in `[-pi, pi]`.
    ///
    /// The sign comes from [`Vector2::cross`]: the result is negative when
    /// `other` lies clockwise from `self`, that is when the cross product is
    /// negative.
    pub fn angle_signed(self, other: Self) -> f32 {
        let angle = self.angle(other);
        if self.cross(other) < 0.0 {
            -angle
        } else {
            angle
        }
    }

    /// Linear interpolation: `self + (goal - self) * alpha`.
    ///
    /// `alpha` is not clamped; values outside `[0, 1]` extrapolate.
    pub fn lerp(self, goal: Self, alpha: f32) -> Self {
        self + (goal - self) * alpha
    }

    /// Component-wise minimum.
    pub fn min(self, other: Self) -> Self {
        Self::new(self.x.min(other.x), self.y.min(other.y))
    }

    /// Component-wise maximum.
    pub fn max(self, other: Self) -> Self {
        Self::new(self.x.max(other.x), self.y.max(other.y))
    }

    /// Component-wise approximate equality with the default tolerance.
    ///
    /// This is the engine's `Vector2:FuzzyEq` method.
    pub fn fuzzy_eq(self, other: Self) -> bool {
        self.fuzzy_eq_with(other, Self::FUZZY_EPSILON)
    }

    /// Component-wise approximate equality with an explicit tolerance.
    ///
    /// Unlike [`crate::Vector3::fuzzy_eq_with`], the engine compares the
    /// absolute component difference against `epsilon` directly:
    /// `|a - b| <= epsilon` for both components. The documented domain is
    /// `0 < epsilon <= 0.1`; this method does not validate it.
    pub fn fuzzy_eq_with(self, other: Self, epsilon: f32) -> bool {
        (self.x - other.x).abs() <= epsilon && (self.y - other.y).abs() <= epsilon
    }
}

/// The sign of a float as `-1`, `0` or `1`; NaN and both zeros yield `0`.
fn sign_f32(value: f32) -> f32 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

macro_rules! vector_ops {
    ($trait:ident, $method:ident, $op:tt) => {
        impl $trait for Vector2 {
            type Output = Self;
            fn $method(self, rhs: Self) -> Self {
                Self::new(self.x $op rhs.x, self.y $op rhs.y)
            }
        }
        impl $trait<f32> for Vector2 {
            type Output = Self;
            fn $method(self, rhs: f32) -> Self {
                Self::new(self.x $op rhs, self.y $op rhs)
            }
        }
        impl $trait<Vector2> for f32 {
            type Output = Vector2;
            fn $method(self, rhs: Vector2) -> Vector2 {
                Vector2::new(self $op rhs.x, self $op rhs.y)
            }
        }
    };
}

vector_ops!(Add, add, +);
vector_ops!(Sub, sub, -);
vector_ops!(Mul, mul, *);
vector_ops!(Div, div, /);

impl Neg for Vector2 {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y)
    }
}

#[cfg(test)]
mod tests {
    use super::Vector2;

    const TOL: f32 = 1e-6;

    fn assert_close(actual: Vector2, expected: Vector2) {
        assert!(
            (actual.x - expected.x).abs() <= TOL && (actual.y - expected.y).abs() <= TOL,
            "{actual:?} is not within {TOL} of {expected:?}"
        );
    }

    fn assert_scalar_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= TOL,
            "{actual} is not within {TOL} of {expected}"
        );
    }

    #[test]
    fn constructors_and_constants() {
        assert_eq!(Vector2::new(3.0, 4.0), Vector2 { x: 3.0, y: 4.0 });
        assert_eq!(Vector2::default(), Vector2::ZERO);
        assert_eq!(Vector2::ZERO, Vector2::new(0.0, 0.0));
        assert_eq!(Vector2::ONE, Vector2::new(1.0, 1.0));
        assert_eq!(Vector2::X_AXIS, Vector2::new(1.0, 0.0));
        assert_eq!(Vector2::Y_AXIS, Vector2::new(0.0, 1.0));
    }

    #[test]
    fn dot_cross_magnitude_and_unit() {
        let v = Vector2::new(3.0, 4.0);
        assert_scalar_close(v.dot(v), 25.0);
        assert_scalar_close(v.magnitude(), 5.0);
        assert_scalar_close(Vector2::ZERO.magnitude(), 0.0);
        assert_close(v.unit(), Vector2::new(0.6, 0.8));
        assert_close(Vector2::new(0.0, 4.0).unit(), Vector2::Y_AXIS);

        let zero_unit = Vector2::ZERO.unit();
        assert!(zero_unit.x.is_nan() && zero_unit.y.is_nan());

        assert_scalar_close(Vector2::X_AXIS.cross(Vector2::Y_AXIS), 1.0);
        assert_scalar_close(Vector2::Y_AXIS.cross(Vector2::X_AXIS), -1.0);
        assert_scalar_close(Vector2::X_AXIS.cross(Vector2::new(2.0, 0.0)), 0.0);
    }

    #[test]
    fn component_rounding_helpers() {
        let v = Vector2::new(-1.5, 2.25);
        assert_eq!(v.abs(), Vector2::new(1.5, 2.25));
        assert_eq!(v.ceil(), Vector2::new(-1.0, 3.0));
        assert_eq!(v.floor(), Vector2::new(-2.0, 2.0));
        assert_eq!(v.sign(), Vector2::new(-1.0, 1.0));
        assert_eq!(Vector2::new(0.0, -3.0).sign(), Vector2::new(0.0, -1.0));
    }

    #[test]
    fn angles_in_radians() {
        assert_scalar_close(
            Vector2::X_AXIS.angle(Vector2::Y_AXIS),
            std::f32::consts::FRAC_PI_2,
        );
        assert_scalar_close(Vector2::X_AXIS.angle(Vector2::X_AXIS), 0.0);
        assert_scalar_close(
            Vector2::X_AXIS.angle(-Vector2::X_AXIS),
            std::f32::consts::PI,
        );

        assert_scalar_close(
            Vector2::X_AXIS.angle_signed(Vector2::Y_AXIS),
            std::f32::consts::FRAC_PI_2,
        );
        assert_scalar_close(
            Vector2::Y_AXIS.angle_signed(Vector2::X_AXIS),
            -std::f32::consts::FRAC_PI_2,
        );
        assert_scalar_close(
            Vector2::Y_AXIS.angle(Vector2::X_AXIS),
            std::f32::consts::FRAC_PI_2,
        );
    }

    #[test]
    fn lerp_is_not_clamped() {
        let start = Vector2::ZERO;
        let goal = Vector2::new(10.0, 20.0);
        assert_eq!(start.lerp(goal, 0.0), start);
        assert_eq!(start.lerp(goal, 0.25), Vector2::new(2.5, 5.0));
        assert_eq!(start.lerp(goal, 1.0), goal);
        assert_eq!(start.lerp(goal, 2.0), Vector2::new(20.0, 40.0));
    }

    #[test]
    fn component_wise_min_and_max() {
        let a = Vector2::new(-1.5, 2.25);
        let b = Vector2::new(0.0, 5.0);
        assert_eq!(a.max(b), Vector2::new(0.0, 5.0));
        assert_eq!(a.min(b), Vector2::new(-1.5, 2.25));
        assert_eq!(a.max(b).max(Vector2::new(3.0, 0.0)), Vector2::new(3.0, 5.0));
        assert_eq!(
            a.min(b).min(Vector2::new(-3.0, 0.0)),
            Vector2::new(-3.0, 0.0)
        );
    }

    #[test]
    fn fuzzy_equality_uses_an_absolute_tolerance() {
        let measured = Vector2::new(1.001, 2.0);
        let exact = Vector2::new(1.0, 2.0);

        assert!(!measured.fuzzy_eq_with(exact, 0.0001));
        assert!(measured.fuzzy_eq_with(exact, 0.01));

        assert!(Vector2::new(1.000_009, 2.000_009).fuzzy_eq(exact));
        assert!(!measured.fuzzy_eq(exact));

        // Unlike Vector3, Vector2 does not scale the tolerance with magnitude.
        assert!(!Vector2::new(20.0, 0.0).fuzzy_eq_with(Vector2::ZERO, 1.0));
        assert!(!Vector2::new(0.0, 0.0).fuzzy_eq_with(Vector2::new(20.0, 0.0), 1.0));
    }

    #[test]
    fn operators_are_component_wise_on_both_sides() {
        let a = Vector2::new(1.0, 2.0);
        let b = Vector2::new(4.0, 5.0);

        assert_eq!(a + b, Vector2::new(5.0, 7.0));
        assert_eq!(b - a, Vector2::new(3.0, 3.0));
        assert_eq!(a * b, Vector2::new(4.0, 10.0));
        assert_eq!(b / a, Vector2::new(4.0, 2.5));

        assert_eq!(a * 2.0, Vector2::new(2.0, 4.0));
        assert_eq!(2.0 * a, Vector2::new(2.0, 4.0));
        assert_eq!(2.0 + a, Vector2::new(3.0, 4.0));
        assert_eq!(2.0 - a, Vector2::new(1.0, 0.0));
        assert_eq!(2.0 / Vector2::new(1.0, 4.0), Vector2::new(2.0, 0.5));
        assert_eq!(-a, Vector2::new(-1.0, -2.0));
    }
}
