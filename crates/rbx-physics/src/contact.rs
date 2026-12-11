//! Contact-manifold generation for every primitive shape pair.
//!
//! The solver needs more than a distance: it needs a contact normal, a
//! penetration depth and one to four contact points for a stable resting
//! contact. This module builds those from the exact support functions of
//! [`CollisionShape`]:
//!
//! - two balls (and a ball against a capsule) use the analytic sphere result;
//! - a ball against any other solid uses the solid's closest surface point and
//!   outward normal;
//! - a penetrating pair that includes a convex hull uses GJK to find an
//!   intersection simplex and EPA for the least-penetration direction, so the
//!   normal comes from the exact hull geometry;
//! - every other pair uses the separating-axis test over the face normals and
//!   edge directions of each solid. A cylinder or capsule contributes radial
//!   sample directions that are refined by a local search, because its curved
//!   side has no finite face set. The axis with the largest projection gap is
//!   the contact normal (it is the least-penetration direction among the
//!   candidates).
//!
//! Contact points come from the support feature of the shape on the contact
//! side. A point is kept when it lies on or behind the reference's facing
//! plane and inside that plane's lateral extent, which clips face contacts to
//! the overlap region and produces the four-point manifold of a box resting on
//! a box. Curved shapes contribute one or two feature points, which is enough
//! for their contact.

use rbx_math::Vector3;

use crate::convex::penetration;
use crate::shape::PartShape;
use crate::solid::{CollisionShape, Solid};

/// The contact tolerance of section 3.7.1, in studs.
pub const CONTACT_TOLERANCE: f32 = 1e-4;

/// The maximum number of contact points in a manifold.
pub const MAX_CONTACT_POINTS: usize = 4;

/// One contact point with its penetration depth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactPoint {
    /// World position of the contact, midway between the two surfaces.
    pub position: Vector3,
    /// Penetration depth in studs; zero for a touching pair.
    pub depth: f32,
}

/// A contact manifold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Manifold {
    /// Unit direction that separates the first shape from the second.
    pub normal: Vector3,
    points: [ContactPoint; MAX_CONTACT_POINTS],
    count: usize,
}

impl Manifold {
    pub(crate) fn new(normal: Vector3) -> Self {
        Self {
            normal,
            points: [ContactPoint {
                position: Vector3::ZERO,
                depth: 0.0,
            }; MAX_CONTACT_POINTS],
            count: 0,
        }
    }

    pub(crate) fn push(&mut self, point: ContactPoint) {
        if self.count < MAX_CONTACT_POINTS {
            self.points[self.count] = point;
            self.count += 1;
        }
    }

    /// The contact points.
    pub fn points(&self) -> &[ContactPoint] {
        &self.points[..self.count]
    }

    /// The number of contact points.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether the manifold has no points.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The deepest penetration in the manifold, in studs.
    pub fn max_depth(&self) -> f32 {
        self.points[..self.count]
            .iter()
            .map(|point| point.depth)
            .fold(0.0, f32::max)
    }
}

/// Builds the contact manifold of two shapes, or `None` when they are farther
/// apart than `tolerance`.
///
/// The normal separates `first` from `second`: moving `first` along it and
/// `second` against it resolves the contact.
pub fn manifold(
    first: &CollisionShape,
    second: &CollisionShape,
    tolerance: f32,
) -> Option<Manifold> {
    if !first.is_compound() && !second.is_compound() {
        return convex_manifold(first, second, tolerance);
    }
    let first_pieces = first.convex_pieces();
    let second_pieces = second.convex_pieces();
    let mut chosen: Option<Manifold> = None;
    for first_piece in &first_pieces {
        for second_piece in &second_pieces {
            let bounds = first_piece
                .world_aabb()
                .expanded(tolerance + CONTACT_TOLERANCE);
            if !bounds.intersects(second_piece.world_aabb()) {
                continue;
            }
            if let Some(candidate) = convex_manifold(first_piece, second_piece, tolerance) {
                choose_manifold(&mut chosen, candidate);
            }
        }
    }
    chosen
}

/// Keeps the deepest piece manifold and merges same-normal contact points.
fn choose_manifold(chosen: &mut Option<Manifold>, candidate: Manifold) {
    match chosen {
        None => *chosen = Some(candidate),
        Some(current) => {
            if candidate.max_depth() > current.max_depth() + 1e-5 {
                *current = candidate;
            } else if candidate.normal.dot(current.normal) > 0.9987 {
                for point in candidate.points() {
                    current.push(*point);
                }
            }
        }
    }
}

/// The contact manifold of two convex solids.
fn convex_manifold(
    first: &CollisionShape,
    second: &CollisionShape,
    tolerance: f32,
) -> Option<Manifold> {
    if first.primitive() == Some(PartShape::Ball) {
        return ball_manifold(first, second, true);
    }
    if second.primitive() == Some(PartShape::Ball) {
        return ball_manifold(second, first, false);
    }
    // A hull pair gets its penetrating normal from GJK/EPA. A separated or
    // shallow pair has no well-defined polytope and falls through to the
    // separating axes below.
    let has_hull =
        matches!(&first.solid, Solid::Hull(_)) || matches!(&second.solid, Solid::Hull(_));
    if has_hull
        && let Some((normal, depth)) = penetration(first, second)
        && depth > 1e-6
    {
        let mut points = Manifold::new(normal);
        let feature_first = support_feature(first, -normal);
        collect_facing_points(&mut points, &feature_first, second, normal);
        if points.is_empty() {
            let feature_second = support_feature(second, normal);
            collect_facing_points(&mut points, &feature_second, first, -normal);
        }
        if points.is_empty() {
            let witness_first = first.support(-normal);
            let witness_second = second.support(normal);
            points.push(ContactPoint {
                position: (witness_first + witness_second) * 0.5,
                depth,
            });
        }
        return Some(points);
    }
    let axis = best_axis(first, second)?;
    if axis.gap > tolerance {
        return None;
    }
    let normal = axis.normal;
    let mut points = Manifold::new(normal);
    let feature_first = support_feature(first, -normal);
    collect_points(&mut points, &feature_first, second, normal);
    if points.is_empty() {
        let feature_second = support_feature(second, normal);
        collect_points(&mut points, &feature_second, first, normal);
    }
    if points.is_empty() {
        let witness_first = first.support(-normal);
        let witness_second = second.support(normal);
        let depth = ((witness_second - witness_first).dot(normal)).max(0.0);
        points.push(ContactPoint {
            position: (witness_first + witness_second) * 0.5,
            depth,
        });
    }
    Some(points)
}

/// One evaluated separating axis.
#[derive(Debug, Clone, Copy)]
struct Axis {
    gap: f32,
    normal: Vector3,
    /// Penetration depth when the axis overlaps; always non-negative.
    #[allow(dead_code)]
    depth: f32,
}

/// Evaluates the projection gap along a unit direction.
fn evaluate_axis(first: &CollisionShape, second: &CollisionShape, direction: Vector3) -> Axis {
    let min_first = first.support(-direction).dot(direction);
    let max_first = first.support(direction).dot(direction);
    let min_second = second.support(-direction).dot(direction);
    let max_second = second.support(direction).dot(direction);
    let gap_positive = min_first - max_second;
    let gap_negative = min_second - max_first;
    if gap_positive >= gap_negative {
        Axis {
            gap: gap_positive,
            normal: direction,
            depth: (max_second - min_first).max(0.0),
        }
    } else {
        Axis {
            gap: gap_negative,
            normal: -direction,
            depth: (max_first - min_second).max(0.0),
        }
    }
}

/// The best separating axis among the face, edge and curved candidates.
fn best_axis(first: &CollisionShape, second: &CollisionShape) -> Option<Axis> {
    let mut best: Option<Axis> = None;
    let mut consider = |direction: Vector3| {
        if direction.magnitude() <= 1e-6 {
            return;
        }
        let axis = evaluate_axis(first, second, direction.unit());
        if best.is_none_or(|best| axis.gap > best.gap) {
            best = Some(axis);
        }
    };

    let first_face_normals = world_directions(first, local_face_normals(first));
    let second_face_normals = world_directions(second, local_face_normals(second));
    let first_edges = world_directions(first, local_edge_directions(first));
    let second_edges = world_directions(second, local_edge_directions(second));
    for direction in &first_face_normals {
        consider(*direction);
    }
    for direction in &second_face_normals {
        consider(*direction);
    }
    for first_edge in &first_edges {
        for second_edge in &second_edges {
            let cross = first_edge.cross(*second_edge);
            if cross.magnitude() > 1e-4 {
                consider(cross.unit());
            }
        }
    }
    for edge in &first_edges {
        consider(*edge);
    }
    for edge in &second_edges {
        consider(*edge);
    }

    // Sample the radial directions of curved sides and refine the best angle.
    for shape in [first, second] {
        if !is_curved_side(shape) {
            continue;
        }
        let axis = shape.cframe.right_vector();
        let (tangent, bitangent) = perpendicular_basis(axis);
        let samples = 16;
        let mut best_angle = 0.0;
        let mut best_gap = f32::NEG_INFINITY;
        for index in 0..samples {
            let angle = std::f32::consts::TAU * index as f32 / samples as f32;
            let direction = tangent * angle.cos() + bitangent * angle.sin();
            let gap = evaluate_axis(first, second, direction).gap;
            if gap > best_gap {
                best_gap = gap;
                best_angle = angle;
            }
        }
        let step = std::f32::consts::TAU / samples as f32;
        let refined = refine_angle(
            first,
            second,
            tangent,
            bitangent,
            best_angle - step,
            best_angle + step,
        );
        for angle in [best_angle, refined] {
            let direction = tangent * angle.cos() + bitangent * angle.sin();
            let axis = evaluate_axis(first, second, direction);
            if best.is_none_or(|best| axis.gap > best.gap) {
                best = Some(axis);
            }
        }
    }
    best
}

fn refine_angle(
    first: &CollisionShape,
    second: &CollisionShape,
    tangent: Vector3,
    bitangent: Vector3,
    mut low: f32,
    mut high: f32,
) -> f32 {
    for _ in 0..24 {
        let third = (high - low) / 3.0;
        let left = low + third;
        let right = high - third;
        let left_gap =
            evaluate_axis(first, second, tangent * left.cos() + bitangent * left.sin()).gap;
        let right_gap = evaluate_axis(
            first,
            second,
            tangent * right.cos() + bitangent * right.sin(),
        )
        .gap;
        if left_gap < right_gap {
            low = left;
        } else {
            high = right;
        }
    }
    (low + high) * 0.5
}

fn is_curved_side(shape: &CollisionShape) -> bool {
    matches!(
        shape.primitive(),
        Some(PartShape::Cylinder | PartShape::Capsule)
    )
}

fn perpendicular_basis(axis: Vector3) -> (Vector3, Vector3) {
    let reference = if axis.y.abs() < 0.9 {
        Vector3::Y_AXIS
    } else {
        Vector3::X_AXIS
    };
    let tangent = axis.cross(reference).unit();
    let bitangent = axis.cross(tangent).unit();
    (tangent, bitangent)
}

fn world_directions(shape: &CollisionShape, local: Vec<Vector3>) -> Vec<Vector3> {
    local
        .into_iter()
        .map(|direction| shape.cframe.vector_to_world_space(direction))
        .filter(|direction| direction.magnitude() > 1e-6)
        .map(Vector3::unit)
        .collect()
}

/// The analytic ball contact.
///
/// `ball` is a [`PartShape::Ball`] and `other` is any solid. When `ball_is_first`
/// is true the returned normal separates the ball from `other`; otherwise it
/// separates `other` from the ball.
fn ball_manifold(
    ball: &CollisionShape,
    other: &CollisionShape,
    ball_is_first: bool,
) -> Option<Manifold> {
    let radius = ball.shape_radius();
    let center = ball.cframe.position();
    let (normal_for_ball, depth, point_on_other) = if other.primitive() == Some(PartShape::Ball) {
        let other_center = other.cframe.position();
        let delta = center - other_center;
        let distance = delta.magnitude();
        let normal = if distance > 1e-6 {
            delta / distance
        } else {
            Vector3::X_AXIS
        };
        let depth = radius + other.shape_radius() - distance;
        (normal, depth, other_center + normal * other.shape_radius())
    } else if other.primitive() == Some(PartShape::Capsule) {
        let (start, end) = other.capsule_segment();
        let closest = closest_point_on_segment(center, start, end);
        let radius_other = other.capsule_radius();
        let delta = center - closest;
        let distance = delta.magnitude();
        let normal = if distance > 1e-6 {
            delta / distance
        } else {
            Vector3::X_AXIS
        };
        let depth = radius + radius_other - distance;
        (normal, depth, closest + normal * radius_other)
    } else {
        let surface = other.closest_surface_point(center);
        let outward = other.surface_normal(surface);
        let delta = center - surface;
        let distance = delta.magnitude();
        let outside = delta.dot(outward) >= 0.0;
        let normal = if outside && distance > 1e-6 {
            delta / distance
        } else {
            outward
        };
        let depth = if outside {
            radius - distance
        } else {
            radius + distance
        };
        (normal, depth, surface)
    };
    if depth < -CONTACT_TOLERANCE {
        return None;
    }
    let point_on_ball = center - normal_for_ball * radius;
    let position = (point_on_ball + point_on_other) * 0.5;
    let normal = if ball_is_first {
        normal_for_ball
    } else {
        -normal_for_ball
    };
    let mut manifold = Manifold::new(normal);
    manifold.push(ContactPoint {
        position,
        depth: depth.max(0.0),
    });
    Some(manifold)
}

impl CollisionShape {
    pub(crate) fn shape_radius(&self) -> f32 {
        self.size.x.min(self.size.y).min(self.size.z) * 0.5
    }

    fn capsule_radius(&self) -> f32 {
        self.size.y.min(self.size.z) * 0.5
    }

    fn capsule_segment(&self) -> (Vector3, Vector3) {
        let radius = self.capsule_radius();
        let effective = radius.min(self.size.x * 0.5);
        let half = self.size.x * 0.5 - effective;
        (
            self.cframe * Vector3::new(-half, 0.0, 0.0),
            self.cframe * Vector3::new(half, 0.0, 0.0),
        )
    }
}

fn closest_point_on_segment(point: Vector3, start: Vector3, end: Vector3) -> Vector3 {
    let direction = end - start;
    let length_squared = direction.dot(direction);
    if length_squared <= 1e-12 {
        return start;
    }
    let t = ((point - start).dot(direction) / length_squared).clamp(0.0, 1.0);
    start + direction * t
}

/// Adds every feature point that lies on or behind `reference`'s nearest
/// surface, as the primitive contact path has always done.
fn collect_points(
    manifold: &mut Manifold,
    feature: &[Vector3],
    reference: &CollisionShape,
    normal: Vector3,
) {
    for point in feature {
        let surface = reference.closest_surface_point(*point);
        let delta = *point - surface;
        let along = delta.dot(normal);
        if along > CONTACT_TOLERANCE {
            continue;
        }
        let lateral = delta - normal * along;
        if lateral.magnitude() > 1e-3 {
            continue;
        }
        manifold.push(ContactPoint {
            position: (*point + surface) * 0.5,
            depth: (-along).max(0.0),
        });
        if manifold.len() == MAX_CONTACT_POINTS {
            break;
        }
    }
}

/// Adds every feature point that lies behind the reference's facing plane.
///
/// Hull contacts use the plane instead of the nearest surface: a deeply
/// penetrating hull vertex can be nearest to the opposite face of a large
/// reference box.
fn collect_facing_points(
    manifold: &mut Manifold,
    feature: &[Vector3],
    reference: &CollisionShape,
    plane_normal: Vector3,
) {
    let plane_point = reference.support(plane_normal);
    for point in feature {
        let along = (*point - plane_point).dot(plane_normal);
        if along > CONTACT_TOLERANCE {
            continue;
        }
        let projection = *point - plane_normal * along;
        let surface = reference.closest_surface_point(projection);
        if (surface - projection).magnitude() > 1e-3 {
            continue;
        }
        manifold.push(ContactPoint {
            position: (*point + projection) * 0.5,
            depth: (-along).max(0.0),
        });
        if manifold.len() == MAX_CONTACT_POINTS {
            break;
        }
    }
}

/// The world points of the support feature of `shape` along `direction`.
pub(crate) fn support_feature(shape: &CollisionShape, direction: Vector3) -> Vec<Vector3> {
    let local = shape.cframe.vector_to_object_space(direction);
    let points = match &shape.solid {
        Solid::Primitive(kind) => match kind {
            PartShape::Ball => vec![kind.support(shape.size, local)],
            PartShape::Block | PartShape::Wedge | PartShape::CornerWedge => {
                let vertices = local_vertices(*kind, shape.size);
                let mut best = f32::NEG_INFINITY;
                for vertex in &vertices {
                    best = best.max(vertex.dot(local));
                }
                let tolerance = 1e-4 * (best.abs() + 1.0);
                vertices
                    .into_iter()
                    .filter(|vertex| vertex.dot(local) >= best - tolerance)
                    .collect()
            }
            PartShape::Cylinder => cylinder_feature(shape.size, local),
            PartShape::Capsule => capsule_feature(shape.size, local),
        },
        Solid::Hull(hull) => hull.support_feature(local),
        Solid::Compound(collision) => {
            let mut best = Vec::new();
            let mut best_projection = f32::NEG_INFINITY;
            for hull in collision.hulls() {
                let feature = hull.support_feature(local);
                let projection = feature
                    .first()
                    .map_or(f32::NEG_INFINITY, |point| point.dot(local));
                if projection > best_projection {
                    best_projection = projection;
                    best = feature;
                }
            }
            best
        }
    };
    points
        .into_iter()
        .map(|point| shape.cframe * point)
        .collect()
}

fn cylinder_feature(size: Vector3, direction: Vector3) -> Vec<Vector3> {
    let radius = size.y.min(size.z) * 0.5;
    let half = size.x * 0.5;
    let radial_length = (direction.y * direction.y + direction.z * direction.z).sqrt();
    let radial = if radial_length > 1e-6 {
        Vector3::new(
            0.0,
            direction.y / radial_length * radius,
            direction.z / radial_length * radius,
        )
    } else {
        Vector3::ZERO
    };
    if direction.x.abs() > 1e-6 {
        vec![Vector3::new(
            direction.x.signum() * half,
            radial.y,
            radial.z,
        )]
    } else if radial_length > 1e-6 {
        vec![
            Vector3::new(-half, radial.y, radial.z),
            Vector3::new(half, radial.y, radial.z),
        ]
    } else {
        let mut points = Vec::with_capacity(4);
        for index in 0..4 {
            let angle = std::f32::consts::FRAC_PI_2 * index as f32;
            points.push(Vector3::new(
                half,
                radius * angle.cos(),
                radius * angle.sin(),
            ));
        }
        points
    }
}

fn capsule_feature(size: Vector3, direction: Vector3) -> Vec<Vector3> {
    let radius = size.y.min(size.z) * 0.5;
    let effective = radius.min(size.x * 0.5);
    let half = size.x * 0.5 - effective;
    let radial_length = (direction.y * direction.y + direction.z * direction.z).sqrt();
    let radial = if radial_length > 1e-6 {
        Vector3::new(
            0.0,
            direction.y / radial_length * effective,
            direction.z / radial_length * effective,
        )
    } else {
        Vector3::ZERO
    };
    if direction.x.abs() > 1e-6 {
        vec![Vector3::new(
            direction.x.signum() * half + direction.x * effective,
            radial.y,
            radial.z,
        )]
    } else {
        vec![
            Vector3::new(-half, radial.y, radial.z),
            Vector3::new(half, radial.y, radial.z),
        ]
    }
}

/// The local vertices of a polyhedral shape.
fn local_vertices(shape: PartShape, size: Vector3) -> Vec<Vector3> {
    let (x, y, z) = (size.x * 0.5, size.y * 0.5, size.z * 0.5);
    match shape {
        PartShape::Block => vec![
            Vector3::new(-x, -y, -z),
            Vector3::new(x, -y, -z),
            Vector3::new(x, -y, z),
            Vector3::new(-x, -y, z),
            Vector3::new(-x, y, -z),
            Vector3::new(x, y, -z),
            Vector3::new(x, y, z),
            Vector3::new(-x, y, z),
        ],
        PartShape::Wedge => vec![
            Vector3::new(-x, -y, -z),
            Vector3::new(x, -y, -z),
            Vector3::new(-x, -y, z),
            Vector3::new(x, -y, z),
            Vector3::new(-x, y, z),
            Vector3::new(x, y, z),
        ],
        PartShape::CornerWedge => vec![
            Vector3::new(-x, -y, -z),
            Vector3::new(x, -y, -z),
            Vector3::new(-x, -y, z),
            Vector3::new(x, -y, z),
            Vector3::new(x, y, z),
        ],
        PartShape::Ball | PartShape::Cylinder | PartShape::Capsule => Vec::new(),
    }
}

fn local_face_normals(shape: &CollisionShape) -> Vec<Vector3> {
    let (x, y, z) = (shape.size.x * 0.5, shape.size.y * 0.5, shape.size.z * 0.5);
    match &shape.solid {
        Solid::Hull(hull) => {
            let mut normals = Vec::with_capacity(hull.faces().len());
            for face in hull.faces() {
                if !normals
                    .iter()
                    .any(|existing: &Vector3| (existing.dot(face.normal) - 1.0).abs() <= 1e-5)
                {
                    normals.push(face.normal);
                }
            }
            return normals;
        }
        Solid::Compound(collision) => {
            let mut normals = Vec::new();
            for hull in collision.hulls() {
                for face in hull.faces() {
                    if !normals
                        .iter()
                        .any(|existing: &Vector3| (existing.dot(face.normal) - 1.0).abs() <= 1e-5)
                    {
                        normals.push(face.normal);
                    }
                }
            }
            return normals;
        }
        Solid::Primitive(_) => {}
    }
    let primitive = shape.primitive().unwrap_or(PartShape::Block);
    match primitive {
        PartShape::Block => vec![
            Vector3::X_AXIS,
            -Vector3::X_AXIS,
            Vector3::Y_AXIS,
            -Vector3::Y_AXIS,
            Vector3::Z_AXIS,
            -Vector3::Z_AXIS,
        ],
        PartShape::Wedge => vec![
            Vector3::X_AXIS,
            -Vector3::X_AXIS,
            -Vector3::Y_AXIS,
            Vector3::Z_AXIS,
            Vector3::new(0.0, 1.0, -y / z).unit(),
        ],
        PartShape::CornerWedge => vec![
            Vector3::X_AXIS,
            Vector3::Z_AXIS,
            -Vector3::Y_AXIS,
            Vector3::new(0.0, 1.0, -y / z).unit(),
            Vector3::new(-y / x, 1.0, 0.0).unit(),
        ],
        PartShape::Ball | PartShape::Cylinder | PartShape::Capsule => Vec::new(),
    }
}

fn local_edge_directions(shape: &CollisionShape) -> Vec<Vector3> {
    let (x, y, z) = (shape.size.x * 0.5, shape.size.y * 0.5, shape.size.z * 0.5);
    if let Solid::Hull(hull) = &shape.solid {
        let mut directions: Vec<Vector3> = Vec::new();
        for face in hull.faces() {
            let [a, b, c] = face.vertices;
            for (start, end) in [(a, b), (b, c), (c, a)] {
                let direction =
                    (hull.vertices()[end as usize] - hull.vertices()[start as usize]).unit();
                let canonical = canonical_direction(direction);
                if !directions
                    .iter()
                    .any(|existing| (existing.dot(canonical) - 1.0).abs() <= 1e-4)
                {
                    directions.push(canonical);
                }
            }
        }
        return directions;
    }
    if let Solid::Compound(collision) = &shape.solid {
        let mut directions: Vec<Vector3> = Vec::new();
        for hull in collision.hulls() {
            for face in hull.faces() {
                let [a, b, c] = face.vertices;
                for (start, end) in [(a, b), (b, c), (c, a)] {
                    let direction =
                        (hull.vertices()[end as usize] - hull.vertices()[start as usize]).unit();
                    let canonical = canonical_direction(direction);
                    if !directions
                        .iter()
                        .any(|existing| (existing.dot(canonical) - 1.0).abs() <= 1e-4)
                    {
                        directions.push(canonical);
                    }
                }
            }
        }
        return directions;
    }
    let primitive = shape.primitive().unwrap_or(PartShape::Ball);
    let raw: Vec<Vector3> = match primitive {
        PartShape::Block => vec![Vector3::X_AXIS, Vector3::Y_AXIS, Vector3::Z_AXIS],
        PartShape::Wedge => vec![
            Vector3::X_AXIS,
            Vector3::Y_AXIS,
            Vector3::Z_AXIS,
            Vector3::new(0.0, y, z),
        ],
        PartShape::CornerWedge => vec![
            Vector3::X_AXIS,
            Vector3::Y_AXIS,
            Vector3::Z_AXIS,
            Vector3::new(0.0, y, z),
            Vector3::new(x, y, 0.0),
            Vector3::new(x, y, z),
        ],
        PartShape::Cylinder | PartShape::Capsule => vec![Vector3::X_AXIS],
        PartShape::Ball => Vec::new(),
    };
    let mut directions: Vec<Vector3> = Vec::new();
    for direction in raw {
        let unit = direction.unit();
        let canonical = canonical_direction(unit);
        if !directions
            .iter()
            .any(|existing| (existing.dot(canonical) - 1.0).abs() <= 1e-4)
        {
            directions.push(canonical);
        }
    }
    directions
}

fn canonical_direction(direction: Vector3) -> Vector3 {
    let first = if direction.x.abs() > 1e-6 {
        direction.x
    } else if direction.y.abs() > 1e-6 {
        direction.y
    } else {
        direction.z
    };
    if first < 0.0 { -direction } else { direction }
}
