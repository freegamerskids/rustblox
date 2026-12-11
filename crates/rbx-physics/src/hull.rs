//! Convex hulls of triangle meshes.
//!
//! A [`ConvexHull`] is the convex solid bounded by the hull of a point set. It
//! is the collision body of `CollisionFidelity.Hull` and the building block of
//! the approximate decompositions in [`crate::PartCollision`]. The hull is
//! built by an incremental algorithm with a bounded, deterministic point set;
//! the solid's volume, centroid and inertia are integrated from its faces, so
//! they describe the actual hull rather than a bounding box.
//!
//! Coordinates are part-local studs. Faces are triangles wound
//! counter-clockwise when seen from outside, and their normals are the
//! outward unit normals used by rays and contacts.

use rbx_math::Vector3;

use crate::aabb::Aabb;
use crate::mass::{MassIntegral, MassProperties};
use crate::mat3::Mat3;
use crate::shape::LocalRayHit;

/// The largest number of input points the hull builder keeps.
///
/// A larger mesh is reduced deterministically before the incremental pass;
/// the cap bounds the build time and memory of a very dense mesh.
pub const MAX_HULL_VERTICES: usize = 2048;

/// The tolerance below which two input vertices are the same point, relative
/// to the point set's longest extent.
const DUPLICATE_TOLERANCE: f64 = 1e-6;

/// One triangular face of a hull.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HullFace {
    /// Outward unit normal.
    pub normal: Vector3,
    /// Plane offset: points on the face satisfy `normal · p = offset`.
    pub offset: f32,
    /// The three vertices, counter-clockwise seen from outside.
    pub vertices: [u32; 3],
}

/// A convex polyhedron.
///
/// Build it with [`ConvexHull::new`]; a degenerate point set returns `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct ConvexHull {
    vertices: Vec<Vector3>,
    faces: Vec<HullFace>,
    properties: MassProperties,
    bounds: Aabb,
}

impl ConvexHull {
    /// Builds the convex hull of `points`.
    ///
    /// Non-finite points are ignored. Points closer than `1e-6` of the set's
    /// longest extent are treated as one vertex, and a set above
    /// [`MAX_HULL_VERTICES`] is reduced to the axis extremes plus an evenly
    /// spaced deterministic subset. `None` is returned when fewer than four
    /// non-coplanar points remain.
    pub fn new(points: &[Vector3]) -> Option<Self> {
        let (points, epsilon) = prepare_points(points)?;
        let tetra = initial_tetrahedron(&points, epsilon)?;
        let interior =
            (points[tetra[0]] + points[tetra[1]] + points[tetra[2]] + points[tetra[3]]) * 0.25;
        let mut faces = Vec::with_capacity(16);
        for triangle in [
            [tetra[0], tetra[1], tetra[2]],
            [tetra[0], tetra[3], tetra[1]],
            [tetra[0], tetra[2], tetra[3]],
            [tetra[1], tetra[3], tetra[2]],
        ] {
            let triangle = triangle.map(|index| index as u32);
            if let Some(face) = oriented_face(&points, triangle, interior) {
                faces.push(face);
            }
        }
        if faces.len() < 4 {
            return None;
        }
        let visibility_epsilon = (epsilon as f32).max(1e-7);
        for (index, point) in points.iter().enumerate() {
            let mut visible = vec![false; faces.len()];
            let mut any_visible = false;
            for (slot, face) in faces.iter().enumerate() {
                if face.normal.dot(*point) - face.offset > visibility_epsilon {
                    visible[slot] = true;
                    any_visible = true;
                }
            }
            if !any_visible {
                continue;
            }
            let mut visible_edges: Vec<(u32, u32)> = Vec::new();
            for (slot, face) in faces.iter().enumerate() {
                if !visible[slot] {
                    continue;
                }
                let [a, b, c] = face.vertices;
                visible_edges.extend([(a, b), (b, c), (c, a)]);
            }
            let mut horizon: Vec<(u32, u32)> = Vec::new();
            for edge in &visible_edges {
                let reverse = (edge.1, edge.0);
                if !visible_edges.contains(&reverse) && !horizon.contains(edge) {
                    horizon.push(*edge);
                }
            }
            faces = faces
                .into_iter()
                .zip(visible)
                .filter_map(|(face, visible)| (!visible).then_some(face))
                .collect();
            let index = index as u32;
            for (start, end) in horizon {
                if let Some(face) = oriented_face(&points, [start, end, index], interior) {
                    faces.push(face);
                }
            }
        }
        if faces.len() < 4 {
            return None;
        }
        let properties = face_properties(&points, &faces).or_else(|| {
            let flipped: Vec<HullFace> = faces
                .iter()
                .map(|face| {
                    let [a, b, c] = face.vertices;
                    HullFace {
                        normal: -face.normal,
                        offset: -face.offset,
                        vertices: [a, c, b],
                    }
                })
                .collect();
            face_properties(&points, &flipped)
        })?;
        let bounds = bounds_of(&points);
        Some(Self {
            vertices: points,
            faces,
            properties,
            bounds,
        })
    }

    /// The hull vertices, including input points that lie inside the hull.
    pub fn vertices(&self) -> &[Vector3] {
        &self.vertices
    }

    /// The triangular faces.
    pub fn faces(&self) -> &[HullFace] {
        &self.faces
    }

    /// The local axis-aligned bounding box.
    pub fn local_bounds(&self) -> Aabb {
        self.bounds
    }

    /// The solid volume in studs³.
    pub fn volume(&self) -> f32 {
        self.properties.volume
    }

    /// The centroid in the hull's frame.
    pub fn center_of_mass(&self) -> Vector3 {
        self.properties.center_of_mass
    }

    /// The inertia tensor about the centroid for a solid of `mass`.
    pub fn inertia(&self, mass: f32) -> Mat3 {
        self.properties.inertia_per_unit_mass * mass
    }

    /// The support point in `direction`.
    ///
    /// A zero direction returns the first vertex; callers pass unit
    /// directions.
    pub fn support(&self, direction: Vector3) -> Vector3 {
        let mut best = f32::NEG_INFINITY;
        let mut point = self.vertices.first().copied().unwrap_or(Vector3::ZERO);
        for vertex in &self.vertices {
            let projection = vertex.dot(direction);
            if projection > best {
                best = projection;
                point = *vertex;
            }
        }
        point
    }

    /// Every vertex of the support feature in `direction`: a face, an edge or
    /// a single vertex.
    pub fn support_feature(&self, direction: Vector3) -> Vec<Vector3> {
        let mut best = f32::NEG_INFINITY;
        for vertex in &self.vertices {
            best = best.max(vertex.dot(direction));
        }
        let tolerance = 1e-4 * (best.abs() + 1.0);
        self.vertices
            .iter()
            .copied()
            .filter(|vertex| vertex.dot(direction) >= best - tolerance)
            .collect()
    }

    /// Whether `point` lies strictly inside the hull.
    pub fn contains_point_strict(&self, point: Vector3) -> bool {
        self.faces
            .iter()
            .all(|face| face.normal.dot(point) - face.offset < 0.0)
    }

    /// The nearest point of the hull surface to `point`.
    ///
    /// A point on the surface maps to itself; a point inside the solid maps
    /// to its nearest boundary point.
    pub fn closest_surface_point(&self, point: Vector3) -> Vector3 {
        let mut best = f32::INFINITY;
        let mut closest = self.vertices.first().copied().unwrap_or(Vector3::ZERO);
        for face in &self.faces {
            let candidate = closest_point_on_triangle(
                point,
                [
                    self.vertices[face.vertices[0] as usize],
                    self.vertices[face.vertices[1] as usize],
                    self.vertices[face.vertices[2] as usize],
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

    /// The outward unit normal of the face nearest `point`.
    pub fn surface_normal(&self, point: Vector3) -> Vector3 {
        let mut best = f32::INFINITY;
        let mut normal = Vector3::Y_AXIS;
        for face in &self.faces {
            let candidate = closest_point_on_triangle(
                point,
                [
                    self.vertices[face.vertices[0] as usize],
                    self.vertices[face.vertices[1] as usize],
                    self.vertices[face.vertices[2] as usize],
                ],
            );
            let distance = (candidate - point).magnitude();
            if distance < best {
                best = distance;
                normal = face.normal;
            }
        }
        normal
    }

    /// The nearest entry hit of a ray, in the hull's frame.
    ///
    /// `direction` must have unit length. A ray that starts strictly inside
    /// the hull has no hit. A crossing face whose winding points away from the
    /// ray is ignored, so the result is always an entry point with a normal
    /// that opposes the ray.
    pub fn ray_intersection(&self, origin: Vector3, direction: Vector3) -> Option<LocalRayHit> {
        if self.contains_point_strict(origin) {
            return None;
        }
        let mut best: Option<LocalRayHit> = None;
        for face in &self.faces {
            if face.normal.dot(direction) >= 0.0 {
                continue;
            }
            let a = self.vertices[face.vertices[0] as usize];
            let b = self.vertices[face.vertices[1] as usize];
            let c = self.vertices[face.vertices[2] as usize];
            let edge1 = b - a;
            let edge2 = c - a;
            let p = direction.cross(edge2);
            let determinant = edge1.dot(p);
            if determinant.abs() <= 1e-9 {
                continue;
            }
            let inverse = 1.0 / determinant;
            let offset = origin - a;
            let u = offset.dot(p) * inverse;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = offset.cross(edge1);
            let v = direction.dot(q) * inverse;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let distance = edge2.dot(q) * inverse;
            if distance < 0.0 {
                continue;
            }
            if best.is_none_or(|hit| distance < hit.distance) {
                best = Some(LocalRayHit {
                    distance,
                    point: origin + direction * distance,
                    normal: face.normal,
                });
            }
        }
        best
    }
}

/// A prepared point set with its duplicate tolerance.
fn prepare_points(points: &[Vector3]) -> Option<(Vec<Vector3>, f64)> {
    let mut valid: Vec<Vector3> = points
        .iter()
        .copied()
        .filter(|point| point.x.is_finite() && point.y.is_finite() && point.z.is_finite())
        .collect();
    if valid.len() < 4 {
        return None;
    }
    let bounds = bounds_of(&valid);
    let extent = bounds.max - bounds.min;
    let scale = f64::from(extent.x.max(extent.y).max(extent.z)).max(1.0);
    let epsilon = DUPLICATE_TOLERANCE * scale;
    valid.sort_by(lexicographic);
    valid.dedup_by(|first, second| (*first - *second).magnitude() as f64 <= epsilon);
    if valid.len() < 4 {
        return None;
    }
    if valid.len() > MAX_HULL_VERTICES {
        reduce_points(&mut valid);
    }
    Some((valid, epsilon))
}

/// A total order on points for deterministic deduplication.
fn lexicographic(first: &Vector3, second: &Vector3) -> std::cmp::Ordering {
    first
        .x
        .total_cmp(&second.x)
        .then_with(|| first.y.total_cmp(&second.y))
        .then_with(|| first.z.total_cmp(&second.z))
}

/// Keeps the axis extremes plus an evenly spaced subset.
fn reduce_points(points: &mut Vec<Vector3>) {
    let mut used = vec![false; points.len()];
    let mut reduced = Vec::with_capacity(MAX_HULL_VERTICES);
    for axis in 0..3 {
        let mut minimum = 0;
        let mut maximum = 0;
        for (index, point) in points.iter().enumerate() {
            let value = match axis {
                0 => point.x,
                1 => point.y,
                _ => point.z,
            };
            let minimum_value = match axis {
                0 => points[minimum].x,
                1 => points[minimum].y,
                _ => points[minimum].z,
            };
            let maximum_value = match axis {
                0 => points[maximum].x,
                1 => points[maximum].y,
                _ => points[maximum].z,
            };
            if value < minimum_value {
                minimum = index;
            }
            if value > maximum_value {
                maximum = index;
            }
        }
        for index in [minimum, maximum] {
            if !used[index] {
                used[index] = true;
                reduced.push(points[index]);
            }
        }
    }
    let remaining = MAX_HULL_VERTICES.saturating_sub(reduced.len());
    if remaining > 0 {
        let stride = points.len().div_ceil(remaining);
        for index in (0..points.len()).step_by(stride.max(1)) {
            if reduced.len() == MAX_HULL_VERTICES {
                break;
            }
            if !used[index] {
                used[index] = true;
                reduced.push(points[index]);
            }
        }
    }
    for (index, point) in points.iter().enumerate() {
        if reduced.len() == MAX_HULL_VERTICES {
            break;
        }
        if !used[index] {
            reduced.push(*point);
        }
    }
    *points = reduced;
}

/// The bounding box of a point set.
fn bounds_of(points: &[Vector3]) -> Aabb {
    let mut minimum = points[0];
    let mut maximum = points[0];
    for point in points {
        minimum = minimum.min(*point);
        maximum = maximum.max(*point);
    }
    Aabb::new(minimum, maximum)
}

/// Four indices forming a non-degenerate tetrahedron.
fn initial_tetrahedron(points: &[Vector3], epsilon: f64) -> Option<[usize; 4]> {
    let first =
        (0..points.len()).min_by(|left, right| lexicographic(&points[*left], &points[*right]))?;
    let second = (0..points.len()).max_by(|left, right| {
        let left = (points[*left] - points[first]).magnitude();
        let right = (points[*right] - points[first]).magnitude();
        left.total_cmp(&right)
    })?;
    let line = points[second] - points[first];
    if line.magnitude() as f64 <= epsilon {
        return None;
    }
    let third = (0..points.len()).max_by(|left, right| {
        let left = (points[*left] - points[first]).cross(line).magnitude();
        let right = (points[*right] - points[first]).cross(line).magnitude();
        left.total_cmp(&right)
    })?;
    let area = (points[third] - points[first]).cross(line).magnitude() as f64;
    if area <= epsilon * f64::from(line.magnitude()).max(epsilon) {
        return None;
    }
    let normal = (points[second] - points[first])
        .cross(points[third] - points[first])
        .unit();
    let fourth = (0..points.len()).max_by(|left, right| {
        let left = (points[*left] - points[first]).dot(normal).abs();
        let right = (points[*right] - points[first]).dot(normal).abs();
        left.total_cmp(&right)
    })?;
    if (points[fourth] - points[first]).dot(normal).abs() as f64 <= epsilon {
        return None;
    }
    Some([first, second, third, fourth])
}

/// Builds an outward face from a triangle and an interior point.
fn oriented_face(vertices: &[Vector3], [a, b, c]: [u32; 3], interior: Vector3) -> Option<HullFace> {
    let first = vertices[a as usize];
    let second = vertices[b as usize];
    let third = vertices[c as usize];
    let mut normal = (second - first).cross(third - first);
    let area = normal.magnitude();
    if !(area.is_finite() && area > 1e-12) {
        return None;
    }
    normal = normal / area;
    let (b, c) = if normal.dot(interior - first) > 0.0 {
        normal = -normal;
        (c, b)
    } else {
        (b, c)
    };
    Some(HullFace {
        normal,
        offset: normal.dot(first),
        vertices: [a, b, c],
    })
}

/// Integrates the faces as signed tetrahedra.
fn face_properties(vertices: &[Vector3], faces: &[HullFace]) -> Option<MassProperties> {
    let mut integral = MassIntegral::new();
    for face in faces {
        integral.add_triangle(
            vertices[face.vertices[0] as usize],
            vertices[face.vertices[1] as usize],
            vertices[face.vertices[2] as usize],
        );
    }
    integral.finish()
}

/// The closest point of a triangle to `point`, Ericson's real-time method.
pub(crate) fn closest_point_on_triangle(point: Vector3, [a, b, c]: [Vector3; 3]) -> Vector3 {
    let ab = b - a;
    let ac = c - a;
    let ap = point - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = point - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return a + ab * v;
    }
    let cp = point - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return a + ac * w;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return b + (c - b) * w;
    }
    let denominator = 1.0 / (va + vb + vc);
    let v = vb * denominator;
    let w = vc * denominator;
    a + ab * v + ac * w
}

#[cfg(test)]
mod tests {
    use super::ConvexHull;
    use rbx_math::Vector3;

    fn tetrahedron() -> Vec<Vector3> {
        vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
        ]
    }

    fn octahedron() -> Vec<Vector3> {
        vec![
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(-1.0, 0.0, 0.0),
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(0.0, -1.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(0.0, 0.0, -1.0),
        ]
    }

    #[test]
    fn tetrahedron_volume_and_centroid() {
        let hull = ConvexHull::new(&tetrahedron()).expect("a tetrahedron is a hull");
        assert!((hull.volume() - 1.0 / 6.0).abs() <= 1e-6);
        let center = hull.center_of_mass();
        assert!((center - Vector3::new(0.25, 0.25, 0.25)).magnitude() <= 1e-6);
    }

    #[test]
    fn octahedron_volume_and_inertia() {
        let hull = ConvexHull::new(&octahedron()).expect("an octahedron is a hull");
        assert!((hull.volume() - 4.0 / 3.0).abs() <= 1e-6);
        assert!(hull.center_of_mass().magnitude() <= 1e-6);
        let inertia = hull.inertia(1.0);
        // The octahedron |x|+|y|+|z| <= 1 has radius of gyration 1/sqrt(5).
        let expected = 1.0 / 5.0;
        assert!((inertia.at(0, 0) - expected).abs() <= 1e-5);
        assert!((inertia.at(1, 1) - expected).abs() <= 1e-5);
        assert!((inertia.at(2, 2) - expected).abs() <= 1e-5);
        assert!(inertia.at(0, 1).abs() <= 1e-5);
    }

    #[test]
    fn degenerate_sets_have_no_hull() {
        assert!(ConvexHull::new(&[]).is_none());
        assert!(
            ConvexHull::new(&[
                Vector3::ZERO,
                Vector3::X_AXIS,
                Vector3::new(2.0, 0.0, 0.0),
                Vector3::new(0.0, 0.0, 0.0),
            ])
            .is_none(),
            "four collinear points are not a solid"
        );
    }

    #[test]
    fn ray_hits_a_face_with_the_outward_normal() {
        let hull = ConvexHull::new(&octahedron()).expect("an octahedron is a hull");
        let hit = hull
            .ray_intersection(Vector3::new(0.2, 10.0, 0.2), -Vector3::Y_AXIS)
            .expect("the ray hits the top face");
        assert!((hit.distance - 9.4).abs() <= 1e-4, "{}", hit.distance);
        assert!((hit.point - Vector3::new(0.2, 0.6, 0.2)).magnitude() <= 1e-4);
        let expected = Vector3::new(1.0, 1.0, 1.0).unit();
        assert!((hit.normal - expected).magnitude() <= 1e-4);
        assert!(
            hull.ray_intersection(Vector3::ZERO, Vector3::Y_AXIS)
                .is_none(),
            "a ray from inside has no hit"
        );
    }
}
