use std::ops::{Add, Div, Mul, Neg, Sub};

/// A three-component vector of 32-bit floats, matching the engine's `Vector3` storage precision.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vector3 {
    /// X component.
    pub x: f32,
    /// Y component.
    pub y: f32,
    /// Z component.
    pub z: f32,
}

impl Vector3 {
    /// `(0, 0, 0)`.
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0);
    /// `(1, 1, 1)`.
    pub const ONE: Self = Self::new(1.0, 1.0, 1.0);
    /// `(1, 0, 0)`.
    pub const X_AXIS: Self = Self::new(1.0, 0.0, 0.0);
    /// `(0, 1, 0)`.
    pub const Y_AXIS: Self = Self::new(0.0, 1.0, 0.0);
    /// `(0, 0, 1)`.
    pub const Z_AXIS: Self = Self::new(0.0, 0.0, 1.0);

    /// The tolerance that [`Vector3::fuzzy_eq`] uses when none is supplied.
    pub const FUZZY_EPSILON: f32 = 1e-5;

    /// Builds a vector from its components.
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    /// Dot product.
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z
    }

    /// Right-handed cross product.
    pub fn cross(self, rhs: Self) -> Self {
        Self::new(
            self.y * rhs.z - self.z * rhs.y,
            self.z * rhs.x - self.x * rhs.z,
            self.x * rhs.y - self.y * rhs.x,
        )
    }

    /// Euclidean length, `sqrt(x^2 + y^2 + z^2)`.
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
        Self::new(self.x.abs(), self.y.abs(), self.z.abs())
    }

    /// Component-wise floor (round toward negative infinity).
    pub fn floor(self) -> Self {
        Self::new(self.x.floor(), self.y.floor(), self.z.floor())
    }

    /// Component-wise ceiling (round toward positive infinity).
    pub fn ceil(self) -> Self {
        Self::new(self.x.ceil(), self.y.ceil(), self.z.ceil())
    }

    /// Component-wise sign: `-1`, `0` or `1`. A `NaN` component yields `0`.
    pub fn sign(self) -> Self {
        Self::new(sign_f32(self.x), sign_f32(self.y), sign_f32(self.z))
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
    /// The magnitude is [`Vector3::angle`]; `axis` only picks the sign. The
    /// result is negative when `self.cross(other)` points against `axis`, so
    /// the sign follows the right-hand rule. Parallel vectors have a zero
    /// cross product and therefore take the positive sign.
    pub fn angle_signed(self, other: Self, axis: Self) -> f32 {
        let angle = self.angle(other);
        if self.cross(other).dot(axis) < 0.0 {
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
        Self::new(
            self.x.min(other.x),
            self.y.min(other.y),
            self.z.min(other.z),
        )
    }

    /// Component-wise maximum.
    pub fn max(self, other: Self) -> Self {
        Self::new(
            self.x.max(other.x),
            self.y.max(other.y),
            self.z.max(other.z),
        )
    }

    /// Component-wise approximate equality with the default tolerance.
    ///
    /// This is the engine's `FuzzyEq` method (also exposed there as
    /// `isClose`). See [`Vector3::fuzzy_eq_with`] for the comparison rule.
    pub fn fuzzy_eq(self, other: Self) -> bool {
        self.fuzzy_eq_with(other, Self::FUZZY_EPSILON)
    }

    /// Component-wise approximate equality with an explicit tolerance.
    ///
    /// A component pair passes when either the two component floats are
    /// exactly equal or `|a - b| <= (|a| + 1) * epsilon`, where `a` is this
    /// vector's component. The tolerance therefore grows with the receiver's
    /// component magnitude and the comparison is not symmetric. The engine
    /// requires a small positive tolerance; this method does not validate it.
    pub fn fuzzy_eq_with(self, other: Self, epsilon: f32) -> bool {
        fuzzy_eq_f32(self.x, other.x, epsilon)
            && fuzzy_eq_f32(self.y, other.y, epsilon)
            && fuzzy_eq_f32(self.z, other.z, epsilon)
    }

    /// Component-wise floor division, the engine's `//` operator for vectors:
    /// `(self / rhs).floor()`.
    pub fn floor_div(self, rhs: Self) -> Self {
        Self::new(
            (self.x / rhs.x).floor(),
            (self.y / rhs.y).floor(),
            (self.z / rhs.z).floor(),
        )
    }

    /// Component-wise floor division by a number: `(self / rhs).floor()`.
    pub fn floor_div_scalar(self, rhs: f32) -> Self {
        Self::new(
            (self.x / rhs).floor(),
            (self.y / rhs).floor(),
            (self.z / rhs).floor(),
        )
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

/// One component of the engine's fuzzy equality test.
fn fuzzy_eq_f32(a: f32, b: f32, epsilon: f32) -> bool {
    a == b || (a - b).abs() <= (a.abs() + 1.0) * epsilon
}

macro_rules! vector_ops {
    ($trait:ident, $method:ident, $op:tt) => {
        impl $trait for Vector3 {
            type Output = Self;
            fn $method(self, rhs: Self) -> Self {
                Self::new(self.x $op rhs.x, self.y $op rhs.y, self.z $op rhs.z)
            }
        }
        impl $trait<f32> for Vector3 {
            type Output = Self;
            fn $method(self, rhs: f32) -> Self {
                Self::new(self.x $op rhs, self.y $op rhs, self.z $op rhs)
            }
        }
        impl $trait<Vector3> for f32 {
            type Output = Vector3;
            fn $method(self, rhs: Vector3) -> Vector3 {
                Vector3::new(self $op rhs.x, self $op rhs.y, self $op rhs.z)
            }
        }
    };
}

vector_ops!(Add, add, +);
vector_ops!(Sub, sub, -);
vector_ops!(Mul, mul, *);
vector_ops!(Div, div, /);

impl Neg for Vector3 {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

#[cfg(test)]
mod tests {
    use super::Vector3;

    const TOL: f32 = 1e-6;

    fn assert_close(actual: Vector3, expected: Vector3) {
        assert!(
            (actual.x - expected.x).abs() <= TOL
                && (actual.y - expected.y).abs() <= TOL
                && (actual.z - expected.z).abs() <= TOL,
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
        assert_eq!(
            Vector3::new(1.0, 2.0, 3.0),
            Vector3 {
                x: 1.0,
                y: 2.0,
                z: 3.0
            }
        );
        assert_eq!(Vector3::default(), Vector3::ZERO);
        assert_eq!(Vector3::ZERO, Vector3::new(0.0, 0.0, 0.0));
        assert_eq!(Vector3::ONE, Vector3::new(1.0, 1.0, 1.0));
        assert_eq!(Vector3::X_AXIS, Vector3::new(1.0, 0.0, 0.0));
        assert_eq!(Vector3::Y_AXIS, Vector3::new(0.0, 1.0, 0.0));
        assert_eq!(Vector3::Z_AXIS, Vector3::new(0.0, 0.0, 1.0));
    }

    #[test]
    fn dot_and_cross_products() {
        let a = Vector3::new(1.0, 2.0, 3.0);
        let b = Vector3::new(4.0, 5.0, 6.0);
        assert_scalar_close(a.dot(b), 32.0);

        assert_eq!(Vector3::X_AXIS.cross(Vector3::Y_AXIS), Vector3::Z_AXIS);
        assert_eq!(Vector3::Y_AXIS.cross(Vector3::X_AXIS), -Vector3::Z_AXIS);
        assert_eq!(Vector3::X_AXIS.cross(Vector3::X_AXIS), Vector3::ZERO);
        assert_eq!(
            Vector3::X_AXIS.cross(Vector3::new(2.0, 0.0, 0.0)),
            Vector3::ZERO
        );
    }

    #[test]
    fn magnitude_and_unit() {
        assert_scalar_close(Vector3::new(2.0, 3.0, 6.0).magnitude(), 7.0);
        assert_scalar_close(Vector3::new(3.0, 4.0, 0.0).magnitude(), 5.0);
        assert_scalar_close(Vector3::ZERO.magnitude(), 0.0);

        assert_close(
            Vector3::new(0.0, 0.0, 10.0).unit(),
            Vector3::new(0.0, 0.0, 1.0),
        );
        assert_close(
            Vector3::new(3.0, 4.0, 0.0).unit(),
            Vector3::new(0.6, 0.8, 0.0),
        );

        let zero_unit = Vector3::ZERO.unit();
        assert!(zero_unit.x.is_nan() && zero_unit.y.is_nan() && zero_unit.z.is_nan());
    }

    #[test]
    fn component_rounding_helpers() {
        let v = Vector3::new(-1.5, 2.25, 0.0);
        assert_eq!(v.abs(), Vector3::new(1.5, 2.25, 0.0));
        assert_eq!(v.ceil(), Vector3::new(-1.0, 3.0, 0.0));
        assert_eq!(v.floor(), Vector3::new(-2.0, 2.0, 0.0));
        assert_eq!(v.sign(), Vector3::new(-1.0, 1.0, 0.0));
        assert_eq!(
            Vector3::new(0.0, -3.0, 8.0).sign(),
            Vector3::new(0.0, -1.0, 1.0)
        );
    }

    #[test]
    fn angles_in_radians() {
        assert_scalar_close(
            Vector3::X_AXIS.angle(Vector3::Y_AXIS),
            std::f32::consts::FRAC_PI_2,
        );
        assert_scalar_close(Vector3::X_AXIS.angle(Vector3::X_AXIS), 0.0);
        assert_scalar_close(
            Vector3::X_AXIS.angle(-Vector3::X_AXIS),
            std::f32::consts::PI,
        );
        assert_scalar_close(
            Vector3::new(1.0, 1.0, 0.0).angle(Vector3::X_AXIS),
            std::f32::consts::FRAC_PI_4,
        );

        assert_scalar_close(
            Vector3::X_AXIS.angle_signed(Vector3::Y_AXIS, Vector3::Z_AXIS),
            std::f32::consts::FRAC_PI_2,
        );
        assert_scalar_close(
            Vector3::Y_AXIS.angle_signed(Vector3::X_AXIS, Vector3::Z_AXIS),
            -std::f32::consts::FRAC_PI_2,
        );
        assert_scalar_close(
            Vector3::X_AXIS.angle_signed(Vector3::Y_AXIS, -Vector3::Z_AXIS),
            -std::f32::consts::FRAC_PI_2,
        );
    }

    #[test]
    fn lerp_is_not_clamped() {
        let start = Vector3::ZERO;
        let goal = Vector3::new(10.0, 20.0, 30.0);
        assert_eq!(start.lerp(goal, 0.0), start);
        assert_eq!(start.lerp(goal, 0.5), Vector3::new(5.0, 10.0, 15.0));
        assert_eq!(start.lerp(goal, 1.0), goal);
        assert_eq!(start.lerp(goal, 2.0), Vector3::new(20.0, 40.0, 60.0));
    }

    #[test]
    fn component_wise_min_and_max() {
        let a = Vector3::new(-1.5, 2.25, 0.0);
        let b = Vector3::new(0.0, 5.0, -1.0);
        assert_eq!(a.max(b), Vector3::new(0.0, 5.0, 0.0));
        assert_eq!(a.min(b), Vector3::new(-1.5, 2.25, -1.0));
        assert_eq!(
            a.max(b).max(Vector3::new(3.0, 0.0, 0.0)),
            Vector3::new(3.0, 5.0, 0.0)
        );
        assert_eq!(
            a.min(b).min(Vector3::new(-3.0, 0.0, 0.0)),
            Vector3::new(-3.0, 0.0, -1.0)
        );
    }

    #[test]
    fn fuzzy_equality_uses_a_scaled_tolerance() {
        let measured = Vector3::new(1.001, 2.0, 3.0);
        let exact = Vector3::new(1.0, 2.0, 3.0);

        assert!(!measured.fuzzy_eq_with(exact, 0.0001));
        assert!(measured.fuzzy_eq_with(exact, 0.01));

        assert!(Vector3::new(1.000_001, 2.0, 3.0).fuzzy_eq(exact));
        assert!(!Vector3::new(1.000_001, 2.0, 3.0).fuzzy_eq_with(exact, 1e-8));

        // The reported engine formula scales with the receiver's component.
        assert!(Vector3::new(1.0, 2.0, 1.0).fuzzy_eq_with(Vector3::new(1.0, 1.0, 1.0), 0.5));
        assert!(
            Vector3::new(100.0, 100.0, 100.0)
                .fuzzy_eq_with(Vector3::new(1000.0, 1000.0, 1000.0), 10.0)
        );

        // ... and is therefore asymmetric.
        assert!(Vector3::new(20.0, 0.0, 0.0).fuzzy_eq_with(Vector3::ZERO, 1.0));
        assert!(!Vector3::ZERO.fuzzy_eq_with(Vector3::new(20.0, 0.0, 0.0), 1.0));
    }

    #[test]
    fn fuzzy_equality_and_nan() {
        let nan = Vector3::new(f32::NAN, 0.0, 0.0);
        assert!(!nan.fuzzy_eq(nan));
        assert!(!nan.fuzzy_eq(Vector3::ZERO));
        assert!(!Vector3::ZERO.fuzzy_eq(nan));
    }

    #[test]
    fn floor_division() {
        let a = Vector3::new(7.0, -7.0, 5.0);
        let b = Vector3::new(2.0, 2.0, 2.0);
        assert_eq!(a.floor_div(b), Vector3::new(3.0, -4.0, 2.0));
        assert_eq!(a.floor_div_scalar(2.0), Vector3::new(3.0, -4.0, 2.0));
        assert_eq!(
            Vector3::new(-1.0, 1.0, -1.0).floor_div_scalar(-2.0),
            Vector3::new(0.0, -1.0, 0.0)
        );
    }

    #[test]
    fn operators_are_component_wise_on_both_sides() {
        let a = Vector3::new(1.0, 2.0, 3.0);
        let b = Vector3::new(4.0, 5.0, 6.0);

        assert_eq!(a + b, Vector3::new(5.0, 7.0, 9.0));
        assert_eq!(b - a, Vector3::new(3.0, 3.0, 3.0));
        assert_eq!(a * b, Vector3::new(4.0, 10.0, 18.0));
        assert_eq!(b / a, Vector3::new(4.0, 2.5, 2.0));

        assert_eq!(a * 2.0, Vector3::new(2.0, 4.0, 6.0));
        assert_eq!(2.0 * a, Vector3::new(2.0, 4.0, 6.0));
        assert_eq!(2.0 + a, Vector3::new(3.0, 4.0, 5.0));
        assert_eq!(2.0 - a, Vector3::new(1.0, 0.0, -1.0));
        assert_eq!(
            2.0 / Vector3::new(1.0, 2.0, 4.0),
            Vector3::new(2.0, 1.0, 0.5)
        );
        assert_eq!(-a, Vector3::new(-1.0, -2.0, -3.0));
    }
}
