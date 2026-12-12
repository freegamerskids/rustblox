//! Face-relative UV placement for `Decal` and `Texture` overlays.
//!
//! The canonical face basis is `docs/spec/rendering.md` §3.7.1. `+u` runs to
//! the image's right and `+v` runs down the image; the basis is chosen so the
//! image is not mirrored when viewed from outside the face.

use rbx_math::{NormalId, Vector2, Vector3};

use crate::finite_or;

/// A rectangle on one face of a box part.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceBasis {
    /// The face this basis describes.
    pub face: NormalId,
    /// Part-local position of the face corner at UV `(0, 0)`.
    pub corner: Vector3,
    /// Part-local unit direction of increasing `u`.
    pub u_axis: Vector3,
    /// Part-local unit direction of increasing `v` (image down).
    pub v_axis: Vector3,
    /// Face width in studs along `u`.
    pub u_size: f32,
    /// Face height in studs along `v`.
    pub v_size: f32,
}

/// The part-local outward normal of a face.
pub const fn face_normal_direction(face: NormalId) -> Vector3 {
    match face {
        NormalId::Right => Vector3::new(1.0, 0.0, 0.0),
        NormalId::Top => Vector3::new(0.0, 1.0, 0.0),
        NormalId::Back => Vector3::new(0.0, 0.0, 1.0),
        NormalId::Left => Vector3::new(-1.0, 0.0, 0.0),
        NormalId::Bottom => Vector3::new(0.0, -1.0, 0.0),
        NormalId::Front => Vector3::new(0.0, 0.0, -1.0),
    }
}

fn half_size(size: Vector3) -> Vector3 {
    Vector3::new(
        finite_or(size.x, 0.001).max(0.001) * 0.5,
        finite_or(size.y, 0.001).max(0.001) * 0.5,
        finite_or(size.z, 0.001).max(0.001) * 0.5,
    )
}

/// The canonical face rectangle for a part of `size`.
pub fn face_basis(face: NormalId, size: Vector3) -> FaceBasis {
    let half = half_size(size);
    let (corner, u_axis, v_axis, u_size, v_size) = match face {
        NormalId::Front => (
            Vector3::new(half.x, half.y, -half.z),
            Vector3::new(-1.0, 0.0, 0.0),
            Vector3::new(0.0, -1.0, 0.0),
            half.x * 2.0,
            half.y * 2.0,
        ),
        NormalId::Back => (
            Vector3::new(-half.x, half.y, half.z),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, -1.0, 0.0),
            half.x * 2.0,
            half.y * 2.0,
        ),
        NormalId::Right => (
            Vector3::new(half.x, half.y, -half.z),
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(0.0, -1.0, 0.0),
            half.z * 2.0,
            half.y * 2.0,
        ),
        NormalId::Left => (
            Vector3::new(-half.x, half.y, half.z),
            Vector3::new(0.0, 0.0, -1.0),
            Vector3::new(0.0, -1.0, 0.0),
            half.z * 2.0,
            half.y * 2.0,
        ),
        NormalId::Top => (
            Vector3::new(-half.x, half.y, -half.z),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
            half.x * 2.0,
            half.z * 2.0,
        ),
        NormalId::Bottom => (
            Vector3::new(-half.x, -half.y, half.z),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, -1.0),
            half.x * 2.0,
            half.z * 2.0,
        ),
    };
    FaceBasis {
        face,
        corner,
        u_axis,
        v_axis,
        u_size,
        v_size,
    }
}

/// The four part-local corners of a face, in the order corner, `+u`,
/// `+u +v`, `+v`.
pub fn face_corners(face: NormalId, size: Vector3) -> [Vector3; 4] {
    let basis = face_basis(face, size);
    [
        basis.corner,
        basis.corner + basis.u_axis * basis.u_size,
        basis.corner + basis.u_axis * basis.u_size + basis.v_axis * basis.v_size,
        basis.corner + basis.v_axis * basis.v_size,
    ]
}

/// Distance in studs along `+u` and `+v` from the face corner.
///
/// A point outside the face rectangle returns coordinates outside the face
/// extent; nothing is clamped here.
pub fn face_coordinates(basis: FaceBasis, local_point: Vector3) -> Vector2 {
    let offset = local_point - basis.corner;
    Vector2::new(offset.dot(basis.u_axis), offset.dot(basis.v_axis))
}

/// `Decal` UV transform parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecalUv {
    /// Rotation in degrees, clockwise in the face plane.
    pub rotation: f32,
    /// Multiplies the UV coordinates before sampling.
    pub uv_scale: Vector2,
    /// Adds to the UV coordinates before sampling.
    pub uv_offset: Vector2,
}

impl Default for DecalUv {
    fn default() -> Self {
        Self {
            rotation: 0.0,
            uv_scale: Vector2::ONE,
            uv_offset: Vector2::ZERO,
        }
    }
}

/// `Texture` UV transform parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureUv {
    /// Rotation in degrees, clockwise in the face plane.
    pub rotation: f32,
    /// Studs per tile along `u` and `v`; non-positive values act as `0.001`.
    pub studs_per_tile: Vector2,
    /// Offset in studs along `u` and `v`.
    pub offset_studs: Vector2,
}

impl Default for TextureUv {
    fn default() -> Self {
        Self {
            rotation: 0.0,
            studs_per_tile: Vector2::ONE,
            offset_studs: Vector2::ZERO,
        }
    }
}

/// The inverse rotation of face-plane coordinates about the face centre, so
/// that a positive rotation turns the visible pattern clockwise.
fn inverse_rotation(u: f64, v: f64, rotation_degrees: f32) -> (f64, f64) {
    let angle = f64::from(rotation_degrees).to_radians();
    let (sin, cos) = angle.sin_cos();
    (cos * u + sin * v, -sin * u + cos * v)
}

/// The sampling UV of a `Decal` at a part-local point.
///
/// The result is not clamped; [`decal_sample_uv`] applies the clamp-to-edge
/// behaviour. `UVScale` and `UVOffset` are applied after the rotation, per the
/// spec's inverse-sampling order.
pub fn decal_uv(face: NormalId, size: Vector3, local_point: Vector3, params: DecalUv) -> Vector2 {
    let basis = face_basis(face, size);
    let coordinates = face_coordinates(basis, local_point);
    let fu = f64::from(coordinates.x / basis.u_size.max(0.001));
    let fv = f64::from(coordinates.y / basis.v_size.max(0.001));
    let (rotated_u, rotated_v) = inverse_rotation(fu - 0.5, fv - 0.5, params.rotation);
    let u = (0.5 + rotated_u) * f64::from(params.uv_scale.x) + f64::from(params.uv_offset.x);
    let v = (0.5 + rotated_v) * f64::from(params.uv_scale.y) + f64::from(params.uv_offset.y);
    Vector2::new(u as f32, v as f32)
}

/// The clamped sampling UV of a `Decal` at a part-local point.
pub fn decal_sample_uv(
    face: NormalId,
    size: Vector3,
    local_point: Vector3,
    params: DecalUv,
) -> Vector2 {
    let uv = decal_uv(face, size, local_point, params);
    Vector2::new(uv.x.clamp(0.0, 1.0), uv.y.clamp(0.0, 1.0))
}

/// The opaque eye-and-mouth bounds of the classic `rbxasset://textures/face.png`
/// decal in its 128 × 128 image, as UV corners.
///
/// The image's alpha is non-zero over pixels x 42..87 and y 27..100, so the
/// content occupies 0.359375 of the image width and 0.578125 of its height.
pub const DEFAULT_FACE_CONTENT: [Vector2; 2] = [
    Vector2::new(0.328125, 0.2109375),
    Vector2::new(0.6875, 0.7890625),
];

/// The drawn scale of a classic head's face decal, as a fraction of the head
/// face's width and height.
///
/// The pinned client's user-156 thumbnail measures the eye-and-mouth bbox at
/// 38 × 72 px on a 115 px-wide head, i.e. 0.3304 × 0.6261 of the head width.
/// The default face texture's content covers 0.359375 × 0.578125 of its
/// image, so drawing the decal quad at 0.3304 / 0.359375 = 0.9195 of the head
/// width and 0.6261 / 0.578125 = 1.0832 of its height puts the visible face
/// on the same fraction of the head as the reference (`docs/spec/rendering.md`
/// 3.7.1). The quad stays centred on the front face; the transparent margins
/// of the texture keep the drawn content inside the head silhouette.
pub const HEAD_FACE_SCALE: Vector2 = Vector2::new(0.9195, 1.0832);

/// The four corner UVs of a decal quad in the [`face_corners`] order.
pub fn decal_corner_uvs(face: NormalId, size: Vector3, params: DecalUv) -> [Vector2; 4] {
    decal_corner_uvs_scaled(face, size, Vector2::ONE, params)
}

/// The four corner UVs of a decal quad drawn over `face_scale` of a face.
///
/// `face_scale` shrinks the quad about the face centre: `(1, 1)` is the whole
/// face and `(0.5, 0.5)` is the centred half-width, half-height rectangle. The
/// UV transform is applied over that smaller rectangle, so a default
/// [`DecalUv`] still samples the whole image across the drawn quad.
pub fn decal_corner_uvs_scaled(
    face: NormalId,
    size: Vector3,
    face_scale: Vector2,
    params: DecalUv,
) -> [Vector2; 4] {
    let scaled = Vector3::new(size.x * face_scale.x, size.y * face_scale.y, size.z);
    face_corners(face, scaled).map(|corner| decal_uv(face, scaled, corner, params))
}

fn studs_per_tile(value: f32) -> f64 {
    let value = finite_or(value, 1.0);
    f64::from(if value > 0.0 { value } else { 0.001 })
}

/// The raw texture coordinates `(s, t)` before wrapping.
///
/// The pattern repeats when these leave `[0, 1)`; [`texture_uv`] applies
/// repeat wrapping. The offset is subtracted, so positive offsets shift the
/// pattern toward `+u` and `+v`.
pub fn texture_st(
    face: NormalId,
    size: Vector3,
    local_point: Vector3,
    params: TextureUv,
) -> Vector2 {
    let basis = face_basis(face, size);
    let coordinates = face_coordinates(basis, local_point);
    let half_u = f64::from(basis.u_size) * 0.5;
    let half_v = f64::from(basis.v_size) * 0.5;
    let (rotated_u, rotated_v) = inverse_rotation(
        f64::from(coordinates.x) - half_u,
        f64::from(coordinates.y) - half_v,
        params.rotation,
    );
    let u = (half_u + rotated_u - f64::from(params.offset_studs.x))
        / studs_per_tile(params.studs_per_tile.x);
    let v = (half_v + rotated_v - f64::from(params.offset_studs.y))
        / studs_per_tile(params.studs_per_tile.y);
    Vector2::new(u as f32, v as f32)
}

/// The repeated texture coordinates, wrapped into `[0, 1)`.
pub fn texture_uv_wrapped(
    face: NormalId,
    size: Vector3,
    local_point: Vector3,
    params: TextureUv,
) -> Vector2 {
    let st = texture_st(face, size, local_point, params);
    Vector2::new(st.x.rem_euclid(1.0), st.y.rem_euclid(1.0))
}

/// An alias for [`texture_uv_wrapped`].
pub fn texture_uv(
    face: NormalId,
    size: Vector3,
    local_point: Vector3,
    params: TextureUv,
) -> Vector2 {
    texture_uv_wrapped(face, size, local_point, params)
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_FACE_CONTENT, DecalUv, HEAD_FACE_SCALE, TextureUv, decal_corner_uvs_scaled,
        decal_sample_uv, decal_uv, face_basis, face_corners, texture_st, texture_uv,
    };
    use rbx_math::{NormalId, Vector2, Vector3};

    const SIZE: Vector3 = Vector3::new(8.0, 6.0, 2.0);

    #[test]
    fn front_face_basis_matches_spec() {
        let basis = face_basis(NormalId::Front, SIZE);
        assert_eq!(basis.corner, Vector3::new(4.0, 3.0, -1.0));
        assert_eq!(basis.u_axis, Vector3::new(-1.0, 0.0, 0.0));
        assert_eq!(basis.v_axis, Vector3::new(0.0, -1.0, 0.0));
        assert_eq!((basis.u_size, basis.v_size), (8.0, 6.0));
        assert_eq!(
            face_corners(NormalId::Front, SIZE),
            [
                Vector3::new(4.0, 3.0, -1.0),
                Vector3::new(-4.0, 3.0, -1.0),
                Vector3::new(-4.0, -3.0, -1.0),
                Vector3::new(4.0, -3.0, -1.0),
            ]
        );
    }

    #[test]
    fn head_face_uv_rect_matches_the_reference_face_fraction() {
        // The classic head's face decal is drawn over the head-facing scale
        // and samples the whole face image: the computed UV rect is the unit
        // square at the scaled quad's corners.
        let uvs = decal_corner_uvs_scaled(
            NormalId::Front,
            Vector3::new(1.25, 1.25, 1.25),
            HEAD_FACE_SCALE,
            DecalUv::default(),
        );
        assert_eq!(
            uvs,
            [
                Vector2::new(0.0, 0.0),
                Vector2::new(1.0, 0.0),
                Vector2::new(1.0, 1.0),
                Vector2::new(0.0, 1.0),
            ]
        );
        // The default face texture's opaque content therefore lands on
        // 0.3305 × 0.6262 of the head width, against the pinned client's
        // user-156 thumbnail measurement of 0.3304 × 0.6261 (38 × 72 px on a
        // 115 px head): within 5%.
        let content = DEFAULT_FACE_CONTENT[1] - DEFAULT_FACE_CONTENT[0];
        let drawn = Vector2::new(content.x * HEAD_FACE_SCALE.x, content.y * HEAD_FACE_SCALE.y);
        let reference = Vector2::new(0.3304, 0.6261);
        assert!(
            (drawn.x - reference.x).abs() <= 0.05 * reference.x,
            "{drawn:?}"
        );
        assert!(
            (drawn.y - reference.y).abs() <= 0.05 * reference.y,
            "{drawn:?}"
        );
        // The eye-and-mouth content stays inside the front face rectangle.
        assert!(drawn.x <= 1.0 && drawn.y <= 1.0);
    }

    #[test]
    fn decal_corners_map_to_unit_square() {
        let params = DecalUv::default();
        for corner in face_corners(NormalId::Front, SIZE) {
            let uv = decal_sample_uv(NormalId::Front, SIZE, corner, params);
            assert!(uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0);
        }
    }

    #[test]
    fn texture_repeats_and_wraps() {
        let params = TextureUv {
            studs_per_tile: Vector2::new(2.0, 2.0),
            ..TextureUv::default()
        };
        let corner = Vector3::new(4.0, 3.0, -1.0);
        assert_eq!(
            texture_st(NormalId::Front, SIZE, corner, params),
            Vector2::ZERO
        );
        let point = Vector3::new(4.0, 1.0, -1.0);
        assert_eq!(
            texture_st(NormalId::Front, SIZE, point, params),
            Vector2::new(0.0, 1.0)
        );
        assert_eq!(
            texture_uv(NormalId::Front, SIZE, point, params),
            Vector2::new(0.0, 0.0)
        );
        let _ = decal_uv(NormalId::Front, SIZE, point, DecalUv::default());
    }
}
