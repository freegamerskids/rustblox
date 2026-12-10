//! The world-service boundary between the script host and a physics world.
//!
//! `Workspace` methods (`Raycast`, `Blockcast`, `Spherecast`, `Shapecast`,
//! `GetPartsInPart`, `GetPartBoundsInBox`, `GetPartBoundsInRadius`) and the
//! derived `BasePart` physics properties cannot be implemented by this crate:
//! `rbx-script` owns no physics world. The integration layer supplies an
//! implementation through [`WorldQueries`].
//!
//! Filter instances are passed as [`Ref`]s. Resolving them to the physics
//! layer's own ids, and applying the descendant-or-self rule of
//! `docs/spec/physics.md` section 3.11.1, is the provider's job.
//!
//! When no provider is installed, the host raises
//! [`WorldQueryError::NoProvider`] from every world member. That is the typed
//! error a caller observes instead of a silently missing feature.

use std::error::Error;
use std::fmt;

use rbx_math::{CFrame, Vector3};
use rbx_variant::Ref;

/// The filter half of a query parameter object.
///
/// The host has already unioned the new and legacy instance lists; the
/// provider resolves the roots to its own part ids.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryFilter {
    /// Descendant-or-self roots that must contain the candidate.
    ///
    /// `None` means no include restriction; `Some(empty)` includes nothing.
    pub include: Option<Vec<Ref>>,
    /// Descendant-or-self roots to remove. An exclusion wins over an
    /// inclusion.
    pub exclude: Vec<Ref>,
    /// The query's collision group. Unregistered names behave as `Default`.
    pub collision_group: String,
    /// Use `CanCollide` instead of `CanQuery` as the eligibility test.
    pub respect_can_collide: bool,
    /// Ignore both query properties and consider every part.
    pub brute_force_all_slow: bool,
}

impl Default for QueryFilter {
    fn default() -> Self {
        Self {
            include: None,
            exclude: Vec::new(),
            collision_group: "Default".to_owned(),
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
}

/// A snapshot of a `RaycastParams` object.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RaycastQuery {
    /// Candidate filtering.
    pub filter: QueryFilter,
    /// Sphere radius used instead of a bare ray; `0` casts a ray.
    pub margin: f32,
    /// Linear growth of the cast shape over the cast; at least `-1`.
    pub size_gradient: f32,
}

/// A snapshot of a `OverlapParams` object.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlapQuery {
    /// Candidate filtering.
    pub filter: QueryFilter,
    /// Result cap; `0` returns every match.
    pub max_parts: usize,
    /// Query-volume expansion, clamped to `[0, 0.05]` by the provider.
    pub tolerance: f32,
}

/// One hit from a raycast or shape cast.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldRaycastResult {
    /// The hit `BasePart` instance.
    pub instance: Ref,
    /// World-space contact point on the part's surface.
    pub position: Vector3,
    /// Outward unit normal at `position`.
    pub normal: Vector3,
    /// Distance the cast travelled before contact.
    pub distance: f32,
    /// The hit part's `Enum.Material` value.
    pub material: u32,
}

/// Why a world query could not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldQueryError {
    /// The context has no [`WorldQueries`] provider.
    NoProvider,
    /// An argument is not usable by the provider, for example a `Shapecast`
    /// part that is not in the world.
    InvalidArgument(String),
    /// The physics backend rejected the query.
    Backend(String),
}

impl fmt::Display for WorldQueryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProvider => formatter.write_str(
                "Workspace queries require a physics provider, and this script host has none",
            ),
            Self::InvalidArgument(message) => formatter.write_str(message),
            Self::Backend(message) => formatter.write_str(message),
        }
    }
}

impl Error for WorldQueryError {}

/// The physics operations `Workspace` and `BasePart` expose to scripts.
///
/// Implementations are installed on a [`crate::ScriptContext`] by the engine
/// wiring. Every method may borrow the instance tree; the host drops its own
/// borrow before calling.
pub trait WorldQueries {
    /// Casts a ray from `origin` along `direction`, returning the nearest hit.
    fn raycast(
        &mut self,
        origin: Vector3,
        direction: Vector3,
        params: &RaycastQuery,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError>;

    /// Sweeps an oriented box of `size` from `cframe` along `direction`.
    fn blockcast(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        direction: Vector3,
        params: &RaycastQuery,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError>;

    /// Sweeps a sphere of `radius` from `position` along `direction`.
    fn spherecast(
        &mut self,
        position: Vector3,
        radius: f32,
        direction: Vector3,
        params: &RaycastQuery,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError>;

    /// Sweeps the shape of `part` along `direction`.
    ///
    /// `part` is always excluded from the result. The overrides replace the
    /// part's current frame and size.
    fn shapecast(
        &mut self,
        part: Ref,
        direction: Vector3,
        params: &RaycastQuery,
        cframe_override: Option<CFrame>,
        size_override: Option<Vector3>,
    ) -> Result<Option<WorldRaycastResult>, WorldQueryError>;

    /// Returns the parts whose exact shape intersects `part`'s exact shape.
    fn parts_in_part(
        &mut self,
        part: Ref,
        params: &OverlapQuery,
    ) -> Result<Vec<Ref>, WorldQueryError>;

    /// Returns the parts whose oriented bounds overlap an oriented box.
    fn part_bounds_in_box(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        params: &OverlapQuery,
    ) -> Result<Vec<Ref>, WorldQueryError>;

    /// Returns the parts whose oriented bounds come within `radius` of a
    /// point.
    fn part_bounds_in_radius(
        &mut self,
        position: Vector3,
        radius: f32,
        params: &OverlapQuery,
    ) -> Result<Vec<Ref>, WorldQueryError>;

    /// `BasePart.AssemblyMass` for the assembly containing `part`.
    ///
    /// `None` when `part` has no physics body in the provider's world.
    fn assembly_mass(&mut self, part: Ref) -> Option<f32>;

    /// `BasePart.AssemblyCenterOfMass` for the assembly containing `part`.
    fn assembly_center_of_mass(&mut self, part: Ref) -> Option<Vector3>;

    /// `BasePart.AssemblyRootPart` for the assembly containing `part`.
    fn assembly_root_part(&mut self, part: Ref) -> Option<Ref>;

    /// `BasePart:GetMass()`: the part's own mass, not its assembly's.
    fn part_mass(&mut self, part: Ref) -> Option<f32>;
}
