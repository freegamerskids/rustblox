//! Small column-major matrix helpers for the wgpu backend.
//!
//! `rbx-math` deliberately has no matrix type, so the GPU backend carries the
//! four matrices it needs: the world transform of a part, the camera view,
//! the projection and the sun-shadow light matrix. All matrices are
//! column-major and map directly to WGSL `mat4x4<f32>` values.

use rbx_math::{CFrame, Vector3};

use crate::camera::Projection;

/// The far plane used by the renderer. The spec requires at least `100000`
/// studs so the default `FogEnd` is meaningful.
pub const FAR_PLANE: f32 = 100_000.0;

/// A column-major 4x4 matrix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mat4 {
    /// Four columns of four components.
    pub columns: [[f32; 4]; 4],
}

impl Mat4 {
    /// The identity matrix.
    pub const IDENTITY: Self = Self {
        columns: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    /// The local-to-world matrix of a frame.
    pub fn from_cframe(cframe: CFrame) -> Self {
        let [x, y, z, r00, r01, r02, r10, r11, r12, r20, r21, r22] = cframe.get_components();
        Self {
            columns: [
                [r00, r10, r20, 0.0],
                [r01, r11, r21, 0.0],
                [r02, r12, r22, 0.0],
                [x, y, z, 1.0],
            ],
        }
    }

    /// A translation matrix.
    pub fn translation(offset: Vector3) -> Self {
        let mut matrix = Self::IDENTITY;
        matrix.columns[3] = [offset.x, offset.y, offset.z, 1.0];
        matrix
    }

    /// A frame plus a component-wise local scale.
    pub fn from_cframe_scale(cframe: CFrame, scale: Vector3) -> Self {
        let mut matrix = Self::from_cframe(cframe);
        for row in 0..3 {
            matrix.columns[0][row] *= scale.x;
            matrix.columns[1][row] *= scale.y;
            matrix.columns[2][row] *= scale.z;
        }
        matrix
    }

    /// The inverse-transpose upper-left 3x3 for a frame with a local scale.
    ///
    /// The frame rotation is orthonormal, so the result is the rotation
    /// matrix with each column divided by the matching scale. Packed as three
    /// `vec4` columns for WGSL's uniform `mat3x3<f32>`.
    pub fn normal_matrix(cframe: CFrame, scale: Vector3) -> [[f32; 4]; 3] {
        let right = cframe.right_vector();
        let up = cframe.up_vector();
        let back = -cframe.look_vector();
        let inverse = |value: f32| {
            if value.abs() <= 1.0e-6 {
                1.0e6
            } else {
                1.0 / value
            }
        };
        [
            [
                right.x * inverse(scale.x),
                right.y * inverse(scale.x),
                right.z * inverse(scale.x),
                0.0,
            ],
            [
                up.x * inverse(scale.y),
                up.y * inverse(scale.y),
                up.z * inverse(scale.y),
                0.0,
            ],
            [
                back.x * inverse(scale.z),
                back.y * inverse(scale.z),
                back.z * inverse(scale.z),
                0.0,
            ],
        ]
    }

    /// The matrix that negates the view-space Z axis so the projection
    /// functions receive a positive forward depth, matching the camera
    /// convention in `docs/spec/rendering.md`.
    pub const FLIP_Z: Self = Self {
        columns: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    /// Matrix product `self * rhs`.
    pub fn mul(self, rhs: Self) -> Self {
        let mut result = [[0.0_f32; 4]; 4];
        for (column, output) in result.iter_mut().enumerate() {
            for row in 0..4 {
                output[row] = (0..4)
                    .map(|k| self.columns[k][row] * rhs.columns[column][k])
                    .sum();
            }
        }
        Self { columns: result }
    }

    /// Transforms a point, returning the homogeneous result.
    pub fn transform_point(self, point: Vector3) -> [f32; 4] {
        let mut result = [0.0_f32; 4];
        for (row, output) in result.iter_mut().enumerate() {
            *output = self.columns[0][row] * point.x
                + self.columns[1][row] * point.y
                + self.columns[2][row] * point.z
                + self.columns[3][row];
        }
        result
    }

    /// The inverse, or `None` for a singular matrix.
    pub fn inverse(self) -> Option<Self> {
        let m = self.columns;
        let a00 = m[0][0];
        let a01 = m[0][1];
        let a02 = m[0][2];
        let a03 = m[0][3];
        let a10 = m[1][0];
        let a11 = m[1][1];
        let a12 = m[1][2];
        let a13 = m[1][3];
        let a20 = m[2][0];
        let a21 = m[2][1];
        let a22 = m[2][2];
        let a23 = m[2][3];
        let a30 = m[3][0];
        let a31 = m[3][1];
        let a32 = m[3][2];
        let a33 = m[3][3];
        let b00 = a00 * a11 - a01 * a10;
        let b01 = a00 * a12 - a02 * a10;
        let b02 = a00 * a13 - a03 * a10;
        let b03 = a01 * a12 - a02 * a11;
        let b04 = a01 * a13 - a03 * a11;
        let b05 = a02 * a13 - a03 * a12;
        let b06 = a20 * a31 - a21 * a30;
        let b07 = a20 * a32 - a22 * a30;
        let b08 = a20 * a33 - a23 * a30;
        let b09 = a21 * a32 - a22 * a31;
        let b10 = a21 * a33 - a23 * a31;
        let b11 = a22 * a33 - a23 * a32;
        let determinant = b00 * b11 - b01 * b10 + b02 * b09 + b03 * b08 - b04 * b07 + b05 * b06;
        if determinant.abs() <= f32::EPSILON {
            return None;
        }
        let inverse_determinant = 1.0 / determinant;
        Some(Self {
            columns: [
                [
                    (a11 * b11 - a12 * b10 + a13 * b09) * inverse_determinant,
                    (a02 * b10 - a01 * b11 - a03 * b09) * inverse_determinant,
                    (a31 * b05 - a32 * b04 + a33 * b03) * inverse_determinant,
                    (a22 * b04 - a21 * b05 - a23 * b03) * inverse_determinant,
                ],
                [
                    (a12 * b08 - a10 * b11 - a13 * b07) * inverse_determinant,
                    (a00 * b11 - a02 * b08 + a03 * b07) * inverse_determinant,
                    (a32 * b02 - a30 * b05 - a33 * b01) * inverse_determinant,
                    (a20 * b05 - a22 * b02 + a23 * b01) * inverse_determinant,
                ],
                [
                    (a10 * b10 - a11 * b08 + a13 * b06) * inverse_determinant,
                    (a01 * b08 - a00 * b10 - a03 * b06) * inverse_determinant,
                    (a30 * b04 - a31 * b02 + a33 * b00) * inverse_determinant,
                    (a21 * b02 - a20 * b04 - a23 * b00) * inverse_determinant,
                ],
                [
                    (a11 * b07 - a10 * b09 - a12 * b06) * inverse_determinant,
                    (a00 * b09 - a01 * b07 + a02 * b06) * inverse_determinant,
                    (a31 * b01 - a30 * b03 - a32 * b00) * inverse_determinant,
                    (a20 * b03 - a21 * b01 + a22 * b00) * inverse_determinant,
                ],
            ],
        })
    }
}

/// The camera view-projection matrix for a render frame.
pub(crate) fn view_projection(
    render_cframe: CFrame,
    projection: Projection,
    near_plane_z: f32,
) -> Mat4 {
    let near = (-near_plane_z).max(0.001);
    let far = FAR_PLANE.max(near + 1.0);
    let view = Mat4::FLIP_Z.mul(
        Mat4::from_cframe(render_cframe)
            .inverse()
            .unwrap_or(Mat4::IDENTITY),
    );
    let projection = if projection.perspective {
        let tan_v = (projection.tan_v as f32).max(1.0e-6);
        let tan_h = (projection.tan_h as f32).max(1.0e-6);
        let depth = far - near;
        Mat4 {
            columns: [
                [1.0 / tan_h, 0.0, 0.0, 0.0],
                [0.0, 1.0 / tan_v, 0.0, 0.0],
                [0.0, 0.0, far / depth, 1.0],
                [0.0, 0.0, -near * far / depth, 0.0],
            ],
        }
    } else {
        let half_w = (projection.half_w as f32).max(1.0e-6);
        let half_h = (projection.half_h as f32).max(1.0e-6);
        let depth = far - near;
        Mat4 {
            columns: [
                [1.0 / half_w, 0.0, 0.0, 0.0],
                [0.0, 1.0 / half_h, 0.0, 0.0],
                [0.0, 0.0, 1.0 / depth, 0.0],
                [0.0, 0.0, -near / depth, 1.0],
            ],
        }
    };
    projection.mul(view)
}

/// A right-handed look-at view matrix for a light.
pub(crate) fn look_at(eye: Vector3, target: Vector3) -> Option<Mat4> {
    let offset = target - eye;
    if offset.magnitude() <= 1.0e-6 {
        return None;
    }
    let direction = offset.unit();
    let up = if direction.y.abs() > 0.99 {
        Vector3::new(0.0, 0.0, 1.0)
    } else {
        Vector3::Y_AXIS
    };
    let right = direction.cross(up).unit();
    let true_up = right.cross(direction).unit();
    let back = -direction;
    let view = Mat4 {
        columns: [
            [right.x, true_up.x, back.x, 0.0],
            [right.y, true_up.y, back.y, 0.0],
            [right.z, true_up.z, back.z, 0.0],
            [-right.dot(eye), -true_up.dot(eye), -back.dot(eye), 1.0],
        ],
    };
    Some(Mat4::FLIP_Z.mul(view))
}

/// A perspective projection with NDC depth in `[0, 1]` and positive-forward
/// view space, matching [`look_at`]'s `FLIP_Z` view.
pub(crate) fn perspective(tan_v: f32, tan_h: f32, near: f32, far: f32) -> Mat4 {
    let near = near.max(1.0e-4);
    let far = far.max(near + 1.0e-3);
    let depth = far - near;
    Mat4 {
        columns: [
            [1.0 / tan_h.max(1.0e-6), 0.0, 0.0, 0.0],
            [0.0, 1.0 / tan_v.max(1.0e-6), 0.0, 0.0],
            [0.0, 0.0, far / depth, 1.0],
            [0.0, 0.0, -near * far / depth, 0.0],
        ],
    }
}

/// A local light's perspective view-projection looking along `direction`.
///
/// `up` is only used to build the view basis; the returned matrix maps the
/// light position to `(0, 0, 0)` and `position + direction * far` to depth 1.
pub(crate) fn light_view_projection(
    position: Vector3,
    direction: Vector3,
    up: Vector3,
    tan_half: f32,
    near: f32,
    far: f32,
) -> Option<Mat4> {
    if direction.magnitude() <= 1.0e-6 {
        return None;
    }
    let target = position + direction.unit();
    let view = look_at_with_up(position, target, up)?;
    Some(perspective(tan_half, tan_half, near, far).mul(view))
}

/// A look-at view with an explicit up vector.
fn look_at_with_up(eye: Vector3, target: Vector3, up: Vector3) -> Option<Mat4> {
    let offset = target - eye;
    if offset.magnitude() <= 1.0e-6 {
        return None;
    }
    let direction = offset.unit();
    let right = direction.cross(up);
    if right.magnitude() <= 1.0e-6 {
        return None;
    }
    let right = right.unit();
    let true_up = right.cross(direction).unit();
    let back = -direction;
    Some(Mat4::FLIP_Z.mul(Mat4 {
        columns: [
            [right.x, true_up.x, back.x, 0.0],
            [right.y, true_up.y, back.y, 0.0],
            [right.z, true_up.z, back.z, 0.0],
            [-right.dot(eye), -true_up.dot(eye), -back.dot(eye), 1.0],
        ],
    }))
}

/// An orthographic projection covering `[-half_w, half_w]` and
/// `[-half_h, half_h]`, with NDC depth in `[0, 1]`.
pub(crate) fn orthographic(half_w: f32, half_h: f32, near: f32, far: f32) -> Mat4 {
    let depth = (far - near).max(1.0e-6);
    Mat4 {
        columns: [
            [1.0 / half_w.max(1.0e-6), 0.0, 0.0, 0.0],
            [0.0, 1.0 / half_h.max(1.0e-6), 0.0, 0.0],
            [0.0, 0.0, 1.0 / depth, 0.0],
            [0.0, 0.0, -near / depth, 1.0],
        ],
    }
}

/// The sun-shadow view-projection: an orthographic camera centred on the
/// focus point and covering the spec's 512-stud cube.
pub(crate) fn sun_light_matrix(focus: Vector3, sun_direction: Vector3) -> Option<Mat4> {
    let direction = sun_direction.unit();
    if sun_direction.magnitude() <= 1.0e-6 {
        return None;
    }
    let eye = focus + direction * 300.0;
    let view = look_at(eye, focus)?;
    Some(orthographic(256.0, 256.0, 0.1, 600.0).mul(view))
}

#[cfg(test)]
mod tests {
    use super::{Mat4, orthographic, sun_light_matrix, view_projection};
    use crate::camera::Projection;
    use rbx_math::{CFrame, Vector3};

    fn projection(perspective: bool, tan_v: f64, tan_h: f64) -> Projection {
        Projection {
            perspective,
            tan_v,
            tan_h,
            half_w: if perspective { 0.0 } else { 10.0 },
            half_h: if perspective { 0.0 } else { 10.0 },
            aspect: 1.0,
        }
    }

    #[test]
    fn inverse_round_trips_identity() {
        let matrix = Mat4::from_cframe(CFrame::new(3.0, -2.0, 5.0));
        let inverse = matrix.inverse().unwrap();
        let identity = matrix.mul(inverse);
        for (column, values) in identity.columns.iter().enumerate() {
            for (row, value) in values.iter().enumerate() {
                let expected = if column == row { 1.0 } else { 0.0 };
                assert!((value - expected).abs() < 1.0e-5);
            }
        }
    }

    #[test]
    fn perspective_center_maps_to_clip_depth() {
        let matrix = view_projection(CFrame::IDENTITY, projection(true, 1.0, 1.0), -0.5);
        let clip = matrix.transform_point(Vector3::new(0.0, 0.0, -10.0));
        assert!(clip[0].abs() < 1.0e-6);
        assert!(clip[1].abs() < 1.0e-6);
        assert!((clip[3] - 10.0).abs() < 1.0e-4);
        let near = 0.5_f32;
        let far = super::FAR_PLANE;
        let ndc = far / (far - near) - near * far / ((far - near) * 10.0);
        assert!((clip[2] / clip[3] - ndc).abs() < 1.0e-4);
    }

    #[test]
    fn orthographic_center_maps_to_zero() {
        let matrix = orthographic(10.0, 10.0, 0.5, 100.0);
        let clip = matrix.transform_point(Vector3::new(0.0, 0.0, 0.5));
        assert!(clip[0].abs() < 1.0e-6);
        assert!(clip[1].abs() < 1.0e-6);
        assert!(clip[2].abs() < 1.0e-6);
        assert!((clip[3] - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn sun_light_matrix_covers_focus() {
        let focus = Vector3::new(1.0, 2.0, 3.0);
        let matrix = sun_light_matrix(focus, Vector3::new(0.0, 1.0, 0.0)).unwrap();
        let clip = matrix.transform_point(focus);
        assert!(clip[0].abs() < 1.0e-4);
        assert!(clip[1].abs() < 1.0e-4);
        assert!((0.0..=1.0).contains(&(clip[2] / clip[3])));
    }
}
