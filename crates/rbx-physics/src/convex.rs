//! Convex support functions, the GJK separation distance and EPA penetration.
//!
//! Every primitive shape and convex hull is convex, so a shape is fully
//! described for distance purposes by its support function: the point of the
//! solid that is farthest along a direction. The Gilbert–Johnson–Keerthi
//! algorithm below computes the distance between two such solids and the
//! supporting points that witness it; shape casts and exact-overlap queries
//! are built from it. When two convex solids intersect, the expansion
//! (EPA) half reports the least-penetration normal and depth used by contact
//! manifolds.

use rbx_math::Vector3;

use crate::hull::ConvexHull;

/// A convex solid that can answer support queries in world space.
pub(crate) trait Convex {
    /// The point of the solid farthest along `direction`.
    fn support(&self, direction: Vector3) -> Vector3;

    /// A representative interior point; used as the initial search
    /// direction.
    fn center(&self) -> Vector3;
}

/// The result of a separation query between two convex solids.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Separation {
    /// The distance between the solids; `0` when they intersect or touch.
    pub distance: f32,
    /// The unit direction from the second solid toward the first, or the
    /// last search direction when the distance is zero.
    pub normal: Vector3,
}

/// A support vertex of the Minkowski difference, with both witnesses.
#[derive(Debug, Clone, Copy)]
struct Vertex {
    difference: Vector3,
    first: Vector3,
    second: Vector3,
}

const MAX_ITERATIONS: usize = 64;
const DUPLICATE_TOLERANCE: f32 = 1e-7;
const CONTACT_TOLERANCE: f32 = 1e-7;

/// The closest point of the convex hull of at most four Minkowski vertices.
#[derive(Debug, Clone, Copy)]
struct HullClosest {
    distance: f32,
    inside: bool,
    point_first: Vector3,
    point_second: Vector3,
    /// Vertices of the supporting feature.
    vertices: [Vertex; 4],
    count: usize,
}

impl HullClosest {
    fn closest_direction(self) -> Vector3 {
        let closest = self.point_first - self.point_second;
        let length = closest.magnitude();
        if length > 1e-9 {
            closest / length
        } else {
            Vector3::X_AXIS
        }
    }
}

/// Computes the distance between two convex solids.
pub(crate) fn separation(first: &dyn Convex, second: &dyn Convex) -> Separation {
    let mut direction = first.center() - second.center();
    if direction.magnitude() <= 1e-6 {
        direction = Vector3::X_AXIS;
    }
    let mut direction = direction.unit();
    let mut points = [Vertex {
        difference: Vector3::ZERO,
        first: Vector3::ZERO,
        second: Vector3::ZERO,
    }; 4];
    let mut count = 0;
    let mut previous_distance_squared = f64::INFINITY;
    let mut result = Separation {
        distance: f32::INFINITY,
        normal: direction,
    };
    for _ in 0..MAX_ITERATIONS {
        let vertex = support_vertex(first, second, direction);
        if points[..count].iter().any(|existing| {
            (existing.difference - vertex.difference).magnitude()
                <= DUPLICATE_TOLERANCE * (1.0 + vertex.difference.magnitude())
        }) {
            break;
        }
        if count >= 4 {
            break;
        }
        points[count] = vertex;
        count += 1;
        let hull = closest_hull(&points[..count]);
        if hull.inside || hull.distance <= CONTACT_TOLERANCE {
            return Separation {
                distance: 0.0,
                normal: direction,
            };
        }
        let distance_squared = f64::from(hull.distance) * f64::from(hull.distance);
        let improved = distance_squared < previous_distance_squared * (1.0 - 1e-9) - 1e-18;
        if !improved {
            break;
        }
        previous_distance_squared = distance_squared;
        direction = -hull.closest_direction();
        result = Separation {
            distance: hull.distance,
            normal: -direction,
        };
        let mut reduced = 0;
        for vertex in &hull.vertices[..hull.count] {
            points[reduced] = *vertex;
            reduced += 1;
        }
        count = reduced;
    }
    if result.distance.is_infinite() {
        let hull = closest_hull(&points[..count.max(1)]);
        return Separation {
            distance: hull.distance,
            normal: hull.closest_direction(),
        };
    }
    result
}

/// The penetration normal and depth of two intersecting convex solids.
///
/// The returned normal separates `first` from `second`: translating `first`
/// along it by the depth resolves the overlap. `None` is returned when the
/// solids are separated or when the intersection is too shallow for a
/// well-defined simplex; callers then use their separating-axis path.
///
/// This is the expansion (EPA) half of the GJK/EPA pair: GJK finds a
/// tetrahedron of the Minkowski difference that contains the origin, and EPA
/// expands it towards the nearest face.
pub(crate) fn penetration(first: &dyn Convex, second: &dyn Convex) -> Option<(Vector3, f32)> {
    if let Some(simplex) = intersection_simplex(first, second)
        && let Some(result) = expand_penetration(first, second, simplex)
    {
        return Some(result);
    }
    seed_penetration(first, second)
}

/// Seeds EPA from the convex hull of supports sampled in 26 directions.
///
/// GJK can terminate on a degenerate simplex for exact support ties (a box
/// corner chosen for a zero direction component, for example). The sampled
/// hull supplies a non-degenerate polytope around the origin whenever the
/// solids overlap deeply enough to matter, and `None` when the origin is not
/// inside it; the caller then uses the separating axes.
fn seed_penetration(first: &dyn Convex, second: &dyn Convex) -> Option<(Vector3, f32)> {
    let mut directions = Vec::with_capacity(26);
    for x in -1_i32..=1 {
        for y in -1_i32..=1 {
            for z in -1_i32..=1 {
                if x == 0 && y == 0 && z == 0 {
                    continue;
                }
                directions.push(Vector3::new(x as f32, y as f32, z as f32).unit());
            }
        }
    }
    let samples: Vec<Vertex> = directions
        .iter()
        .map(|direction| support_vertex(first, second, *direction))
        .collect();
    let positions: Vec<Vector3> = samples.iter().map(|vertex| vertex.difference).collect();
    let hull = ConvexHull::new(&positions)?;
    if !hull.contains_point_strict(Vector3::ZERO) {
        return None;
    }
    let mut vertices = Vec::with_capacity(hull.vertices().len());
    for position in hull.vertices() {
        let sample = samples.iter().find(|sample| {
            (sample.difference - *position).magnitude() <= 1e-6 * (1.0 + position.magnitude())
        })?;
        vertices.push(*sample);
    }
    let faces: Vec<EpaFace> = hull
        .faces()
        .iter()
        .map(|face| EpaFace {
            vertices: [
                face.vertices[0] as usize,
                face.vertices[1] as usize,
                face.vertices[2] as usize,
            ],
            normal: face.normal,
            offset: face.offset,
        })
        .collect();
    if faces.is_empty() {
        return None;
    }
    expand(first, second, vertices, faces)
}

/// A GJK tetrahedron of Minkowski difference vertices that contains the
/// origin.
fn intersection_simplex(first: &dyn Convex, second: &dyn Convex) -> Option<[Vertex; 4]> {
    let mut direction = first.center() - second.center();
    if direction.magnitude() <= 1e-6 {
        direction = Vector3::X_AXIS;
    }
    let mut direction = direction.unit();
    let mut points = [Vertex {
        difference: Vector3::ZERO,
        first: Vector3::ZERO,
        second: Vector3::ZERO,
    }; 4];
    let mut count = 0;
    for _ in 0..MAX_ITERATIONS {
        let vertex = support_vertex(first, second, direction);
        if vertex.difference.dot(direction) < 0.0 {
            return None;
        }
        if points[..count].iter().any(|existing| {
            (existing.difference - vertex.difference).magnitude()
                <= DUPLICATE_TOLERANCE * (1.0 + vertex.difference.magnitude())
        }) {
            return None;
        }
        if count >= 4 {
            return None;
        }
        points[count] = vertex;
        count += 1;
        let hull = closest_hull(&points[..count]);
        // f32 support points cannot resolve the origin exactly. A tetrahedron
        // whose closest point to the origin is within a small fraction of the
        // point scale is treated as containing it, and EPA refines from there.
        let scale = points[..count]
            .iter()
            .map(|vertex| vertex.difference.magnitude())
            .fold(1.0_f32, f32::max);
        if hull.inside
            || (hull.count == 4 && hull.distance <= 1e-4 * scale)
            || (count == 4 && tetra_contains_origin(&points))
        {
            if hull.count == 4 || count == 4 {
                return Some(points);
            }
            return None;
        }
        let mut reduced = 0;
        for vertex in &hull.vertices[..hull.count] {
            points[reduced] = *vertex;
            reduced += 1;
        }
        count = reduced;
        if count == 0 {
            return None;
        }
        direction = -hull.closest_direction();
    }
    None
}

/// Whether the origin is inside or on the boundary of a tetrahedron.
fn tetra_contains_origin(points: &[Vertex]) -> bool {
    least_norm_weights(points, &[0, 1, 2, 3]).is_some()
}

/// One face of the expanding polytope.
#[derive(Debug, Clone, Copy)]
struct EpaFace {
    vertices: [usize; 3],
    normal: Vector3,
    offset: f32,
}

/// Expands the GJK tetrahedron towards the nearest face of the difference.
fn expand_penetration(
    first: &dyn Convex,
    second: &dyn Convex,
    initial: [Vertex; 4],
) -> Option<(Vector3, f32)> {
    let vertices = initial.to_vec();
    let mut faces: Vec<EpaFace> = Vec::with_capacity(16);
    for triangle in [[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]] {
        if let Some(face) = epa_face(&vertices, triangle) {
            faces.push(face);
        }
    }
    if faces.len() < 4 {
        return None;
    }
    expand(first, second, vertices, faces)
}

/// Expands an origin-containing polytope towards the nearest Minkowski face.
fn expand(
    first: &dyn Convex,
    second: &dyn Convex,
    mut vertices: Vec<Vertex>,
    mut faces: Vec<EpaFace>,
) -> Option<(Vector3, f32)> {
    for _ in 0..64 {
        let (best, best_offset) = faces.iter().fold(None, |best, face| match best {
            Some((best, offset)) if offset <= face.offset => Some((best, offset)),
            _ => Some((face, face.offset)),
        })?;
        let best = *best;
        let support = support_vertex(first, second, best.normal);
        let distance = support.difference.dot(best.normal);
        if distance - best_offset <= 1e-6 * (1.0 + best_offset) {
            return Some((-best.normal, best_offset.max(0.0)));
        }
        let mut visible = vec![false; faces.len()];
        let mut any_visible = false;
        for (slot, face) in faces.iter().enumerate() {
            if face.normal.dot(support.difference) - face.offset > 1e-6 {
                visible[slot] = true;
                any_visible = true;
            }
        }
        if !any_visible {
            return Some((-best.normal, best_offset.max(0.0)));
        }
        let mut visible_edges: Vec<(usize, usize)> = Vec::new();
        for (slot, face) in faces.iter().enumerate() {
            if !visible[slot] {
                continue;
            }
            let [a, b, c] = face.vertices;
            visible_edges.extend([(a, b), (b, c), (c, a)]);
        }
        let mut horizon: Vec<(usize, usize)> = Vec::new();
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
        let index = vertices.len();
        vertices.push(support);
        for (start, end) in horizon {
            if let Some(face) = epa_face(&vertices, [start, end, index]) {
                faces.push(face);
            }
        }
        if faces.is_empty() {
            return None;
        }
        if faces.len() > 512 {
            return Some((-best.normal, best_offset.max(0.0)));
        }
    }
    None
}

/// Builds an outward face of the expanding polytope around the origin.
fn epa_face(vertices: &[Vertex], [a, b, c]: [usize; 3]) -> Option<EpaFace> {
    let first = vertices[a].difference;
    let second = vertices[b].difference;
    let third = vertices[c].difference;
    let mut normal = (second - first).cross(third - first);
    let length = normal.magnitude();
    if !(length.is_finite() && length > 1e-12) {
        return None;
    }
    normal = normal / length;
    let mut offset = normal.dot(first);
    let (b, c) = if offset < 0.0 {
        normal = -normal;
        offset = -offset;
        (c, b)
    } else {
        (b, c)
    };
    Some(EpaFace {
        vertices: [a, b, c],
        normal,
        offset,
    })
}

fn support_vertex(first: &dyn Convex, second: &dyn Convex, direction: Vector3) -> Vertex {
    let a = first.support(direction);
    let b = second.support(-direction);
    Vertex {
        difference: a - b,
        first: a,
        second: b,
    }
}

/// The closest point to the origin of the convex hull of `points`.
fn closest_hull(points: &[Vertex]) -> HullClosest {
    let count = points.len().min(4);
    let mut best = HullClosest {
        distance: f32::INFINITY,
        inside: false,
        point_first: Vector3::ZERO,
        point_second: Vector3::ZERO,
        vertices: [Vertex {
            difference: Vector3::ZERO,
            first: Vector3::ZERO,
            second: Vector3::ZERO,
        }; 4],
        count: 0,
    };
    let mut best_distance_squared = f64::INFINITY;
    for mask in 1u32..(1u32 << count) {
        let mut indices = [0usize; 4];
        let mut index_count = 0;
        for index in 0..count {
            if mask & (1 << index) != 0 {
                indices[index_count] = index;
                index_count += 1;
            }
        }
        let Some(weights) = least_norm_weights(points, &indices[..index_count]) else {
            continue;
        };
        let mut closest = [0.0_f64; 3];
        for (slot, index) in indices[..index_count].iter().enumerate() {
            let vertex = points[*index].difference;
            closest[0] += weights[slot] * f64::from(vertex.x);
            closest[1] += weights[slot] * f64::from(vertex.y);
            closest[2] += weights[slot] * f64::from(vertex.z);
        }
        let distance_squared =
            closest[0] * closest[0] + closest[1] * closest[1] + closest[2] * closest[2];
        if distance_squared <= CONTACT_TOLERANCE as f64 * CONTACT_TOLERANCE as f64 {
            return hull_from(points, &indices[..index_count], &weights, true);
        }
        if distance_squared < best_distance_squared {
            best_distance_squared = distance_squared;
            best = hull_from(points, &indices[..index_count], &weights, false);
        }
    }
    best
}

fn hull_from(points: &[Vertex], indices: &[usize], weights: &[f64], inside: bool) -> HullClosest {
    let mut first = [0.0_f64; 3];
    let mut second = [0.0_f64; 3];
    let mut vertices = [points[indices[0]]; 4];
    for (slot, index) in indices.iter().enumerate() {
        let vertex = points[*index];
        vertices[slot] = vertex;
        first[0] += weights[slot] * f64::from(vertex.first.x);
        first[1] += weights[slot] * f64::from(vertex.first.y);
        first[2] += weights[slot] * f64::from(vertex.first.z);
        second[0] += weights[slot] * f64::from(vertex.second.x);
        second[1] += weights[slot] * f64::from(vertex.second.y);
        second[2] += weights[slot] * f64::from(vertex.second.z);
    }
    let point_first = Vector3::new(first[0] as f32, first[1] as f32, first[2] as f32);
    let point_second = Vector3::new(second[0] as f32, second[1] as f32, second[2] as f32);
    let distance = (point_first - point_second).magnitude();
    HullClosest {
        distance,
        inside,
        point_first,
        point_second,
        vertices,
        count: indices.len(),
    }
}

/// Barycentric weights of the least-norm point of the affine hull of the
/// selected points.
fn least_norm_weights(points: &[Vertex], indices: &[usize]) -> Option<[f64; 4]> {
    let count = indices.len();
    if count == 1 {
        return Some([1.0, 0.0, 0.0, 0.0]);
    }
    let size = count + 1;
    let mut matrix = [[0.0_f64; 5]; 5];
    let mut rhs = [0.0_f64; 5];
    for row in 0..count {
        for column in 0..count {
            let first = points[indices[row]].difference;
            let second = points[indices[column]].difference;
            matrix[row][column] = f64::from(first.dot(second));
        }
        matrix[row][count] = 1.0;
        matrix[count][row] = 1.0;
    }
    rhs[count] = 1.0;
    let solution = solve_linear(matrix, rhs, size)?;
    let mut weights = [0.0_f64; 4];
    for (slot, value) in solution.iter().take(count).enumerate() {
        if *value < -1e-9 {
            return None;
        }
        weights[slot] = value.max(0.0);
    }
    let sum: f64 = weights.iter().take(count).sum();
    if sum <= 0.0 {
        return None;
    }
    for weight in weights.iter_mut().take(count) {
        *weight /= sum;
    }
    Some(weights)
}

/// Solves a small dense linear system with partial pivoting.
fn solve_linear(mut matrix: [[f64; 5]; 5], mut rhs: [f64; 5], size: usize) -> Option<[f64; 5]> {
    let mut scale = 1.0_f64;
    for row in matrix.iter().take(size) {
        for value in row.iter().take(size) {
            scale = scale.max(value.abs());
        }
    }
    let threshold = 1e-14 * scale;
    for column in 0..size {
        let mut pivot = column;
        for row in column + 1..size {
            if matrix[row][column].abs() > matrix[pivot][column].abs() {
                pivot = row;
            }
        }
        if matrix[pivot][column].abs() <= threshold {
            return None;
        }
        if pivot != column {
            matrix.swap(pivot, column);
            rhs.swap(pivot, column);
        }
        let divisor = matrix[column][column];
        for row in column + 1..size {
            let factor = matrix[row][column] / divisor;
            if factor == 0.0 {
                continue;
            }
            for entry in column..size {
                matrix[row][entry] -= factor * matrix[column][entry];
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    let mut solution = [0.0_f64; 5];
    for row in (0..size).rev() {
        let mut value = rhs[row];
        for column in row + 1..size {
            value -= matrix[row][column] * solution[column];
        }
        let divisor = matrix[row][row];
        if divisor == 0.0 {
            return None;
        }
        solution[row] = value / divisor;
    }
    Some(solution)
}

#[cfg(test)]
mod tests {
    use super::{Convex, separation};
    use rbx_math::Vector3;

    struct Sphere {
        center: Vector3,
        radius: f32,
    }

    impl Convex for Sphere {
        fn support(&self, direction: Vector3) -> Vector3 {
            self.center + direction.unit() * self.radius
        }

        fn center(&self) -> Vector3 {
            self.center
        }
    }

    struct Box {
        center: Vector3,
        half: Vector3,
    }

    impl Convex for Box {
        fn support(&self, direction: Vector3) -> Vector3 {
            self.center
                + Vector3::new(
                    direction.x.signum() * self.half.x,
                    direction.y.signum() * self.half.y,
                    direction.z.signum() * self.half.z,
                )
        }

        fn center(&self) -> Vector3 {
            self.center
        }
    }

    #[test]
    fn spheres_separate() {
        let a = Sphere {
            center: Vector3::new(0.0, 10.0, 0.0),
            radius: 1.0,
        };
        let b = Sphere {
            center: Vector3::ZERO,
            radius: 2.0,
        };
        let result = separation(&a, &b);
        assert!((result.distance - 7.0).abs() <= 1e-4, "{}", result.distance);
        assert!(result.normal.dot(Vector3::Y_AXIS) > 0.99);
    }

    #[test]
    fn spheres_touch_and_overlap() {
        let a = Sphere {
            center: Vector3::new(0.0, 3.0, 0.0),
            radius: 1.0,
        };
        let b = Sphere {
            center: Vector3::ZERO,
            radius: 2.0,
        };
        assert!(separation(&a, &b).distance <= 1e-4);
        let overlapping = Sphere {
            center: Vector3::new(0.0, 2.0, 0.0),
            radius: 1.0,
        };
        assert_eq!(separation(&overlapping, &b).distance, 0.0);
    }

    #[test]
    fn boxes_separate_on_every_axis() {
        let a = Box {
            center: Vector3::new(0.5, 10.0, -0.25),
            half: Vector3::new(2.0, 1.0, 1.0),
        };
        let b = Box {
            center: Vector3::ZERO,
            half: Vector3::new(10.0, 0.5, 10.0),
        };
        // The boxes' footprints overlap, so the 8.5-stud vertical gap is the
        // separation.
        let result = separation(&a, &b);
        assert!((result.distance - 8.5).abs() <= 1e-3, "{}", result.distance);
        assert!(
            result.normal.dot(Vector3::Y_AXIS) > 0.99,
            "{:?}",
            result.normal
        );

        let side = Box {
            center: Vector3::new(5.0, 0.0, 0.0),
            half: Vector3::ONE,
        };
        let side_width = Box {
            center: Vector3::ZERO,
            half: Vector3::new(2.0, 1.0, 1.0),
        };
        let result = separation(&side, &side_width);
        assert!((result.distance - 2.0).abs() <= 1e-3, "{}", result.distance);
    }

    #[test]
    fn boxes_that_intersect_have_zero_distance() {
        let a = Box {
            center: Vector3::new(1.0, 0.0, 0.0),
            half: Vector3::ONE,
        };
        let b = Box {
            center: Vector3::ZERO,
            half: Vector3::new(2.0, 2.0, 2.0),
        };
        assert_eq!(separation(&a, &b).distance, 0.0);
    }

    #[test]
    fn penetration_of_overlapping_boxes_is_the_shortest_push() {
        let a = Box {
            center: Vector3::new(0.0, 0.9, 0.0),
            half: Vector3::new(2.0, 1.0, 2.0),
        };
        let b = Box {
            center: Vector3::new(0.0, -0.5, 0.0),
            half: Vector3::new(5.0, 0.5, 5.0),
        };
        let (normal, depth) = super::penetration(&a, &b).expect("the boxes overlap");
        assert!(depth > 0.0);
        assert!((depth - 0.1).abs() <= 1e-3, "depth {depth}");
        assert!(normal.dot(Vector3::Y_AXIS) > 0.99, "normal {normal:?}");
    }

    #[test]
    fn separated_boxes_have_no_penetration() {
        let a = Box {
            center: Vector3::new(0.0, 10.0, 0.0),
            half: Vector3::ONE,
        };
        let b = Box {
            center: Vector3::ZERO,
            half: Vector3::new(2.0, 2.0, 2.0),
        };
        assert!(super::penetration(&a, &b).is_none());
    }
}
