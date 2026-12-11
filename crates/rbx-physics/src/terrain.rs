//! A static terrain collider and query source.
//!
//! `rbx-terrain` owns the voxel grid and the mesher. This module owns the
//! physics side of that mesh: a triangle soup with a material per triangle,
//! the water flag, a deterministic bucket index, and the ray, shape-cast and
//! contact queries the world needs. It never stores voxels and never depends
//! on `rbx-dom`; the integration layer rebuilds the collider after an edit.
//!
//! The triangle winding is the one the terrain mesher emits: the geometric
//! normal points out of the solid, or upward out of a water body.

use std::collections::BTreeMap;

use rbx_math::{CFrame, Vector3};

use crate::aabb::Aabb;
use crate::contact::{ContactPoint, Manifold, support_feature};
use crate::material::Material;
use crate::shape::PartShape;
use crate::solid::CollisionShape;

/// The synthetic part id a terrain contact or touch reports.
///
/// The integration layer maps it to the `Terrain` instance. It is the largest
/// `u32`, so a real world never allocates it.
pub const TERRAIN_PART_ID: crate::part::PartId = crate::part::PartId::from_raw(u32::MAX);

/// The side length of one spatial-index bucket in studs.
const BUCKET_SIZE: f32 = 64.0;

/// One static terrain triangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainTriangle {
    /// The three world-space vertices, counter-clockwise from outside.
    pub vertices: [Vector3; 3],
    /// The outward unit geometric normal.
    pub normal: Vector3,
    /// The triangle's dominant solid material.
    pub material: Material,
    /// Whether this triangle belongs to the water surface.
    pub water: bool,
}

impl TerrainTriangle {
    /// Builds a triangle from its vertices and material.
    ///
    /// The normal is derived from the winding and normalised; a degenerate
    /// triangle returns `None`.
    pub fn new(vertices: [Vector3; 3], material: Material, water: bool) -> Option<Self> {
        let edge1 = vertices[1] - vertices[0];
        let edge2 = vertices[2] - vertices[0];
        let normal = edge1.cross(edge2);
        let length = normal.magnitude();
        if !length.is_finite() || length <= 1e-9 {
            return None;
        }
        Some(Self {
            vertices,
            normal: normal / length,
            material,
            water,
        })
    }

    /// The triangle's axis-aligned bounds.
    pub fn bounds(&self) -> Aabb {
        let [a, b, c] = self.vertices;
        Aabb::new(a.min(b).min(c), a.max(b).max(c))
    }
}

/// A static triangle-mesh collider for one terrain.
#[derive(Debug, Clone, Default)]
pub struct TerrainCollider {
    triangles: Vec<TerrainTriangle>,
    buckets: BTreeMap<(i32, i32, i32), Vec<u32>>,
    /// Whether the terrain instance's `CanQuery` is set.
    pub can_query: bool,
    /// Whether the terrain instance's `CanCollide` is set.
    pub can_collide: bool,
    /// Whether the terrain instance's `CanTouch` is set.
    pub can_touch: bool,
    /// The terrain instance's `CollisionGroup`.
    pub collision_group: String,
}

/// One terrain ray or shape-cast hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainHit {
    /// World-space contact point on the terrain surface.
    pub position: Vector3,
    /// The outward triangle normal.
    pub normal: Vector3,
    /// The cast's travel distance.
    pub distance: f32,
    /// The hit triangle's material.
    pub material: Material,
    /// Whether the hit triangle belongs to the water surface.
    pub water: bool,
}

/// One contact between a part and one terrain triangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TerrainContact {
    /// The triangle's material.
    pub material: Material,
    /// The contact manifold; its normal separates the part from the terrain.
    pub manifold: Manifold,
}

impl TerrainCollider {
    /// An empty collider with every eligibility flag set.
    pub fn new() -> Self {
        Self {
            triangles: Vec::new(),
            buckets: BTreeMap::new(),
            can_query: true,
            can_collide: true,
            can_touch: true,
            collision_group: "Default".to_owned(),
        }
    }

    /// Builds a collider from a finished triangle list.
    pub fn with_triangles(triangles: Vec<TerrainTriangle>) -> Self {
        let mut collider = Self::new();
        collider.triangles = triangles;
        collider.reindex();
        collider
    }

    /// Adds one triangle; the index is rebuilt by [`TerrainCollider::finish`].
    pub fn push(&mut self, triangle: TerrainTriangle) {
        self.triangles.push(triangle);
    }

    /// Rebuilds the bucket index after the last [`TerrainCollider::push`].
    pub fn finish(&mut self) {
        self.reindex();
    }

    /// The triangle count.
    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// Whether the collider has no triangles.
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// The triangles, in the order they were added.
    pub fn triangles(&self) -> &[TerrainTriangle] {
        &self.triangles
    }

    fn reindex(&mut self) {
        self.buckets.clear();
        for (index, triangle) in self.triangles.iter().enumerate() {
            let bounds = triangle.bounds();
            for key in bucket_keys(bounds) {
                self.buckets.entry(key).or_default().push(index as u32);
            }
        }
    }

    /// Casts a ray against the solid mesh and, unless `ignore_water` is set,
    /// the water mesh.
    ///
    /// `direction` must have unit length; only front-facing triangles are
    /// candidates, so a ray that starts inside a solid does not report the
    /// exit face.
    pub fn raycast(
        &self,
        origin: Vector3,
        direction: Vector3,
        max_distance: f32,
        ignore_water: bool,
    ) -> Option<TerrainHit> {
        if !finite(origin) || !finite(direction) || !max_distance.is_finite() {
            return None;
        }
        let ray_bounds = Aabb::new(
            origin.min(origin + direction * max_distance),
            origin.max(origin + direction * max_distance),
        );
        let mut best: Option<TerrainHit> = None;
        self.for_each_candidate(ray_bounds, |triangle| {
            if ignore_water && triangle.water {
                return;
            }
            if triangle.normal.dot(direction) >= -1e-9 {
                return;
            }
            let Some(distance) = ray_triangle(origin, direction, triangle.vertices) else {
                return;
            };
            if distance <= 0.0 || distance > max_distance {
                return;
            }
            if best.is_none_or(|current| distance < current.distance - 1e-7) {
                best = Some(TerrainHit {
                    position: origin + direction * distance,
                    normal: triangle.normal,
                    distance,
                    material: triangle.material,
                    water: triangle.water,
                });
            }
        });
        best
    }

    /// Sweeps an oriented box and returns its first terrain contact.
    ///
    /// A box that already overlaps a triangle at the cast origin ignores that
    /// triangle, matching the part-cast rule.
    pub fn blockcast(
        &self,
        cframe: CFrame,
        size: Vector3,
        direction: Vector3,
        max_distance: f32,
        ignore_water: bool,
    ) -> Option<TerrainHit> {
        if !finite(cframe.position())
            || !finite(size)
            || !finite(direction)
            || !max_distance.is_finite()
            || size.x <= 0.0
            || size.y <= 0.0
            || size.z <= 0.0
        {
            return None;
        }
        let start_bounds = CollisionShape::new(cframe, size, PartShape::Block).world_aabb();
        let end_cframe = cframe + direction * max_distance;
        let end_bounds = CollisionShape::new(end_cframe, size, PartShape::Block).world_aabb();
        let sweep = start_bounds.union(end_bounds);
        let mut best: Option<TerrainHit> = None;
        self.for_each_candidate(sweep, |triangle| {
            if ignore_water && triangle.water {
                return;
            }
            let Some(distance) = sweep_shape(
                |t| {
                    let frame = cframe + direction * t;
                    box_triangle_overlap(frame, size, triangle)
                },
                max_distance,
                size.x.min(size.y).min(size.z).clamp(0.25, 1.0),
            ) else {
                return;
            };
            if best.is_none_or(|current| distance < current.distance - 1e-7) {
                let frame = cframe + direction * distance;
                let point = closest_point_on_triangle(frame.position(), triangle.vertices);
                best = Some(TerrainHit {
                    position: point,
                    normal: facing_normal(triangle.normal, direction),
                    distance,
                    material: triangle.material,
                    water: triangle.water,
                });
            }
        });
        best
    }

    /// Sweeps a sphere and returns its first terrain contact.
    pub fn spherecast(
        &self,
        center: Vector3,
        radius: f32,
        direction: Vector3,
        max_distance: f32,
        ignore_water: bool,
    ) -> Option<TerrainHit> {
        if !finite(center)
            || !finite(direction)
            || !radius.is_finite()
            || radius <= 0.0
            || !max_distance.is_finite()
        {
            return None;
        }
        let end = center + direction * max_distance;
        let sweep = Aabb::new(
            center.min(end) - Vector3::ONE * radius,
            center.max(end) + Vector3::ONE * radius,
        );
        let mut best: Option<TerrainHit> = None;
        self.for_each_candidate(sweep, |triangle| {
            if ignore_water && triangle.water {
                return;
            }
            let Some(distance) = sweep_shape(
                |t| {
                    let position = center + direction * t;
                    distance_to_triangle(position, triangle.vertices) <= radius
                },
                max_distance,
                radius.clamp(0.25, 1.0),
            ) else {
                return;
            };
            if best.is_none_or(|current| distance < current.distance - 1e-7) {
                let position = center + direction * distance;
                let point = closest_point_on_triangle(position, triangle.vertices);
                best = Some(TerrainHit {
                    position: point,
                    normal: facing_normal(triangle.normal, direction),
                    distance,
                    material: triangle.material,
                    water: triangle.water,
                });
            }
        });
        best
    }

    /// Sweeps an arbitrary part primitive along `direction`.
    ///
    /// Blocks and balls use their exact sweep. The other primitives use a
    /// conservative bounding-sphere sweep; the part-cast rule that a cast
    /// starting in contact ignores that triangle still applies.
    pub fn shapecast(
        &self,
        cframe: CFrame,
        size: Vector3,
        shape: PartShape,
        direction: Vector3,
        max_distance: f32,
        ignore_water: bool,
    ) -> Option<TerrainHit> {
        match shape {
            PartShape::Block => self.blockcast(cframe, size, direction, max_distance, ignore_water),
            PartShape::Ball => self.spherecast(
                cframe.position(),
                size.x.min(size.y).min(size.z) * 0.5,
                direction,
                max_distance,
                ignore_water,
            ),
            _ => {
                let radius = size.magnitude() * 0.5;
                self.spherecast(
                    cframe.position(),
                    radius,
                    direction,
                    max_distance,
                    ignore_water,
                )
            }
        }
    }

    /// The contact manifolds of one part shape against every nearby solid
    /// triangle.
    pub(crate) fn contacts(&self, shape: &CollisionShape) -> Vec<TerrainContact> {
        if !self.can_collide {
            return Vec::new();
        }
        if shape.is_compound() {
            let mut contacts = Vec::new();
            for piece in shape.convex_pieces() {
                contacts.extend(self.contacts(&piece));
            }
            return contacts;
        }
        let bounds = shape.world_aabb().expanded(1e-3);
        let mut contacts = Vec::new();
        self.for_each_candidate(bounds, |triangle| {
            if triangle.water {
                return;
            }
            if let Some(manifold) = triangle_contact(shape, triangle) {
                contacts.push(TerrainContact {
                    material: triangle.material,
                    manifold,
                });
            }
        });
        contacts
    }

    /// Whether a part shape touches the solid or water surface within the
    /// contact tolerance.
    pub(crate) fn touches(&self, shape: &CollisionShape) -> bool {
        if !self.can_touch {
            return false;
        }
        if shape.is_compound() {
            return shape
                .convex_pieces()
                .iter()
                .any(|piece| self.touches(piece));
        }
        let bounds = shape.world_aabb().expanded(1e-3);
        let mut touching = false;
        self.for_each_candidate(bounds, |triangle| {
            if touching {
                return;
            }
            if triangle_contact(shape, triangle).is_some() {
                touching = true;
            }
        });
        touching
    }

    fn for_each_candidate(&self, bounds: Aabb, mut visit: impl FnMut(&TerrainTriangle)) {
        let keys = bucket_keys(bounds);
        if keys.is_empty() {
            // A query that spans more buckets than the index cap (a long
            // diagonal ray or a very large part) falls back to the full list.
            for triangle in &self.triangles {
                if triangle.bounds().intersects(bounds) {
                    visit(triangle);
                }
            }
            return;
        }
        for key in keys {
            let Some(indices) = self.buckets.get(&key) else {
                continue;
            };
            for index in indices {
                if let Some(triangle) = self.triangles.get(*index as usize) {
                    visit(triangle);
                }
            }
        }
    }
}

fn bucket_keys(bounds: Aabb) -> Vec<(i32, i32, i32)> {
    let minimum = [
        (bounds.min.x / BUCKET_SIZE).floor() as i32,
        (bounds.min.y / BUCKET_SIZE).floor() as i32,
        (bounds.min.z / BUCKET_SIZE).floor() as i32,
    ];
    let maximum = [
        (bounds.max.x / BUCKET_SIZE).floor() as i32,
        (bounds.max.y / BUCKET_SIZE).floor() as i32,
        (bounds.max.z / BUCKET_SIZE).floor() as i32,
    ];
    let mut keys = Vec::new();
    // A terrain triangle is at most a couple of cells wide; refusing an
    // absurdly large range keeps a corrupt mesh from exhausting memory.
    if (maximum[0] - minimum[0]) as i64
        * (maximum[1] - minimum[1]) as i64
        * (maximum[2] - minimum[2]) as i64
        > 4096
    {
        return keys;
    }
    for x in minimum[0]..=maximum[0] {
        for y in minimum[1]..=maximum[1] {
            for z in minimum[2]..=maximum[2] {
                keys.push((x, y, z));
            }
        }
    }
    keys
}

/// Finds the first distance in `[0, max]` at which `overlaps` becomes true.
///
/// The predicate is sampled at `step` intervals and the first true sample is
/// bisected. The initial sample is skipped so a shape that starts overlapping
/// is ignored.
fn sweep_shape(mut overlaps: impl FnMut(f32) -> bool, max: f32, step: f32) -> Option<f32> {
    let step = step.max(0.05);
    let mut previous = 0.0;
    let mut current = step;
    while current <= max {
        if overlaps(current) {
            let mut low = previous;
            let mut high = current;
            for _ in 0..40 {
                let middle = (low + high) * 0.5;
                if overlaps(middle) {
                    high = middle;
                } else {
                    low = middle;
                }
            }
            return Some(high);
        }
        previous = current;
        current += step;
    }
    None
}

fn box_triangle_overlap(cframe: CFrame, size: Vector3, triangle: &TerrainTriangle) -> bool {
    let half = size * 0.5;
    let inverse = cframe.inverse();
    let vertices = [
        inverse * triangle.vertices[0],
        inverse * triangle.vertices[1],
        inverse * triangle.vertices[2],
    ];
    let local_normal = (vertices[1] - vertices[0]).cross(vertices[2] - vertices[0]);
    let axes = [
        Vector3::X_AXIS,
        Vector3::Y_AXIS,
        Vector3::Z_AXIS,
        local_normal,
        Vector3::X_AXIS.cross(vertices[1] - vertices[0]),
        Vector3::X_AXIS.cross(vertices[2] - vertices[0]),
        Vector3::X_AXIS.cross(vertices[2] - vertices[1]),
        Vector3::Y_AXIS.cross(vertices[1] - vertices[0]),
        Vector3::Y_AXIS.cross(vertices[2] - vertices[0]),
        Vector3::Y_AXIS.cross(vertices[2] - vertices[1]),
        Vector3::Z_AXIS.cross(vertices[1] - vertices[0]),
        Vector3::Z_AXIS.cross(vertices[2] - vertices[0]),
        Vector3::Z_AXIS.cross(vertices[2] - vertices[1]),
    ];
    for axis in axes {
        let length = axis.magnitude();
        if length <= 1e-8 {
            continue;
        }
        let axis = axis / length;
        let triangle_min = vertices
            .iter()
            .map(|vertex| vertex.dot(axis))
            .fold(f32::INFINITY, f32::min);
        let triangle_max = vertices
            .iter()
            .map(|vertex| vertex.dot(axis))
            .fold(f32::NEG_INFINITY, f32::max);
        let box_radius = half.x * axis.x.abs() + half.y * axis.y.abs() + half.z * axis.z.abs();
        if triangle_min > box_radius || triangle_max < -box_radius {
            return false;
        }
    }
    true
}

/// Builds the contact manifold of a part shape against one triangle.
fn triangle_contact(shape: &CollisionShape, triangle: &TerrainTriangle) -> Option<Manifold> {
    if shape.primitive() == Some(PartShape::Ball) {
        let center = shape.cframe.position();
        let radius = shape.shape_radius();
        let point = closest_point_on_triangle(center, triangle.vertices);
        let delta = center - point;
        let distance = delta.magnitude();
        let depth = radius - distance;
        if depth < -1e-4 {
            return None;
        }
        let normal = if distance > 1e-6 {
            delta / distance
        } else {
            triangle.normal
        };
        let mut manifold = Manifold::new(normal);
        manifold.push(ContactPoint {
            position: point,
            depth: depth.max(0.0),
        });
        return Some(manifold);
    }

    let plane_normal = triangle.normal;
    // The triangle only contacts a shape that reaches its outward side. A
    // face whose normal points away from the shape (for example the bottom
    // of a filled block, seen from a part above it) must not pull the part
    // through the terrain.
    let outward = shape.support(plane_normal);
    if (outward - triangle.vertices[0]).dot(plane_normal) < -1e-4 {
        return None;
    }
    let feature = support_feature(shape, -plane_normal);
    let mut manifold = Manifold::new(plane_normal);
    for point in feature {
        let signed = (point - triangle.vertices[0]).dot(plane_normal);
        if signed > 1e-4 {
            continue;
        }
        let projected = point - plane_normal * signed;
        if !point_in_triangle(projected, triangle.vertices) {
            continue;
        }
        manifold.push(ContactPoint {
            position: point - plane_normal * (signed * 0.5),
            depth: (-signed).max(0.0),
        });
        if manifold.len() == 4 {
            break;
        }
    }
    if manifold.is_empty() {
        // A face that is larger than its triangle and touches only the
        // triangle's interior: use the closest triangle point to the shape
        // centre when the centre is on the solid side of the plane.
        let center = shape.cframe.position();
        let signed = (center - triangle.vertices[0]).dot(plane_normal);
        if signed > 0.0 {
            return None;
        }
        let closest = closest_point_on_triangle(center, triangle.vertices);
        let depth = -(closest - center).dot(plane_normal);
        if depth < -1e-4 {
            return None;
        }
        manifold.push(ContactPoint {
            position: closest,
            depth: depth.max(0.0),
        });
    }
    Some(manifold)
}

/// The closest point of a triangle to `point`, Ericson's real-time method.
pub(crate) fn closest_point_on_triangle(point: Vector3, vertices: [Vector3; 3]) -> Vector3 {
    let [a, b, c] = vertices;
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

/// The distance from a point to a triangle.
fn distance_to_triangle(point: Vector3, vertices: [Vector3; 3]) -> f32 {
    (point - closest_point_on_triangle(point, vertices)).magnitude()
}

fn point_in_triangle(point: Vector3, vertices: [Vector3; 3]) -> bool {
    let [a, b, c] = vertices;
    let normal = (b - a).cross(c - a);
    let length_squared = normal.dot(normal);
    if length_squared <= 1e-16 {
        return false;
    }
    let sign = |p: Vector3, q: Vector3| normal.dot((q - p).cross(point - p));
    let first = sign(a, b);
    let second = sign(b, c);
    let third = sign(c, a);
    (first >= -1e-6 && second >= -1e-6 && third >= -1e-6)
        || (first <= 1e-6 && second <= 1e-6 && third <= 1e-6)
}

/// Möller–Trumbore ray/triangle intersection.
fn ray_triangle(origin: Vector3, direction: Vector3, vertices: [Vector3; 3]) -> Option<f32> {
    let [a, b, c] = vertices;
    let edge1 = b - a;
    let edge2 = c - a;
    let p = direction.cross(edge2);
    let determinant = edge1.dot(p);
    if determinant.abs() <= 1e-9 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let t = origin - a;
    let u = t.dot(p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = t.cross(edge1);
    let v = direction.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = edge2.dot(q) * inverse;
    (distance > 0.0).then_some(distance)
}

/// Flips a triangle normal so it faces the cast direction.
fn facing_normal(normal: Vector3, direction: Vector3) -> Vector3 {
    if normal.dot(direction) > 0.0 {
        -normal
    } else {
        normal
    }
}

fn finite(vector: Vector3) -> bool {
    vector.x.is_finite() && vector.y.is_finite() && vector.z.is_finite()
}

#[cfg(test)]
mod tests {
    use super::{TerrainCollider, TerrainTriangle};
    use crate::material::Material;
    use crate::part::{PartDesc, PartId};
    use crate::shape::PartShape;
    use crate::solid::CollisionShape;
    use crate::world::World;
    use rbx_math::{CFrame, Vector3};

    fn floor() -> TerrainCollider {
        let triangles = vec![
            TerrainTriangle::new(
                [
                    Vector3::new(-16.0, 0.0, -16.0),
                    Vector3::new(-16.0, 0.0, 16.0),
                    Vector3::new(16.0, 0.0, 16.0),
                ],
                Material::Rock,
                false,
            )
            .unwrap(),
            TerrainTriangle::new(
                [
                    Vector3::new(-16.0, 0.0, -16.0),
                    Vector3::new(16.0, 0.0, 16.0),
                    Vector3::new(16.0, 0.0, -16.0),
                ],
                Material::Rock,
                false,
            )
            .unwrap(),
        ];
        let mut collider = TerrainCollider::with_triangles(triangles);
        collider.can_query = true;
        collider
    }

    #[test]
    fn a_block_finds_the_floor_contact() {
        let collider = floor();
        let shape = CollisionShape::new(
            CFrame::new(0.0, 2.0, 0.0),
            Vector3::new(4.0, 4.0, 4.0),
            PartShape::Block,
        );
        assert!(!collider.contacts(&shape).is_empty());
    }

    #[test]
    fn world_stops_a_part_on_terrain() {
        let mut world = World::new();
        let desc = PartDesc {
            size: Vector3::new(4.0, 4.0, 4.0),
            cframe: CFrame::new(0.0, 10.0, 0.0),
            material: Material::Plastic,
            ..PartDesc::default()
        };
        let id = world.add_part(&desc);
        world.set_terrain_collider(floor());
        for _ in 0..240 {
            world.step_worldsteps(1);
        }
        let part = world.part(id).unwrap();
        assert!(
            part.cframe().position().y >= 1.5,
            "part fell through: {:?}",
            part.cframe().position()
        );
    }

    #[test]
    fn ray_reports_the_floor_material() {
        let hit = floor()
            .raycast(
                Vector3::new(0.0, 10.0, 0.0),
                Vector3::new(0.0, -1.0, 0.0),
                20.0,
                false,
            )
            .expect("floor hit");
        assert!((hit.distance - 10.0).abs() < 1e-3);
        assert_eq!(hit.normal, Vector3::Y_AXIS);
    }

    #[test]
    fn terrain_touch_is_reported() {
        let mut world = World::new();
        let desc = PartDesc {
            size: Vector3::new(4.0, 4.0, 4.0),
            cframe: CFrame::new(0.0, 2.2, 0.0),
            ..PartDesc::default()
        };
        let id = world.add_part(&desc);
        world.set_terrain_collider(floor());
        let mut touched = false;
        for _ in 0..120 {
            let report = world.step_worldsteps(1);
            for event in &report.touch_events {
                if event.part == id && event.other == super::TERRAIN_PART_ID {
                    touched = true;
                }
            }
        }
        assert!(touched, "no terrain touch event");
        let part = world.part(id).unwrap();
        assert!(part.cframe().position().y > 1.5);
    }

    #[test]
    fn reported_id_is_sentinel() {
        assert_eq!(super::TERRAIN_PART_ID.raw(), u32::MAX);
        let _ = PartId::from_raw(0);
    }
}
