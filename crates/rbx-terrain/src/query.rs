//! Raycasts, shape casts and overlap tests against the terrain meshes.

use rbx_math::{CFrame, Region3, Vector3};

use crate::material::Material;
use crate::mesh::{Mesh, MeshTriangle};
use crate::terrain::Terrain;

/// Which field a hit belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    /// The solid occupancy surface.
    Solid,
    /// The liquid occupancy surface.
    Water,
}

/// Instance-level query filters.
///
/// The dom owner computes these booleans from `Terrain.CanQuery`,
/// `Terrain.CanCollide`, `RaycastParams.RespectCanCollide`,
/// `BruteForceAllSlow`, the collision-group matrix and include/exclude filter
/// lists, then passes the value to [`Terrain::raycast_with_options`] or one
/// of its shape-cast siblings. Terrain itself does not own instance state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryOptions {
    /// Skip every water triangle.
    pub ignore_water: bool,
    /// The terrain instance's `CanQuery`.
    pub can_query: bool,
    /// The terrain instance's `CanCollide`.
    pub can_collide: bool,
    /// Whether the caller set `RespectCanCollide`.
    pub respect_can_collide: bool,
    /// Whether the caller set `BruteForceAllSlow`.
    pub brute_force_all_slow: bool,
    /// Whether the collision groups are collidable.
    pub collision_group_collides: bool,
    /// Whether the include/exclude filters leave terrain in the candidate set.
    pub included: bool,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            ignore_water: false,
            can_query: true,
            can_collide: true,
            respect_can_collide: false,
            brute_force_all_slow: false,
            collision_group_collides: true,
            included: true,
        }
    }
}

impl QueryOptions {
    /// Whether terrain is considered at all under these options.
    pub const fn permits_terrain(&self) -> bool {
        if !self.included || !self.collision_group_collides {
            return false;
        }
        if self.brute_force_all_slow {
            return true;
        }
        if self.respect_can_collide {
            self.can_collide
        } else {
            self.can_query
        }
    }
}

/// A ray or shape cast hit against terrain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainHit {
    /// World-space contact point on the terrain surface.
    pub position: Vector3,
    /// Unit geometric normal, flipped so it faces the cast.
    pub normal: Vector3,
    /// Travel distance of the ray origin or cast shape.
    pub distance: f32,
    /// The hit triangle's dominant solid material, or `Water`.
    pub material: Material,
    /// Whether the hit is on the solid or water surface.
    pub surface: SurfaceKind,
}

impl Terrain {
    /// Casts a ray against the solid mesh and, unless `ignore_water` is set,
    /// the water mesh.
    ///
    /// The direction's length is the maximum travel distance. Triangles whose
    /// outward normal faces away from the direction are skipped, so a ray
    /// that starts inside a solid never reports that solid's exit face.
    pub fn raycast(
        &self,
        origin: Vector3,
        direction: Vector3,
        ignore_water: bool,
    ) -> Option<TerrainHit> {
        if !finite(origin) || !finite(direction) {
            return None;
        }
        let maximum = direction.magnitude();
        if maximum <= 0.0 {
            return None;
        }
        let unit = direction / maximum;
        let solid = self.solid_mesh();
        let mut best = raycast_mesh(&solid, origin, unit, maximum, SurfaceKind::Solid);
        if !ignore_water {
            let water = self.water_mesh();
            if let Some(hit) = raycast_mesh(&water, origin, unit, maximum, SurfaceKind::Water)
                && best.is_none_or(|current| hit.distance < current.distance - 1.0e-6)
            {
                best = Some(hit);
            }
        }
        best
    }

    /// Sweeps an oriented box along `direction`.
    ///
    /// Returns the first contact of the box with the solid mesh, or with the
    /// water mesh when `ignore_water` is false. `distance` is the travel of
    /// the box centre.
    pub fn blockcast(
        &self,
        cframe: CFrame,
        size: Vector3,
        direction: Vector3,
        ignore_water: bool,
    ) -> Option<TerrainHit> {
        if !finite(cframe.position())
            || !finite(size)
            || !finite(direction)
            || size.x <= 0.0
            || size.y <= 0.0
            || size.z <= 0.0
        {
            return None;
        }
        let maximum = direction.magnitude();
        if maximum <= 0.0 {
            return None;
        }
        let unit = direction / maximum;
        let solid = self.solid_mesh();
        let mut best = boxcast_mesh(&solid, cframe, size, unit, maximum, SurfaceKind::Solid);
        if !ignore_water {
            let water = self.water_mesh();
            if let Some(hit) = boxcast_mesh(&water, cframe, size, unit, maximum, SurfaceKind::Water)
                && best.is_none_or(|current| hit.distance < current.distance - 1.0e-6)
            {
                best = Some(hit);
            }
        }
        best
    }

    /// Sweeps a sphere along `direction`.
    ///
    /// `distance` is the travel of the sphere centre.
    pub fn spherecast(
        &self,
        center: Vector3,
        radius: f32,
        direction: Vector3,
        ignore_water: bool,
    ) -> Option<TerrainHit> {
        if !finite(center) || !finite(direction) || !radius.is_finite() || radius <= 0.0 {
            return None;
        }
        let maximum = direction.magnitude();
        if maximum <= 0.0 {
            return None;
        }
        let unit = direction / maximum;
        let solid = self.solid_mesh();
        let mut best = spherecast_mesh(&solid, center, radius, unit, maximum, SurfaceKind::Solid);
        if !ignore_water {
            let water = self.water_mesh();
            if let Some(hit) =
                spherecast_mesh(&water, center, radius, unit, maximum, SurfaceKind::Water)
                && best.is_none_or(|current| hit.distance < current.distance - 1.0e-6)
            {
                best = Some(hit);
            }
        }
        best
    }

    /// Casts a ray with instance-level query filters applied.
    pub fn raycast_with_options(
        &self,
        origin: Vector3,
        direction: Vector3,
        options: &QueryOptions,
    ) -> Option<TerrainHit> {
        if !options.permits_terrain() {
            return None;
        }
        self.raycast(origin, direction, options.ignore_water)
    }

    /// Sweeps a box with instance-level query filters applied.
    pub fn blockcast_with_options(
        &self,
        cframe: CFrame,
        size: Vector3,
        direction: Vector3,
        options: &QueryOptions,
    ) -> Option<TerrainHit> {
        if !options.permits_terrain() {
            return None;
        }
        self.blockcast(cframe, size, direction, options.ignore_water)
    }

    /// Sweeps a sphere with instance-level query filters applied.
    pub fn spherecast_with_options(
        &self,
        center: Vector3,
        radius: f32,
        direction: Vector3,
        options: &QueryOptions,
    ) -> Option<TerrainHit> {
        if !options.permits_terrain() {
            return None;
        }
        self.spherecast(center, radius, direction, options.ignore_water)
    }

    /// Whether any terrain triangle overlaps the axis-aligned region.
    ///
    /// `include_water` adds the water mesh to the candidate triangles.
    ///
    /// A region wholly inside the solid or water body counts as overlapping
    /// even though it touches no surface triangle.
    pub fn overlaps(&self, region: Region3, include_water: bool) -> bool {
        if !region_ordered(region) {
            return false;
        }
        let center = (region.min + region.max) * 0.5;
        self.solid_at(center)
            || (include_water && self.water_at(center))
            || self.overlaps_solid(region)
            || (include_water && self.overlaps_water(region))
    }

    /// Whether the trilinear solid field at `point` is at least `0.5`.
    pub fn solid_at(&self, point: Vector3) -> bool {
        point.x.is_finite()
            && point.y.is_finite()
            && point.z.is_finite()
            && self.trilinear_solid(point) >= 0.5
    }

    /// The trilinear solid field at a world point.
    pub fn solid_field_at(&self, point: Vector3) -> f32 {
        self.trilinear_solid(point)
    }

    /// Whether the solid body overlaps the axis-aligned region.
    ///
    /// The region is inclusive of its minimum and maximum corners. A region
    /// wholly inside the solid counts as overlapping even when it touches no
    /// surface triangle. An improperly ordered region returns `false`.
    pub fn overlaps_solid(&self, region: Region3) -> bool {
        if !region_ordered(region) {
            return false;
        }
        let center = (region.min + region.max) * 0.5;
        self.solid_at(center) || overlaps_mesh(&self.solid_mesh(), region)
    }

    /// Whether the water body overlaps the axis-aligned region.
    pub fn overlaps_water(&self, region: Region3) -> bool {
        if !region_ordered(region) {
            return false;
        }
        let center = (region.min + region.max) * 0.5;
        self.water_at(center) || overlaps_mesh(&self.water_mesh(), region)
    }
}

fn finite(vector: Vector3) -> bool {
    vector.x.is_finite() && vector.y.is_finite() && vector.z.is_finite()
}

fn region_ordered(region: Region3) -> bool {
    finite(region.min)
        && finite(region.max)
        && region.min.x <= region.max.x
        && region.min.y <= region.max.y
        && region.min.z <= region.max.z
}

fn triangle_positions(mesh: &Mesh, triangle: &MeshTriangle) -> [Vector3; 3] {
    triangle
        .indices
        .map(|index| mesh.vertices[index as usize].position)
}

fn raycast_mesh(
    mesh: &Mesh,
    origin: Vector3,
    direction: Vector3,
    maximum: f32,
    surface: SurfaceKind,
) -> Option<TerrainHit> {
    let mut best: Option<TerrainHit> = None;
    for triangle in &mesh.triangles {
        if triangle.normal.dot(direction) >= -1.0e-9 {
            continue;
        }
        let [a, b, c] = triangle_positions(mesh, triangle);
        let Some(distance) = ray_triangle(origin, direction, a, b, c) else {
            continue;
        };
        if distance <= 0.0 || distance > maximum {
            continue;
        }
        if best.is_none_or(|current| distance < current.distance - 1.0e-7) {
            best = Some(TerrainHit {
                position: origin + direction * distance,
                normal: triangle.normal,
                distance,
                material: triangle.material,
                surface,
            });
        }
    }
    best
}

fn ray_triangle(
    origin: Vector3,
    direction: Vector3,
    a: Vector3,
    b: Vector3,
    c: Vector3,
) -> Option<f32> {
    let edge1 = b - a;
    let edge2 = c - a;
    let p = direction.cross(edge2);
    let determinant = edge1.dot(p);
    if determinant.abs() < 1.0e-9 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let tvec = origin - a;
    let u = tvec.dot(p) * inverse;
    if !(-1.0e-6..=1.0 + 1.0e-6).contains(&u) {
        return None;
    }
    let q = tvec.cross(edge1);
    let v = direction.dot(q) * inverse;
    if v < -1.0e-6 || u + v > 1.0 + 1.0e-6 {
        return None;
    }
    Some(edge2.dot(q) * inverse)
}

fn spherecast_mesh(
    mesh: &Mesh,
    center: Vector3,
    radius: f32,
    direction: Vector3,
    maximum: f32,
    surface: SurfaceKind,
) -> Option<TerrainHit> {
    let radius_squared = radius * radius;
    let mut best: Option<(f32, TerrainHit)> = None;
    for triangle in &mesh.triangles {
        if triangle.normal.dot(direction) >= -1.0e-9 {
            continue;
        }
        let [a, b, c] = triangle_positions(mesh, triangle);
        let initial = closest_point_on_triangle(center, a, b, c);
        if (initial - center).dot(initial - center) <= radius_squared {
            continue;
        }
        let distance_at = |t: f32| {
            let origin = center + direction * t;
            let closest = closest_point_on_triangle(origin, a, b, c);
            (closest - origin).dot(closest - origin) - radius_squared
        };
        // The squared distance from a linearly moving point to a convex set
        // is convex, so a ternary search locates its minimum on the segment.
        let mut low = 0.0_f32;
        let mut high = maximum;
        for _ in 0..100 {
            let first = low + (high - low) / 3.0;
            let second = high - (high - low) / 3.0;
            if distance_at(first) <= distance_at(second) {
                high = second;
            } else {
                low = first;
            }
        }
        let closest_approach = (low + high) * 0.5;
        if distance_at(closest_approach) > 0.0 {
            continue;
        }
        let mut low = 0.0_f32;
        let mut high = closest_approach;
        for _ in 0..100 {
            let middle = (low + high) * 0.5;
            if distance_at(middle) <= 0.0 {
                high = middle;
            } else {
                low = middle;
            }
        }
        if best
            .as_ref()
            .is_some_and(|(distance, _)| high >= *distance - 1.0e-6)
        {
            continue;
        }
        let origin = center + direction * high;
        let contact = closest_point_on_triangle(origin, a, b, c);
        best = Some((
            high,
            TerrainHit {
                position: contact,
                normal: triangle.normal,
                distance: high,
                material: triangle.material,
                surface,
            },
        ));
    }
    best.map(|(_, hit)| hit)
}

fn boxcast_mesh(
    mesh: &Mesh,
    cframe: CFrame,
    size: Vector3,
    direction: Vector3,
    maximum: f32,
    surface: SurfaceKind,
) -> Option<TerrainHit> {
    let mut best: Option<(f32, TerrainHit)> = None;
    for triangle in &mesh.triangles {
        if triangle.normal.dot(direction) >= -1.0e-9 {
            continue;
        }
        let [a, b, c] = triangle_positions(mesh, triangle);
        let Some(distance) = sweep_box_triangle(cframe, size, direction, maximum, a, b, c) else {
            continue;
        };
        if best
            .as_ref()
            .is_some_and(|(current, _)| distance >= *current - 1.0e-6)
        {
            continue;
        }
        let origin = cframe.position() + direction * distance;
        let contact = closest_point_on_triangle(origin, a, b, c);
        best = Some((
            distance,
            TerrainHit {
                position: contact,
                normal: triangle.normal,
                distance,
                material: triangle.material,
                surface,
            },
        ));
    }
    best.map(|(_, hit)| hit)
}

fn sweep_box_triangle(
    cframe: CFrame,
    size: Vector3,
    direction: Vector3,
    maximum: f32,
    a: Vector3,
    b: Vector3,
    c: Vector3,
) -> Option<f32> {
    let axes = [
        cframe.right_vector(),
        cframe.up_vector(),
        -cframe.look_vector(),
    ];
    let half = [size.x * 0.5, size.y * 0.5, size.z * 0.5];
    let normal = (b - a).cross(c - a).unit();
    if normal.dot(direction) >= -1.0e-9 {
        return None;
    }
    let edges = [b - a, c - b, a - c];
    let mut candidates = Vec::with_capacity(13);
    candidates.extend(axes);
    candidates.push(normal);
    for axis in axes {
        for edge in edges {
            candidates.push(axis.cross(edge));
        }
    }
    let mut enter = f64::NEG_INFINITY;
    let mut exit = f64::INFINITY;
    let origin = cframe.position();
    for candidate in candidates {
        if candidate.dot(candidate) < 1.0e-12 {
            continue;
        }
        let velocity = f64::from(candidate.dot(direction));
        let center_projection = f64::from(candidate.dot(origin));
        let radius = f64::from(
            candidate.dot(axes[0]).abs() * half[0]
                + candidate.dot(axes[1]).abs() * half[1]
                + candidate.dot(axes[2]).abs() * half[2],
        );
        let p0 = f64::from(candidate.dot(a));
        let p1 = f64::from(candidate.dot(b));
        let p2 = f64::from(candidate.dot(c));
        let minimum = p0.min(p1).min(p2);
        let maximum_projection = p0.max(p1).max(p2);
        let middle = (minimum + maximum_projection) * 0.5;
        let half_triangle = (maximum_projection - minimum) * 0.5;
        let reach = radius + half_triangle;
        if velocity.abs() < 1.0e-12 {
            if (center_projection - middle).abs() > reach {
                return None;
            }
            continue;
        }
        let first = (middle - reach - center_projection) / velocity;
        let second = (middle + reach - center_projection) / velocity;
        let (low, high) = if first <= second {
            (first, second)
        } else {
            (second, first)
        };
        enter = enter.max(low);
        exit = exit.min(high);
        if enter > exit {
            return None;
        }
    }
    if exit < 0.0 || enter <= 0.0 {
        return None;
    }
    if enter > f64::from(maximum) {
        return None;
    }
    Some(enter as f32)
}

fn overlaps_mesh(mesh: &Mesh, region: Region3) -> bool {
    if region.min.x > region.max.x
        || region.min.y > region.max.y
        || region.min.z > region.max.z
        || !finite(region.min)
        || !finite(region.max)
    {
        return false;
    }
    let center = (region.min + region.max) * 0.5;
    let half = (region.max - region.min) * 0.5;
    let axes = [Vector3::X_AXIS, Vector3::Y_AXIS, Vector3::Z_AXIS];
    for triangle in &mesh.triangles {
        let [a, b, c] = triangle_positions(mesh, triangle);
        let normal = (b - a).cross(c - a);
        if normal.dot(normal) < 1.0e-18 {
            continue;
        }
        let edges = [b - a, c - b, a - c];
        let mut overlapping = true;
        let mut candidates = vec![normal];
        candidates.extend(axes);
        for axis in axes {
            for edge in edges {
                candidates.push(axis.cross(edge));
            }
        }
        for candidate in candidates {
            if candidate.dot(candidate) < 1.0e-12 {
                continue;
            }
            let box_center = candidate.dot(center);
            let box_radius = candidate.dot(axes[0]).abs() * half.x
                + candidate.dot(axes[1]).abs() * half.y
                + candidate.dot(axes[2]).abs() * half.z;
            let p0 = candidate.dot(a);
            let p1 = candidate.dot(b);
            let p2 = candidate.dot(c);
            let triangle_min = p0.min(p1).min(p2);
            let triangle_max = p0.max(p1).max(p2);
            if box_center + box_radius < triangle_min || box_center - box_radius > triangle_max {
                overlapping = false;
                break;
            }
        }
        if overlapping {
            return true;
        }
    }
    false
}

/// The point on triangle `(a, b, c)` closest to `point`.
fn closest_point_on_triangle(point: Vector3, a: Vector3, b: Vector3, c: Vector3) -> Vector3 {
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
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return b + (c - b) * w;
    }
    let denominator = 1.0 / (va + vb + vc);
    let v = vb * denominator;
    let w = vc * denominator;
    a + ab * v + ac * w
}
