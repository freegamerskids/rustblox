//! A small 3x3 matrix type used for inertia tensors and rotations.
//!
//! The layout is row-major: `rows[row][column]`. A matrix is always stored as
//! nine `f32` values, matching the precision of the rest of the value types.

use std::ops::{Add, Mul, Sub};

use rbx_math::{CFrame, Vector3};

/// A 3x3 matrix of 32-bit floats stored in row-major order.
///
/// Physics uses this type for inertia tensors (symmetric, positive definite
/// for a non-degenerate body) and for the rotation matrices that re-express a
/// part's local tensor in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat3 {
    rows: [[f32; 3]; 3],
}

impl Mat3 {
    /// The zero matrix.
    pub const ZERO: Self = Self {
        rows: [[0.0; 3]; 3],
    };

    /// The identity matrix.
    pub const IDENTITY: Self = Self {
        rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    };

    /// A diagonal matrix with the supplied diagonal entries.
    pub const fn from_diagonal(x: f32, y: f32, z: f32) -> Self {
        Self {
            rows: [[x, 0.0, 0.0], [0.0, y, 0.0], [0.0, 0.0, z]],
        }
    }

    /// A matrix with the supplied rows.
    pub const fn from_rows(row0: [f32; 3], row1: [f32; 3], row2: [f32; 3]) -> Self {
        Self {
            rows: [row0, row1, row2],
        }
    }

    /// A matrix whose three columns are `right`, `up` and `back`.
    ///
    /// These are the local axes of a [`CFrame`] expressed in world space, so
    /// this is the rotation matrix that maps a local vector to world space.
    pub const fn from_columns(right: Vector3, up: Vector3, back: Vector3) -> Self {
        Self {
            rows: [
                [right.x, up.x, back.x],
                [right.y, up.y, back.y],
                [right.z, up.z, back.z],
            ],
        }
    }

    /// The rotation of `frame`: maps a vector from the frame's local space to
    /// world space. The position is ignored.
    pub fn from_cframe(frame: CFrame) -> Self {
        Self::from_columns(frame.right_vector(), frame.up_vector(), frame.look_vector())
            .with_negated_column(2)
    }

    /// The value at `row`, `column`. Rows and columns outside `0..3` return
    /// `0`.
    pub fn at(self, row: usize, column: usize) -> f32 {
        self.rows
            .get(row)
            .and_then(|values| values.get(column))
            .copied()
            .unwrap_or(0.0)
    }

    /// The diagonal entries `(m00, m11, m22)`.
    pub fn diagonal(self) -> Vector3 {
        Vector3::new(self.rows[0][0], self.rows[1][1], self.rows[2][2])
    }

    /// The transpose.
    pub fn transpose(self) -> Self {
        let mut rows = [[0.0; 3]; 3];
        for (row, values) in rows.iter_mut().enumerate() {
            for (column, value) in values.iter_mut().enumerate() {
                *value = self.rows[column][row];
            }
        }
        Self { rows }
    }

    /// The trace `m00 + m11 + m22`.
    pub fn trace(self) -> f32 {
        self.rows[0][0] + self.rows[1][1] + self.rows[2][2]
    }

    /// The determinant.
    pub fn determinant(self) -> f32 {
        let [[a, b, c], [d, e, f], [g, h, i]] = self.rows;
        a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    }

    /// The inverse, or `None` when the matrix is singular.
    pub fn inverse(self) -> Option<Self> {
        let [[a, b, c], [d, e, f], [g, h, i]] = self.rows;
        let cofactor = [
            [e * i - f * h, c * h - b * i, b * f - c * e],
            [f * g - d * i, a * i - c * g, c * d - a * f],
            [d * h - e * g, b * g - a * h, a * e - b * d],
        ];
        let determinant = a * cofactor[0][0] + b * cofactor[1][0] + c * cofactor[2][0];
        if determinant == 0.0 || !determinant.is_finite() {
            return None;
        }
        let inverse = 1.0 / determinant;
        Some(Self {
            rows: [
                [
                    cofactor[0][0] * inverse,
                    cofactor[0][1] * inverse,
                    cofactor[0][2] * inverse,
                ],
                [
                    cofactor[1][0] * inverse,
                    cofactor[1][1] * inverse,
                    cofactor[1][2] * inverse,
                ],
                [
                    cofactor[2][0] * inverse,
                    cofactor[2][1] * inverse,
                    cofactor[2][2] * inverse,
                ],
            ],
        })
    }

    /// The matrix product `self * vector`.
    pub fn mul_vector(self, vector: Vector3) -> Vector3 {
        Vector3::new(
            self.rows[0][0] * vector.x + self.rows[0][1] * vector.y + self.rows[0][2] * vector.z,
            self.rows[1][0] * vector.x + self.rows[1][1] * vector.y + self.rows[1][2] * vector.z,
            self.rows[2][0] * vector.x + self.rows[2][1] * vector.y + self.rows[2][2] * vector.z,
        )
    }

    /// Re-expresses this tensor in a rotated frame: `R * self * Rᵀ`, where `R`
    /// is `rotation`.
    ///
    /// `rotation` must be orthonormal for the physical meaning to hold; the
    /// arithmetic is total for any finite matrix.
    pub fn rotated(self, rotation: Self) -> Self {
        rotation * self * rotation.transpose()
    }

    /// Adds the parallel-axis contribution of a point mass `mass` at `offset`
    /// from the centre of mass: `mass * (|offset|² I - offset offsetᵀ)`.
    ///
    /// This is the term that shifts a body's inertia from its own centre of
    /// mass to another reference point.
    pub fn parallel_axis(mass: f32, offset: Vector3) -> Self {
        let squared = offset.dot(offset);
        Self::from_rows(
            [
                mass * (squared - offset.x * offset.x),
                mass * -offset.x * offset.y,
                mass * -offset.x * offset.z,
            ],
            [
                mass * -offset.y * offset.x,
                mass * (squared - offset.y * offset.y),
                mass * -offset.y * offset.z,
            ],
            [
                mass * -offset.z * offset.x,
                mass * -offset.z * offset.y,
                mass * (squared - offset.z * offset.z),
            ],
        )
    }

    fn with_negated_column(self, column: usize) -> Self {
        let mut rows = self.rows;
        for values in rows.iter_mut() {
            values[column] = -values[column];
        }
        Self { rows }
    }
}

impl Default for Mat3 {
    fn default() -> Self {
        Self::ZERO
    }
}

impl Add for Mat3 {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        let mut rows = [[0.0; 3]; 3];
        for (row, values) in rows.iter_mut().enumerate() {
            for (column, value) in values.iter_mut().enumerate() {
                *value = self.rows[row][column] + rhs.rows[row][column];
            }
        }
        Self { rows }
    }
}

impl Sub for Mat3 {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        let mut rows = [[0.0; 3]; 3];
        for (row, values) in rows.iter_mut().enumerate() {
            for (column, value) in values.iter_mut().enumerate() {
                *value = self.rows[row][column] - rhs.rows[row][column];
            }
        }
        Self { rows }
    }
}

impl Mul<f32> for Mat3 {
    type Output = Self;

    fn mul(self, rhs: f32) -> Self {
        let mut rows = [[0.0; 3]; 3];
        for (row, values) in rows.iter_mut().enumerate() {
            for (column, value) in values.iter_mut().enumerate() {
                *value = self.rows[row][column] * rhs;
            }
        }
        Self { rows }
    }
}

impl Mul<Vector3> for Mat3 {
    type Output = Vector3;

    fn mul(self, rhs: Vector3) -> Vector3 {
        self.mul_vector(rhs)
    }
}

impl Mul for Mat3 {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        let mut rows = [[0.0; 3]; 3];
        for (row, values) in rows.iter_mut().enumerate() {
            for (column, value) in values.iter_mut().enumerate() {
                *value = self.rows[row][0] * rhs.rows[0][column]
                    + self.rows[row][1] * rhs.rows[1][column]
                    + self.rows[row][2] * rhs.rows[2][column];
            }
        }
        Self { rows }
    }
}

#[cfg(test)]
mod tests {
    use super::Mat3;
    use rbx_math::{CFrame, Vector3};

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 1e-5,
            "{actual} is not within 1e-5 of {expected}"
        );
    }

    #[test]
    fn identity_and_multiplication() {
        let m = Mat3::from_rows([1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]);
        assert_eq!(Mat3::IDENTITY * m, m);
        assert_eq!(m * Mat3::IDENTITY, m);
        assert_eq!(m * Vector3::new(1.0, 0.0, 0.0), Vector3::new(1.0, 4.0, 7.0));
    }

    #[test]
    fn inverse_round_trip() {
        let m = Mat3::from_rows([4.0, 7.0, 2.0], [3.0, 6.0, 1.0], [2.0, 5.0, 3.0]);
        let inverse = m.inverse().expect("matrix is invertible");
        let product = m * inverse;
        for row in 0..3 {
            for column in 0..3 {
                let expected = if row == column { 1.0 } else { 0.0 };
                assert_close(product.at(row, column), expected);
            }
        }
        assert!(Mat3::ZERO.inverse().is_none());
    }

    #[test]
    fn rotation_of_cframe_maps_local_axes() {
        let frame = CFrame::angles(0.0, std::f32::consts::FRAC_PI_2, 0.0);
        let rotation = Mat3::from_cframe(frame);
        assert_eq!(rotation * Vector3::X_AXIS, frame.right_vector());
        assert_eq!(rotation * Vector3::Y_AXIS, frame.up_vector());
        assert_eq!(rotation * Vector3::Z_AXIS, frame.look_vector() * -1.0);
    }

    #[test]
    fn parallel_axis_matches_point_mass_formula() {
        let offset = Vector3::new(0.0, 2.0, 0.0);
        let tensor = Mat3::parallel_axis(3.0, offset);
        assert_close(tensor.at(0, 0), 12.0);
        assert_close(tensor.at(2, 2), 12.0);
        assert_close(tensor.at(1, 1), 0.0);
    }
}
