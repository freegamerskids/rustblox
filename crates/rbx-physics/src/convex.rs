//! Convex support functions and the GJK separation distance.
//!
//! Every primitive shape is convex, so a shape is fully described for
//! distance purposes by its support function: the point of the solid that is
//! farthest along a direction. The Gilbert–Johnson–Keerthi algorithm below
//! computes the distance between two such solids, and the supporting points
//! that witness it. Shape casts and exact-overlap queries are built from it.

use rbx_math::Vector3;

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
}
