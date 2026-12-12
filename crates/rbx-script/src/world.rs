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
use rbx_variant::{Ref, Variant};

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
    /// Whether the cast skips terrain water.
    pub ignore_water: bool,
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

/// The assembly velocity of one part after an impulse.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AssemblyVelocity {
    /// The assembly's linear velocity, in studs per second.
    pub linear: Vector3,
    /// The assembly's angular velocity, in radians per second.
    pub angular: Vector3,
}

/// One property value the physics step wrote back to the tree.
///
/// The old value is carried so the host can honour a script write that landed
/// between the step and the write-back: when the current property differs from
/// `previous`, the script's value wins and the write is skipped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PhysicsWrite {
    /// A pose update to `part`'s `CFrame`.
    CFrame {
        /// The mirrored part.
        part: Ref,
        /// The DOM value the physics step started from.
        previous: CFrame,
        /// The simulated value.
        value: CFrame,
    },
    /// An assembly linear-velocity update to `part`'s
    /// `AssemblyLinearVelocity`.
    LinearVelocity {
        /// The mirrored part.
        part: Ref,
        /// The DOM value the physics step started from.
        previous: Vector3,
        /// The simulated value.
        value: Vector3,
    },
    /// An assembly angular-velocity update to `part`'s
    /// `AssemblyAngularVelocity`.
    AngularVelocity {
        /// The mirrored part.
        part: Ref,
        /// The DOM value the physics step started from.
        previous: Vector3,
        /// The simulated value.
        value: Vector3,
    },
}

/// The two contact signals a physics step can raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TouchKind {
    /// The parts entered contact.
    Touched,
    /// The parts' bounds separated.
    TouchEnded,
}

/// One `Touched` or `TouchEnded` invocation the host dispatches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TouchTransition {
    /// The part whose signal fires.
    pub part: Ref,
    /// The other part, passed as the signal's argument.
    pub other: Ref,
    /// The transition kind.
    pub kind: TouchKind,
}

/// One argument of an engine-raised signal.
///
/// A state value needs its enumeration name to become the right `EnumItem`,
/// so it cannot be carried as a bare [`Variant::Enum`].
#[derive(Debug, Clone, PartialEq)]
pub enum EventArg {
    /// A plain value, converted by the ordinary variant bridge.
    Value(Variant),
    /// An item of a named enumeration.
    Enum {
        /// The enumeration name, for example `"HumanoidStateType"`.
        enumeration: String,
        /// The item's numeric value.
        value: u32,
    },
    /// An instance reference, or `nil`.
    Instance(Option<Ref>),
}

/// Which signal an engine-raised event targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalTarget {
    /// A named instance event such as `StateChanged` or `Died`.
    Named(String),
    /// The tree's `Changed` signal and the property-changed signal for one
    /// property, whose name is passed to `Changed`.
    Changed {
        /// The property that changed.
        property: String,
    },
}

/// One signal the engine raises as part of a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalEmission {
    /// The instance whose signal fires.
    pub instance: Ref,
    /// The signal to fire.
    pub target: SignalTarget,
    /// The arguments, in order. Ignored by [`SignalTarget::Changed`].
    pub args: Vec<EventArg>,
}

/// Everything one physics step contributes to a frame.
///
/// The host clears the output before each step and applies it after dropping
/// its provider borrow, so a property-change or touch handler can query the
/// world without re-entering a borrowed provider.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhysicsStepOutput {
    /// Pose and velocity writes, in deterministic part order.
    pub writes: Vec<PhysicsWrite>,
    /// Parts and emptied `Model` ancestors to parent to `nil`, in order.
    pub removed: Vec<Ref>,
    /// Touch transitions, in dispatch order.
    pub touches: Vec<TouchTransition>,
    /// Script signals to raise before the touch transitions.
    ///
    /// The blast phase raises `Explosion.Hit` here so an immediate handler
    /// observes the post-blast velocities and runs before `Touched`.
    pub blast_signals: Vec<SignalEmission>,
    /// Script signals to raise after the writes, removals and touches.
    pub signals: Vec<SignalEmission>,
}

impl PhysicsStepOutput {
    /// Empties every collection, keeping their capacity.
    pub fn clear(&mut self) {
        self.writes.clear();
        self.removed.clear();
        self.touches.clear();
        self.blast_signals.clear();
        self.signals.clear();
    }
}

/// The physics half of a scheduler frame.
///
/// The integration layer installs one of these alongside its
/// [`WorldQueries`] provider. The host calls [`PhysicsStep::step`] at the
/// physics row of `docs/spec/frame-pipeline.md` — after `PreSimulation` and
/// before `PostSimulation` — then writes the poses and velocities back to the
/// tree, detaches fallen parts and dispatches the touch transitions.
pub trait PhysicsStep {
    /// Reconciles the mirror with the tree, advances the world by `sim_delta`
    /// seconds and fills `output`.
    fn step(&mut self, sim_delta: f64, output: &mut PhysicsStepOutput);
}

/// One contact patch reported to a `BasePart:BindToCollisionSummaries()`
/// subscription.
///
/// The provider builds one summary per contact patch of one physics substep,
/// with the normal oriented outward from `part0` (the subscribed part) and the
/// relative velocity of `part1` at the patch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionSummary {
    /// Simulation time of the substep that produced the patch, in seconds.
    pub time: f64,
    /// The subscribed part.
    pub part0: Ref,
    /// The other part of the pair.
    pub part1: Ref,
    /// Contact point in world space, averaged across the patch.
    pub point: Vector3,
    /// Unit contact normal, outward from `part0`.
    pub normal: Vector3,
    /// Velocity of `part1` relative to `part0` at the contact point.
    pub relative_velocity: Vector3,
    /// Estimated patch area in square studs; zero for edge and corner patches.
    pub area: f32,
}

/// Which assembly of a constraint a debug force is reported for.
///
/// `bodyId = 0` selects the assembly that owns `Attachment0`, `bodyId = 1`
/// selects the assembly that owns `Attachment1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConstraintBody {
    /// The assembly that owns the constraint's `Attachment0`.
    Attachment0,
    /// The assembly that owns the constraint's `Attachment1`.
    Attachment1,
}

/// The inverse-kinematics chain an `IKControl` resolves to.
///
/// The provider builds this from the instance tree: the chain follows the
/// rigid-joint graph from the control's `ChainRoot` to the node that owns its
/// `EndEffector`; the host's `IKControl` members turn it into a solve request.
#[derive(Debug, Clone, PartialEq)]
pub struct IkChain {
    /// The world frame of the chain root's own parent node, used for the
    /// root's local frame. Identity when the root has no parent node.
    pub parent: CFrame,
    /// World frames from the chain root to the node that owns the end
    /// effector.
    pub nodes: Vec<CFrame>,
    /// The end effector's pivot relative to the last node.
    pub effector: CFrame,
}

/// What part of the target an inverse-kinematics solve matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IkKind {
    /// Match the target's position and orientation.
    Transform,
    /// Match the target's position only.
    Position,
    /// Match the target's orientation only.
    Rotation,
    /// Reach toward the target and point the effector's look axis at it.
    LookAt,
}

/// The goal of one inverse-kinematics solve, in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IkGoal {
    /// The world frame the end effector reaches for.
    pub target: CFrame,
    /// What part of `target` is matched.
    pub kind: IkKind,
    /// An optional world point the intermediate joints bend toward.
    pub pole: Option<Vector3>,
    /// The blend between the current pose (`0`) and the solved pose (`1`).
    pub weight: f32,
}

/// The outcome of one inverse-kinematics solve.
#[derive(Debug, Clone, PartialEq)]
pub struct IkPose {
    /// The solved world frames, one per chain node.
    pub nodes: Vec<CFrame>,
    /// The solver passes that ran.
    pub iterations: u32,
    /// The end-effector position error in studs.
    pub error: f32,
}

/// The answer of `BasePart:CanSetNetworkOwnership()`.
///
/// Roblox returns `true`, or `false` followed by a human-readable reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkOwnershipCheck {
    /// Whether ownership can be read or changed for the part's assembly.
    pub settable: bool,
    /// Why ownership cannot be changed, when [`Self::settable`] is false.
    pub reason: Option<String>,
}

impl NetworkOwnershipCheck {
    /// The answer for an assembly whose ownership can be changed.
    pub fn allowed() -> Self {
        Self {
            settable: true,
            reason: None,
        }
    }

    /// The answer for an assembly whose ownership cannot be changed.
    pub fn refused(reason: impl Into<String>) -> Self {
        Self {
            settable: false,
            reason: Some(reason.into()),
        }
    }
}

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

    /// `BasePart:GetTouchingParts()`: the parts whose exact shapes intersect
    /// `part`'s shape, have `CanCollide = true`, and are not joined to it by
    /// an active `NoCollisionConstraint`.
    ///
    /// A part outside the provider's world contributes no results.
    fn touching_parts(&mut self, part: Ref) -> Result<Vec<Ref>, WorldQueryError>;

    /// `BasePart:GetConnectedParts(recursive)`: the parts joined to `part` by
    /// active rigid joints, or its whole assembly when `recursive` is true.
    fn connected_parts(&mut self, part: Ref, recursive: bool) -> Result<Vec<Ref>, WorldQueryError>;

    /// `BasePart:GetVelocityAtPosition()`: the assembly's linear velocity at
    /// a world position. `None` when `part` is not in the provider's world.
    fn velocity_at_position(&mut self, part: Ref, position: Vector3) -> Option<Vector3>;

    /// `BasePart:GetNetworkOwner()`: the owning player, or `None` when the
    /// server owns the assembly (and for a part outside the world).
    fn network_owner(&mut self, part: Ref) -> Option<Ref>;

    /// `BasePart:GetNetworkOwnershipAuto()`.
    fn network_ownership_auto(&mut self, part: Ref) -> bool;

    /// `BasePart:CanSetNetworkOwnership()`.
    fn can_set_network_ownership(&mut self, part: Ref) -> NetworkOwnershipCheck;

    /// `BasePart:SetNetworkOwner(player?)`: assigns the part's assembly.
    fn set_network_owner(&mut self, part: Ref, owner: Option<Ref>) -> Result<(), WorldQueryError>;

    /// `BasePart:SetNetworkOwnershipAuto()`: returns the assembly to
    /// automatic ownership.
    fn set_network_ownership_auto(&mut self, part: Ref) -> Result<(), WorldQueryError>;

    /// `Workspace:GetNumAwakeParts()`: the number of `BasePart`s in awake
    /// assemblies.
    fn awake_part_count(&mut self) -> usize;

    /// `WorldRoot:RegisterCollisionGroup(name)`.
    ///
    /// A duplicate name, the reserved `Default` name, an empty name or a full
    /// registry is refused.
    fn register_collision_group(&mut self, name: &str) -> Result<(), WorldQueryError>;

    /// `WorldRoot:UnregisterCollisionGroup(name)`.
    ///
    /// An unknown name is a no-op; `Default` is refused.
    fn unregister_collision_group(&mut self, name: &str) -> Result<(), WorldQueryError>;

    /// `WorldRoot:RenameCollisionGroup(from, to)`.
    ///
    /// An unknown source name is a no-op; `Default` on either side and a
    /// duplicate destination name are refused.
    fn rename_collision_group(&mut self, from: &str, to: &str) -> Result<(), WorldQueryError>;

    /// `WorldRoot:GetRegisteredCollisionGroups()`: registration-slot order.
    fn registered_collision_groups(&mut self) -> Vec<String>;

    /// `WorldRoot:GetMaxCollisionGroups()`.
    fn max_collision_groups(&mut self) -> usize;

    /// `WorldRoot:IsCollisionGroupRegistered(name)`.
    fn is_collision_group_registered(&mut self, name: &str) -> bool;

    /// `WorldRoot:CollisionGroupsAreCollidable(name1, name2)`.
    ///
    /// An unregistered name collides with every group.
    fn collision_groups_are_collidable(&mut self, first: &str, second: &str) -> bool;

    /// `WorldRoot:CollisionGroupSetCollidable(name1, name2, collidable)`.
    ///
    /// Either name being unregistered is refused.
    fn set_collision_groups_collidable(
        &mut self,
        first: &str,
        second: &str,
        collidable: bool,
    ) -> Result<(), WorldQueryError>;

    /// `BasePart:ApplyImpulse(impulse)`: adds an impulse at the assembly's
    /// centre of mass.
    fn apply_impulse(
        &mut self,
        part: Ref,
        impulse: Vector3,
    ) -> Result<AssemblyVelocity, WorldQueryError>;

    /// `BasePart:ApplyImpulseAtPosition(impulse, position)`: adds an impulse
    /// at a world position.
    fn apply_impulse_at_position(
        &mut self,
        part: Ref,
        impulse: Vector3,
        position: Vector3,
    ) -> Result<AssemblyVelocity, WorldQueryError>;

    /// `BasePart:ApplyAngularImpulse(impulse)`: adds an angular impulse about
    /// the assembly's centre of mass.
    fn apply_angular_impulse(
        &mut self,
        part: Ref,
        impulse: Vector3,
    ) -> Result<AssemblyVelocity, WorldQueryError>;

    /// `BasePart:AngularAccelerationToTorque()` and
    /// `TorqueToAngularAcceleration()`: the assembly's world-space inertia
    /// tensor, row-major. `None` when `part` is not in the provider's world.
    fn assembly_inertia(&mut self, part: Ref) -> Option<[[f32; 3]; 3]>;

    /// Whether the assembly containing `part` has an anchored part. `None`
    /// when `part` is not in the provider's world.
    fn assembly_anchored(&mut self, part: Ref) -> Option<bool>;

    /// `BasePart:GetClosestPointOnSurface()`: the point of the part's exact
    /// collision shape closest to `position`, or `position` itself when it is
    /// inside the shape. `None` when the provider does not know the part.
    fn closest_point_on_surface(&mut self, part: Ref, position: Vector3) -> Option<Vector3>;

    /// `BasePart:CanCollideWith()`: whether the two parts may produce a
    /// collision response under `CanCollide`, collision groups and enabled
    /// no-collision constraints.
    fn can_collide_with(&mut self, first: Ref, second: Ref) -> Result<bool, WorldQueryError>;

    /// `BasePart:BindToCollisionSummaries()`: the contact patches of `part`
    /// for the latest simulation step, in deterministic pair order.
    ///
    /// A part outside the provider's world, a part with `CanCollide` false or
    /// a part with no contacts reports nothing.
    fn collision_summaries(&mut self, part: Ref, time: f64) -> Vec<CollisionSummary>;

    /// `Constraint:GetDebugAppliedForce()`: the linear force the constraint
    /// applied to one of its linked assemblies during the most recent
    /// worldstep, in world space.
    ///
    /// A constraint the provider does not simulate, a disabled or inactive
    /// constraint and a body the constraint does not link report the zero
    /// vector.
    fn constraint_force(&mut self, constraint: Ref, body: ConstraintBody) -> Vector3;

    /// `Constraint:GetDebugAppliedTorque()`: the torque the constraint
    /// applied to one of its linked assemblies about that assembly's centre of
    /// mass during the most recent worldstep.
    fn constraint_torque(&mut self, constraint: Ref, body: ConstraintBody) -> Vector3;

    /// The world frame of an instance that has one: a `BasePart`, an
    /// `Attachment`, a `Bone` (including its `Transform`), or the joint frame
    /// of a `Motor6D`.
    ///
    /// The inverse-kinematics members use this for targets, poles and chain
    /// nodes. An instance without a world frame reports `None`.
    fn world_frame(&mut self, instance: Ref) -> Option<CFrame>;

    /// The inverse-kinematics chain an `IKControl` resolves to, or `None` when
    /// its `ChainRoot` and `EndEffector` do not form a chain.
    fn ik_chain(&mut self, control: Ref) -> Option<IkChain>;

    /// `IKControl:Solve()`: runs one inverse-kinematics solve for a resolved
    /// chain.
    fn solve_ik(&mut self, chain: &IkChain, goal: &IkGoal) -> IkPose;

    /// The `IKControl` instances the provider holds, in ascending `Ref` order.
    ///
    /// The host solves each enabled control once per frame, which is how the
    /// engine applies an `IKControl` to the rig it animates.
    fn ik_controls(&mut self) -> Vec<Ref>;
}
