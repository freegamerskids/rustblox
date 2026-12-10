use std::ops::{Add, Div, Mul, Sub};

use crate::{Vector2, Vector3};

/// A two-component vector of signed 16-bit integers, matching the engine's `Vector2int16`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Vector2int16 {
    /// X component.
    pub x: i16,
    /// Y component.
    pub y: i16,
}

impl Vector2int16 {
    /// Builds a vector from integer components.
    pub const fn new(x: i16, y: i16) -> Self {
        Self { x, y }
    }

    /// Builds a vector using the engine's number constructor.
    ///
    /// Each component is rounded toward negative infinity, then reduced
    /// modulo 2^16 into the signed 16-bit range: `32768.0` becomes `-32768`
    /// and `-32769.0` becomes `32767`. Non-finite inputs become `0`; the
    /// engine's behaviour for them is not publicly documented.
    pub fn from_f32(x: f32, y: f32) -> Self {
        Self::new(floor_to_i16(x), floor_to_i16(y))
    }

    /// Widens both components to a [`Vector2`].
    pub fn to_vector2(self) -> Vector2 {
        Vector2::new(f32::from(self.x), f32::from(self.y))
    }

    /// Narrows a [`Vector2`] using the same rules as [`Vector2int16::from_f32`].
    pub fn from_vector2(value: Vector2) -> Self {
        Self::from_f32(value.x, value.y)
    }
}

/// A three-component vector of signed 16-bit integers, matching the engine's `Vector3int16`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Vector3int16 {
    /// X component.
    pub x: i16,
    /// Y component.
    pub y: i16,
    /// Z component.
    pub z: i16,
}

impl Vector3int16 {
    /// Builds a vector from integer components.
    pub const fn new(x: i16, y: i16, z: i16) -> Self {
        Self { x, y, z }
    }

    /// Builds a vector using the engine's number constructor.
    ///
    /// Each component is rounded toward negative infinity, then reduced
    /// modulo 2^16 into the signed 16-bit range: `32768.0` becomes `-32768`
    /// and `-32769.0` becomes `32767`. Non-finite inputs become `0`; the
    /// engine's behaviour for them is not publicly documented.
    pub fn from_f32(x: f32, y: f32, z: f32) -> Self {
        Self::new(floor_to_i16(x), floor_to_i16(y), floor_to_i16(z))
    }

    /// Widens all three components to a [`Vector3`].
    pub fn to_vector3(self) -> Vector3 {
        Vector3::new(f32::from(self.x), f32::from(self.y), f32::from(self.z))
    }

    /// Narrows a [`Vector3`] using the same rules as [`Vector3int16::from_f32`].
    pub fn from_vector3(value: Vector3) -> Self {
        Self::from_f32(value.x, value.y, value.z)
    }
}

/// Converts a number to `i16` by rounding toward negative infinity, with
/// two's-complement wrapping for values outside the signed 16-bit range.
fn floor_to_i16(value: f32) -> i16 {
    if value.is_finite() {
        value.floor().rem_euclid(65536.0) as i32 as i16
    } else {
        0
    }
}

/// Converts a number to `i16` by rounding toward zero, with two's-complement
/// wrapping for values outside the signed 16-bit range.
fn trunc_to_i16(value: f32) -> i16 {
    if value.is_finite() {
        value.trunc().rem_euclid(65536.0) as i32 as i16
    } else {
        0
    }
}

/// Integer division rounded toward negative infinity.
///
/// # Panics
///
/// Panics when `divisor` is zero.
fn floor_div_i16(dividend: i16, divisor: i16) -> i16 {
    let dividend = i32::from(dividend);
    let divisor = i32::from(divisor);
    let quotient = dividend / divisor;
    let remainder = dividend % divisor;
    let floored = if remainder != 0 && (remainder < 0) != (divisor < 0) {
        quotient - 1
    } else {
        quotient
    };
    floored as i16
}

macro_rules! vector_int16_ops {
    ($vector:ident, $($field:ident),+) => {
        impl Add for $vector {
            type Output = Self;
            fn add(self, rhs: Self) -> Self {
                Self::new($(self.$field.wrapping_add(rhs.$field)),+)
            }
        }
        impl Sub for $vector {
            type Output = Self;
            fn sub(self, rhs: Self) -> Self {
                Self::new($(self.$field.wrapping_sub(rhs.$field)),+)
            }
        }
        impl Mul for $vector {
            type Output = Self;
            fn mul(self, rhs: Self) -> Self {
                Self::new($(self.$field.wrapping_mul(rhs.$field)),+)
            }
        }
        impl Div for $vector {
            type Output = Self;
            fn div(self, rhs: Self) -> Self {
                Self::new($(floor_div_i16(self.$field, rhs.$field)),+)
            }
        }
        impl Mul<f32> for $vector {
            type Output = Self;
            fn mul(self, rhs: f32) -> Self {
                Self::new($(
                    trunc_to_i16(f32::from(self.$field) * rhs)
                ),+)
            }
        }
        impl Mul<$vector> for f32 {
            type Output = $vector;
            fn mul(self, rhs: $vector) -> $vector {
                rhs * self
            }
        }
        impl Div<f32> for $vector {
            type Output = Self;
            fn div(self, rhs: f32) -> Self {
                assert!(rhs != 0.0, "attempt to divide an int16 vector by zero");
                Self::new($(
                    trunc_to_i16(f32::from(self.$field) / rhs)
                ),+)
            }
        }
    };
}

vector_int16_ops!(Vector2int16, x, y);
vector_int16_ops!(Vector3int16, x, y, z);

#[cfg(test)]
mod tests {
    use super::{Vector2int16, Vector3int16};
    use crate::{Vector2, Vector3};

    #[test]
    fn vector2int16_constructor_and_conversions() {
        assert_eq!(Vector2int16::new(3, 4), Vector2int16 { x: 3, y: 4 });
        assert_eq!(Vector2int16::default(), Vector2int16::new(0, 0));
        assert_eq!(Vector2int16::from_f32(3.0, 4.0), Vector2int16::new(3, 4));
        assert_eq!(Vector2int16::from_f32(1.9, -1.1), Vector2int16::new(1, -2));

        assert_eq!(
            Vector2int16::from_f32(32768.0, -32769.0),
            Vector2int16::new(-32768, 32767)
        );
        assert_eq!(
            Vector2int16::from_f32(65535.0, 70000.0),
            Vector2int16::new(-1, 4464)
        );
        assert_eq!(
            Vector2int16::from_f32(f32::NAN, f32::INFINITY),
            Vector2int16::new(0, 0)
        );

        assert_eq!(Vector2int16::new(1, 2).to_vector2(), Vector2::new(1.0, 2.0));
        assert_eq!(
            Vector2int16::from_vector2(Vector2::new(-1.5, 2.5)),
            Vector2int16::new(-2, 2)
        );
    }

    #[test]
    fn vector2int16_operators_wrap() {
        assert_eq!(
            Vector2int16::new(32767, -32768) + Vector2int16::new(1, -1),
            Vector2int16::new(-32768, 32767)
        );
        assert_eq!(
            Vector2int16::new(-32768, 1) - Vector2int16::new(1, 2),
            Vector2int16::new(32767, -1)
        );
        assert_eq!(
            Vector2int16::new(200, -200) * Vector2int16::new(200, 200),
            Vector2int16::new(-25536, 25536)
        );
    }

    #[test]
    fn vector2int16_division_rounds_floor_for_vectors_and_zero_for_numbers() {
        assert_eq!(
            Vector2int16::new(7, -7) / Vector2int16::new(2, 2),
            Vector2int16::new(3, -4)
        );
        assert_eq!(
            Vector2int16::new(7, -7) / Vector2int16::new(-2, -2),
            Vector2int16::new(-4, 3)
        );
        assert_eq!(
            Vector2int16::new(-32768, 1) / Vector2int16::new(-1, 1),
            Vector2int16::new(-32768, 1)
        );

        assert_eq!(Vector2int16::new(7, -7) / 2.0, Vector2int16::new(3, -3));
        assert_eq!(Vector2int16::new(7, -7) / -2.0, Vector2int16::new(-3, 3));
        assert_eq!(Vector2int16::new(32767, 0) / 0.5, Vector2int16::new(-2, 0));
    }

    #[test]
    fn vector2int16_scalar_multiplication_truncates_and_wraps() {
        assert_eq!(Vector2int16::new(3, -3) * 2.5, Vector2int16::new(7, -7));
        assert_eq!(2.5 * Vector2int16::new(3, -3), Vector2int16::new(7, -7));
        assert_eq!(Vector2int16::new(32767, 0) * 2.0, Vector2int16::new(-2, 0));
    }

    #[test]
    fn vector3int16_constructor_and_conversions() {
        assert_eq!(
            Vector3int16::new(1, 2, 3),
            Vector3int16 { x: 1, y: 2, z: 3 }
        );
        assert_eq!(Vector3int16::default(), Vector3int16::new(0, 0, 0));
        assert_eq!(
            Vector3int16::from_f32(1.9, -1.1, 32768.0),
            Vector3int16::new(1, -2, -32768)
        );
        assert_eq!(
            Vector3int16::new(1, 2, 3).to_vector3(),
            Vector3::new(1.0, 2.0, 3.0)
        );
        assert_eq!(
            Vector3int16::from_vector3(Vector3::new(-1.5, 2.5, 3.0)),
            Vector3int16::new(-2, 2, 3)
        );
    }

    #[test]
    fn vector3int16_operators_wrap() {
        assert_eq!(
            Vector3int16::new(32767, -32768, 1) + Vector3int16::new(1, -1, 1),
            Vector3int16::new(-32768, 32767, 2)
        );
        assert_eq!(
            Vector3int16::new(-32768, 1, 2) - Vector3int16::new(1, 2, 3),
            Vector3int16::new(32767, -1, -1)
        );
        assert_eq!(
            Vector3int16::new(200, -200, 2) * Vector3int16::new(200, 200, 3),
            Vector3int16::new(-25536, 25536, 6)
        );
    }

    #[test]
    fn vector3int16_division_and_scalar_operators() {
        assert_eq!(
            Vector3int16::new(7, -7, 5) / Vector3int16::new(2, 2, 2),
            Vector3int16::new(3, -4, 2)
        );
        assert_eq!(
            Vector3int16::new(7, -7, 5) / 2.0,
            Vector3int16::new(3, -3, 2)
        );
        assert_eq!(
            Vector3int16::new(3, -3, 4) * 2.5,
            Vector3int16::new(7, -7, 10)
        );
        assert_eq!(
            2.5 * Vector3int16::new(3, -3, 4),
            Vector3int16::new(7, -7, 10)
        );
    }
}
