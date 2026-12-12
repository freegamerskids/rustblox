//! Primitive and built-in `SpecialMesh` geometry.
//!
//! Primitive tessellation follows `docs/spec/rendering.md` §3.5.2: a
//! 12-triangle block, a 32×16 UV sphere for balls, a 32-segment cylinder,
//! exact planar wedge and corner-wedge triangles, and a Y-axis capsule.
//! Curved silhouettes stay within the spec's `0.01` stud tolerance at the
//! default quality level.
//!
//! Section 3.6.2 also needs the built-in `SpecialMesh` meshes: the classic
//! head is a rounded block (not a sphere), the deprecated torso is a bevelled
//! block, and `Prism`, `Pyramid` and `ParallelRamp` have their own silhouettes.
//! [`rounded_box_mesh`] builds the block-like meshes with analytic normals;
//! [`special_mesh_unit`] caches one unit-box mesh per shape. All triangles are
//! counter-clockwise when viewed from outside.

use std::sync::{Arc, LazyLock};

use rbx_math::{Vector2, Vector3};

use crate::finite_or;

/// Longitude segments of the ball and capsule.
const BALL_LONGITUDE_SEGMENTS: usize = 32;
/// Latitude segments of the ball.
const BALL_LATITUDE_SEGMENTS: usize = 16;
/// Radial segments of the cylinder.
const CYLINDER_RADIAL_SEGMENTS: usize = 32;
/// Longitude segments of the capsule cap.
const CAPSULE_LONGITUDE_SEGMENTS: usize = 32;
/// Latitude segments of one capsule hemisphere.
const CAPSULE_HEMISPHERE_SEGMENTS: usize = 8;
/// Segments across one 90-degree rounding arc of a generated rounded box.
const ROUNDED_BOX_SEGMENTS: usize = 8;

/// The head mesh's rounding profile, as a fraction of the unit box's size.
///
/// Derived from the pinned client's `content/avatar/heads/head.mesh` (runtime
/// content, not vendored). Its bounds are 1.19785 × 1.20242 × 1.19785 and its
/// front silhouette is full width at 25%, 50% and 75% of the height: the
/// widest rings at |y| = 0.30061 reach |x| = |z| = 0.59892, the full half
/// extent. Above that the rings are |y| = 0.41564, 0.51317, 0.57833 and
/// 0.60121 with radial extents 0.57613, 0.51121, 0.41406 and 0.29946. Fitting
/// a quarter ellipse to those four rings gives radial radius 0.29946 and
/// vertical radius 0.30061 around the centre (0.29946, 0.30061), i.e. exactly
/// 25% of the box width and height (residual < 0.5%); the flat top is half the
/// width. A corner radius of 0.25 on all three axes therefore reproduces the
/// client mesh's silhouette at 25/50/75% height, its 50%-wide flat top and its
/// 0.25 silhouette corner radius (`docs/spec/rendering.md` 3.6.2).
const HEAD_ROUNDING: Vector3 = Vector3::new(0.25, 0.25, 0.25);

/// The deprecated torso mesh's rounding profile, as a fraction of the unit box.
///
/// Derived from the pinned client's `content/avatar/meshes/torso.mesh`
/// (runtime content, not vendored). The mesh is a 2 × 2 × 1 bevelled block:
/// its front face spans x/y ±0.935 at z = ±0.5, and the bevel reaches the
/// body edge x/y ±1.0 at z = ±0.435. The 0.065 inset is 0.065/2 = 0.0325 of
/// the normalised box width and height and 0.065/1 = 0.065 of its depth, so
/// the normalised radii are (0.0325, 0.0325, 0.065).
const TORSO_ROUNDING: Vector3 = Vector3::new(0.0325, 0.0325, 0.065);

/// The six primitive part shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PartShape {
    /// Axis-aligned box.
    Block,
    /// Ellipsoid with smooth normals.
    Ball,
    /// X-axis cylinder with flat caps.
    Cylinder,
    /// Triangular prism with its slope on the front and top edge.
    Wedge,
    /// Rectangular pyramid with its apex above `(+X, +Z)`.
    CornerWedge,
    /// Y-axis capsule with hemispherical caps.
    Capsule,
}

impl PartShape {
    /// Maps the `PartType` enum value to a shape.
    ///
    /// `0` is `Ball`, `1` `Block`, `2` `Cylinder`, `3` `Wedge`, `4`
    /// `CornerWedge` and `5` the compatibility `Capsule` value.
    pub const fn from_enum_value(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Ball),
            1 => Some(Self::Block),
            2 => Some(Self::Cylinder),
            3 => Some(Self::Wedge),
            4 => Some(Self::CornerWedge),
            5 => Some(Self::Capsule),
            _ => None,
        }
    }

    /// The `PartType` enum value.
    pub const fn enum_value(self) -> i32 {
        match self {
            Self::Ball => 0,
            Self::Block => 1,
            Self::Cylinder => 2,
            Self::Wedge => 3,
            Self::CornerWedge => 4,
            Self::Capsule => 5,
        }
    }
}

/// Clamps every size component to at least `0.001` studs for drawing.
pub fn clamp_part_size(size: Vector3) -> Vector3 {
    Vector3::new(
        finite_or(size.x, 0.001).max(0.001),
        finite_or(size.y, 0.001).max(0.001),
        finite_or(size.z, 0.001).max(0.001),
    )
}

/// An axis-aligned box, usually a world-space bounds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bounds {
    /// Minimum corner.
    pub min: Vector3,
    /// Maximum corner.
    pub max: Vector3,
}

impl Bounds {
    /// Bounds from minimum and maximum corners.
    pub const fn new(min: Vector3, max: Vector3) -> Self {
        Self { min, max }
    }

    /// Bounds centred on `center` with the given full `size`.
    pub fn from_center_size(center: Vector3, size: Vector3) -> Self {
        let half = size * 0.5;
        Self {
            min: center - half,
            max: center + half,
        }
    }

    /// The box centre.
    pub fn center(self) -> Vector3 {
        (self.min + self.max) * 0.5
    }

    /// The full size along each axis.
    pub fn size(self) -> Vector3 {
        self.max - self.min
    }

    /// The eight corners, in min/max bit order.
    pub fn corners(self) -> [Vector3; 8] {
        [
            Vector3::new(self.min.x, self.min.y, self.min.z),
            Vector3::new(self.max.x, self.min.y, self.min.z),
            Vector3::new(self.min.x, self.max.y, self.min.z),
            Vector3::new(self.max.x, self.max.y, self.min.z),
            Vector3::new(self.min.x, self.min.y, self.max.z),
            Vector3::new(self.max.x, self.min.y, self.max.z),
            Vector3::new(self.min.x, self.max.y, self.max.z),
            Vector3::new(self.max.x, self.max.y, self.max.z),
        ]
    }

    /// The axis-aligned bounds of the eight transformed corners.
    pub fn transformed(self, cframe: rbx_math::CFrame) -> Self {
        let mut iterator = self.corners().into_iter().map(|point| cframe * point);
        let first = iterator.next().unwrap_or_default();
        iterator.fold(
            Self {
                min: first,
                max: first,
            },
            |bounds, point| Self {
                min: bounds.min.min(point),
                max: bounds.max.max(point),
            },
        )
    }

    /// Whether `point` lies inside the box, edges inclusive.
    pub fn contains(self, point: Vector3) -> bool {
        (self.min.x..=self.max.x).contains(&point.x)
            && (self.min.y..=self.max.y).contains(&point.y)
            && (self.min.z..=self.max.z).contains(&point.z)
    }
}

/// Why [`MeshData::new`] rejected a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshError {
    /// The position, normal and UV arrays have different lengths.
    LengthMismatch {
        /// Number of positions.
        positions: usize,
        /// Number of normals.
        normals: usize,
        /// Number of UVs.
        uvs: usize,
    },
    /// An index is outside the position array.
    IndexOutOfRange {
        /// The offending index.
        index: u32,
        /// Number of vertices.
        vertices: usize,
    },
}

impl std::fmt::Display for MeshError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LengthMismatch {
                positions,
                normals,
                uvs,
            } => write!(
                formatter,
                "mesh arrays differ in length: {positions} positions, {normals} normals, {uvs} uvs"
            ),
            Self::IndexOutOfRange { index, vertices } => {
                write!(
                    formatter,
                    "mesh index {index} is out of range for {vertices} vertices"
                )
            }
        }
    }
}

impl std::error::Error for MeshError {}

/// CPU vertex and index data for one mesh.
///
/// Positions, normals, UVs and tangents are parallel arrays; `indices` holds
/// triangle corners in groups of three.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MeshData {
    /// Vertex positions in part-local studs.
    pub positions: Vec<Vector3>,
    /// Vertex normals, unit length where the surface is smooth.
    pub normals: Vec<Vector3>,
    /// Texture coordinates.
    pub uvs: Vec<Vector2>,
    /// Tangent-space basis tangents. XYZ is the unit tangent and W is the
    /// bitangent handedness (`±1`) for `bitangent = cross(normal, tangent) * w`.
    pub tangents: Vec<[f32; 4]>,
    /// Triangle indices.
    pub indices: Vec<u32>,
    /// Local-space axis-aligned bounds of the positions.
    pub bounds: Bounds,
}

impl MeshData {
    /// Builds a mesh, validating parallel-array lengths and indices.
    pub fn new(
        positions: Vec<Vector3>,
        normals: Vec<Vector3>,
        uvs: Vec<Vector2>,
        indices: Vec<u32>,
    ) -> Result<Self, MeshError> {
        if positions.len() != normals.len() || positions.len() != uvs.len() {
            return Err(MeshError::LengthMismatch {
                positions: positions.len(),
                normals: normals.len(),
                uvs: uvs.len(),
            });
        }
        let vertices = positions.len();
        if let Some(&index) = indices.iter().find(|&&index| index as usize >= vertices) {
            return Err(MeshError::IndexOutOfRange { index, vertices });
        }
        Ok(Self::assemble(positions, normals, uvs, indices))
    }

    fn assemble(
        positions: Vec<Vector3>,
        normals: Vec<Vector3>,
        uvs: Vec<Vector2>,
        indices: Vec<u32>,
    ) -> Self {
        let bounds = positions
            .iter()
            .fold(None, |bounds: Option<Bounds>, point| {
                Some(match bounds {
                    None => Bounds {
                        min: *point,
                        max: *point,
                    },
                    Some(bounds) => Bounds {
                        min: bounds.min.min(*point),
                        max: bounds.max.max(*point),
                    },
                })
            });
        let tangents = generate_tangents(&positions, &normals, &uvs, &indices);
        Self {
            positions,
            normals,
            uvs,
            tangents,
            indices,
            bounds: bounds.unwrap_or_default(),
        }
    }

    /// The number of vertices.
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// The number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Whether the mesh has no triangles.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// The three corners of triangle `index`, if it exists.
    pub fn triangle(&self, index: usize) -> Option<[Vector3; 3]> {
        let base = index.checked_mul(3)?;
        let vertices = [
            *self.indices.get(base)? as usize,
            *self.indices.get(base + 1)? as usize,
            *self.indices.get(base + 2)? as usize,
        ];
        Some(vertices.map(|vertex| self.positions[vertex]))
    }
}

/// Computes one tangent per vertex from the UV derivatives.
///
/// Degenerate UV triangles contribute nothing; a vertex whose accumulated
/// tangent is parallel to its normal falls back to an orthogonal axis. The
/// handedness is the sign of the UV triangle determinant that contributed
/// most strongly, so a mirrored mapping flips the bitangent.
fn generate_tangents(
    positions: &[Vector3],
    normals: &[Vector3],
    uvs: &[Vector2],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    let mut sums = vec![Vector3::ZERO; positions.len()];
    let mut handedness = vec![0.0_f32; positions.len()];
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = [
            triangle[0] as usize,
            triangle[1] as usize,
            triangle[2] as usize,
        ];
        let (Some(&origin), Some(&edge1), Some(&edge2)) =
            (positions.get(a), positions.get(b), positions.get(c))
        else {
            continue;
        };
        let (Some(&uv0), Some(&uv1), Some(&uv2)) = (uvs.get(a), uvs.get(b), uvs.get(c)) else {
            continue;
        };
        let edge1 = edge1 - origin;
        let edge2 = edge2 - origin;
        let uv1 = uv1 - uv0;
        let uv2 = uv2 - uv0;
        let determinant = uv1.x * uv2.y - uv2.x * uv1.y;
        if determinant.abs() < 1.0e-12 {
            continue;
        }
        let reciprocal = 1.0 / determinant;
        let tangent = (edge1 * uv2.y - edge2 * uv1.y) * reciprocal;
        let sign = if determinant < 0.0 { -1.0 } else { 1.0 };
        for vertex in [a, b, c] {
            if let (Some(sum), Some(handed)) = (sums.get_mut(vertex), handedness.get_mut(vertex)) {
                *sum = *sum + tangent;
                *handed += sign;
            }
        }
    }
    positions
        .iter()
        .zip(normals)
        .zip(&sums)
        .zip(&handedness)
        .map(|(((&_position, &normal), &sum), &sign)| {
            let normal = normal.unit();
            let projected = sum - normal * normal.dot(sum);
            let tangent = if projected.dot(projected) > 1.0e-12 {
                projected.unit()
            } else {
                let axis = if normal.x.abs() < 0.9 {
                    Vector3::X_AXIS
                } else {
                    Vector3::Y_AXIS
                };
                (axis - normal * normal.dot(axis)).unit()
            };
            let w = if sign < 0.0 { -1.0 } else { 1.0 };
            [tangent.x, tangent.y, tangent.z, w]
        })
        .collect()
}

struct MeshBuilder {
    positions: Vec<Vector3>,
    normals: Vec<Vector3>,
    uvs: Vec<Vector2>,
    indices: Vec<u32>,
}

impl MeshBuilder {
    fn with_capacity(vertices: usize, indices: usize) -> Self {
        Self {
            positions: Vec::with_capacity(vertices),
            normals: Vec::with_capacity(vertices),
            uvs: Vec::with_capacity(vertices),
            indices: Vec::with_capacity(indices),
        }
    }

    fn vertex(&mut self, position: Vector3, normal: Vector3, uv: Vector2) -> u32 {
        let index = self.positions.len() as u32;
        self.positions.push(position);
        self.normals.push(normal);
        self.uvs.push(uv);
        index
    }

    fn triangle(&mut self, a: u32, b: u32, c: u32) {
        self.indices.extend([a, b, c]);
    }

    fn quad(&mut self, a: u32, b: u32, c: u32, d: u32) {
        self.triangle(a, b, c);
        self.triangle(a, c, d);
    }

    fn face(&mut self, corners: [Vector3; 4], normal: Vector3, uvs: [Vector2; 4]) {
        let indices = [
            self.vertex(corners[0], normal, uvs[0]),
            self.vertex(corners[1], normal, uvs[1]),
            self.vertex(corners[2], normal, uvs[2]),
            self.vertex(corners[3], normal, uvs[3]),
        ];
        self.quad(indices[0], indices[1], indices[2], indices[3]);
    }

    fn finish(self) -> MeshData {
        MeshData::assemble(self.positions, self.normals, self.uvs, self.indices)
    }
}

/// The built-in `SpecialMesh` shapes this crate generates itself.
///
/// `Wedge`, `Brick`, `Sphere`, `Cylinder` and `CornerWedge` reuse the part
/// primitives; the remaining legacy shapes have no `PartShape` equivalent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpecialMeshShape {
    /// The classic rounded head block.
    Head,
    /// The deprecated bevelled torso block.
    Torso,
    /// A triangular prism with its ridge along Z.
    Prism,
    /// A square pyramid with its apex on the +Y axis.
    Pyramid,
    /// A sheared ramp block whose top and bottom faces stay parallel.
    ParallelRamp,
}

impl SpecialMeshShape {
    /// Maps a `SpecialMesh.MeshType` value to a generated shape.
    ///
    /// `Head` (0), `Torso` (1), `Prism` (7), `Pyramid` (8) and
    /// `ParallelRamp` (9) are generated here. `Wedge` (2), `Sphere` (3),
    /// `Cylinder` (4), `Brick` (6), `RightAngleRamp` (10) and `CornerWedge`
    /// (11) map onto the matching [`PartShape`] primitive.
    pub const fn from_mesh_type(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Head),
            1 => Some(Self::Torso),
            7 => Some(Self::Prism),
            8 => Some(Self::Pyramid),
            9 => Some(Self::ParallelRamp),
            _ => None,
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Head => 0,
            Self::Torso => 1,
            Self::Prism => 2,
            Self::Pyramid => 3,
            Self::ParallelRamp => 4,
        }
    }
}

static SPECIAL_MESHES: LazyLock<[Arc<MeshData>; 5]> = LazyLock::new(|| {
    [
        Arc::new(rounded_box_mesh(Vector3::ONE, HEAD_ROUNDING)),
        Arc::new(rounded_box_mesh(Vector3::ONE, TORSO_ROUNDING)),
        Arc::new(prism_mesh()),
        Arc::new(pyramid_mesh()),
        Arc::new(parallel_ramp_mesh()),
    ]
});

/// The unit-box geometry of a generated `SpecialMesh` shape.
///
/// The mesh is centred on the origin with a `1 × 1 × 1` bounding box and is
/// cached for the lifetime of the process, so the renderer's mesh cache keys
/// it once and every instance shares the upload.
pub fn special_mesh_unit(shape: SpecialMeshShape) -> Arc<MeshData> {
    Arc::clone(&SPECIAL_MESHES[shape.index()])
}

/// Generates a block whose edges and corners are rounded by `radii`.
///
/// `radii` names the ellipsoid radius along each axis; the flat face
/// rectangles are inset by the corresponding radii, and the twelve edges and
/// eight corners are swept between them. All normals are analytic, so the
/// rounded surface shades smoothly while each flat face stays flat. The
/// result is centred on the origin with a bounding box of `size`.
pub fn rounded_box_mesh(size: Vector3, radii: Vector3) -> MeshData {
    let size = clamp_part_size(size);
    let half = size * 0.5;
    let radii = Vector3::new(
        finite_or(radii.x, 0.0).clamp(0.001, half.x * 0.999),
        finite_or(radii.y, 0.0).clamp(0.001, half.y * 0.999),
        finite_or(radii.z, 0.0).clamp(0.001, half.z * 0.999),
    );
    let core = half - radii;
    let segments = ROUNDED_BOX_SEGMENTS;
    let vertices = 6 * 4 + 12 * (segments + 1) * 2 + 8 * (segments * (segments + 1) + 1);
    let triangles = 6 * 2 + 12 * segments * 2 + 8 * (segments * segments * 2 + segments);
    let mut builder = MeshBuilder::with_capacity(vertices, triangles * 3);
    for axis in 0..3 {
        for sign in [-1.0_f32, 1.0] {
            add_rounded_face(&mut builder, half, core, axis, sign, size);
        }
    }
    for first in 0..3 {
        for second in first + 1..3 {
            for sign_first in [-1.0_f32, 1.0] {
                for sign_second in [-1.0_f32, 1.0] {
                    add_rounded_edge(
                        &mut builder,
                        core,
                        radii,
                        RoundedEdge {
                            first,
                            second,
                            sign_first,
                            sign_second,
                        },
                        size,
                    );
                }
            }
        }
    }
    for sign_x in [-1.0_f32, 1.0] {
        for sign_y in [-1.0_f32, 1.0] {
            for sign_z in [-1.0_f32, 1.0] {
                add_rounded_corner(&mut builder, core, radii, sign_x, sign_y, sign_z, size);
            }
        }
    }
    builder.finish()
}

/// One axis unit vector.
fn axis_unit(axis: usize) -> Vector3 {
    match axis {
        0 => Vector3::X_AXIS,
        1 => Vector3::Y_AXIS,
        _ => Vector3::Z_AXIS,
    }
}

/// The component of `value` along `axis`.
fn axis_get(value: Vector3, axis: usize) -> f32 {
    match axis {
        0 => value.x,
        1 => value.y,
        _ => value.z,
    }
}

/// A copy of `value` with `axis` replaced.
fn axis_set(mut value: Vector3, axis: usize, component: f32) -> Vector3 {
    match axis {
        0 => value.x = component,
        1 => value.y = component,
        _ => value.z = component,
    }
    value
}

/// A box-projected texture coordinate for a rounded-block vertex.
///
/// The generated special meshes have no albedo texture of their own; this
/// mapping only keeps the tangent basis well conditioned and the material
/// patterns contiguous within each patch.
fn rounded_box_uv(position: Vector3, size: Vector3) -> Vector2 {
    let (ax, ay, az) = (position.x.abs(), position.y.abs(), position.z.abs());
    if ax >= ay && ax >= az {
        Vector2::new(position.z / size.z + 0.5, 0.5 - position.y / size.y)
    } else if ay >= az {
        Vector2::new(position.x / size.x + 0.5, 0.5 - position.z / size.z)
    } else {
        Vector2::new(position.x / size.x + 0.5, 0.5 - position.y / size.y)
    }
}

/// Adds a quad with the winding that faces away from its vertex normals.
fn push_patch_quad(builder: &mut MeshBuilder, mut corners: [(Vector3, Vector3); 4], size: Vector3) {
    let geometric = (corners[1].0 - corners[0].0).cross(corners[2].0 - corners[0].0);
    let average = (corners[0].1 + corners[1].1 + corners[2].1 + corners[3].1) * 0.25;
    if geometric.dot(average) < 0.0 {
        corners.swap(1, 3);
    }
    let indices = corners
        .map(|(position, normal)| builder.vertex(position, normal, rounded_box_uv(position, size)));
    builder.quad(indices[0], indices[1], indices[2], indices[3]);
}

/// Adds a triangle with the winding that faces away from its vertex normals.
fn push_patch_triangle(
    builder: &mut MeshBuilder,
    mut corners: [(Vector3, Vector3); 3],
    size: Vector3,
) {
    let geometric = (corners[1].0 - corners[0].0).cross(corners[2].0 - corners[0].0);
    let average = (corners[0].1 + corners[1].1 + corners[2].1) / 3.0;
    if geometric.dot(average) < 0.0 {
        corners.swap(1, 2);
    }
    let indices = corners
        .map(|(position, normal)| builder.vertex(position, normal, rounded_box_uv(position, size)));
    builder.triangle(indices[0], indices[1], indices[2]);
}

/// Adds one flat face of a rounded box.
fn add_rounded_face(
    builder: &mut MeshBuilder,
    half: Vector3,
    core: Vector3,
    axis: usize,
    sign: f32,
    size: Vector3,
) {
    let normal = axis_unit(axis) * sign;
    let mut center = Vector3::ZERO;
    center = axis_set(center, axis, axis_get(half, axis) * sign);
    let first = (axis + 1) % 3;
    let second = (axis + 2) % 3;
    let du = axis_unit(first) * axis_get(core, first);
    let dv = axis_unit(second) * axis_get(core, second);
    push_patch_quad(
        builder,
        [
            (center - du - dv, normal),
            (center - du + dv, normal),
            (center + du + dv, normal),
            (center + du - dv, normal),
        ],
        size,
    );
}

/// The two axes and signs of one rounded-box edge.
#[derive(Clone, Copy)]
struct RoundedEdge {
    first: usize,
    second: usize,
    sign_first: f32,
    sign_second: f32,
}

/// Adds one quarter-ellipse edge strip of a rounded box.
fn add_rounded_edge(
    builder: &mut MeshBuilder,
    core: Vector3,
    radii: Vector3,
    edge: RoundedEdge,
    size: Vector3,
) {
    let RoundedEdge {
        first,
        second,
        sign_first,
        sign_second,
    } = edge;
    let third = 3 - first - second;
    let core_first = axis_get(core, first);
    let core_second = axis_get(core, second);
    let core_third = axis_get(core, third);
    let radius_first = axis_get(radii, first);
    let radius_second = axis_get(radii, second);
    let mut previous: Option<[(Vector3, Vector3); 2]> = None;
    for step in 0..=ROUNDED_BOX_SEGMENTS {
        let angle = std::f64::consts::FRAC_PI_2 * (step as f64) / (ROUNDED_BOX_SEGMENTS as f64);
        let (sin, cos) = angle.sin_cos();
        let mut normal = Vector3::ZERO;
        normal = axis_set(normal, first, sign_first * cos as f32 / radius_first);
        normal = axis_set(normal, second, sign_second * sin as f32 / radius_second);
        let normal = normal.unit();
        let mut ring = [(Vector3::ZERO, normal); 2];
        for (slot, sign_third) in ring.iter_mut().zip([-1.0_f32, 1.0]) {
            let mut position = Vector3::ZERO;
            position = axis_set(
                position,
                first,
                sign_first * (core_first + radius_first * cos as f32),
            );
            position = axis_set(
                position,
                second,
                sign_second * (core_second + radius_second * sin as f32),
            );
            position = axis_set(position, third, sign_third * core_third);
            *slot = (position, normal);
        }
        if let Some(previous) = previous {
            push_patch_quad(builder, [previous[0], previous[1], ring[1], ring[0]], size);
        }
        previous = Some(ring);
    }
}

/// Adds one ellipsoid-octant corner of a rounded box.
fn add_rounded_corner(
    builder: &mut MeshBuilder,
    core: Vector3,
    radii: Vector3,
    sign_x: f32,
    sign_y: f32,
    sign_z: f32,
    size: Vector3,
) {
    let center = Vector3::new(sign_x * core.x, sign_y * core.y, sign_z * core.z);
    let mut previous: Option<Vec<(Vector3, Vector3)>> = None;
    for ring_index in 0..ROUNDED_BOX_SEGMENTS {
        let phi = std::f64::consts::FRAC_PI_2 * (ring_index as f64) / (ROUNDED_BOX_SEGMENTS as f64);
        let (sin_phi, cos_phi) = phi.sin_cos();
        let mut ring = Vec::with_capacity(ROUNDED_BOX_SEGMENTS + 1);
        for sample in 0..=ROUNDED_BOX_SEGMENTS {
            let theta =
                std::f64::consts::FRAC_PI_2 * (sample as f64) / (ROUNDED_BOX_SEGMENTS as f64);
            let (sin_theta, cos_theta) = theta.sin_cos();
            let offset = Vector3::new(
                sign_x * radii.x * (cos_phi * cos_theta) as f32,
                sign_y * radii.y * sin_phi as f32,
                sign_z * radii.z * (cos_phi * sin_theta) as f32,
            );
            let normal = Vector3::new(
                offset.x / (radii.x * radii.x),
                offset.y / (radii.y * radii.y),
                offset.z / (radii.z * radii.z),
            )
            .unit();
            ring.push((center + offset, normal));
        }
        if let Some(previous) = previous.as_ref() {
            for sample in 0..ROUNDED_BOX_SEGMENTS {
                push_patch_quad(
                    builder,
                    [
                        previous[sample],
                        previous[sample + 1],
                        ring[sample + 1],
                        ring[sample],
                    ],
                    size,
                );
            }
        }
        previous = Some(ring);
    }
    let Some(last) = previous else {
        return;
    };
    let pole = (
        center + Vector3::new(0.0, sign_y * radii.y, 0.0),
        Vector3::new(0.0, sign_y, 0.0),
    );
    for sample in 0..ROUNDED_BOX_SEGMENTS {
        push_patch_triangle(builder, [last[sample], last[sample + 1], pole], size);
    }
}

/// The outward normal of a convex polygon centred around the origin.
fn convex_normal(corners: &[Vector3]) -> Vector3 {
    let geometric = (corners[1] - corners[0])
        .cross(corners[2] - corners[0])
        .unit();
    let mut centroid = Vector3::ZERO;
    for corner in corners {
        centroid = centroid + *corner;
    }
    centroid = centroid * (1.0 / corners.len() as f32);
    if geometric.dot(centroid) < 0.0 {
        -geometric
    } else {
        geometric
    }
}

/// Adds a flat convex quad with its outward normal computed from the winding.
fn push_flat_quad(builder: &mut MeshBuilder, corners: [Vector3; 4], size: Vector3) {
    let normal = convex_normal(&corners);
    push_patch_quad(builder, corners.map(|corner| (corner, normal)), size);
}

/// Adds a flat convex triangle with its outward normal computed from the winding.
fn push_flat_triangle(builder: &mut MeshBuilder, corners: [Vector3; 3], size: Vector3) {
    let normal = convex_normal(&corners);
    push_patch_triangle(builder, corners.map(|corner| (corner, normal)), size);
}

/// A triangular prism with its ridge along Z.
fn prism_mesh() -> MeshData {
    let half = 0.5;
    let mut builder = MeshBuilder::with_capacity(18, 24);
    let size = Vector3::ONE;
    let left = Vector3::new(-half, -half, -half);
    let right = Vector3::new(half, -half, -half);
    let peak = Vector3::new(0.0, half, -half);
    let left_back = Vector3::new(-half, -half, half);
    let right_back = Vector3::new(half, -half, half);
    let peak_back = Vector3::new(0.0, half, half);
    push_flat_triangle(&mut builder, [left, peak, right], size);
    push_flat_triangle(&mut builder, [left_back, right_back, peak_back], size);
    push_flat_quad(&mut builder, [left, right, right_back, left_back], size);
    push_flat_quad(&mut builder, [right, peak, peak_back, right_back], size);
    push_flat_quad(&mut builder, [peak, left, left_back, peak_back], size);
    builder.finish()
}

/// A square pyramid with its apex on the +Y axis.
fn pyramid_mesh() -> MeshData {
    let half = 0.5;
    let mut builder = MeshBuilder::with_capacity(16, 18);
    let size = Vector3::ONE;
    let base_left = Vector3::new(-half, -half, -half);
    let base_right = Vector3::new(half, -half, -half);
    let base_back_right = Vector3::new(half, -half, half);
    let base_back_left = Vector3::new(-half, -half, half);
    let apex = Vector3::new(0.0, half, 0.0);
    push_flat_quad(
        &mut builder,
        [base_left, base_right, base_back_right, base_back_left],
        size,
    );
    push_flat_triangle(&mut builder, [base_left, apex, base_right], size);
    push_flat_triangle(&mut builder, [base_right, apex, base_back_right], size);
    push_flat_triangle(&mut builder, [base_back_right, apex, base_back_left], size);
    push_flat_triangle(&mut builder, [base_back_left, apex, base_left], size);
    builder.finish()
}

/// A sheared block whose top and bottom faces stay parallel.
fn parallel_ramp_mesh() -> MeshData {
    let half = 0.5;
    let raw = [
        Vector3::new(-half, -half, -half),
        Vector3::new(half, -half, -half),
        Vector3::new(half, -half, half),
        Vector3::new(-half, -half, half),
        Vector3::new(-half, half, half),
        Vector3::new(half, half, half),
        Vector3::new(half, half, half * 3.0),
        Vector3::new(-half, half, half * 3.0),
    ];
    let mut bounds_min = raw[0];
    let mut bounds_max = raw[0];
    for point in &raw {
        bounds_min = bounds_min.min(*point);
        bounds_max = bounds_max.max(*point);
    }
    let center = (bounds_min + bounds_max) * 0.5;
    let extent = bounds_max - bounds_min;
    let normalized: Vec<Vector3> = raw
        .iter()
        .map(|point| {
            Vector3::new(
                (point.x - center.x) / extent.x,
                (point.y - center.y) / extent.y,
                (point.z - center.z) / extent.z,
            )
        })
        .collect();
    let mut builder = MeshBuilder::with_capacity(24, 36);
    let size = Vector3::ONE;
    push_flat_quad(
        &mut builder,
        [normalized[0], normalized[3], normalized[7], normalized[4]],
        size,
    );
    push_flat_quad(
        &mut builder,
        [normalized[1], normalized[5], normalized[6], normalized[2]],
        size,
    );
    push_flat_quad(
        &mut builder,
        [normalized[0], normalized[1], normalized[5], normalized[4]],
        size,
    );
    push_flat_quad(
        &mut builder,
        [normalized[2], normalized[3], normalized[7], normalized[6]],
        size,
    );
    push_flat_quad(
        &mut builder,
        [normalized[0], normalized[4], normalized[7], normalized[3]],
        size,
    );
    push_flat_quad(
        &mut builder,
        [normalized[1], normalized[2], normalized[6], normalized[5]],
        size,
    );
    builder.finish()
}

/// Generates the canonical mesh for a primitive shape and size.
///
/// Size components at or below zero are clamped to `0.001` studs.
pub fn primitive_mesh(shape: PartShape, size: Vector3) -> MeshData {
    let size = clamp_part_size(size);
    match shape {
        PartShape::Block => block_mesh(size),
        PartShape::Ball => ellipsoid_mesh(size),
        PartShape::Cylinder => cylinder_mesh(size),
        PartShape::Wedge => wedge_mesh(size),
        PartShape::CornerWedge => corner_wedge_mesh(size),
        PartShape::Capsule => capsule_mesh(size),
    }
}

fn block_mesh(size: Vector3) -> MeshData {
    let half = size * 0.5;
    let mut builder = MeshBuilder::with_capacity(24, 36);
    let y_axis = Vector3::Y_AXIS;
    let x_axis = Vector3::X_AXIS;
    let z_axis = Vector3::Z_AXIS;
    let uv = [
        Vector2::new(0.0, 1.0),
        Vector2::new(0.0, 0.0),
        Vector2::new(1.0, 0.0),
        Vector2::new(1.0, 1.0),
    ];
    let (hx, hy, hz) = (half.x, half.y, half.z);
    builder.face(
        [
            Vector3::new(hx, -hy, -hz),
            Vector3::new(hx, hy, -hz),
            Vector3::new(hx, hy, hz),
            Vector3::new(hx, -hy, hz),
        ],
        x_axis,
        uv,
    );
    builder.face(
        [
            Vector3::new(-hx, -hy, hz),
            Vector3::new(-hx, hy, hz),
            Vector3::new(-hx, hy, -hz),
            Vector3::new(-hx, -hy, -hz),
        ],
        -x_axis,
        uv,
    );
    builder.face(
        [
            Vector3::new(-hx, hy, -hz),
            Vector3::new(-hx, hy, hz),
            Vector3::new(hx, hy, hz),
            Vector3::new(hx, hy, -hz),
        ],
        y_axis,
        uv,
    );
    builder.face(
        [
            Vector3::new(-hx, -hy, hz),
            Vector3::new(-hx, -hy, -hz),
            Vector3::new(hx, -hy, -hz),
            Vector3::new(hx, -hy, hz),
        ],
        -y_axis,
        uv,
    );
    builder.face(
        [
            Vector3::new(-hx, -hy, hz),
            Vector3::new(hx, -hy, hz),
            Vector3::new(hx, hy, hz),
            Vector3::new(-hx, hy, hz),
        ],
        z_axis,
        uv,
    );
    builder.face(
        [
            Vector3::new(hx, -hy, -hz),
            Vector3::new(-hx, -hy, -hz),
            Vector3::new(-hx, hy, -hz),
            Vector3::new(hx, hy, -hz),
        ],
        -z_axis,
        uv,
    );
    builder.finish()
}

struct RingVertex {
    position: Vector3,
    normal: Vector3,
    v: f32,
}

fn ellipsoid_normal(position: Vector3, radii: Vector3) -> Vector3 {
    let rx = radii.x * radii.x;
    let ry = radii.y * radii.y;
    let rz = radii.z * radii.z;
    Vector3::new(position.x / rx, position.y / ry, position.z / rz).unit()
}

fn ellipsoid_ring(
    i: usize,
    latitude_segments: usize,
    radii: Vector3,
    longitude_segments: usize,
) -> Vec<RingVertex> {
    let phi = -std::f64::consts::FRAC_PI_2
        + std::f64::consts::PI * (i as f64) / (latitude_segments as f64);
    let cos_phi = phi.cos();
    let sin_phi = phi.sin();
    let v = 1.0 - (i as f32) / (latitude_segments as f32);
    (0..=longitude_segments)
        .map(|j| {
            let theta = 2.0 * std::f64::consts::PI * (j as f64) / (longitude_segments as f64);
            let position = Vector3::new(
                (radii.x as f64 * cos_phi * theta.cos()) as f32,
                (radii.y as f64 * sin_phi) as f32,
                (radii.z as f64 * cos_phi * theta.sin()) as f32,
            );
            RingVertex {
                normal: ellipsoid_normal(position, radii),
                position,
                v,
            }
        })
        .collect()
}

fn bands(
    builder: &mut MeshBuilder,
    longitude_segments: usize,
    lower_index: u32,
    upper_index: u32,
    lower_is_pole: bool,
    upper_is_pole: bool,
) {
    for j in 0..longitude_segments {
        let a = lower_index + j as u32;
        let b = a + 1;
        let d = upper_index + j as u32;
        let c = d + 1;
        if !upper_is_pole {
            builder.triangle(a, d, c);
        }
        if !lower_is_pole {
            builder.triangle(a, c, b);
        }
    }
}

fn add_ring_with_u(builder: &mut MeshBuilder, ring: &[RingVertex]) -> u32 {
    let base = builder.positions.len() as u32;
    let last = ring.len().saturating_sub(1);
    for (index, vertex) in ring.iter().enumerate() {
        let u = if last == 0 {
            0.0
        } else {
            index as f32 / last as f32
        };
        builder.vertex(vertex.position, vertex.normal, Vector2::new(u, vertex.v));
    }
    base
}

fn ellipsoid_mesh(size: Vector3) -> MeshData {
    let radii = size * 0.5;
    let rings: Vec<Vec<RingVertex>> = (0..=BALL_LATITUDE_SEGMENTS)
        .map(|i| ellipsoid_ring(i, BALL_LATITUDE_SEGMENTS, radii, BALL_LONGITUDE_SEGMENTS))
        .collect();
    let mut builder = MeshBuilder::with_capacity(
        rings.len() * (BALL_LONGITUDE_SEGMENTS + 1),
        BALL_LATITUDE_SEGMENTS * BALL_LONGITUDE_SEGMENTS * 6,
    );
    let mut bases = Vec::with_capacity(rings.len());
    for ring in &rings {
        bases.push(add_ring_with_u(&mut builder, ring));
    }
    for i in 0..BALL_LATITUDE_SEGMENTS {
        bands(
            &mut builder,
            BALL_LONGITUDE_SEGMENTS,
            bases[i],
            bases[i + 1],
            i == 0,
            i + 1 == BALL_LATITUDE_SEGMENTS,
        );
    }
    builder.finish()
}

fn cylinder_mesh(size: Vector3) -> MeshData {
    let half = size * 0.5;
    let (hx, ry, rz) = (half.x, half.y, half.z);
    let segments = CYLINDER_RADIAL_SEGMENTS;
    let mut builder =
        MeshBuilder::with_capacity((segments + 1) * 2 + segments * 2 + 2, segments * 12);
    let side_normal = |theta: f64| {
        let y = ry as f64 * theta.cos();
        let z = rz as f64 * theta.sin();
        let normal = Vector3::new(
            0.0,
            (y / (ry as f64 * ry as f64)) as f32,
            (z / (rz as f64 * rz as f64)) as f32,
        );
        normal.unit()
    };
    let side_point = |x: f32, theta: f64| {
        Vector3::new(
            x,
            (ry as f64 * theta.cos()) as f32,
            (rz as f64 * theta.sin()) as f32,
        )
    };
    let mut left = Vec::with_capacity(segments + 1);
    let mut right = Vec::with_capacity(segments + 1);
    for j in 0..=segments {
        let theta = 2.0 * std::f64::consts::PI * (j as f64) / (segments as f64);
        let normal = side_normal(theta);
        let u = j as f32 / segments as f32;
        left.push((side_point(-hx, theta), normal, Vector2::new(u, 0.0)));
        right.push((side_point(hx, theta), normal, Vector2::new(u, 1.0)));
    }
    let left_base = builder.positions.len() as u32;
    for (position, normal, uv) in &left {
        builder.vertex(*position, *normal, *uv);
    }
    let right_base = builder.positions.len() as u32;
    for (position, normal, uv) in &right {
        builder.vertex(*position, *normal, *uv);
    }
    for j in 0..segments {
        let a = left_base + j as u32;
        let b = a + 1;
        let d = right_base + j as u32;
        let c = d + 1;
        builder.quad(a, b, c, d);
    }
    cap(&mut builder, hx, ry, rz, segments, 1.0, Vector3::X_AXIS);
    cap(&mut builder, -hx, ry, rz, segments, -1.0, -Vector3::X_AXIS);
    builder.finish()
}

fn cap(
    builder: &mut MeshBuilder,
    x: f32,
    ry: f32,
    rz: f32,
    segments: usize,
    facing: f32,
    normal: Vector3,
) {
    let center = builder.vertex(Vector3::new(x, 0.0, 0.0), normal, Vector2::new(0.5, 0.5));
    let rim_base = builder.positions.len() as u32;
    for j in 0..=segments {
        let theta = 2.0 * std::f64::consts::PI * (j as f64) / (segments as f64);
        let y = (ry as f64 * theta.cos()) as f32;
        let z = (rz as f64 * theta.sin()) as f32;
        let u = 0.5 + y / (ry * 2.0);
        let v = 0.5 - z / (rz * 2.0);
        builder.vertex(Vector3::new(x, y, z), normal, Vector2::new(u, v));
    }
    for j in 0..segments {
        let a = rim_base + j as u32;
        let b = a + 1;
        if facing > 0.0 {
            builder.triangle(center, a, b);
        } else {
            builder.triangle(center, b, a);
        }
    }
}

fn wedge_mesh(size: Vector3) -> MeshData {
    let half = size * 0.5;
    let (hx, hy, hz) = (half.x, half.y, half.z);
    let slope = Vector3::new(0.0, hz, -hy).unit();
    let mut builder = MeshBuilder::with_capacity(18, 24);
    let uv = [
        Vector2::new(0.0, 1.0),
        Vector2::new(0.0, 0.0),
        Vector2::new(1.0, 0.0),
        Vector2::new(1.0, 1.0),
    ];
    // Bottom, normal -Y.
    builder.face(
        [
            Vector3::new(-hx, -hy, -hz),
            Vector3::new(hx, -hy, -hz),
            Vector3::new(hx, -hy, hz),
            Vector3::new(-hx, -hy, hz),
        ],
        -Vector3::Y_AXIS,
        uv,
    );
    // Vertical back face at +Z.
    builder.face(
        [
            Vector3::new(-hx, -hy, hz),
            Vector3::new(hx, -hy, hz),
            Vector3::new(hx, hy, hz),
            Vector3::new(-hx, hy, hz),
        ],
        Vector3::Z_AXIS,
        uv,
    );
    // Sloped front face from the bottom-front edge to the top-back edge.
    builder.face(
        [
            Vector3::new(-hx, -hy, -hz),
            Vector3::new(-hx, hy, hz),
            Vector3::new(hx, hy, hz),
            Vector3::new(hx, -hy, -hz),
        ],
        slope,
        uv,
    );
    // Triangular sides.
    builder.triangle_face(
        [
            Vector3::new(hx, -hy, -hz),
            Vector3::new(hx, hy, hz),
            Vector3::new(hx, -hy, hz),
        ],
        Vector3::X_AXIS,
        uv,
    );
    builder.triangle_face(
        [
            Vector3::new(-hx, -hy, -hz),
            Vector3::new(-hx, -hy, hz),
            Vector3::new(-hx, hy, hz),
        ],
        -Vector3::X_AXIS,
        uv,
    );
    builder.finish()
}

fn corner_wedge_mesh(size: Vector3) -> MeshData {
    let half = size * 0.5;
    let (hx, hy, hz) = (half.x, half.y, half.z);
    let mut builder = MeshBuilder::with_capacity(15, 21);
    let a = Vector3::new(-hx, -hy, -hz);
    let b = Vector3::new(hx, -hy, -hz);
    let c = Vector3::new(hx, -hy, hz);
    let d = Vector3::new(-hx, -hy, hz);
    let apex = Vector3::new(hx, hy, hz);
    let uv = [
        Vector2::new(0.0, 1.0),
        Vector2::new(0.0, 0.0),
        Vector2::new(1.0, 0.0),
        Vector2::new(1.0, 1.0),
    ];
    // Bottom rectangle.
    builder.face([a, b, c, d], -Vector3::Y_AXIS, uv);
    // Vertical back (+Z) triangle.
    builder.triangle_face([d, c, apex], Vector3::Z_AXIS, uv);
    // Vertical right (+X) triangle.
    builder.triangle_face([b, apex, c], Vector3::X_AXIS, uv);
    // Sloped front (-Z) triangle.
    builder.triangle_face([a, apex, b], Vector3::new(0.0, hz, -hy).unit(), uv);
    // Sloped left (-X) triangle.
    builder.triangle_face([a, d, apex], Vector3::new(-hy, hx, 0.0).unit(), uv);
    builder.finish()
}

impl MeshBuilder {
    fn triangle_face(&mut self, corners: [Vector3; 3], normal: Vector3, uvs: [Vector2; 4]) {
        let indices = [
            self.vertex(corners[0], normal, uvs[0]),
            self.vertex(corners[1], normal, uvs[1]),
            self.vertex(corners[2], normal, uvs[2]),
        ];
        self.triangle(indices[0], indices[1], indices[2]);
    }
}

fn capsule_mesh(size: Vector3) -> MeshData {
    let radius = size.x.min(size.z) * 0.5;
    let half_length = (size.y * 0.5 - radius).max(0.0);
    if half_length <= 1e-5 {
        let diameter = radius * 2.0;
        return ellipsoid_mesh(Vector3::new(diameter, diameter, diameter));
    }
    let longitude = CAPSULE_LONGITUDE_SEGMENTS;
    let hemispheres = CAPSULE_HEMISPHERE_SEGMENTS;
    let mut rings: Vec<Vec<RingVertex>> = Vec::new();
    let mut kinds: Vec<RingKind> = Vec::new();
    rings.push(capsule_ring(
        -half_length - radius,
        0.0,
        longitude,
        0.0,
        Some(-half_length),
    ));
    kinds.push(RingKind::Pole);
    for i in 1..=hemispheres {
        let phi = -std::f64::consts::FRAC_PI_2
            + std::f64::consts::FRAC_PI_2 * (i as f64) / (hemispheres as f64);
        let y = -half_length + (radius as f64 * phi.sin()) as f32;
        let ring_radius = (radius as f64 * phi.cos()) as f32;
        rings.push(capsule_ring(
            y,
            ring_radius,
            longitude,
            (i as f32) / (hemispheres as f32 + 1.0) * 0.5,
            Some(-half_length),
        ));
        kinds.push(RingKind::Curved);
    }
    rings.push(capsule_ring(half_length, radius, longitude, 0.5, None));
    kinds.push(RingKind::Cylinder);
    for i in 1..=hemispheres {
        let phi = std::f64::consts::FRAC_PI_2 * (i as f64) / (hemispheres as f64);
        let y = half_length + (radius as f64 * phi.sin()) as f32;
        let ring_radius = (radius as f64 * phi.cos()) as f32;
        rings.push(capsule_ring(
            y,
            ring_radius,
            longitude,
            if i == hemispheres {
                1.0
            } else {
                0.5 + (i as f32) / (hemispheres as f32 + 1.0) * 0.5
            },
            Some(half_length),
        ));
        kinds.push(if i == hemispheres {
            RingKind::Pole
        } else {
            RingKind::Curved
        });
    }
    let mut builder =
        MeshBuilder::with_capacity(rings.len() * (longitude + 1), rings.len() * longitude * 6);
    let mut bases = Vec::with_capacity(rings.len());
    for ring in &rings {
        bases.push(add_ring_with_u(&mut builder, ring));
    }
    for i in 0..rings.len() - 1 {
        bands(
            &mut builder,
            longitude,
            bases[i],
            bases[i + 1],
            matches!(kinds[i], RingKind::Pole),
            matches!(kinds[i + 1], RingKind::Pole),
        );
    }
    builder.finish()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RingKind {
    Pole,
    Curved,
    Cylinder,
}

fn capsule_ring(
    y: f32,
    ring_radius: f32,
    longitude: usize,
    v: f32,
    normal_center: Option<f32>,
) -> Vec<RingVertex> {
    let mut ring = Vec::with_capacity(longitude + 1);
    for j in 0..=longitude {
        let theta = 2.0 * std::f64::consts::PI * (j as f64) / (longitude as f64);
        let position = Vector3::new(
            (ring_radius as f64 * theta.cos()) as f32,
            y,
            (ring_radius as f64 * theta.sin()) as f32,
        );
        let normal = match normal_center {
            Some(center) => Vector3::new(position.x, position.y - center, position.z).unit(),
            None => Vector3::new(position.x, 0.0, position.z).unit(),
        };
        ring.push(RingVertex {
            position,
            normal,
            v,
        });
    }
    ring
}

#[cfg(test)]
mod tests {
    use super::{
        Bounds, HEAD_ROUNDING, MeshData, PartShape, SpecialMeshShape, TORSO_ROUNDING,
        primitive_mesh, rounded_box_mesh, special_mesh_unit,
    };
    use rbx_math::Vector3;

    fn check_outward_winding(label: &str, data: &MeshData) {
        for triangle in 0..data.triangle_count() {
            let base = triangle * 3;
            let indices = [
                data.indices[base] as usize,
                data.indices[base + 1] as usize,
                data.indices[base + 2] as usize,
            ];
            let corners = indices.map(|index| data.positions[index]);
            let geometric = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
            if geometric.magnitude() < 1e-9 {
                continue;
            }
            let average =
                (data.normals[indices[0]] + data.normals[indices[1]] + data.normals[indices[2]])
                    / 3.0;
            assert!(
                geometric.dot(average) >= 0.0,
                "{label} triangle {triangle} winds against its normals"
            );
        }
    }

    fn mesh(shape: PartShape, size: Vector3) -> MeshData {
        primitive_mesh(shape, size)
    }

    #[test]
    fn mesh_data_validates_arrays_and_indices() {
        assert!(MeshData::new(vec![Vector3::ZERO], vec![Vector3::Y_AXIS], vec![], vec![]).is_err());
        assert!(
            MeshData::new(
                vec![Vector3::ZERO],
                vec![Vector3::Y_AXIS],
                vec![rbx_math::Vector2::ZERO],
                vec![0, 0, 1],
            )
            .is_err()
        );
    }

    #[test]
    fn block_has_twelve_triangles_and_six_normals() {
        let data = mesh(PartShape::Block, Vector3::new(4.0, 2.0, 2.0));
        assert_eq!(data.triangle_count(), 12);
        assert_eq!(data.vertex_count(), 24);
        let mut normals: Vec<(i32, i32, i32)> = data
            .normals
            .iter()
            .map(|n| (n.x as i32, n.y as i32, n.z as i32))
            .collect();
        normals.sort_unstable();
        normals.dedup();
        assert_eq!(normals.len(), 6);
        let bounds = Bounds::from_center_size(Vector3::ZERO, Vector3::new(4.0, 2.0, 2.0));
        assert_eq!(data.bounds, bounds);
    }

    #[test]
    fn tangents_follow_the_known_quad_uvs() {
        use rbx_math::Vector2;
        let data = MeshData::new(
            vec![
                Vector3::new(-1.0, -1.0, 0.0),
                Vector3::new(1.0, -1.0, 0.0),
                Vector3::new(1.0, 1.0, 0.0),
                Vector3::new(-1.0, 1.0, 0.0),
            ],
            vec![Vector3::Z_AXIS; 4],
            vec![
                Vector2::new(0.0, 1.0),
                Vector2::new(1.0, 1.0),
                Vector2::new(1.0, 0.0),
                Vector2::new(0.0, 0.0),
            ],
            vec![0, 1, 2, 0, 2, 3],
        )
        .expect("quad is valid");
        assert_eq!(data.tangents.len(), 4);
        for (index, tangent) in data.tangents.iter().enumerate() {
            assert!(
                (tangent[0] - 1.0).abs() < 1e-6
                    && tangent[1].abs() < 1e-6
                    && tangent[2].abs() < 1e-6,
                "vertex {index} tangent is {tangent:?}"
            );
            // The UVs rise toward -Y, so the bitangent handedness is -1.
            assert_eq!(tangent[3], -1.0, "vertex {index} handedness");
        }
    }

    #[test]
    fn every_primitive_has_a_unit_tangent() {
        let shapes = [
            PartShape::Block,
            PartShape::Ball,
            PartShape::Cylinder,
            PartShape::Wedge,
            PartShape::CornerWedge,
            PartShape::Capsule,
        ];
        for shape in shapes {
            let data = primitive_mesh(shape, Vector3::new(4.0, 2.0, 2.0));
            assert_eq!(data.tangents.len(), data.positions.len());
            for (index, tangent) in data.tangents.iter().enumerate() {
                let length =
                    (tangent[0] * tangent[0] + tangent[1] * tangent[1] + tangent[2] * tangent[2])
                        .sqrt();
                assert!(
                    (length - 1.0).abs() < 1e-5,
                    "{shape:?} vertex {index} tangent length {length}"
                );
                assert!(tangent[3] == 1.0 || tangent[3] == -1.0);
                let normal = data.normals[index];
                let dot = tangent[0] * normal.x + tangent[1] * normal.y + tangent[2] * normal.z;
                assert!(
                    dot.abs() < 1e-5,
                    "{shape:?} vertex {index} tangent not orthogonal"
                );
            }
        }
    }

    #[test]
    fn every_primitive_winds_outward() {
        let shapes = [
            PartShape::Block,
            PartShape::Ball,
            PartShape::Cylinder,
            PartShape::Wedge,
            PartShape::CornerWedge,
            PartShape::Capsule,
        ];
        for shape in shapes {
            let data = primitive_mesh(shape, Vector3::new(4.0, 2.0, 2.0));
            for triangle in 0..data.triangle_count() {
                let base = triangle * 3;
                let indices = [
                    data.indices[base] as usize,
                    data.indices[base + 1] as usize,
                    data.indices[base + 2] as usize,
                ];
                let corners = indices.map(|index| data.positions[index]);
                let geometric = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
                if geometric.magnitude() < 1e-9 {
                    continue;
                }
                let average = (data.normals[indices[0]]
                    + data.normals[indices[1]]
                    + data.normals[indices[2]])
                    / 3.0;
                assert!(
                    geometric.dot(average) >= 0.0,
                    "{shape:?} triangle {triangle} winds against its normals"
                );
            }
        }
    }

    #[test]
    fn rounded_box_has_a_flat_front_and_rounded_corners() {
        let head = rounded_box_mesh(Vector3::ONE, HEAD_ROUNDING);
        assert_eq!(
            head.bounds,
            Bounds::from_center_size(Vector3::ZERO, Vector3::ONE)
        );
        // The front face stays flat over the inset rectangle.
        let front: Vec<Vector3> = head
            .positions
            .iter()
            .copied()
            .filter(|position| (position.z + 0.5).abs() < 1e-6)
            .collect();
        assert!(!front.is_empty());
        let max_x = front
            .iter()
            .fold(0.0_f32, |max, point| max.max(point.x.abs()));
        let max_y = front
            .iter()
            .fold(0.0_f32, |max, point| max.max(point.y.abs()));
        assert!((max_x - (0.5 - HEAD_ROUNDING.x)).abs() < 1e-5);
        assert!((max_y - (0.5 - HEAD_ROUNDING.y)).abs() < 1e-5);
        // The flat sides span most of the height, so the head is a rounded
        // block rather than an ellipsoid. The client head.mesh measures the
        // flat front over 50% of the width and height, so the centre half of
        // each axis is planar (`docs/spec/rendering.md` 3.6.2).
        let side_y = head
            .positions
            .iter()
            .filter(|point| (point.x.abs() - 0.5).abs() < 1e-6)
            .fold(0.0_f32, |max, point| max.max(point.y.abs()));
        assert!((side_y - (0.5 - HEAD_ROUNDING.y)).abs() < 1e-5);
        assert!((max_x * 2.0 - 0.5).abs() < 1e-5);
        assert!((max_y * 2.0 - 0.5).abs() < 1e-5);
        // Every cube corner is rounded away.
        assert!(head.positions.iter().all(|point| {
            !(point.x.abs() > 0.49 && point.y.abs() > 0.49 && point.z.abs() > 0.49)
        }));
        assert!(head.triangle_count() > 300);
        check_outward_winding("Head", &head);
    }

    /// The front-view half width of `mesh` at `height`, as a fraction of the
    /// mesh's bounding box height.
    fn silhouette_half_width(mesh: &MeshData, height: f32) -> f32 {
        let y = mesh.bounds.min.y + height * mesh.bounds.size().y;
        let mut widest = 0.0_f32;
        for triangle in 0..mesh.triangle_count() {
            let base = triangle * 3;
            let points = [0, 1, 2].map(|slot| mesh.positions[mesh.indices[base + slot] as usize]);
            for edge in 0..3 {
                let a = points[edge];
                let b = points[(edge + 1) % 3];
                if (a.y - b.y).abs() < 1e-9 {
                    continue;
                }
                let t = (y - a.y) / (b.y - a.y);
                if (0.0..=1.0).contains(&t) {
                    widest = widest.max((a.x + t * (b.x - a.x)).abs());
                }
            }
        }
        widest
    }

    #[test]
    fn head_silhouette_matches_the_client_mesh() {
        // Measured on the pinned client's `content/avatar/heads/head.mesh`
        // (runtime content, not vendored): the front silhouette is full width
        // at 25/50/75% of the height, the top edge is flat over half the width
        // and the corner arc is a quarter ellipse with a 0.25 radius of the
        // box size on both axes. The same measurement is recorded in
        // `docs/spec/rendering.md` 3.6.2.
        let head = rounded_box_mesh(Vector3::ONE, HEAD_ROUNDING);
        for height in [0.25_f32, 0.5, 0.75] {
            let ratio = silhouette_half_width(&head, height) / 0.5;
            assert!(
                (ratio - 1.0).abs() <= 0.02,
                "silhouette at {height} height is {ratio} of the client mesh"
            );
        }
        // The corner radius is the inset from the full half width to the flat
        // top: the client mesh's top half width is 0.29946/0.59892 = 0.5 of
        // the full half width, exactly a 0.25 radius of the box width.
        let top = silhouette_half_width(&head, 1.0);
        let radius = 0.5 - top;
        assert!(
            (radius - 0.25).abs() <= 0.25 * 0.02,
            "corner radius {radius} is not the client mesh's 0.25"
        );
        // The quarter ellipse has to pass through the client mesh's measured
        // rings at 85% and 95% of the height within 2%.
        for height in [0.85_f32, 0.95] {
            let y = -0.5 + height;
            let dy = (y - (0.5 - HEAD_ROUNDING.y)) / HEAD_ROUNDING.y;
            let expected =
                0.5 - HEAD_ROUNDING.x + HEAD_ROUNDING.x * (1.0 - dy * dy).max(0.0).sqrt();
            let measured = silhouette_half_width(&head, height);
            assert!(
                (measured - expected).abs() <= 0.02 * expected,
                "silhouette at {height} height is {measured}, expected {expected}"
            );
        }
    }

    #[test]
    fn torso_bevel_matches_the_deprecated_mesh() {
        // `content/avatar/meshes/torso.mesh`: the front face spans 0.935 of a
        // 1.0 half extent and the bevel insets 0.065, i.e. 0.0325 of the
        // normalised width/height and 0.065 of its depth.
        let torso = rounded_box_mesh(Vector3::ONE, TORSO_ROUNDING);
        for height in [0.25_f32, 0.5, 0.75] {
            let ratio = silhouette_half_width(&torso, height) / 0.5;
            assert!((ratio - 1.0).abs() <= 0.02, "torso silhouette at {height}");
        }
        let bevel = 0.5 - silhouette_half_width(&torso, 1.0);
        assert!((bevel - 0.0325).abs() < 1e-4, "torso bevel {bevel}");
    }

    #[test]
    fn special_meshes_have_unit_bounds_and_shared_geometry() {
        for shape in [
            SpecialMeshShape::Head,
            SpecialMeshShape::Torso,
            SpecialMeshShape::Prism,
            SpecialMeshShape::Pyramid,
            SpecialMeshShape::ParallelRamp,
        ] {
            let data = special_mesh_unit(shape);
            let bounds = data.bounds;
            assert!(
                (bounds.min + Vector3::new(0.5, 0.5, 0.5)).magnitude() < 1e-5,
                "{shape:?} min {:?}",
                bounds.min
            );
            assert!(
                (bounds.max - Vector3::new(0.5, 0.5, 0.5)).magnitude() < 1e-5,
                "{shape:?} max {:?}",
                bounds.max
            );
            assert!(data.triangle_count() > 0);
            for (index, tangent) in data.tangents.iter().enumerate() {
                let length =
                    (tangent[0] * tangent[0] + tangent[1] * tangent[1] + tangent[2] * tangent[2])
                        .sqrt();
                assert!(
                    (length - 1.0).abs() < 1e-5,
                    "{shape:?} vertex {index} tangent length {length}"
                );
            }
            check_outward_winding("SpecialMesh", &data);
        }
        assert!(std::sync::Arc::ptr_eq(
            &special_mesh_unit(SpecialMeshShape::Head),
            &special_mesh_unit(SpecialMeshShape::Head)
        ));
    }

    #[test]
    fn sphere_contains_axis_points() {
        let data = mesh(PartShape::Ball, Vector3::new(4.0, 2.0, 2.0));
        assert!(data.triangle_count() > 0);
        let x_point = Vector3::new(2.0, 0.0, 0.0);
        let index = data
            .positions
            .iter()
            .position(|p| (*p - x_point).magnitude() < 1e-6)
            .unwrap();
        assert!((data.normals[index] - Vector3::new(1.0, 0.0, 0.0)).magnitude() < 1e-6);
    }
}
