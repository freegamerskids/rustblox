//! Coordinate frames: a world-space position paired with a 3x3 rotation.
//!
//! The rotation is stored row-major and its **columns** are the frame's local
//! axes expressed in world space. The third column points backwards, so the
//! look direction is its negation. This mirrors the component order that the
//! engine exposes through `CFrame:GetComponents()`.

use std::f32::consts::PI;
use std::ops::{Add, Mul, Sub};

use crate::Vector3;

/// The rotation used by [`CFrame::IDENTITY`], row-major `R00` through `R22`.
const IDENTITY_ROTATION: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Below this length a cross product is treated as degenerate.
const AXIS_EPSILON: f32 = 1e-6;

/// Below this cosine an Euler decomposition is treated as gimbal-locked.
const GIMBAL_EPSILON: f32 = 1e-6;

/// A coordinate frame: a position plus a 3x3 rotation, all stored as `f32`.
///
/// For a rotation matrix `R` and position `p`, a point `v` given in the
/// frame's local space maps to `R v + p` in world space, and a direction `d`
/// maps to `R d`. The matrix is stored row-major as nine values `R00` through
/// `R22`; its columns are [`CFrame::right_vector`], [`CFrame::up_vector`] and
/// the negated [`CFrame::look_vector`], in that order.
///
/// Two frames compare equal only when all twelve stored values are equal.
/// Frames are plain values, so they are [`Copy`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CFrame {
    position: Vector3,
    rotation: [f32; 9],
}

impl CFrame {
    /// The identity frame: position `(0, 0, 0)` and no rotation.
    pub const IDENTITY: Self = Self {
        position: Vector3::ZERO,
        rotation: IDENTITY_ROTATION,
    };

    /// The tolerance that [`CFrame::fuzzy_eq`] uses when none is supplied.
    pub const FUZZY_EPSILON: f32 = 1e-5;

    /// A frame at `(x, y, z)` with no rotation.
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self {
            position: Vector3::new(x, y, z),
            rotation: IDENTITY_ROTATION,
        }
    }

    /// A frame at `position` with no rotation.
    ///
    /// This is the Rust spelling of the `CFrame.new(pos)` constructor.
    pub const fn from_position(position: Vector3) -> Self {
        Self {
            position,
            rotation: IDENTITY_ROTATION,
        }
    }

    /// A frame built from the twelve values returned by
    /// [`CFrame::get_components`]: position `x`, `y`, `z` followed by the
    /// row-major rotation entries `R00` through `R22`.
    ///
    /// The nine rotation values are stored exactly as supplied; they are not
    /// normalized or orthonormalized.
    #[allow(clippy::too_many_arguments)]
    pub const fn from_components(
        x: f32,
        y: f32,
        z: f32,
        r00: f32,
        r01: f32,
        r02: f32,
        r10: f32,
        r11: f32,
        r12: f32,
        r20: f32,
        r21: f32,
        r22: f32,
    ) -> Self {
        Self {
            position: Vector3::new(x, y, z),
            rotation: [r00, r01, r02, r10, r11, r12, r20, r21, r22],
        }
    }

    /// A frame at `(x, y, z)` with the rotation described by the quaternion
    /// `(qx, qy, qz, qw)`.
    ///
    /// This is the seven-argument `CFrame.new` overload. The quaternion is
    /// expected to have unit length and is normalized here, so any non-zero
    /// scalar multiple produces the same rotation. The zero quaternion has no
    /// unit form and leaves the rotation undefined.
    #[allow(clippy::too_many_arguments)]
    pub fn from_quaternion(x: f32, y: f32, z: f32, qx: f32, qy: f32, qz: f32, qw: f32) -> Self {
        Self {
            position: Vector3::new(x, y, z),
            rotation: Quaternion {
                x: qx,
                y: qy,
                z: qz,
                w: qw,
            }
            .normalized()
            .to_matrix(),
        }
    }

    /// A frame at `position` whose rotation has the columns `vx` and `vy`.
    ///
    /// The third column is the unit vector `vx.Cross(vy)`, matching the
    /// engine's default for the optional `vZ` argument of `CFrame.fromMatrix`.
    pub fn from_matrix(position: Vector3, vx: Vector3, vy: Vector3) -> Self {
        Self::from_matrix_with_back(position, vx, vy, normalize(vx.cross(vy)))
    }

    /// A frame at `position` whose rotation columns are `vx`, `vy` and `vz`.
    ///
    /// The vectors are stored as given. `vz` is the negated look direction,
    /// not the look direction itself.
    pub fn from_matrix_with_back(position: Vector3, vx: Vector3, vy: Vector3, vz: Vector3) -> Self {
        Self {
            position,
            rotation: from_columns(vx, vy, vz),
        }
    }

    /// A frame at `at` whose look direction points at `target`, with world
    /// `Y` as the reference up direction.
    ///
    /// This covers both the two-argument `CFrame.new(pos, lookAt)`
    /// constructor and `CFrame.lookAt(at, lookAt)` with its default `up`.
    /// If the look direction is parallel to the reference up vector, the
    /// reference up becomes the world `X` axis, so the frame stays
    /// well-defined when looking straight up or down.
    ///
    /// The result is undefined when `at == target` (there is no direction to
    /// face).
    pub fn look_at(at: Vector3, target: Vector3) -> Self {
        Self::look_at_with_up(at, target, Vector3::Y_AXIS)
    }

    /// A frame at `at` whose look direction points at `target`, using `up`
    /// as the reference for the frame's up direction.
    ///
    /// The frame's up vector is `up` projected onto the plane perpendicular
    /// to the look direction. If the look direction is parallel to `up`, the
    /// world `X` axis is used as the reference instead, unless the look
    /// direction itself lies along world `X`, in which case world `Y` is
    /// used.
    ///
    /// The result is undefined when `at == target`.
    pub fn look_at_with_up(at: Vector3, target: Vector3, up: Vector3) -> Self {
        let look = normalize(target - at);
        let reference_up = if look.cross(up).magnitude() > AXIS_EPSILON {
            up
        } else if look.cross(Vector3::X_AXIS).magnitude() > AXIS_EPSILON {
            Vector3::X_AXIS
        } else {
            Vector3::Y_AXIS
        };
        let right = normalize(look.cross(reference_up));
        let back = -look;
        let up = back.cross(right);
        Self {
            position: at,
            rotation: from_columns(right, up, back),
        }
    }

    /// A frame at `at` whose look direction points along `direction`, with
    /// world `Y` as the reference up direction.
    ///
    /// This is the `CFrame.lookAlong` constructor and is equivalent to
    /// [`CFrame::look_at`] with the target `at + direction`. The length of
    /// `direction` does not matter; a zero direction is undefined.
    pub fn look_along(at: Vector3, direction: Vector3) -> Self {
        Self::look_at(at, at + direction)
    }

    /// A frame at `at` whose look direction points along `direction`, using
    /// `up` as the reference for the frame's up direction.
    ///
    /// Equivalent to [`CFrame::look_at_with_up`] with the target
    /// `at + direction`. A zero direction is undefined.
    pub fn look_along_with_up(at: Vector3, direction: Vector3, up: Vector3) -> Self {
        Self::look_at_with_up(at, at + direction, up)
    }

    /// A frame with no translation, rotated by `angle` radians around `axis`
    /// using the right-hand rule.
    ///
    /// The axis is normalized internally, so its length does not matter. A
    /// positive angle turns counter-clockwise when looking from the tip of
    /// `axis` toward the origin.
    ///
    /// The result is undefined for a zero `axis`.
    pub fn from_axis_angle(axis: Vector3, angle: f32) -> Self {
        let axis = normalize(axis);
        let (sin, cos) = angle.sin_cos();
        let one_minus_cos = 1.0 - cos;
        let (x, y, z) = (axis.x, axis.y, axis.z);
        Self {
            position: Vector3::ZERO,
            rotation: [
                one_minus_cos * x * x + cos,
                one_minus_cos * x * y - sin * z,
                one_minus_cos * x * z + sin * y,
                one_minus_cos * x * y + sin * z,
                one_minus_cos * y * y + cos,
                one_minus_cos * y * z - sin * x,
                one_minus_cos * x * z - sin * y,
                one_minus_cos * y * z + sin * x,
                one_minus_cos * z * z + cos,
            ],
        }
    }

    /// A frame with no translation whose rotation turns `from` toward `to`
    /// along the shortest arc.
    ///
    /// Both inputs are normalized first, so their lengths do not matter. For
    /// non-parallel vectors the rotation axis is `from.Cross(to)` and the
    /// angle is the unsigned angle between them, following the right-hand
    /// rule. Exactly aligned vectors produce the identity. Exactly opposite
    /// vectors produce a half-turn about a well-conditioned unit vector
    /// perpendicular to `from`. A zero input leaves the result undefined.
    pub fn from_rotation_between_vectors(from: Vector3, to: Vector3) -> Self {
        let from = normalize(from);
        let to = normalize(to);
        let cosine = from.dot(to).clamp(-1.0, 1.0);
        if cosine >= 1.0 {
            Self::IDENTITY
        } else if cosine <= -1.0 {
            Self::from_axis_angle(orthogonal_unit(from), PI)
        } else {
            Self::from_axis_angle(from.cross(to), cosine.acos())
        }
    }

    /// A frame with no translation, built from Euler angles in radians.
    ///
    /// This is the `CFrame.fromEulerAnglesXYZ` / `CFrame.Angles` rotation:
    /// the result is `Rx(rx) * Ry(ry) * Rz(rz)`, i.e. the X rotation is
    /// applied first.
    pub fn from_euler_angles_xyz(rx: f32, ry: f32, rz: f32) -> Self {
        Self::from_rotation(multiply(
            &multiply(&rotation_x(rx), &rotation_y(ry)),
            &rotation_z(rz),
        ))
    }

    /// A frame with no translation, built from Euler angles in radians using
    /// the `YXZ` application order.
    ///
    /// This is the `CFrame.fromEulerAnglesYXZ` / `CFrame.fromOrientation`
    /// rotation: the result is `Ry(ry) * Rx(rx) * Rz(rz)`, i.e. the Y
    /// rotation is applied first. The arguments are still the X, Y and Z
    /// angles in that order.
    pub fn from_euler_angles_yxz(rx: f32, ry: f32, rz: f32) -> Self {
        Self::from_rotation(multiply(
            &multiply(&rotation_y(ry), &rotation_x(rx)),
            &rotation_z(rz),
        ))
    }

    /// Alias for [`CFrame::from_euler_angles_xyz`], matching `CFrame.Angles`.
    pub fn angles(rx: f32, ry: f32, rz: f32) -> Self {
        Self::from_euler_angles_xyz(rx, ry, rz)
    }

    /// Alias for [`CFrame::from_euler_angles_yxz`], matching
    /// `CFrame.fromOrientation`.
    pub fn from_orientation(rx: f32, ry: f32, rz: f32) -> Self {
        Self::from_euler_angles_yxz(rx, ry, rz)
    }

    /// The world-space position of the frame.
    pub fn position(self) -> Vector3 {
        self.position
    }

    /// The X coordinate of the position.
    pub fn x(self) -> f32 {
        self.position.x
    }

    /// The Y coordinate of the position.
    pub fn y(self) -> f32 {
        self.position.y
    }

    /// The Z coordinate of the position.
    pub fn z(self) -> f32 {
        self.position.z
    }

    /// A copy of this frame with the position set to `(0, 0, 0)`.
    pub fn rotation(self) -> Self {
        Self {
            position: Vector3::ZERO,
            rotation: self.rotation,
        }
    }

    /// The first column of the rotation matrix: the local X axis in world
    /// space, also called the right vector.
    pub fn right_vector(self) -> Vector3 {
        Vector3::new(self.rotation[0], self.rotation[3], self.rotation[6])
    }

    /// The second column of the rotation matrix: the local Y axis in world
    /// space, also called the up vector.
    pub fn up_vector(self) -> Vector3 {
        Vector3::new(self.rotation[1], self.rotation[4], self.rotation[7])
    }

    /// The negated third column of the rotation matrix: the direction the
    /// frame is facing.
    pub fn look_vector(self) -> Vector3 {
        -Vector3::new(self.rotation[2], self.rotation[5], self.rotation[8])
    }

    /// The twelve stored components in `x, y, z, R00, R01, R02, R10, R11,
    /// R12, R20, R21, R22` order.
    pub fn get_components(self) -> [f32; 12] {
        [
            self.position.x,
            self.position.y,
            self.position.z,
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
            self.rotation[3],
            self.rotation[4],
            self.rotation[5],
            self.rotation[6],
            self.rotation[7],
            self.rotation[8],
        ]
    }

    /// The frame that undoes this transform.
    ///
    /// The rotation is transposed and the translation is negated after being
    /// rotated into local space, so `cf * cf.inverse()` is the identity.
    pub fn inverse(self) -> Self {
        let rotation = transpose(&self.rotation);
        Self {
            position: -transform(&rotation, self.position),
            rotation,
        }
    }

    /// Interpolates from this frame to `goal` by the fraction `alpha`.
    ///
    /// The position is interpolated linearly and the rotation uses spherical
    /// linear interpolation along the shortest arc. `alpha == 0.0` returns
    /// this frame exactly and `alpha == 1.0` returns `goal` exactly. Values
    /// outside `[0, 1]` extrapolate along the same path rather than clamping.
    pub fn lerp(self, goal: Self, alpha: f32) -> Self {
        if alpha == 0.0 {
            return self;
        }
        if alpha == 1.0 {
            return goal;
        }
        let position = self.position + (goal.position - self.position) * alpha;
        let rotation = Quaternion::from_matrix(&self.rotation)
            .slerp(Quaternion::from_matrix(&goal.rotation), alpha)
            .to_matrix();
        Self { position, rotation }
    }

    /// Transforms `cf` from this frame's object space into world space.
    ///
    /// Equivalent to `self * cf`.
    pub fn to_world_space(self, cf: Self) -> Self {
        self * cf
    }

    /// Transforms `cf` from world space into this frame's object space.
    ///
    /// Equivalent to `self.inverse() * cf`.
    pub fn to_object_space(self, cf: Self) -> Self {
        self.inverse() * cf
    }

    /// Transforms a point from this frame's object space into world space.
    ///
    /// Equivalent to `self * point`; unlike the vector variant, the frame's
    /// position is included.
    pub fn point_to_world_space(self, point: Vector3) -> Vector3 {
        self * point
    }

    /// Transforms a point from world space into this frame's object space.
    ///
    /// Equivalent to `self.inverse() * point`.
    pub fn point_to_object_space(self, point: Vector3) -> Vector3 {
        transform(&transpose(&self.rotation), point - self.position)
    }

    /// Rotates a direction from this frame's object space into world space.
    ///
    /// The frame's position is ignored.
    pub fn vector_to_world_space(self, vector: Vector3) -> Vector3 {
        transform(&self.rotation, vector)
    }

    /// Rotates a direction from world space into this frame's object space.
    ///
    /// The frame's position is ignored.
    pub fn vector_to_object_space(self, vector: Vector3) -> Vector3 {
        transform(&transpose(&self.rotation), vector)
    }

    /// Decomposes the rotation into Euler angles in radians using the `XYZ`
    /// order.
    ///
    /// Returns `(rx, ry, rz)` such that
    /// [`CFrame::from_euler_angles_xyz`] rebuilds the same rotation. `ry` is
    /// in `[-pi/2, pi/2]`; `rx` and `rz` are in `[-pi, pi]`. Near gimbal lock
    /// (`ry` at `±pi/2`) the decomposition is not unique and `rz` is zero.
    pub fn to_euler_angles_xyz(self) -> (f32, f32, f32) {
        let r = self.rotation;
        let ry = r[2].clamp(-1.0, 1.0).asin();
        let cos_y = (1.0 - r[2] * r[2]).max(0.0).sqrt();
        if cos_y > GIMBAL_EPSILON {
            ((-r[5]).atan2(r[8]), ry, (-r[1]).atan2(r[0]))
        } else {
            let sin_y = if r[2] >= 0.0 { 1.0 } else { -1.0 };
            (r[7].atan2(-sin_y * r[6]), ry, 0.0)
        }
    }

    /// Decomposes the rotation into Euler angles in radians using the `YXZ`
    /// order.
    ///
    /// Returns `(rx, ry, rz)` such that
    /// [`CFrame::from_euler_angles_yxz`] rebuilds the same rotation. `rx` is
    /// in `[-pi/2, pi/2]`; `ry` and `rz` are in `[-pi, pi]`. Near gimbal lock
    /// (`rx` at `±pi/2`) the decomposition is not unique and `rz` is zero.
    pub fn to_euler_angles_yxz(self) -> (f32, f32, f32) {
        let r = self.rotation;
        let rx = (-r[5]).clamp(-1.0, 1.0).asin();
        let cos_x = (1.0 - r[5] * r[5]).max(0.0).sqrt();
        if cos_x > GIMBAL_EPSILON {
            (rx, r[2].atan2(r[8]), r[3].atan2(r[4]))
        } else {
            let sin_x = -r[5];
            (rx, (sin_x * r[1]).atan2(r[0]), 0.0)
        }
    }

    /// Alias for [`CFrame::to_euler_angles_yxz`], matching `CFrame:ToOrientation`.
    pub fn to_orientation(self) -> (f32, f32, f32) {
        self.to_euler_angles_yxz()
    }

    /// The angle in radians between this frame's orientation and `other`'s.
    ///
    /// The position of either frame is ignored. The result is in `[0, pi]`
    /// and is the rotation angle of `self.inverse() * other`, read from the
    /// trace of the relative rotation matrix. Orthonormal rotations are
    /// assumed for the geometric meaning, but the calculation is total for
    /// any finite matrices.
    pub fn angle_between(self, other: Self) -> f32 {
        let relative = multiply(&self.rotation, &transpose(&other.rotation));
        let cosine = ((relative[0] + relative[4] + relative[8]) - 1.0) * 0.5;
        cosine.clamp(-1.0, 1.0).acos()
    }

    /// Whether `other` is within [`CFrame::FUZZY_EPSILON`] of this frame in
    /// both position and rotation.
    pub fn fuzzy_eq(self, other: Self) -> bool {
        self.fuzzy_eq_with(other, Self::FUZZY_EPSILON)
    }

    /// Whether `other` is within `epsilon` of this frame in both position and
    /// rotation.
    ///
    /// Every position component must satisfy `|a - b| <= epsilon`, and the
    /// rotation angle from [`CFrame::angle_between`] must also be at most
    /// `epsilon`. The public documentation describes the rotation test as a
    /// fast approximation without pinning a formula; this crate compares the
    /// relative angle directly. `epsilon` is not validated, and a negative or
    /// `NaN` tolerance makes every comparison fail.
    pub fn fuzzy_eq_with(self, other: Self, epsilon: f32) -> bool {
        let offset = self.position - other.position;
        if offset.x.abs() > epsilon || offset.y.abs() > epsilon || offset.z.abs() > epsilon {
            return false;
        }
        self.angle_between(other) <= epsilon
    }

    /// Decomposes the rotation into a unit axis and an angle in radians.
    ///
    /// The returned angle is in `[0, pi]` and a positive angle follows the
    /// right-hand rule around the returned axis. The pair rebuilds the same
    /// rotation through [`CFrame::from_axis_angle`]. The axis is arbitrary
    /// when the angle is zero (this implementation returns the Z axis) and
    /// its sign is arbitrary when the angle is pi.
    pub fn to_axis_angle(self) -> (Vector3, f32) {
        let mut quaternion = Quaternion::from_matrix(&self.rotation);
        if quaternion.w < 0.0 {
            quaternion = Quaternion {
                x: -quaternion.x,
                y: -quaternion.y,
                z: -quaternion.z,
                w: -quaternion.w,
            };
        }
        let axis = Vector3::new(quaternion.x, quaternion.y, quaternion.z);
        let sin_half = axis.magnitude();
        let angle = 2.0 * sin_half.atan2(quaternion.w);
        if angle <= AXIS_EPSILON {
            (Vector3::Z_AXIS, 0.0)
        } else {
            (axis / sin_half, angle)
        }
    }

    /// Returns a copy with the same position and an orthonormal rotation.
    ///
    /// The right column is normalized first, the up column is made
    /// perpendicular to it, and the back column is recomputed as their cross
    /// product. If a column cannot produce a usable direction (for example a
    /// zero matrix), a world axis least aligned with the previous column is
    /// substituted, so the result is always a valid orthonormal frame with
    /// the original position.
    pub fn orthonormalize(self) -> Self {
        let normalized_right = normalize(self.right_vector());
        let right = if normalized_right.magnitude().is_finite() {
            normalized_right
        } else {
            Vector3::X_AXIS
        };
        let up_candidate = self.up_vector() - right * right.dot(self.up_vector());
        let normalized_up = normalize(up_candidate);
        let up = if normalized_up.magnitude().is_finite() {
            normalized_up
        } else {
            orthogonal_unit(right)
        };
        Self {
            position: self.position,
            rotation: from_columns(right, up, right.cross(up)),
        }
    }

    fn from_rotation(rotation: [f32; 9]) -> Self {
        Self {
            position: Vector3::ZERO,
            rotation,
        }
    }
}

impl Default for CFrame {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Mul for CFrame {
    type Output = Self;

    /// Composes two frames: the right-hand frame is applied first, in the
    /// left-hand frame's object space.
    #[allow(clippy::suspicious_arithmetic_impl)] // affine composition adds a rotated translation
    fn mul(self, rhs: Self) -> Self {
        Self {
            position: self.position + transform(&self.rotation, rhs.position),
            rotation: multiply(&self.rotation, &rhs.rotation),
        }
    }
}

impl Mul<Vector3> for CFrame {
    type Output = Vector3;

    /// Transforms a point from object space to world space.
    #[allow(clippy::suspicious_arithmetic_impl)] // an affine point transform adds a translation
    fn mul(self, rhs: Vector3) -> Vector3 {
        transform(&self.rotation, rhs) + self.position
    }
}

impl Add<Vector3> for CFrame {
    type Output = Self;

    /// Translates the frame in world space.
    fn add(self, rhs: Vector3) -> Self {
        Self {
            position: self.position + rhs,
            rotation: self.rotation,
        }
    }
}

impl Sub<Vector3> for CFrame {
    type Output = Self;

    /// Translates the frame in world space by the negated vector.
    fn sub(self, rhs: Vector3) -> Self {
        Self {
            position: self.position - rhs,
            rotation: self.rotation,
        }
    }
}

/// A unit quaternion `(x, y, z, w)` used only for rotation interpolation.
#[derive(Debug, Clone, Copy)]
struct Quaternion {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

impl Quaternion {
    /// Converts a rotation matrix to a normalized quaternion.
    fn from_matrix(m: &[f32; 9]) -> Self {
        let trace = m[0] + m[4] + m[8];
        let quaternion = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            Self {
                x: (m[7] - m[5]) / s,
                y: (m[2] - m[6]) / s,
                z: (m[3] - m[1]) / s,
                w: 0.25 * s,
            }
        } else if m[0] > m[4] && m[0] > m[8] {
            let s = (1.0 + m[0] - m[4] - m[8]).sqrt() * 2.0;
            Self {
                x: 0.25 * s,
                y: (m[1] + m[3]) / s,
                z: (m[2] + m[6]) / s,
                w: (m[7] - m[5]) / s,
            }
        } else if m[4] > m[8] {
            let s = (1.0 + m[4] - m[0] - m[8]).sqrt() * 2.0;
            Self {
                x: (m[1] + m[3]) / s,
                y: 0.25 * s,
                z: (m[5] + m[7]) / s,
                w: (m[2] - m[6]) / s,
            }
        } else {
            let s = (1.0 + m[8] - m[0] - m[4]).sqrt() * 2.0;
            Self {
                x: (m[2] + m[6]) / s,
                y: (m[5] + m[7]) / s,
                z: 0.25 * s,
                w: (m[3] - m[1]) / s,
            }
        };
        quaternion.normalized()
    }

    /// Converts a normalized quaternion to a rotation matrix.
    fn to_matrix(self) -> [f32; 9] {
        let (x, y, z, w) = (self.x, self.y, self.z, self.w);
        let (x2, y2, z2) = (x + x, y + y, z + z);
        let (xx, xy, xz) = (x * x2, x * y2, x * z2);
        let (yy, yz, zz) = (y * y2, y * z2, z * z2);
        let (wx, wy, wz) = (w * x2, w * y2, w * z2);
        [
            1.0 - (yy + zz),
            xy - wz,
            xz + wy,
            xy + wz,
            1.0 - (xx + zz),
            yz - wx,
            xz - wy,
            yz + wx,
            1.0 - (xx + yy),
        ]
    }

    fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z + self.w * other.w
    }

    fn normalized(self) -> Self {
        let length = self.dot(self).sqrt();
        Self {
            x: self.x / length,
            y: self.y / length,
            z: self.z / length,
            w: self.w / length,
        }
    }

    /// Spherical linear interpolation along the shortest arc.
    fn slerp(self, other: Self, alpha: f32) -> Self {
        let mut other = other;
        let mut dot = self.dot(other);
        if dot < 0.0 {
            other = Self {
                x: -other.x,
                y: -other.y,
                z: -other.z,
                w: -other.w,
            };
            dot = -dot;
        }
        if dot > 0.9995 {
            let lerped = Self {
                x: self.x + (other.x - self.x) * alpha,
                y: self.y + (other.y - self.y) * alpha,
                z: self.z + (other.z - self.z) * alpha,
                w: self.w + (other.w - self.w) * alpha,
            };
            return lerped.normalized();
        }
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sin_theta = theta.sin();
        let scale_self = ((1.0 - alpha) * theta).sin() / sin_theta;
        let scale_other = (alpha * theta).sin() / sin_theta;
        Self {
            x: self.x * scale_self + other.x * scale_other,
            y: self.y * scale_self + other.y * scale_other,
            z: self.z * scale_self + other.z * scale_other,
            w: self.w * scale_self + other.w * scale_other,
        }
        .normalized()
    }
}

/// Divides a vector by its length. A zero vector produces non-finite values.
fn normalize(vector: Vector3) -> Vector3 {
    vector / vector.magnitude()
}

/// A unit vector perpendicular to `unit`, chosen to be well-conditioned.
fn orthogonal_unit(unit: Vector3) -> Vector3 {
    let (x, y, z) = (unit.x.abs(), unit.y.abs(), unit.z.abs());
    let candidate = if x <= y && x <= z {
        Vector3::X_AXIS
    } else if y <= z {
        Vector3::Y_AXIS
    } else {
        Vector3::Z_AXIS
    };
    normalize(candidate - unit * unit.dot(candidate))
}

/// Builds a row-major matrix whose columns are the three supplied vectors.
fn from_columns(right: Vector3, up: Vector3, back: Vector3) -> [f32; 9] {
    [
        right.x, up.x, back.x, right.y, up.y, back.y, right.z, up.z, back.z,
    ]
}

/// Applies a row-major matrix to a vector.
fn transform(matrix: &[f32; 9], vector: Vector3) -> Vector3 {
    Vector3::new(
        matrix[0] * vector.x + matrix[1] * vector.y + matrix[2] * vector.z,
        matrix[3] * vector.x + matrix[4] * vector.y + matrix[5] * vector.z,
        matrix[6] * vector.x + matrix[7] * vector.y + matrix[8] * vector.z,
    )
}

/// Multiplies two row-major matrices.
fn multiply(a: &[f32; 9], b: &[f32; 9]) -> [f32; 9] {
    let mut result = [0.0; 9];
    for row in 0..3 {
        for column in 0..3 {
            result[row * 3 + column] = a[row * 3] * b[column]
                + a[row * 3 + 1] * b[3 + column]
                + a[row * 3 + 2] * b[6 + column];
        }
    }
    result
}

/// Returns the transpose of a row-major matrix.
fn transpose(matrix: &[f32; 9]) -> [f32; 9] {
    [
        matrix[0], matrix[3], matrix[6], matrix[1], matrix[4], matrix[7], matrix[2], matrix[5],
        matrix[8],
    ]
}

/// Right-handed rotation around X.
fn rotation_x(angle: f32) -> [f32; 9] {
    let (sin, cos) = angle.sin_cos();
    [1.0, 0.0, 0.0, 0.0, cos, -sin, 0.0, sin, cos]
}

/// Right-handed rotation around Y.
fn rotation_y(angle: f32) -> [f32; 9] {
    let (sin, cos) = angle.sin_cos();
    [cos, 0.0, sin, 0.0, 1.0, 0.0, -sin, 0.0, cos]
}

/// Right-handed rotation around Z.
fn rotation_z(angle: f32) -> [f32; 9] {
    let (sin, cos) = angle.sin_cos();
    [cos, -sin, 0.0, sin, cos, 0.0, 0.0, 0.0, 1.0]
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_3, FRAC_PI_4, FRAC_PI_6, PI};

    use super::{CFrame, normalize};
    use crate::Vector3;

    const TOLERANCE: f32 = 1e-4;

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

    #[track_caller]
    fn assert_rotation_approx(actual: CFrame, expected: CFrame) {
        let actual = actual.get_components();
        let expected = expected.get_components();
        for (actual, expected) in actual[3..].iter().zip(expected[3..].iter()) {
            assert_approx(*actual, *expected);
        }
    }

    #[track_caller]
    fn assert_frame_approx(actual: CFrame, expected: CFrame) {
        assert_vector_approx(actual.position(), expected.position());
        assert_rotation_approx(actual, expected);
    }

    #[test]
    fn identity_has_the_expected_components_and_axes() {
        let identity = CFrame::IDENTITY;
        assert_eq!(
            identity.get_components(),
            [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(identity.position(), Vector3::ZERO);
        assert_eq!(identity.right_vector(), Vector3::X_AXIS);
        assert_eq!(identity.up_vector(), Vector3::Y_AXIS);
        assert_eq!(identity.look_vector(), -Vector3::Z_AXIS);
        assert_eq!(CFrame::default(), identity);
    }

    #[test]
    fn y_quarter_turn_rotates_x_axis_onto_negative_z() {
        let frame = CFrame::angles(0.0, FRAC_PI_2, 0.0);
        assert_vector_approx(frame * Vector3::X_AXIS, Vector3::new(0.0, 0.0, -1.0));
        assert_vector_approx(frame.right_vector(), Vector3::new(0.0, 0.0, -1.0));
        assert_vector_approx(frame.up_vector(), Vector3::Y_AXIS);
        assert_vector_approx(frame.look_vector(), Vector3::new(-1.0, 0.0, 0.0));
        let expected = [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0];
        let actual = frame.get_components();
        for (actual, expected) in actual.iter().zip(expected.iter()) {
            assert_approx(*actual, *expected);
        }
    }

    #[test]
    fn x_and_z_quarter_turns_have_the_expected_matrices() {
        let pitch = CFrame::angles(FRAC_PI_2, 0.0, 0.0);
        assert_vector_approx(pitch.right_vector(), Vector3::X_AXIS);
        assert_vector_approx(pitch.up_vector(), Vector3::Z_AXIS);
        assert_vector_approx(pitch.look_vector(), Vector3::Y_AXIS);

        let roll = CFrame::angles(0.0, 0.0, FRAC_PI_2);
        assert_vector_approx(roll.right_vector(), Vector3::Y_AXIS);
        assert_vector_approx(roll.up_vector(), -Vector3::X_AXIS);
        assert_vector_approx(roll.look_vector(), -Vector3::Z_AXIS);
    }

    #[test]
    fn euler_xyz_matches_the_documented_composition() {
        let (rx, ry, rz) = (FRAC_PI_6, FRAC_PI_4, FRAC_PI_3);
        let composed = CFrame::angles(rx, 0.0, 0.0)
            * CFrame::angles(0.0, ry, 0.0)
            * CFrame::angles(0.0, 0.0, rz);
        let direct = CFrame::from_euler_angles_xyz(rx, ry, rz);
        assert_rotation_approx(direct, composed);

        let expected = [
            0.353_553_4,
            -0.612_372_4,
            FRAC_1_SQRT_2,
            0.926_776_7,
            0.126_826_5,
            -0.353_553_4,
            0.126_826_5,
            0.780_330_1,
            0.612_372_5,
        ];
        let actual = direct.get_components();
        for (actual, expected) in actual[3..].iter().zip(expected.iter()) {
            assert_approx(*actual, *expected);
        }
    }

    #[test]
    fn euler_yxz_matches_the_documented_composition() {
        let (rx, ry, rz) = (FRAC_PI_6, FRAC_PI_4, FRAC_PI_3);
        let composed = CFrame::from_euler_angles_yxz(0.0, ry, 0.0)
            * CFrame::from_euler_angles_yxz(rx, 0.0, 0.0)
            * CFrame::from_euler_angles_yxz(0.0, 0.0, rz);
        let direct = CFrame::from_orientation(rx, ry, rz);
        assert_rotation_approx(direct, composed);

        let expected = [
            0.659_739_6,
            -0.435_595_7,
            0.612_372_4,
            0.75,
            0.433_012_7,
            -0.5,
            -0.047_367_2,
            0.789_149_1,
            0.612_372_5,
        ];
        let actual = direct.get_components();
        for (actual, expected) in actual[3..].iter().zip(expected.iter()) {
            assert_approx(*actual, *expected);
        }
    }

    #[test]
    fn euler_xyz_round_trips_through_the_decomposition() {
        for angles in [
            (0.3, -0.7, 1.1),
            (-1.2, 0.4, -2.3),
            (2.5, 1.2, -2.8),
            (-2.0, -1.3, 0.5),
        ] {
            let frame = CFrame::from_euler_angles_xyz(angles.0, angles.1, angles.2);
            let (rx, ry, rz) = frame.to_euler_angles_xyz();
            assert_rotation_approx(CFrame::from_euler_angles_xyz(rx, ry, rz), frame);
        }

        let frame = CFrame::from_euler_angles_xyz(0.3, -0.7, 1.1);
        let (rx, ry, rz) = frame.to_euler_angles_xyz();
        assert_approx(rx, 0.3);
        assert_approx(ry, -0.7);
        assert_approx(rz, 1.1);
    }

    #[test]
    fn euler_yxz_round_trips_through_the_decomposition() {
        for angles in [
            (-0.4, 0.9, 2.1),
            (0.6, -1.5, 0.2),
            (2.5, 1.2, -2.8),
            (-2.0, -1.3, 0.5),
        ] {
            let frame = CFrame::from_euler_angles_yxz(angles.0, angles.1, angles.2);
            let (rx, ry, rz) = frame.to_euler_angles_yxz();
            assert_rotation_approx(CFrame::from_euler_angles_yxz(rx, ry, rz), frame);
        }

        let frame = CFrame::from_euler_angles_yxz(-0.4, 0.9, 2.1);
        let (rx, ry, rz) = frame.to_euler_angles_yxz();
        assert_approx(rx, -0.4);
        assert_approx(ry, 0.9);
        assert_approx(rz, 2.1);
    }

    #[test]
    fn euler_decompositions_survive_gimbal_lock() {
        let frame = CFrame::from_euler_angles_xyz(0.3, FRAC_PI_2, 0.4);
        let (rx, ry, rz) = frame.to_euler_angles_xyz();
        assert_approx(rx, 0.7);
        assert_approx(ry, FRAC_PI_2);
        assert_approx(rz, 0.0);
        assert_rotation_approx(CFrame::from_euler_angles_xyz(rx, ry, rz), frame);

        let frame = CFrame::from_euler_angles_xyz(0.3, -FRAC_PI_2, 0.4);
        let (rx, ry, rz) = frame.to_euler_angles_xyz();
        assert_approx(rx, -0.1);
        assert_approx(ry, -FRAC_PI_2);
        assert_approx(rz, 0.0);
        assert_rotation_approx(CFrame::from_euler_angles_xyz(rx, ry, rz), frame);

        let frame = CFrame::from_euler_angles_yxz(FRAC_PI_2, 0.3, 0.4);
        let (rx, ry, rz) = frame.to_euler_angles_yxz();
        assert_approx(rx, FRAC_PI_2);
        assert_approx(ry, -0.1);
        assert_approx(rz, 0.0);
        assert_rotation_approx(CFrame::from_euler_angles_yxz(rx, ry, rz), frame);

        let frame = CFrame::from_euler_angles_yxz(-FRAC_PI_2, 0.3, 0.4);
        let (rx, ry, rz) = frame.to_euler_angles_yxz();
        assert_approx(rx, -FRAC_PI_2);
        assert_approx(ry, 0.7);
        assert_approx(rz, 0.0);
        assert_rotation_approx(CFrame::from_euler_angles_yxz(rx, ry, rz), frame);
    }

    #[test]
    fn axis_angle_matches_the_euler_quarter_turn() {
        let quarter_turn = CFrame::from_axis_angle(Vector3::Y_AXIS, FRAC_PI_2);
        assert_rotation_approx(quarter_turn, CFrame::angles(0.0, FRAC_PI_2, 0.0));

        let scaled_axis = CFrame::from_axis_angle(Vector3::new(0.0, 2.0, 0.0), FRAC_PI_2);
        assert_rotation_approx(scaled_axis, quarter_turn);

        let frame = CFrame::from_axis_angle(Vector3::new(1.0, 2.0, 3.0), 0.7);
        let (axis, angle) = frame.to_axis_angle();
        assert_vector_approx(axis, Vector3::new(1.0, 2.0, 3.0) / 14.0_f32.sqrt());
        assert_approx(angle, 0.7);
        assert_rotation_approx(CFrame::from_axis_angle(axis, angle), frame);
    }

    #[test]
    fn axis_angle_edge_cases_are_reconstructible() {
        let (axis, angle) = CFrame::IDENTITY.to_axis_angle();
        assert_eq!(axis, Vector3::Z_AXIS);
        assert_eq!(angle, 0.0);

        let frame = CFrame::angles(0.0, -FRAC_PI_2, 0.0);
        let (axis, angle) = frame.to_axis_angle();
        assert_vector_approx(axis, -Vector3::Y_AXIS);
        assert_approx(angle, FRAC_PI_2);

        let frame = CFrame::from_axis_angle(Vector3::X_AXIS, PI);
        let (axis, angle) = frame.to_axis_angle();
        assert_approx(axis.x.abs(), 1.0);
        assert_approx(angle, PI);
        assert_rotation_approx(CFrame::from_axis_angle(axis, angle), frame);

        let axis = normalize(Vector3::new(1.0, 1.0, 1.0));
        let frame = CFrame::from_axis_angle(axis, PI);
        let (result_axis, angle) = frame.to_axis_angle();
        assert_approx(result_axis.magnitude(), 1.0);
        assert_approx(angle, PI);
        assert_rotation_approx(CFrame::from_axis_angle(result_axis, angle), frame);
    }

    #[test]
    fn look_at_faces_the_documented_directions() {
        let identity = CFrame::look_at(Vector3::ZERO, -Vector3::Z_AXIS);
        assert_rotation_approx(identity, CFrame::IDENTITY);

        let facing_x = CFrame::look_at(Vector3::ZERO, Vector3::X_AXIS);
        assert_vector_approx(facing_x.look_vector(), Vector3::X_AXIS);
        assert_vector_approx(facing_x.up_vector(), Vector3::Y_AXIS);
        assert_vector_approx(facing_x.right_vector(), Vector3::Z_AXIS);

        let at = Vector3::new(5.0, 10.0, 0.0);
        let frame = CFrame::look_at(at, at - Vector3::Z_AXIS);
        assert_vector_approx(frame.position(), at);
        assert_rotation_approx(frame, CFrame::from_position(at));
    }

    #[test]
    fn look_at_straight_up_uses_the_x_axis_as_its_reference() {
        let frame = CFrame::look_at(Vector3::ZERO, Vector3::Y_AXIS);
        assert_vector_approx(frame.look_vector(), Vector3::Y_AXIS);
        assert_vector_approx(frame.up_vector(), Vector3::X_AXIS);
        assert_vector_approx(frame.right_vector(), -Vector3::Z_AXIS);

        // Community-observed behaviour: rotating this frame back down about
        // its own X axis yields a frame looking along world -X.
        let tilted = frame * CFrame::angles(-FRAC_PI_2, 0.0, 0.0);
        assert_vector_approx(tilted.look_vector(), -Vector3::X_AXIS);
    }

    #[test]
    fn look_at_straight_down_uses_the_x_axis_as_its_reference() {
        let frame = CFrame::look_at(Vector3::ZERO, -Vector3::Y_AXIS);
        assert_vector_approx(frame.look_vector(), -Vector3::Y_AXIS);
        assert_vector_approx(frame.up_vector(), Vector3::X_AXIS);
        assert_vector_approx(frame.right_vector(), Vector3::Z_AXIS);
    }

    #[test]
    fn look_at_along_x_does_not_divide_by_zero() {
        let frame = CFrame::look_at_with_up(Vector3::ZERO, Vector3::X_AXIS, Vector3::X_AXIS);
        assert_vector_approx(frame.look_vector(), Vector3::X_AXIS);
        assert_vector_approx(frame.right_vector(), Vector3::Z_AXIS);
        assert_vector_approx(frame.up_vector(), Vector3::Y_AXIS);
    }

    #[test]
    fn yxz_quarter_turns_match_the_documented_format_rotations() {
        let straight_up = CFrame::from_orientation(FRAC_PI_2, FRAC_PI_2, 0.0);
        assert_rotation_approx(straight_up, CFrame::look_at(Vector3::ZERO, Vector3::Y_AXIS));

        let straight_down = CFrame::from_orientation(-FRAC_PI_2, -FRAC_PI_2, 0.0);
        assert_rotation_approx(
            straight_down,
            CFrame::look_at(Vector3::ZERO, -Vector3::Y_AXIS),
        );
    }

    #[test]
    fn from_matrix_sets_columns_and_defaults_the_back_vector() {
        let position = Vector3::new(0.0, 5.0, 0.0);
        let frame = CFrame::from_matrix(position, Vector3::X_AXIS, Vector3::Y_AXIS);
        assert_eq!(
            frame.get_components(),
            [0.0, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(
            frame,
            CFrame::from_matrix_with_back(
                position,
                Vector3::X_AXIS,
                Vector3::Y_AXIS,
                Vector3::Z_AXIS
            )
        );

        let look_up =
            CFrame::from_matrix(Vector3::ZERO, Vector3::new(0.0, 0.0, -1.0), Vector3::X_AXIS);
        assert_rotation_approx(look_up, CFrame::look_at(Vector3::ZERO, Vector3::Y_AXIS));
        assert_vector_approx(look_up.look_vector(), Vector3::Y_AXIS);
    }

    #[test]
    fn twelve_component_form_round_trips_exactly() {
        let values = [1.5, -2.5, 3.5, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9];
        let frame = CFrame::from_components(
            values[0], values[1], values[2], values[3], values[4], values[5], values[6], values[7],
            values[8], values[9], values[10], values[11],
        );
        assert_eq!(frame.get_components(), values);

        let look_up =
            CFrame::from_components(0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0, -1.0, 0.0, 0.0);
        assert_rotation_approx(look_up, CFrame::look_at(Vector3::ZERO, Vector3::Y_AXIS));
    }

    #[test]
    fn composition_and_vector_products_follow_object_space() {
        let frame = CFrame::new(1.0, 2.0, 3.0) * CFrame::angles(0.0, FRAC_PI_2, 0.0);
        let translated = CFrame::new(4.0, 5.0, 6.0);

        let composed = frame * translated;
        assert_vector_approx(composed.position(), Vector3::new(7.0, 7.0, -1.0));
        assert_rotation_approx(composed, frame.rotation());

        let point = frame * Vector3::X_AXIS;
        assert_vector_approx(point, Vector3::new(1.0, 2.0, 2.0));

        let moved = frame + Vector3::new(0.0, 1.0, 0.0);
        assert_vector_approx(moved.position(), Vector3::new(1.0, 3.0, 3.0));
        assert_rotation_approx(moved, frame.rotation());

        let moved_back = frame - Vector3::new(0.0, 1.0, 0.0);
        assert_vector_approx(moved_back.position(), Vector3::new(1.0, 1.0, 3.0));
    }

    #[test]
    fn inverse_reverses_position_and_rotation() {
        let frame = CFrame::new(1.0, 2.0, 3.0) * CFrame::angles(0.0, FRAC_PI_2, 0.0);
        let inverse = frame.inverse();
        assert_vector_approx(inverse.position(), Vector3::new(3.0, -2.0, -1.0));
        assert_rotation_approx(inverse, CFrame::angles(0.0, -FRAC_PI_2, 0.0));

        assert_frame_approx(frame * inverse, CFrame::IDENTITY);
        assert_frame_approx(inverse * frame, CFrame::IDENTITY);
    }

    #[test]
    fn lerp_hits_the_endpoints_and_the_documented_midpoint() {
        let start = CFrame::IDENTITY;
        let goal = CFrame::new(10.0, 20.0, 30.0) * CFrame::angles(0.0, FRAC_PI_2, 0.0);

        assert_eq!(start.lerp(goal, 0.0), start);
        assert_eq!(start.lerp(goal, 1.0), goal);

        let midpoint = start.lerp(goal, 0.5);
        assert_vector_approx(midpoint.position(), Vector3::new(5.0, 10.0, 15.0));
        assert_rotation_approx(midpoint, CFrame::angles(0.0, FRAC_PI_4, 0.0));
    }

    #[test]
    fn lerp_rotates_along_the_shortest_arc() {
        let goal = CFrame::angles(0.0, 3.0 * FRAC_PI_2, 0.0);
        let midpoint = CFrame::IDENTITY.lerp(goal, 0.5);
        assert_rotation_approx(midpoint, CFrame::angles(0.0, -FRAC_PI_4, 0.0));
    }

    #[test]
    fn world_and_object_space_helpers_match_the_documented_examples() {
        let frame = CFrame::new(5.0, 10.0, 0.0);
        let offset = CFrame::new(0.0, 2.0, 0.0);
        assert_frame_approx(frame.to_world_space(offset), CFrame::new(5.0, 12.0, 0.0));
        assert_vector_approx(
            frame.point_to_world_space(Vector3::new(0.0, 4.0, 0.0)),
            Vector3::new(5.0, 14.0, 0.0),
        );
        assert_vector_approx(
            frame.vector_to_world_space(Vector3::new(0.0, 4.0, 0.0)),
            Vector3::new(0.0, 4.0, 0.0),
        );

        let frame = CFrame::new(1.0, 2.0, 3.0) * CFrame::angles(0.3, -0.7, 1.1);
        let other = CFrame::new(-4.0, 0.5, 2.0) * CFrame::angles(-0.2, 0.8, 0.1);
        assert_frame_approx(frame.to_object_space(frame.to_world_space(other)), other);

        let point = Vector3::new(2.0, -3.0, 5.0);
        assert_vector_approx(
            frame.point_to_object_space(frame.point_to_world_space(point)),
            point,
        );
        let vector = Vector3::new(-1.0, 4.0, 0.5);
        assert_vector_approx(
            frame.vector_to_object_space(frame.vector_to_world_space(vector)),
            vector,
        );
    }

    #[test]
    fn vector_transforms_ignore_translation() {
        let frame = CFrame::new(5.0, 10.0, 0.0) * CFrame::angles(0.0, FRAC_PI_2, 0.0);
        let vector = Vector3::new(1.0, 2.0, 3.0);
        assert_vector_approx(
            frame.vector_to_world_space(vector),
            frame.rotation() * vector,
        );
        assert_vector_approx(
            frame.point_to_world_space(vector),
            frame.vector_to_world_space(vector) + frame.position(),
        );
    }

    #[test]
    fn rotation_is_a_copy_without_translation() {
        let frame = CFrame::new(4.0, 5.0, 6.0) * CFrame::angles(0.0, FRAC_PI_2, 0.0);
        let rotation = frame.rotation();
        assert_eq!(rotation.position(), Vector3::ZERO);
        assert_rotation_approx(rotation, frame);
        assert_eq!(frame.x(), 4.0);
        assert_eq!(frame.y(), 5.0);
        assert_eq!(frame.z(), 6.0);
    }

    #[test]
    fn orthonormalize_repairs_scaled_and_sheared_columns() {
        let frame =
            CFrame::from_components(1.0, 2.0, 3.0, 2.0, 2.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, 4.0);
        assert_eq!(
            frame.orthonormalize(),
            CFrame::from_position(Vector3::new(1.0, 2.0, 3.0))
        );

        let zero =
            CFrame::from_components(1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        assert_eq!(
            zero.orthonormalize(),
            CFrame::from_position(Vector3::new(1.0, 2.0, 3.0))
        );

        let rotated = CFrame::angles(0.3, -0.7, 1.1);
        assert_rotation_approx(rotated.orthonormalize(), rotated);
    }

    #[test]
    fn look_along_is_look_at_toward_the_sum() {
        let at = Vector3::new(1.0, 2.0, 3.0);
        let direction = Vector3::new(0.0, -2.0, 0.0);
        let along = CFrame::look_along(at, direction);
        assert_frame_approx(along, CFrame::look_at(at, at + direction));
        assert_vector_approx(along.position(), at);
        assert_vector_approx(along.look_vector(), -Vector3::Y_AXIS);

        let up = Vector3::X_AXIS;
        let direction = Vector3::new(0.0, 0.0, 5.0);
        let along = CFrame::look_along_with_up(at, direction, up);
        let target = CFrame::look_at_with_up(at, at + direction, up);
        assert_frame_approx(along, target);
        assert_vector_approx(along.look_vector(), Vector3::Z_AXIS);
        assert_vector_approx(along.up_vector(), Vector3::X_AXIS);
    }

    #[test]
    fn quaternion_constructor_normalizes_and_builds_the_rotation() {
        assert_eq!(
            CFrame::from_quaternion(1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0),
            CFrame::new(1.0, 2.0, 3.0)
        );

        let (sin, cos) = FRAC_PI_4.sin_cos();
        let quarter = CFrame::from_quaternion(0.0, 0.0, 0.0, 0.0, sin, 0.0, cos);
        assert_rotation_approx(quarter, CFrame::angles(0.0, FRAC_PI_2, 0.0));

        let scaled = CFrame::from_quaternion(0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 2.0);
        assert_rotation_approx(scaled, quarter);

        let negated = CFrame::from_quaternion(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0);
        assert_rotation_approx(negated, CFrame::IDENTITY);

        let positioned = CFrame::from_quaternion(4.0, 5.0, 6.0, 0.0, sin, 0.0, cos);
        assert_vector_approx(positioned.position(), Vector3::new(4.0, 5.0, 6.0));
        assert_rotation_approx(positioned, quarter);
    }

    #[test]
    fn rotation_between_vectors_aligns_the_inputs() {
        let frame = CFrame::from_rotation_between_vectors(
            Vector3::new(0.0, 2.0, 0.0),
            Vector3::new(3.0, 0.0, 0.0),
        );
        assert_eq!(frame.position(), Vector3::ZERO);
        assert_vector_approx(frame * Vector3::Y_AXIS, Vector3::X_AXIS);
        assert_rotation_approx(frame, CFrame::from_axis_angle(-Vector3::Z_AXIS, FRAC_PI_2));

        let aligned = CFrame::from_rotation_between_vectors(
            Vector3::new(5.0, 0.0, 0.0),
            Vector3::new(2.0, 0.0, 0.0),
        );
        assert_rotation_approx(aligned, CFrame::IDENTITY);

        let opposite =
            CFrame::from_rotation_between_vectors(Vector3::Y_AXIS, Vector3::new(0.0, -3.0, 0.0));
        assert_vector_approx(opposite * Vector3::Y_AXIS, -Vector3::Y_AXIS);
        assert_rotation_approx(opposite, CFrame::from_axis_angle(Vector3::X_AXIS, PI));

        let diagonal = CFrame::from_rotation_between_vectors(
            Vector3::new(1.0, 1.0, 0.0),
            Vector3::new(1.0, -1.0, 0.0),
        );
        assert_vector_approx(
            diagonal * normalize(Vector3::new(1.0, 1.0, 0.0)),
            normalize(Vector3::new(1.0, -1.0, 0.0)),
        );
    }

    #[test]
    fn angle_between_compares_orientation_only() {
        let quarter = CFrame::angles(0.0, FRAC_PI_2, 0.0);
        assert_approx(CFrame::IDENTITY.angle_between(quarter), FRAC_PI_2);
        assert_approx(quarter.angle_between(CFrame::IDENTITY), FRAC_PI_2);

        assert_approx(
            CFrame::new(5.0, 6.0, 7.0).angle_between(CFrame::new(-1.0, -2.0, -3.0)),
            0.0,
        );

        let three_quarters = CFrame::angles(0.0, 3.0 * FRAC_PI_2, 0.0);
        assert_approx(CFrame::IDENTITY.angle_between(three_quarters), FRAC_PI_2);

        let opposite = quarter.angle_between(CFrame::angles(0.0, -FRAC_PI_2, 0.0));
        assert_approx(opposite, PI);

        let a = CFrame::angles(0.3, -0.7, 1.1);
        let b = CFrame::angles(-0.2, 0.8, 0.1);
        assert_approx(a.angle_between(b), b.angle_between(a));
        assert!((0.0..=PI).contains(&a.angle_between(b)));
    }

    #[test]
    fn fuzzy_eq_checks_position_components_and_rotation_angle() {
        let frame = CFrame::new(10.0, 20.0, 30.0) * CFrame::angles(0.0, FRAC_PI_2, 0.0);
        assert!(frame.fuzzy_eq(frame));

        let close = frame + Vector3::new(1e-6, -1e-6, 1e-6);
        assert!(frame.fuzzy_eq(close));
        assert!(!frame.fuzzy_eq_with(close, 0.0));

        let far = frame + Vector3::new(0.02, 0.0, 0.0);
        assert!(!frame.fuzzy_eq_with(far, 0.01));

        let rotated = frame * CFrame::angles(0.005, 0.0, 0.0);
        assert!(frame.fuzzy_eq_with(rotated, 0.01));
        let rotated = frame * CFrame::angles(0.02, 0.0, 0.0);
        assert!(!frame.fuzzy_eq_with(rotated, 0.01));

        assert!(frame.fuzzy_eq(frame + Vector3::new(9e-6, 0.0, 0.0)));
        assert!(!frame.fuzzy_eq(frame + Vector3::new(1e-4, 0.0, 0.0)));
        assert!(!frame.fuzzy_eq_with(frame, -1.0));
        assert!(!frame.fuzzy_eq_with(frame, f32::NAN));
    }
}
