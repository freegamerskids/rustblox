//! Spatial queries: raycasts, shape casts and overlap tests.
//!
//! The pipeline and semantics are those of section 3.11 of
//! `docs/spec/physics.md`. Queries read the applied part state without
//! waking assemblies or generating contacts.
//!
//! Filter roots are resolved to [`PartId`]s by the caller. The instance-tree
//! layer unions `IncludeInstances`/`ExcludeInstances` with the legacy
//! descendant list and resolves each instance to the parts under it; this
//! module applies the resulting id sets, treating a part as a descendant-or-
//! self root.

use std::error::Error;
use std::fmt;

use rbx_math::{CFrame, Vector3};

use crate::aabb::Aabb;
use crate::cast::{CastShape, cast_against};
use crate::convex::{Convex, separation};
use crate::material::Material;
use crate::part::{Part, PartId};
use crate::shape::PartShape;
use crate::solid::{CollisionShape, Solid};
use crate::world::World;

/// The maximum length of a raycast, in studs.
pub const RAYCAST_MAX_DISTANCE: f32 = 15_000.0;
/// The maximum travel of a block, sphere or shape cast, in studs.
pub const SHAPE_CAST_MAX_DISTANCE: f32 = 1_024.0;
/// The maximum side of a block or shape cast after expansion.
pub const MAX_CAST_SIDE: f32 = 512.0;
/// The maximum radius of a sphere cast after expansion.
pub const MAX_CAST_RADIUS: f32 = 256.0;
/// The largest accepted overlap tolerance.
pub const MAX_OVERLAP_TOLERANCE: f32 = 0.05;
/// The tolerance within which a query treats two surfaces as touching.
const CONTACT_TOLERANCE: f32 = 1e-4;
/// The distance within which two cast hits count as tied.
const HIT_TIE_TOLERANCE: f32 = 1e-4;

/// Why a spatial query rejected its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryError {
    /// An origin, direction, frame, size, radius, margin, gradient or
    /// tolerance was NaN or infinite.
    NonFiniteArgument,
    /// A box or cast size had a negative component.
    NegativeSize,
    /// A sphere-cast radius was negative.
    NegativeRadius,
    /// A cast margin was negative.
    NegativeMargin,
    /// A size gradient was below `-1`.
    InvalidSizeGradient,
    /// A block or shape cast side exceeded [`MAX_CAST_SIDE`] after expansion.
    CastSizeTooLarge,
    /// A sphere-cast radius exceeded [`MAX_CAST_RADIUS`] after expansion.
    CastRadiusTooLarge,
    /// The part named by the query does not belong to the world.
    PartNotInWorld,
}

impl fmt::Display for QueryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            QueryError::NonFiniteArgument => "a query argument is not finite",
            QueryError::NegativeSize => "a box size component is negative",
            QueryError::NegativeRadius => "a sphere radius is negative",
            QueryError::NegativeMargin => "a cast margin is negative",
            QueryError::InvalidSizeGradient => "a size gradient is below -1",
            QueryError::CastSizeTooLarge => "a cast shape side exceeds 512 studs",
            QueryError::CastRadiusTooLarge => "a cast radius exceeds 256 studs",
            QueryError::PartNotInWorld => "the part is not in this world",
        };
        formatter.write_str(message)
    }
}

impl Error for QueryError {}

/// The filtering half of the query parameter objects.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryFilter {
    /// Descendant-or-self roots that must contain the candidate. `None`
    /// means no restriction; `Some(empty)` includes nothing.
    pub include: Option<Vec<PartId>>,
    /// Descendant-or-self roots to remove; exclusion wins over inclusion.
    pub exclude: Vec<PartId>,
    /// The query's collision group. Unregistered names filter nothing.
    pub collision_group: String,
    /// Use `CanCollide` instead of `CanQuery` as the query eligibility test.
    pub respect_can_collide: bool,
    /// Ignore both query properties and consider every part.
    pub brute_force_all_slow: bool,
}

impl Default for QueryFilter {
    fn default() -> Self {
        Self {
            include: None,
            exclude: Vec::new(),
            collision_group: crate::collision::DEFAULT_GROUP.to_string(),
            respect_can_collide: false,
            brute_force_all_slow: false,
        }
    }
}

impl QueryFilter {
    /// A filter with every field at its default.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends parts to the exclude list, skipping duplicates, matching
    /// `AddToFilter`.
    pub fn add_to_filter(&mut self, parts: impl IntoIterator<Item = PartId>) {
        for part in parts {
            if !self.exclude.contains(&part) {
                self.exclude.push(part);
            }
        }
    }
}

/// The terrain eligibility values a query carries.
///
/// The integration layer resolves them from `Terrain.CanQuery`,
/// `Terrain.CanCollide`, `Terrain.CollisionGroup` and the include/exclude
/// lists. Queries without a terrain collider ignore them.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainQueryParams {
    /// Whether the include/exclude lists leave terrain in the candidate set.
    pub included: bool,
    /// `Terrain.CanQuery`.
    pub can_query: bool,
    /// `Terrain.CanCollide`.
    pub can_collide: bool,
    /// `Terrain.CollisionGroup`.
    pub collision_group: String,
}

impl Default for TerrainQueryParams {
    fn default() -> Self {
        Self {
            included: true,
            can_query: true,
            can_collide: true,
            collision_group: crate::collision::DEFAULT_GROUP.to_string(),
        }
    }
}

/// Parameters for a raycast or shape cast.
#[derive(Debug, Clone, PartialEq)]
pub struct RaycastParams {
    /// Candidate filtering.
    pub filter: QueryFilter,
    /// Radius of the sphere used instead of a bare ray; `0` casts a ray.
    pub margin: f32,
    /// Linear growth of the cast shape over the cast; `-1` shrinks it away.
    pub size_gradient: f32,
    /// Whether terrain water is ignored.
    pub ignore_water: bool,
    /// Terrain eligibility.
    pub terrain: TerrainQueryParams,
}

impl Default for RaycastParams {
    fn default() -> Self {
        Self {
            filter: QueryFilter::default(),
            margin: 0.0,
            size_gradient: 0.0,
            ignore_water: false,
            terrain: TerrainQueryParams::default(),
        }
    }
}

impl RaycastParams {
    /// Parameters casting a bare ray.
    pub fn new() -> Self {
        Self::default()
    }
}

/// Parameters for an overlap query.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlapParams {
    /// Candidate filtering.
    pub filter: QueryFilter,
    /// Result cap; `0` returns every match.
    pub max_parts: usize,
    /// Expansion of the query volume, clamped to `[0, 0.05]`.
    pub tolerance: f32,
}

impl OverlapParams {
    /// Parameters with no tolerance and no result cap.
    pub fn new() -> Self {
        Self::default()
    }
}

/// A raycast or shape-cast hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RaycastResult {
    /// The hit part.
    pub instance: PartId,
    /// World-space contact point on the part's surface.
    pub position: Vector3,
    /// Outward unit normal of the part's surface at `position`.
    pub normal: Vector3,
    /// Distance the cast travelled before contact.
    pub distance: f32,
    /// The hit part's material.
    pub material: Material,
    /// Whether the hit is the static terrain collider rather than a part.
    /// When true, `instance` is [`crate::TERRAIN_PART_ID`].
    pub terrain: bool,
}

impl World {
    /// Casts a ray and returns the nearest eligible hit.
    ///
    /// The direction's length is the cast length, capped at
    /// [`RAYCAST_MAX_DISTANCE`]. A zero-length direction returns `Ok(None)`.
    /// A positive `margin` turns the query into a sphere cast of that radius,
    /// with `size_gradient` growing the radius over the cast.
    pub fn raycast(
        &self,
        origin: Vector3,
        direction: Vector3,
        params: &RaycastParams,
    ) -> Result<Option<RaycastResult>, QueryError> {
        validate_vector(origin)?;
        validate_vector(direction)?;
        validate_params(params)?;
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            return Ok(None);
        }
        let unit = direction / length;
        let travel = length.min(RAYCAST_MAX_DISTANCE);
        if params.margin > 0.0 {
            let largest_radius = params.margin * (1.0 + params.size_gradient.max(0.0));
            if largest_radius > MAX_CAST_RADIUS {
                return Err(QueryError::CastRadiusTooLarge);
            }
            let cast = CastShape {
                cframe: CFrame::from_position(origin),
                size: Vector3::ONE * (2.0 * params.margin),
                solid: Solid::Primitive(PartShape::Ball),
                margin: 0.0,
                gradient: params.size_gradient,
                travel,
                direction: unit,
            };
            let part = self.sweep(&cast, &params.filter, None);
            let terrain = self
                .terrain_collider_for(params)
                .and_then(|collider| {
                    collider.spherecast(origin, params.margin, unit, travel, params.ignore_water)
                })
                .map(terrain_raycast_result);
            return Ok(pick_nearest(part, terrain));
        }
        let mut hits: Vec<RayHit> = Vec::new();
        self.for_each_in_ray(origin, unit, travel, |id| {
            let Some(part) = self.part(id) else {
                return;
            };
            if !self.candidate_passes(part, &params.filter) {
                return;
            }
            let Some(hit) = part.collision_shape().ray_intersection(origin, unit) else {
                return;
            };
            if hit.distance > travel || hit.normal.dot(unit) >= 0.0 {
                return;
            }
            hits.push(RayHit {
                distance: hit.distance,
                instance: id,
                position: hit.point,
                normal: hit.normal,
                material: part.material(),
                terrain: false,
            });
        });
        if let Some(collider) = self.terrain_collider_for(params)
            && let Some(hit) = collider.raycast(origin, unit, travel, params.ignore_water)
        {
            hits.push(RayHit {
                distance: hit.distance,
                instance: crate::TERRAIN_PART_ID,
                position: hit.position,
                normal: hit.normal,
                material: hit.material,
                terrain: true,
            });
        }
        Ok(pick_hit(hits))
    }

    /// Sweeps an oriented box and returns the nearest eligible hit.
    ///
    /// A part that already intersects the box at the cast's start is ignored
    /// for the whole cast.
    pub fn blockcast(
        &self,
        cframe: CFrame,
        size: Vector3,
        direction: Vector3,
        params: &RaycastParams,
    ) -> Result<Option<RaycastResult>, QueryError> {
        validate_cframe(cframe)?;
        validate_vector(size)?;
        validate_vector(direction)?;
        validate_params(params)?;
        if size.x < 0.0 || size.y < 0.0 || size.z < 0.0 {
            return Err(QueryError::NegativeSize);
        }
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            return Ok(None);
        }
        let unit = direction / length;
        let travel = length.min(SHAPE_CAST_MAX_DISTANCE);
        let growth = 1.0 + params.size_gradient.max(0.0);
        let largest = size * growth + Vector3::ONE * (2.0 * params.margin);
        if largest.x > MAX_CAST_SIDE || largest.y > MAX_CAST_SIDE || largest.z > MAX_CAST_SIDE {
            return Err(QueryError::CastSizeTooLarge);
        }
        let cast = CastShape {
            cframe,
            size,
            solid: Solid::Primitive(PartShape::Block),
            margin: params.margin,
            gradient: params.size_gradient,
            travel,
            direction: unit,
        };
        let part = self.sweep(&cast, &params.filter, None);
        let terrain = self
            .terrain_collider_for(params)
            .and_then(|collider| {
                collider.blockcast(cframe, size, unit, travel, params.ignore_water)
            })
            .map(terrain_raycast_result);
        Ok(pick_nearest(part, terrain))
    }

    /// Sweeps a sphere and returns the nearest eligible hit.
    ///
    /// The radius and margin act as one sphere and scale together with
    /// `size_gradient`.
    pub fn spherecast(
        &self,
        position: Vector3,
        radius: f32,
        direction: Vector3,
        params: &RaycastParams,
    ) -> Result<Option<RaycastResult>, QueryError> {
        validate_vector(position)?;
        validate_finite(radius)?;
        validate_vector(direction)?;
        validate_params(params)?;
        if radius < 0.0 {
            return Err(QueryError::NegativeRadius);
        }
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            return Ok(None);
        }
        let unit = direction / length;
        let travel = length.min(SHAPE_CAST_MAX_DISTANCE);
        let effective = (radius + params.margin) * (1.0 + params.size_gradient.max(0.0));
        if effective > MAX_CAST_RADIUS {
            return Err(QueryError::CastRadiusTooLarge);
        }
        let cast = CastShape {
            cframe: CFrame::from_position(position),
            size: Vector3::ONE * (2.0 * (radius + params.margin)),
            solid: Solid::Primitive(PartShape::Ball),
            margin: 0.0,
            gradient: params.size_gradient,
            travel,
            direction: unit,
        };
        let part = self.sweep(&cast, &params.filter, None);
        let terrain = self
            .terrain_collider_for(params)
            .and_then(|collider| {
                collider.spherecast(
                    position,
                    radius + params.margin,
                    unit,
                    travel,
                    params.ignore_water,
                )
            })
            .map(terrain_raycast_result);
        Ok(pick_nearest(part, terrain))
    }

    /// Sweeps the exact geometry of a part and returns the nearest hit.
    ///
    /// The cast part itself is always excluded. A frame or size override
    /// replaces the part's current values.
    pub fn shapecast(
        &self,
        part: PartId,
        direction: Vector3,
        params: &RaycastParams,
        cframe_override: Option<CFrame>,
        size_override: Option<Vector3>,
    ) -> Result<Option<RaycastResult>, QueryError> {
        let Some(cast_part) = self.part(part) else {
            return Err(QueryError::PartNotInWorld);
        };
        let cframe = cframe_override.unwrap_or(cast_part.cframe());
        let size = size_override.unwrap_or(cast_part.physical_size());
        validate_cframe(cframe)?;
        validate_vector(size)?;
        validate_vector(direction)?;
        validate_params(params)?;
        if size.x < 0.0 || size.y < 0.0 || size.z < 0.0 {
            return Err(QueryError::NegativeSize);
        }
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            return Ok(None);
        }
        let unit = direction / length;
        let travel = length.min(SHAPE_CAST_MAX_DISTANCE);
        let growth = 1.0 + params.size_gradient.max(0.0);
        let largest = size * growth + Vector3::ONE * (2.0 * params.margin);
        if largest.x > MAX_CAST_SIDE || largest.y > MAX_CAST_SIDE || largest.z > MAX_CAST_SIDE {
            return Err(QueryError::CastSizeTooLarge);
        }
        let cast = CastShape {
            cframe,
            size,
            solid: cast_part.collision_shape().solid,
            margin: params.margin,
            gradient: params.size_gradient,
            travel,
            direction: unit,
        };
        let part_result = self.sweep(&cast, &params.filter, Some(part));
        let shape = cast_part.shape();
        let terrain = self
            .terrain_collider_for(params)
            .and_then(|collider| {
                collider.shapecast(cframe, size, shape, unit, travel, params.ignore_water)
            })
            .map(terrain_raycast_result);
        Ok(pick_nearest(part_result, terrain))
    }

    /// Returns the parts whose exact shape intersects the query part's exact
    /// shape, expanded uniformly by the overlap tolerance.
    ///
    /// The query part itself is excluded. A part that merely touches the
    /// expanded shape is included; a gap above `1e-4` studs excludes it.
    pub fn parts_in_part(
        &self,
        part: PartId,
        params: &OverlapParams,
    ) -> Result<Vec<PartId>, QueryError> {
        let Some(query_part) = self.part(part) else {
            return Err(QueryError::PartNotInWorld);
        };
        let tolerance = validate_tolerance(params.tolerance)?;
        let query_shape = query_part.collision_shape();
        let bounds = query_shape
            .world_aabb()
            .expanded(tolerance + CONTACT_TOLERANCE);
        let mut results = Vec::new();
        self.for_each_in_aabb(bounds, |id| {
            if id == part {
                return;
            }
            let Some(candidate) = self.part(id) else {
                return;
            };
            if !self.candidate_passes(candidate, &params.filter) {
                return;
            }
            if bodies_within(&query_shape, &candidate.collision_shape(), tolerance) {
                results.push(id);
            }
        });
        Ok(truncate_sorted(results, params.max_parts))
    }

    /// Returns the parts whose oriented bounding box overlaps an oriented
    /// query box.
    ///
    /// The query box is expanded by twice the overlap tolerance on each local
    /// axis; touching counts as overlapping.
    pub fn part_bounds_in_box(
        &self,
        cframe: CFrame,
        size: Vector3,
        params: &OverlapParams,
    ) -> Result<Vec<PartId>, QueryError> {
        validate_cframe(cframe)?;
        validate_vector(size)?;
        if size.x < 0.0 || size.y < 0.0 || size.z < 0.0 {
            return Err(QueryError::NegativeSize);
        }
        let tolerance = validate_tolerance(params.tolerance)?;
        let query = CollisionShape::new(
            cframe,
            size + Vector3::ONE * (2.0 * tolerance),
            PartShape::Block,
        );
        let bounds = query.world_aabb();
        let mut results = Vec::new();
        self.for_each_in_aabb(bounds, |id| {
            let Some(candidate) = self.part(id) else {
                return;
            };
            if !self.candidate_passes(candidate, &params.filter) {
                return;
            }
            let candidate_bounds = CollisionShape::new(
                candidate.cframe(),
                candidate.physical_size(),
                PartShape::Block,
            );
            if oriented_boxes_overlap(&query, &candidate_bounds) {
                results.push(id);
            }
        });
        Ok(truncate_sorted(results, params.max_parts))
    }

    /// Returns the parts whose oriented bounding box comes within `radius`
    /// of a point.
    ///
    /// The radius is raised by the overlap tolerance; touching counts.
    pub fn part_bounds_in_radius(
        &self,
        position: Vector3,
        radius: f32,
        params: &OverlapParams,
    ) -> Result<Vec<PartId>, QueryError> {
        validate_vector(position)?;
        validate_finite(radius)?;
        if radius < 0.0 {
            return Err(QueryError::NegativeRadius);
        }
        let tolerance = validate_tolerance(params.tolerance)?;
        let limit = radius + tolerance;
        let bounds =
            Aabb::from_center_half_extents(position, Vector3::ONE * (limit + CONTACT_TOLERANCE));
        let mut results = Vec::new();
        self.for_each_in_aabb(bounds, |id| {
            let Some(candidate) = self.part(id) else {
                return;
            };
            if !self.candidate_passes(candidate, &params.filter) {
                return;
            }
            let candidate_bounds = CollisionShape::new(
                candidate.cframe(),
                candidate.physical_size(),
                PartShape::Block,
            );
            let closest = closest_point_on_box(&candidate_bounds, position);
            if (closest - position).magnitude() <= limit + CONTACT_TOLERANCE {
                results.push(id);
            }
        });
        Ok(truncate_sorted(results, params.max_parts))
    }

    /// The terrain collider when this query's flags leave terrain in.
    fn terrain_collider_for(
        &self,
        params: &RaycastParams,
    ) -> Option<&crate::terrain::TerrainCollider> {
        let collider = self.terrain.as_ref()?;
        if !params.terrain.included {
            return None;
        }
        if !self
            .groups
            .are_collidable(&params.filter.collision_group, &collider.collision_group)
        {
            return None;
        }
        if params.filter.brute_force_all_slow {
            return Some(collider);
        }
        let eligible = if params.filter.respect_can_collide {
            collider.can_collide
        } else {
            collider.can_query
        };
        eligible.then_some(collider)
    }

    fn sweep(
        &self,
        cast: &CastShape,
        filter: &QueryFilter,
        excluded: Option<PartId>,
    ) -> Option<RaycastResult> {
        let bounds = cast.swept_aabb();
        let mut hits: Vec<RayHit> = Vec::new();
        self.for_each_in_aabb(bounds, |id| {
            if Some(id) == excluded {
                return;
            }
            let Some(part) = self.part(id) else {
                return;
            };
            if !self.candidate_passes(part, filter) {
                return;
            }
            if let Some(contact) = cast_against(cast, &part.collision_shape()) {
                hits.push(RayHit {
                    distance: contact.distance,
                    instance: id,
                    position: contact.position,
                    normal: contact.normal,
                    material: part.material(),
                    terrain: false,
                });
            }
        });
        pick_hit(hits)
    }

    /// The query eligibility and filter pipeline of section 3.11.1, steps 2–5.
    fn candidate_passes(&self, part: &Part, filter: &QueryFilter) -> bool {
        let eligible = if filter.brute_force_all_slow {
            true
        } else if filter.respect_can_collide {
            part.can_collide()
        } else {
            part.can_query()
        };
        if !eligible {
            return false;
        }
        if let Some(include) = &filter.include
            && !include.contains(&part.id())
        {
            return false;
        }
        if filter.exclude.contains(&part.id()) {
            return false;
        }
        self.groups
            .query_collidable(part.collision_group(), &filter.collision_group)
    }
}

/// Whether two collision bodies touch within `radius`.
///
/// The query body is expanded uniformly; a compound body is tested piece by
/// piece.
fn bodies_within(first: &CollisionShape, second: &CollisionShape, radius: f32) -> bool {
    if !first.is_compound() && !second.is_compound() {
        let expanded = Expanded {
            shape: first.clone(),
            radius,
        };
        return separation(&expanded, second).distance <= CONTACT_TOLERANCE;
    }
    let first_pieces = first.convex_pieces();
    let second_pieces = second.convex_pieces();
    for first_piece in &first_pieces {
        let expanded = Expanded {
            shape: first_piece.clone(),
            radius,
        };
        let bounds = first_piece
            .world_aabb()
            .expanded(radius + CONTACT_TOLERANCE);
        for second_piece in &second_pieces {
            if !bounds.intersects(second_piece.world_aabb()) {
                continue;
            }
            if separation(&expanded, second_piece).distance <= CONTACT_TOLERANCE {
                return true;
            }
        }
    }
    false
}

/// The support expansion used by [`World::parts_in_part`].
struct Expanded {
    shape: CollisionShape,
    radius: f32,
}

impl Convex for Expanded {
    fn support(&self, direction: Vector3) -> Vector3 {
        let length = direction.magnitude();
        if length <= f32::EPSILON {
            self.shape.support(direction)
        } else {
            self.shape.support(direction) + direction / length * self.radius
        }
    }

    fn center(&self) -> Vector3 {
        self.shape.cframe.position()
    }
}

/// A hit collected during a query, before the nearest is chosen.
#[derive(Debug, Clone, Copy)]
struct RayHit {
    distance: f32,
    instance: PartId,
    position: Vector3,
    normal: Vector3,
    material: Material,
    terrain: bool,
}

/// Converts a terrain hit to the common result.
fn terrain_raycast_result(hit: crate::terrain::TerrainHit) -> RaycastResult {
    RaycastResult {
        instance: crate::TERRAIN_PART_ID,
        position: hit.position,
        normal: hit.normal,
        distance: hit.distance,
        material: hit.material,
        terrain: true,
    }
}

/// Chooses between a part result and a terrain result.
///
/// A terrain hit only wins when it is more than [`HIT_TIE_TOLERANCE`] nearer;
/// the part id ordering breaks an exact tie towards the part.
fn pick_nearest(
    part: Option<RaycastResult>,
    terrain: Option<RaycastResult>,
) -> Option<RaycastResult> {
    match (part, terrain) {
        (Some(part), Some(terrain)) => {
            if terrain.distance < part.distance - HIT_TIE_TOLERANCE {
                Some(terrain)
            } else {
                Some(part)
            }
        }
        (Some(part), None) => Some(part),
        (None, Some(terrain)) => Some(terrain),
        (None, None) => None,
    }
}

/// Chooses the nearest hit; distances within [`HIT_TIE_TOLERANCE`] are ties
/// broken by the lower part id.
fn pick_hit(mut hits: Vec<RayHit>) -> Option<RaycastResult> {
    if hits.is_empty() {
        return None;
    }
    hits.sort_by(|first, second| {
        first
            .distance
            .total_cmp(&second.distance)
            .then_with(|| first.instance.cmp(&second.instance))
    });
    let nearest = hits[0].distance;
    let chosen = hits
        .iter()
        .filter(|hit| hit.distance <= nearest + HIT_TIE_TOLERANCE)
        .min_by_key(|hit| hit.instance)?;
    Some(RaycastResult {
        instance: chosen.instance,
        position: chosen.position,
        normal: chosen.normal,
        distance: chosen.distance,
        material: chosen.material,
        terrain: chosen.terrain,
    })
}

fn truncate_sorted(mut results: Vec<PartId>, max_parts: usize) -> Vec<PartId> {
    results.sort_unstable();
    results.dedup();
    if max_parts > 0 {
        results.truncate(max_parts);
    }
    results
}

fn validate_finite(value: f32) -> Result<(), QueryError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(QueryError::NonFiniteArgument)
    }
}

fn validate_vector(vector: Vector3) -> Result<(), QueryError> {
    if vector.x.is_finite() && vector.y.is_finite() && vector.z.is_finite() {
        Ok(())
    } else {
        Err(QueryError::NonFiniteArgument)
    }
}

fn validate_cframe(cframe: CFrame) -> Result<(), QueryError> {
    if cframe
        .get_components()
        .iter()
        .all(|value| value.is_finite())
    {
        Ok(())
    } else {
        Err(QueryError::NonFiniteArgument)
    }
}

fn validate_params(params: &RaycastParams) -> Result<(), QueryError> {
    validate_finite(params.margin)?;
    validate_finite(params.size_gradient)?;
    if params.margin < 0.0 {
        return Err(QueryError::NegativeMargin);
    }
    if params.size_gradient < -1.0 {
        return Err(QueryError::InvalidSizeGradient);
    }
    Ok(())
}

fn validate_tolerance(tolerance: f32) -> Result<f32, QueryError> {
    validate_finite(tolerance)?;
    Ok(tolerance.clamp(0.0, MAX_OVERLAP_TOLERANCE))
}

/// The closest point of an oriented box to a world point.
fn closest_point_on_box(shape: &CollisionShape, point: Vector3) -> Vector3 {
    let local = shape.cframe.point_to_object_space(point);
    let half = shape.size * 0.5;
    let clamped = Vector3::new(
        local.x.clamp(-half.x, half.x),
        local.y.clamp(-half.y, half.y),
        local.z.clamp(-half.z, half.z),
    );
    shape.cframe * clamped
}

/// Separating-axis overlap test between two oriented boxes.
fn oriented_boxes_overlap(first: &CollisionShape, second: &CollisionShape) -> bool {
    let axes_first = [
        first.cframe.right_vector(),
        first.cframe.up_vector(),
        first.cframe.look_vector(),
    ];
    let axes_second = [
        second.cframe.right_vector(),
        second.cframe.up_vector(),
        second.cframe.look_vector(),
    ];
    let mut axes = [Vector3::ZERO; 15];
    let mut axis_count = 0;
    for axis in axes_first.iter().chain(axes_second.iter()) {
        axes[axis_count] = *axis;
        axis_count += 1;
    }
    for first_axis in &axes_first {
        for second_axis in &axes_second {
            let cross = first_axis.cross(*second_axis);
            if cross.dot(cross) > 1e-12 {
                axes[axis_count] = cross.unit();
                axis_count += 1;
            }
        }
    }
    let center_offset = second.cframe.position() - first.cframe.position();
    let first_half = first.size * 0.5;
    let second_half = second.size * 0.5;
    for axis in axes.into_iter().take(axis_count) {
        let first_radius = first_half.x * axis.dot(axes_first[0]).abs()
            + first_half.y * axis.dot(axes_first[1]).abs()
            + first_half.z * axis.dot(axes_first[2]).abs();
        let second_radius = second_half.x * axis.dot(axes_second[0]).abs()
            + second_half.y * axis.dot(axes_second[1]).abs()
            + second_half.z * axis.dot(axes_second[2]).abs();
        if center_offset.dot(axis).abs() > first_radius + second_radius + CONTACT_TOLERANCE {
            return false;
        }
    }
    true
}
