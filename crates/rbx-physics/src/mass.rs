//! Mass properties integrated from triangle-faced solids.
//!
//! Volume, first moment and second moment are accumulated as signed
//! tetrahedra with the origin as apex, following the divergence theorem. The
//! same code serves the convex hull of [`crate::ConvexHull`] and the triangle
//! mesh of [`crate::TriangleMesh`], so both report mass, centre of mass and
//! inertia from the solid their faces bound.

use rbx_math::Vector3;

use crate::mat3::Mat3;

/// The volume, centroid and inertia of one or more solids.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MassProperties {
    /// Solid volume in studs³.
    pub volume: f32,
    /// Centroid in the frame the triangles were supplied in.
    pub center_of_mass: Vector3,
    /// Inertia tensor about `center_of_mass` for a body of mass `1`.
    pub inertia_per_unit_mass: Mat3,
}

/// A running signed-tetrahedron integral.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MassIntegral {
    volume: f64,
    first: [f64; 3],
    second: [[f64; 3]; 3],
}

impl MassIntegral {
    /// An empty integral.
    pub(crate) fn new() -> Self {
        Self {
            volume: 0.0,
            first: [0.0; 3],
            second: [[0.0; 3]; 3],
        }
    }

    /// Adds the tetrahedron `(origin, a, b, c)` with the winding of the
    /// triangle `(a, b, c)`.
    pub(crate) fn add_triangle(&mut self, a: Vector3, b: Vector3, c: Vector3) {
        let a = [f64::from(a.x), f64::from(a.y), f64::from(a.z)];
        let b = [f64::from(b.x), f64::from(b.y), f64::from(b.z)];
        let c = [f64::from(c.x), f64::from(c.y), f64::from(c.z)];
        let cross = [
            b[1] * c[2] - b[2] * c[1],
            b[2] * c[0] - b[0] * c[2],
            b[0] * c[1] - b[1] * c[0],
        ];
        let six_volume = a[0] * cross[0] + a[1] * cross[1] + a[2] * cross[2];
        let volume = six_volume / 6.0;
        if !volume.is_finite() {
            return;
        }
        let sum = [a[0] + b[0] + c[0], a[1] + b[1] + c[1], a[2] + b[2] + c[2]];
        self.volume += volume;
        for axis in 0..3 {
            self.first[axis] += volume * sum[axis] * 0.25;
        }
        // ∫ x xᵀ dV over the tetrahedron (origin, a, b, c):
        // V/20 · (a aᵀ + b bᵀ + c cᵀ + s sᵀ), s = a + b + c.
        let factor = volume / 20.0;
        for row in 0..3 {
            for column in 0..3 {
                self.second[row][column] += factor
                    * (a[row] * a[column]
                        + b[row] * b[column]
                        + c[row] * c[column]
                        + sum[row] * sum[column]);
            }
        }
    }

    /// The finished properties, or `None` when the faces enclose no volume.
    ///
    /// A negative total volume is treated as reversed winding: its magnitude
    /// is used and the moments are sign-flipped with it.
    pub(crate) fn finish(self) -> Option<MassProperties> {
        let mut volume = self.volume;
        let mut first = self.first;
        let mut second = self.second;
        if !volume.is_finite() {
            return None;
        }
        if volume < 0.0 {
            volume = -volume;
            for value in &mut first {
                *value = -*value;
            }
            for row in &mut second {
                for value in row {
                    *value = -*value;
                }
            }
        }
        if volume <= 1e-12 {
            return None;
        }
        let center = Vector3::new(
            (first[0] / volume) as f32,
            (first[1] / volume) as f32,
            (first[2] / volume) as f32,
        );
        // C = ∫ x xᵀ dV / V is the unit-density second moment about the
        // origin. The inertia about the origin is trace(C)·I - C; the
        // parallel-axis theorem moves it to the centroid.
        let mut covariance = [[0.0_f32; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                covariance[row][column] = (second[row][column] / volume) as f32;
            }
        }
        let trace = covariance[0][0] + covariance[1][1] + covariance[2][2];
        let mut inertia = Mat3::from_rows(
            [
                trace - covariance[0][0],
                -covariance[0][1],
                -covariance[0][2],
            ],
            [
                -covariance[1][0],
                trace - covariance[1][1],
                -covariance[1][2],
            ],
            [
                -covariance[2][0],
                -covariance[2][1],
                trace - covariance[2][2],
            ],
        );
        inertia = inertia - Mat3::parallel_axis(1.0, center);
        // A numerical negative eigenvalue would make the inverse unusable.
        if !(0..3).all(|axis| inertia.at(axis, axis).is_finite()) {
            return None;
        }
        Some(MassProperties {
            volume: volume as f32,
            center_of_mass: center,
            inertia_per_unit_mass: inertia,
        })
    }
}

/// Combines piece properties into one body of mass `1`.
///
/// Pieces are weighted by volume, so an overlapping decomposition counts each
/// piece separately. The returned tensor is about the combined centroid.
pub(crate) fn combine(pieces: &[MassProperties]) -> Option<MassProperties> {
    let mut volume = 0.0_f64;
    let mut center = [0.0_f64; 3];
    for piece in pieces {
        if !(piece.volume.is_finite() && piece.volume > 0.0) {
            continue;
        }
        let piece_volume = f64::from(piece.volume);
        volume += piece_volume;
        center[0] += piece_volume * f64::from(piece.center_of_mass.x);
        center[1] += piece_volume * f64::from(piece.center_of_mass.y);
        center[2] += piece_volume * f64::from(piece.center_of_mass.z);
    }
    if volume <= 1e-12 {
        return None;
    }
    let centroid = Vector3::new(
        (center[0] / volume) as f32,
        (center[1] / volume) as f32,
        (center[2] / volume) as f32,
    );
    let mut inertia = Mat3::ZERO;
    for piece in pieces {
        if !(piece.volume.is_finite() && piece.volume > 0.0) {
            continue;
        }
        let fraction = piece.volume / volume as f32;
        inertia = inertia + piece.inertia_per_unit_mass * fraction;
        let offset = piece.center_of_mass - centroid;
        inertia = inertia + Mat3::parallel_axis(fraction, offset);
    }
    Some(MassProperties {
        volume: volume as f32,
        center_of_mass: centroid,
        inertia_per_unit_mass: inertia,
    })
}
