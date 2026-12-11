//! Triangle meshes, collision fidelity and approximate convex decomposition.
//!
//! [`TriangleMesh`] is the exact triangle geometry of a mesh asset, scaled to
//! the part's physical size. It answers ray queries through a triangle
//! bounding-volume hierarchy and integrates its own mass properties.
//!
//! [`PartCollision`] is the collision body of a `MeshPart` or `PartOperation`
//! for one [`CollisionFidelity`]. It holds the one or more convex hulls that
//! contacts, casts and overlaps use, plus the exact triangle mesh for the
//! precise fidelities. The rules are those of `docs/spec/physics.md` 3.4.3.

use std::sync::Arc;

use rbx_math::Vector3;

use crate::aabb::Aabb;
use crate::hull::{ConvexHull, closest_point_on_triangle};
use crate::mass::{MassIntegral, MassProperties, combine};
use crate::mat3::Mat3;
use crate::shape::{LocalRayHit, physical_size};

/// The largest number of pieces a decomposition may produce.
const MAX_DECOMPOSITION_PIECES: usize = 32;

/// A triangle of a piece below this relative area is ignored.
const DEGENERATE_AREA: f32 = 1e-10;

/// The distance below which a mesh triangle is treated as duplicating a hit.
const RAY_EPSILON: f32 = 1e-6;

/// The collision fidelity values of `TriangleMeshPart.CollisionFidelity`.
///
/// The numeric values match the `CollisionFidelity` enum of the reflection
/// database. `Tunable` is accepted and behaves as
/// [`CollisionFidelity::PreciseConvexDecomposition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CollisionFidelity {
    /// A coarse convex decomposition that supports concavity.
    #[default]
    Default,
    /// The single convex hull of the mesh vertices.
    Hull,
    /// The oriented box of the physical size.
    Box,
    /// A fine convex decomposition; rays use the exact triangles.
    PreciseConvexDecomposition,
    /// The precision-tuned variant; treated as the precise decomposition.
    Tunable,
}

impl CollisionFidelity {
    /// Every fidelity value.
    pub const ALL: [CollisionFidelity; 5] = [
        CollisionFidelity::Default,
        CollisionFidelity::Hull,
        CollisionFidelity::Box,
        CollisionFidelity::PreciseConvexDecomposition,
        CollisionFidelity::Tunable,
    ];

    /// The enum value from the API dump.
    pub fn enum_value(self) -> u32 {
        match self {
            CollisionFidelity::Default => 0,
            CollisionFidelity::Hull => 1,
            CollisionFidelity::Box => 2,
            CollisionFidelity::PreciseConvexDecomposition => 3,
            CollisionFidelity::Tunable => 4,
        }
    }

    /// The fidelity for an enum value, or `None` when the value is unknown.
    pub fn from_enum_value(value: u32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|fidelity| fidelity.enum_value() == value)
    }

    /// The enum item name.
    pub fn name(self) -> &'static str {
        match self {
            CollisionFidelity::Default => "Default",
            CollisionFidelity::Hull => "Hull",
            CollisionFidelity::Box => "Box",
            CollisionFidelity::PreciseConvexDecomposition => "PreciseConvexDecomposition",
            CollisionFidelity::Tunable => "Tunable",
        }
    }

    /// Whether the body keeps the exact triangle mesh for ray queries.
    pub fn uses_exact_triangles(self) -> bool {
        matches!(
            self,
            CollisionFidelity::PreciseConvexDecomposition | CollisionFidelity::Tunable
        )
    }

    fn limits(self) -> DecompositionLimits {
        match self {
            CollisionFidelity::Default => DecompositionLimits {
                max_pieces: 8,
                max_depth: 2,
                tolerance: 0.05,
            },
            CollisionFidelity::Hull | CollisionFidelity::Box => DecompositionLimits {
                max_pieces: 1,
                max_depth: 0,
                tolerance: 0.0,
            },
            CollisionFidelity::PreciseConvexDecomposition | CollisionFidelity::Tunable => {
                DecompositionLimits {
                    max_pieces: MAX_DECOMPOSITION_PIECES,
                    max_depth: 4,
                    tolerance: 0.01,
                }
            }
        }
    }
}

/// One node of the triangle bounding-volume hierarchy.
#[derive(Debug, Clone)]
enum TriangleNode {
    Leaf { bounds: Aabb, start: u32, end: u32 },
    Inner { bounds: Aabb, left: u32, right: u32 },
}

impl TriangleNode {
    fn bounds(&self) -> Aabb {
        match self {
            TriangleNode::Leaf { bounds, .. } | TriangleNode::Inner { bounds, .. } => *bounds,
        }
    }
}

/// An exact triangle mesh in part-local coordinates.
///
/// The mesh is built from the scaled vertices and the decoded triangle
/// indices. A triangle face is counter-clockwise when seen from outside, as
/// `docs/spec/assets.md` 6.3 requires. The bounding-volume hierarchy answers
/// rays without scanning every triangle.
#[derive(Debug, Clone)]
pub struct TriangleMesh {
    vertices: Vec<Vector3>,
    indices: Vec<u32>,
    bounds: Aabb,
    properties: Option<MassProperties>,
    nodes: Vec<TriangleNode>,
    order: Vec<u32>,
    root: Option<u32>,
}

impl TriangleMesh {
    /// Builds a mesh from part-local vertices and triangle indices.
    ///
    /// `indices` must hold a multiple of three entries, every index must be
    /// in range, and every coordinate must be finite. `None` is returned
    /// otherwise. An empty triangle list is accepted and has no mass
    /// properties.
    pub fn new(vertices: Vec<Vector3>, indices: Vec<u32>) -> Option<Self> {
        if !indices.len().is_multiple_of(3) {
            return None;
        }
        if vertices
            .iter()
            .any(|vertex| !(vertex.x.is_finite() && vertex.y.is_finite() && vertex.z.is_finite()))
        {
            return None;
        }
        if indices
            .iter()
            .any(|index| *index as usize >= vertices.len())
        {
            return None;
        }
        let bounds = match vertices.first() {
            Some(first) => vertices.iter().fold(Aabb::point(*first), |bounds, vertex| {
                Aabb::new(bounds.min.min(*vertex), bounds.max.max(*vertex))
            }),
            None => Aabb::point(Vector3::ZERO),
        };
        let mut properties = MassIntegral::new();
        for triangle in indices.as_chunks::<3>().0 {
            properties.add_triangle(
                vertices[triangle[0] as usize],
                vertices[triangle[1] as usize],
                vertices[triangle[2] as usize],
            );
        }
        let triangle_count = indices.len() / 3;
        let centroids: Vec<Vector3> = indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| {
                (vertices[triangle[0] as usize]
                    + vertices[triangle[1] as usize]
                    + vertices[triangle[2] as usize])
                    / 3.0
            })
            .collect();
        let mut mesh = Self {
            vertices,
            indices,
            bounds,
            properties: properties.finish(),
            nodes: Vec::new(),
            order: (0..triangle_count as u32).collect(),
            root: None,
        };
        if triangle_count > 0 {
            mesh.root = Some(mesh.build_range(&centroids, 0, triangle_count));
        }
        Some(mesh)
    }

    /// The vertices in part-local studs.
    pub fn vertices(&self) -> &[Vector3] {
        &self.vertices
    }

    /// The triangle indices, three per face.
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// The local axis-aligned bounding box.
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    /// The solid volume from the signed tetrahedron integral.
    ///
    /// `None` when the mesh encloses no finite volume, which is the case for
    /// an open surface or a flat sheet.
    pub fn volume(&self) -> Option<f32> {
        self.properties.map(|properties| properties.volume)
    }

    /// The centroid from the signed tetrahedron integral.
    pub fn center_of_mass(&self) -> Option<Vector3> {
        self.properties.map(|properties| properties.center_of_mass)
    }

    /// The inertia tensor about the centroid for a solid of `mass`.
    pub fn inertia(&self, mass: f32) -> Option<Mat3> {
        self.properties
            .map(|properties| properties.inertia_per_unit_mass * mass)
    }

    /// The nearest entry hit of a ray.
    ///
    /// `direction` must have unit length. A triangle whose winding faces away
    /// from the ray reports the negated normal, so the result always opposes
    /// the ray. Callers apply the initial-overlap rule by rejecting a ray that
    /// starts inside the solid; the mesh itself does not classify inside
    /// points.
    pub fn ray_intersection(&self, origin: Vector3, direction: Vector3) -> Option<LocalRayHit> {
        let root = self.root?;
        let inverse = Vector3::new(1.0 / direction.x, 1.0 / direction.y, 1.0 / direction.z);
        let mut stack = [0_u32; 64];
        let mut depth = 1;
        stack[0] = root;
        let mut best: Option<LocalRayHit> = None;
        while depth > 0 {
            depth -= 1;
            let node = &self.nodes[stack[depth] as usize];
            let limit = best.map_or(f32::INFINITY, |hit| hit.distance);
            if !ray_hits_box(node.bounds(), origin, direction, inverse, limit) {
                continue;
            }
            match node {
                TriangleNode::Leaf { start, end, .. } => {
                    for slot in *start..*end {
                        let triangle = self.order[slot as usize] as usize;
                        let [a, b, c] = [
                            self.vertices[self.indices[triangle * 3] as usize],
                            self.vertices[self.indices[triangle * 3 + 1] as usize],
                            self.vertices[self.indices[triangle * 3 + 2] as usize],
                        ];
                        let Some((distance, mut normal)) = triangle_ray(a, b, c, origin, direction)
                        else {
                            continue;
                        };
                        if normal.dot(direction) > 0.0 {
                            normal = -normal;
                        }
                        if best.is_none_or(|hit| distance < hit.distance) {
                            best = Some(LocalRayHit {
                                distance,
                                point: origin + direction * distance,
                                normal,
                            });
                        }
                    }
                }
                TriangleNode::Inner { left, right, .. } => {
                    if depth + 2 <= stack.len() {
                        stack[depth] = *left;
                        stack[depth + 1] = *right;
                        depth += 2;
                    }
                }
            }
        }
        best
    }

    /// The nearest point of the mesh surface to `point`.
    pub fn closest_surface_point(&self, point: Vector3) -> Vector3 {
        let mut best = f32::INFINITY;
        let mut closest = point;
        for triangle in self.indices.as_chunks::<3>().0 {
            let candidate = closest_point_on_triangle(
                point,
                [
                    self.vertices[triangle[0] as usize],
                    self.vertices[triangle[1] as usize],
                    self.vertices[triangle[2] as usize],
                ],
            );
            let distance = (candidate - point).magnitude();
            if distance < best {
                best = distance;
                closest = candidate;
            }
        }
        closest
    }

    /// The outward unit normal of the triangle nearest `point`.
    pub fn surface_normal(&self, point: Vector3) -> Vector3 {
        let mut best = f32::INFINITY;
        let mut normal = Vector3::Y_AXIS;
        for triangle in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = [
                self.vertices[triangle[0] as usize],
                self.vertices[triangle[1] as usize],
                self.vertices[triangle[2] as usize],
            ];
            let candidate = closest_point_on_triangle(point, [a, b, c]);
            let distance = (candidate - point).magnitude();
            if distance < best {
                best = distance;
                let face = (b - a).cross(c - a);
                if face.magnitude() > RAY_EPSILON {
                    normal = face.unit();
                }
            }
        }
        normal
    }

    /// Builds one node of the tree over `order[start..end]`.
    fn build_range(&mut self, centroids: &[Vector3], start: usize, end: usize) -> u32 {
        let mut bounds = Aabb::point(centroids[self.order[start] as usize]);
        for triangle in start..end {
            let index = self.order[triangle] as usize;
            let a = self.vertices[self.indices[index * 3] as usize];
            let b = self.vertices[self.indices[index * 3 + 1] as usize];
            let c = self.vertices[self.indices[index * 3 + 2] as usize];
            bounds = bounds
                .union(Aabb::point(a))
                .union(Aabb::point(b))
                .union(Aabb::point(c));
        }
        let count = end - start;
        if count <= 4 {
            let index = self.nodes.len() as u32;
            self.nodes.push(TriangleNode::Leaf {
                bounds,
                start: start as u32,
                end: end as u32,
            });
            return index;
        }
        let mut centroid_min = centroids[self.order[start] as usize];
        let mut centroid_max = centroid_min;
        for triangle in start..end {
            let centroid = centroids[self.order[triangle] as usize];
            centroid_min = centroid_min.min(centroid);
            centroid_max = centroid_max.max(centroid);
        }
        let extent = centroid_max - centroid_min;
        let axis = if extent.x >= extent.y && extent.x >= extent.z {
            0
        } else if extent.y >= extent.z {
            1
        } else {
            2
        };
        self.order[start..end].sort_by(|first, second| {
            let first_centroid = centroids[*first as usize];
            let second_centroid = centroids[*second as usize];
            let first_value = match axis {
                0 => first_centroid.x,
                1 => first_centroid.y,
                _ => first_centroid.z,
            };
            let second_value = match axis {
                0 => second_centroid.x,
                1 => second_centroid.y,
                _ => second_centroid.z,
            };
            first_value
                .total_cmp(&second_value)
                .then_with(|| first.cmp(second))
        });
        let middle = start + count / 2;
        let left = self.build_range(centroids, start, middle);
        let right = self.build_range(centroids, middle, end);
        let index = self.nodes.len() as u32;
        self.nodes.push(TriangleNode::Inner {
            bounds,
            left,
            right,
        });
        index
    }
}

/// The decomposition limits of one fidelity.
#[derive(Debug, Clone, Copy)]
struct DecompositionLimits {
    max_pieces: usize,
    max_depth: usize,
    tolerance: f32,
}

/// The collision body of one mesh part at one fidelity.
///
/// A body always holds at least one convex hull. `Box` and `Hull` hold one;
/// the decomposed fidelities hold up to the limits of
/// `docs/spec/physics.md` 3.4.3.2. The precise fidelities additionally keep
/// the exact triangle mesh for ray queries.
#[derive(Debug, Clone)]
pub struct PartCollision {
    fidelity: CollisionFidelity,
    hulls: Arc<[Arc<ConvexHull>]>,
    mesh: Option<Arc<TriangleMesh>>,
    bounds: Aabb,
    properties: MassProperties,
}

impl PartCollision {
    /// Builds the collision body of a mesh asset.
    ///
    /// `positions` are the unit-box positions of `docs/spec/assets.md` 7.1;
    /// they are scaled by the physical size (`Size` with every component at
    /// least `0.05`). `indices` are triangle indices into `positions`. A
    /// malformed mesh returns `None`; a degenerate hull or decomposition
    /// falls back to the box of the physical size.
    pub fn from_unit_mesh(
        positions: &[Vector3],
        indices: &[u32],
        size: Vector3,
        fidelity: CollisionFidelity,
    ) -> Option<Self> {
        let size = physical_size(size);
        if positions.is_empty() || indices.len() < 3 || !indices.len().is_multiple_of(3) {
            return None;
        }
        if positions
            .iter()
            .any(|vertex| !(vertex.x.is_finite() && vertex.y.is_finite() && vertex.z.is_finite()))
        {
            return None;
        }
        if indices
            .iter()
            .any(|index| *index as usize >= positions.len())
        {
            return None;
        }
        if fidelity == CollisionFidelity::Box {
            return Self::from_box(size);
        }
        let scaled: Vec<Vector3> = positions
            .iter()
            .map(|vertex| Vector3::new(vertex.x * size.x, vertex.y * size.y, vertex.z * size.z))
            .collect();
        let hulls = if fidelity == CollisionFidelity::Hull {
            ConvexHull::new(&scaled)
                .map(|hull| vec![Arc::new(hull)])
                .unwrap_or_default()
        } else {
            decompose(&scaled, indices, fidelity.limits())
        };
        let hulls = if hulls.is_empty() {
            let hull = box_hull(size)?;
            vec![Arc::new(hull)]
        } else {
            hulls
        };
        let mesh = if fidelity.uses_exact_triangles() {
            TriangleMesh::new(scaled, indices.to_vec()).map(Arc::new)
        } else {
            None
        };
        Self::assemble(fidelity, hulls, mesh, size)
    }

    /// The fidelity this body was built for.
    pub fn fidelity(&self) -> CollisionFidelity {
        self.fidelity
    }

    /// The convex pieces used by contacts, casts and overlaps.
    pub fn hulls(&self) -> &[Arc<ConvexHull>] {
        &self.hulls
    }

    /// The exact triangle mesh of the precise fidelities.
    pub fn triangle_mesh(&self) -> Option<&Arc<TriangleMesh>> {
        self.mesh.as_ref()
    }

    /// The union of the piece bounds.
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    /// The solid volume in studs³.
    pub fn volume(&self) -> f32 {
        self.properties.volume
    }

    /// The centre of mass in the part frame.
    pub fn center_of_mass(&self) -> Vector3 {
        self.properties.center_of_mass
    }

    /// The inertia tensor about the centre of mass for a body of `mass`.
    pub fn inertia(&self, mass: f32) -> Mat3 {
        self.properties.inertia_per_unit_mass * mass
    }

    /// Builds the `Box` body of a physical size.
    fn from_box(size: Vector3) -> Option<Self> {
        let hull = box_hull(size)?;
        Self::assemble(CollisionFidelity::Box, vec![Arc::new(hull)], None, size)
    }

    /// Assembles the mass properties and bounds of a piece list.
    fn assemble(
        fidelity: CollisionFidelity,
        hulls: Vec<Arc<ConvexHull>>,
        mesh: Option<Arc<TriangleMesh>>,
        size: Vector3,
    ) -> Option<Self> {
        if hulls.is_empty() {
            return None;
        }
        let mut bounds = hulls[0].local_bounds();
        let mut pieces = Vec::with_capacity(hulls.len());
        for hull in &hulls {
            bounds = bounds.union(hull.local_bounds());
            pieces.push(MassProperties {
                volume: hull.volume(),
                center_of_mass: hull.center_of_mass(),
                inertia_per_unit_mass: hull.inertia(1.0),
            });
        }
        if let Some(mesh) = &mesh {
            bounds = bounds.union(mesh.bounds());
        }
        let box_volume = size.x * size.y * size.z;
        let mesh_properties = mesh
            .as_ref()
            .and_then(|mesh| mesh.properties)
            .filter(|properties| properties.volume >= 1e-4 * box_volume);
        let properties = mesh_properties.or_else(|| combine(&pieces))?;
        Some(Self {
            fidelity,
            hulls: hulls.into(),
            mesh,
            bounds,
            properties,
        })
    }
}

/// The box hull of a physical size.
fn box_hull(size: Vector3) -> Option<ConvexHull> {
    let half = size * 0.5;
    let corners: Vec<Vector3> = [
        (-1.0, -1.0, -1.0),
        (1.0, -1.0, -1.0),
        (1.0, -1.0, 1.0),
        (-1.0, -1.0, 1.0),
        (-1.0, 1.0, -1.0),
        (1.0, 1.0, -1.0),
        (1.0, 1.0, 1.0),
        (-1.0, 1.0, 1.0),
    ]
    .into_iter()
    .map(|(x, y, z)| Vector3::new(x * half.x, y * half.y, z * half.z))
    .collect();
    ConvexHull::new(&corners)
}

/// Splits the triangle mesh into approximately convex pieces.
///
/// Each split clips the triangles at the plane, so the two halves are
/// disjoint solids and the piece volumes add up to at most the visual mesh's
/// convex hull volume instead of double-counting shared regions.
fn decompose(
    vertices: &[Vector3],
    indices: &[u32],
    limits: DecompositionLimits,
) -> Vec<Arc<ConvexHull>> {
    let mut scale: f32 = 1.0;
    let mut first = true;
    let mut bounds = Aabb::point(Vector3::ZERO);
    for index in indices {
        let vertex = vertices[*index as usize];
        if first {
            bounds = Aabb::point(vertex);
            first = false;
        } else {
            bounds = Aabb::new(bounds.min.min(vertex), bounds.max.max(vertex));
        }
    }
    if !first {
        let extent = bounds.max - bounds.min;
        scale = extent.x.max(extent.y).max(extent.z).max(1e-6);
    }
    let degenerate_area = DEGENERATE_AREA * scale * scale;
    let mut positions = vertices.to_vec();
    let triangles: Vec<[u32; 3]> = indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|corners| {
            let triangle = [corners[0], corners[1], corners[2]];
            let area = triangle_area(&positions, triangle);
            (area.is_finite() && area > degenerate_area).then_some(triangle)
        })
        .collect();
    let mut hulls = Vec::new();
    if !triangles.is_empty() {
        split_piece(&mut positions, &triangles, 0, limits, &mut hulls);
    }
    hulls
}

/// Recursively hulls or splits one triangle set.
fn split_piece(
    positions: &mut Vec<Vector3>,
    triangles: &[[u32; 3]],
    depth: usize,
    limits: DecompositionLimits,
    hulls: &mut Vec<Arc<ConvexHull>>,
) {
    if hulls.len() >= limits.max_pieces {
        return;
    }
    let remaining = limits.max_pieces - hulls.len();
    if depth >= limits.max_depth
        || remaining <= 1
        || is_convex_surface(positions, triangles, limits.tolerance)
    {
        push_hull(positions, triangles, hulls);
        return;
    }
    let mut centroid_min = Vector3::ZERO;
    let mut centroid_max = Vector3::ZERO;
    let mut first = true;
    for triangle in triangles {
        let centroid = triangle_centroid(positions, *triangle);
        if first {
            centroid_min = centroid;
            centroid_max = centroid;
            first = false;
        } else {
            centroid_min = centroid_min.min(centroid);
            centroid_max = centroid_max.max(centroid);
        }
    }
    let extent = centroid_max - centroid_min;
    if extent.x <= 1e-6 && extent.y <= 1e-6 && extent.z <= 1e-6 {
        push_hull(positions, triangles, hulls);
        return;
    }
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    let mut values: Vec<f32> = triangles
        .iter()
        .map(|triangle| axis_value(triangle_centroid(positions, *triangle), axis))
        .collect();
    values.sort_by(f32::total_cmp);
    let split = values[values.len() / 2];
    let (below, above) = clip_triangles(positions, triangles, axis, split);
    if below.is_empty() || above.is_empty() {
        push_hull(positions, triangles, hulls);
        return;
    }
    split_piece(positions, &below, depth + 1, limits, hulls);
    split_piece(positions, &above, depth + 1, limits, hulls);
}

/// Clips every triangle at the plane `coordinate = split`.
fn clip_triangles(
    positions: &mut Vec<Vector3>,
    triangles: &[[u32; 3]],
    axis: usize,
    split: f32,
) -> (Vec<[u32; 3]>, Vec<[u32; 3]>) {
    let mut below = Vec::new();
    let mut above = Vec::new();
    for triangle in triangles {
        clip_side(positions, *triangle, axis, split, true, &mut below);
        clip_side(positions, *triangle, axis, split, false, &mut above);
    }
    (below, above)
}

/// Clips one triangle to one side and appends its triangles.
fn clip_side(
    positions: &mut Vec<Vector3>,
    triangle: [u32; 3],
    axis: usize,
    split: f32,
    keep_below: bool,
    output: &mut Vec<[u32; 3]>,
) {
    let inside = |value: f32| {
        if keep_below {
            value <= split
        } else {
            value >= split
        }
    };
    let mut polygon = Vec::with_capacity(4);
    for index in 0..3 {
        let current = triangle[index];
        let next = triangle[(index + 1) % 3];
        let current_value = axis_value(positions[current as usize], axis);
        let next_value = axis_value(positions[next as usize], axis);
        let current_inside = inside(current_value);
        let next_inside = inside(next_value);
        if current_inside {
            polygon.push(current);
        }
        if current_inside != next_inside {
            let denominator = next_value - current_value;
            if denominator.abs() > 1e-9 {
                let t = ((split - current_value) / denominator).clamp(0.0, 1.0);
                let current_point = positions[current as usize];
                let next_point = positions[next as usize];
                let point = current_point + (next_point - current_point) * t;
                let new_index = positions.len() as u32;
                positions.push(point);
                polygon.push(new_index);
            }
        }
    }
    let mut filtered: Vec<u32> = Vec::with_capacity(polygon.len());
    for index in polygon {
        if filtered.last() != Some(&index) {
            filtered.push(index);
        }
    }
    if filtered.len() >= 2 && filtered.first() == filtered.last() {
        filtered.pop();
    }
    if filtered.len() < 3 {
        return;
    }
    for index in 1..filtered.len() - 1 {
        output.push([filtered[0], filtered[index], filtered[index + 1]]);
    }
}

/// Adds the hull of one piece when it is a solid.
fn push_hull(positions: &[Vector3], triangles: &[[u32; 3]], hulls: &mut Vec<Arc<ConvexHull>>) {
    let mut points = Vec::with_capacity(triangles.len() * 3);
    for triangle in triangles {
        for corner in triangle {
            points.push(positions[*corner as usize]);
        }
    }
    if let Some(hull) = ConvexHull::new(&points) {
        hulls.push(Arc::new(hull));
    }
}

/// Whether every triangle of the set is a supporting face of its vertex hull.
fn is_convex_surface(positions: &[Vector3], triangles: &[[u32; 3]], tolerance: f32) -> bool {
    let mut bounds = Aabb::point(triangle_centroid(positions, triangles[0]));
    for triangle in triangles {
        for corner in triangle {
            let vertex = positions[*corner as usize];
            bounds = Aabb::new(bounds.min.min(vertex), bounds.max.max(vertex));
        }
    }
    let extent = bounds.max - bounds.min;
    let distance_tolerance = tolerance * extent.magnitude().max(1e-6);
    let triangle_stride = (triangles.len() / 64).max(1);
    let mut sampled_points = Vec::new();
    for triangle in triangles.iter().step_by(triangle_stride) {
        for corner in triangle {
            sampled_points.push(positions[*corner as usize]);
        }
    }
    for triangle in triangles.iter().step_by(triangle_stride) {
        let a = positions[triangle[0] as usize];
        let b = positions[triangle[1] as usize];
        let c = positions[triangle[2] as usize];
        let normal = (b - a).cross(c - a);
        let area = normal.magnitude();
        if !(area.is_finite() && area > 1e-12) {
            continue;
        }
        let normal = normal / area;
        let offset = normal.dot(a);
        for point in &sampled_points {
            if normal.dot(*point) - offset > distance_tolerance {
                return false;
            }
        }
    }
    true
}

/// One coordinate of a point.
fn axis_value(point: Vector3, axis: usize) -> f32 {
    match axis {
        0 => point.x,
        1 => point.y,
        _ => point.z,
    }
}

/// The area of a triangle.
fn triangle_area(positions: &[Vector3], triangle: [u32; 3]) -> f32 {
    let a = positions[triangle[0] as usize];
    let b = positions[triangle[1] as usize];
    let c = positions[triangle[2] as usize];
    (b - a).cross(c - a).magnitude()
}

/// The centroid of a triangle.
fn triangle_centroid(positions: &[Vector3], triangle: [u32; 3]) -> Vector3 {
    (positions[triangle[0] as usize]
        + positions[triangle[1] as usize]
        + positions[triangle[2] as usize])
        / 3.0
}

/// The first ray hit of a triangle, with its outward normal.
fn triangle_ray(
    a: Vector3,
    b: Vector3,
    c: Vector3,
    origin: Vector3,
    direction: Vector3,
) -> Option<(f32, Vector3)> {
    let edge1 = b - a;
    let edge2 = c - a;
    let p = direction.cross(edge2);
    let determinant = edge1.dot(p);
    if determinant.abs() <= 1e-9 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let offset = origin - a;
    let u = offset.dot(p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = offset.cross(edge1);
    let v = direction.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = edge2.dot(q) * inverse;
    if distance < 0.0 {
        return None;
    }
    let normal = edge1.cross(edge2).unit();
    Some((distance, normal))
}

/// Whether a ray reaches a box within `limit`.
fn ray_hits_box(
    bounds: Aabb,
    origin: Vector3,
    direction: Vector3,
    inverse: Vector3,
    limit: f32,
) -> bool {
    let mut near = 0.0_f32;
    let mut far = limit;
    for axis in 0..3 {
        let (position, dir, inverse, low, high) = match axis {
            0 => (origin.x, direction.x, inverse.x, bounds.min.x, bounds.max.x),
            1 => (origin.y, direction.y, inverse.y, bounds.min.y, bounds.max.y),
            _ => (origin.z, direction.z, inverse.z, bounds.min.z, bounds.max.z),
        };
        if dir.abs() <= RAY_EPSILON {
            if position < low || position > high {
                return false;
            }
            continue;
        }
        let first = (low - position) * inverse;
        let second = (high - position) * inverse;
        let (enter, exit) = if first <= second {
            (first, second)
        } else {
            (second, first)
        };
        near = near.max(enter);
        far = far.min(exit);
        if near > far {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{CollisionFidelity, PartCollision, TriangleMesh};
    use rbx_math::Vector3;

    fn octahedron() -> (Vec<Vector3>, Vec<u32>) {
        let vertices = vec![
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(-1.0, 0.0, 0.0),
            Vector3::new(0.0, -1.0, 0.0),
            Vector3::new(0.0, 0.0, -1.0),
        ];
        let indices = vec![
            0, 1, 2, 0, 2, 3, 0, 3, 4, 0, 4, 1, 5, 2, 1, 5, 3, 2, 5, 4, 3, 5, 1, 4,
        ];
        (vertices, indices)
    }

    #[test]
    fn mesh_volume_matches_the_octahedron() {
        let (vertices, indices) = octahedron();
        let mesh = TriangleMesh::new(vertices, indices).expect("a valid mesh");
        assert!((mesh.volume().expect("closed") - 4.0 / 3.0).abs() <= 1e-6);
        assert!(mesh.center_of_mass().expect("closed").magnitude() <= 1e-6);
    }

    #[test]
    fn mesh_ray_reports_the_outward_normal() {
        let (vertices, indices) = octahedron();
        let mesh = TriangleMesh::new(vertices, indices).expect("a valid mesh");
        let hit = mesh
            .ray_intersection(Vector3::new(0.2, 10.0, 0.2), -Vector3::Y_AXIS)
            .expect("the ray hits a face");
        assert!((hit.distance - 9.4).abs() <= 1e-4, "{}", hit.distance);
        let expected = Vector3::new(1.0, 1.0, 1.0).unit();
        assert!((hit.normal - expected).magnitude() <= 1e-4);
    }

    #[test]
    fn box_fidelity_matches_the_primitive_block() {
        let (vertices, indices) = octahedron();
        let collision = PartCollision::from_unit_mesh(
            &vertices,
            &indices,
            Vector3::new(4.0, 2.0, 3.0),
            CollisionFidelity::Box,
        )
        .expect("the box body is built");
        assert!((collision.volume() - 24.0).abs() <= 1e-4);
        assert!(collision.center_of_mass().magnitude() <= 1e-5);
        let inertia = collision.inertia(1.0);
        assert!((inertia.at(0, 0) - (2.0 * 2.0 + 3.0 * 3.0) / 12.0).abs() <= 1e-4);
        assert!((inertia.at(1, 1) - (4.0 * 4.0 + 3.0 * 3.0) / 12.0).abs() <= 1e-4);
        assert!((inertia.at(2, 2) - (4.0 * 4.0 + 2.0 * 2.0) / 12.0).abs() <= 1e-4);
    }

    /// The same octahedron as a unit-box asset: axis vertices at `0.5`.
    fn unit_octahedron() -> (Vec<Vector3>, Vec<u32>) {
        let (vertices, indices) = octahedron();
        (
            vertices.into_iter().map(|vertex| vertex * 0.5).collect(),
            indices,
        )
    }

    #[test]
    fn hull_fidelity_uses_the_hull_volume() {
        let (vertices, indices) = unit_octahedron();
        let collision = PartCollision::from_unit_mesh(
            &vertices,
            &indices,
            Vector3::new(2.0, 2.0, 2.0),
            CollisionFidelity::Hull,
        )
        .expect("the hull body is built");
        assert!((collision.volume() - 4.0 / 3.0).abs() <= 1e-5);
        assert_eq!(collision.hulls().len(), 1);
    }
}
