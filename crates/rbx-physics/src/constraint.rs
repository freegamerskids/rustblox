//! The constraint catalogue.
//!
//! Section 3.9 of `docs/spec/physics.md` describes mechanical constraints,
//! movers and their parameters. Constraints act between two
//! [`Attachment`](crate::Attachment) frames; unlike rigid joints they do not
//! merge assemblies. A constraint is *active* when it is enabled, its links
//! are valid and its two attachments are on different assemblies.
//!
//! Angle-valued limit and servo properties are in degrees. `HingeConstraint`
//! and `PrismaticConstraint` motor velocity properties use radians per second
//! and studs per second respectively.

use rbx_math::{CFrame, Vector3};

use crate::attachment::AttachmentId;

/// A stable constraint identifier, allocated in creation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConstraintId(u32);

impl ConstraintId {
    /// Wraps a raw id.
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw numeric id.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// How a hinge or prismatic actuator drives its degree of freedom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ActuatorType {
    /// No motor or servo force.
    #[default]
    None,
    /// Drive toward the class's velocity property.
    Motor,
    /// Drive toward the class's target property.
    Servo,
}

/// The frame a mover's vector parameters are expressed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RelativeTo {
    /// World space.
    #[default]
    World,
    /// The frame of `Attachment0`.
    Attachment0,
    /// The frame of `Attachment1`.
    Attachment1,
}

/// How a mover caps its force or torque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ForceLimitMode {
    /// One scalar magnitude cap.
    #[default]
    Magnitude,
    /// A per-axis cap in the mover's frame.
    PerAxis,
}

/// Whether an align constraint uses one or two attachments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AlignMode {
    /// Only `Attachment0` is used; the target comes from the parameter.
    OneAttachment,
    /// `Attachment0` is driven toward `Attachment1`.
    #[default]
    TwoAttachment,
}

/// `AlignOrientation.AlignType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AlignType {
    /// The primary axes are parallel.
    Parallel,
    /// The primary axes are perpendicular.
    Perpendicular,
    /// `Attachment0`'s primary axis is parallel to the target primary axis.
    PrimaryAxisParallel,
    /// `Attachment0`'s primary axis is perpendicular to the target primary
    /// axis.
    PrimaryAxisPerpendicular,
    /// `Attachment0`'s primary axis looks at the target position.
    PrimaryAxisLookAt,
    /// The frames coincide in all axes.
    #[default]
    AllAxes,
}

/// `LinearVelocity.VelocityConstraintMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VelocityConstraintMode {
    /// Motion along one line.
    Line,
    /// Motion in a plane.
    Plane,
    /// Motion along a full vector.
    #[default]
    Vector,
}

/// `BallSocketConstraint` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BallSocket {
    /// Whether the tilt cone is enforced.
    pub limits_enabled: bool,
    /// Tilt-cone half angle in degrees.
    pub upper_angle: f32,
    /// Whether the twist range is enforced.
    pub twist_limits_enabled: bool,
    /// Lower twist angle in degrees.
    pub twist_lower_angle: f32,
    /// Upper twist angle in degrees.
    pub twist_upper_angle: f32,
    /// Bounce at a limit.
    pub restitution: f32,
    /// Torque cap that damps relative rotation.
    pub max_friction_torque: f32,
}

impl Default for BallSocket {
    fn default() -> Self {
        Self {
            limits_enabled: false,
            upper_angle: 45.0,
            twist_limits_enabled: false,
            twist_lower_angle: -45.0,
            twist_upper_angle: 45.0,
            restitution: 0.0,
            max_friction_torque: 0.0,
        }
    }
}

/// `HingeConstraint` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hinge {
    /// Whether the angle limits are enforced.
    pub limits_enabled: bool,
    /// Lower angle limit in degrees.
    pub lower_angle: f32,
    /// Upper angle limit in degrees.
    pub upper_angle: f32,
    /// Bounce at a limit.
    pub restitution: f32,
    /// Actuator mode.
    pub actuator_type: ActuatorType,
    /// Motor target angular velocity in radians per second.
    pub angular_velocity: f32,
    /// Motor torque cap.
    pub motor_max_torque: f32,
    /// Motor angular-acceleration cap in radians per second squared; infinite
    /// means uncapped.
    pub motor_max_acceleration: f32,
    /// Servo target angle in degrees.
    pub target_angle: f32,
    /// Servo angular speed in degrees per second.
    pub angular_speed: f32,
    /// Servo torque cap.
    pub servo_max_torque: f32,
    /// Servo responsiveness in reciprocal seconds.
    pub angular_responsiveness: f32,
}

impl Default for Hinge {
    fn default() -> Self {
        Self {
            limits_enabled: false,
            lower_angle: -45.0,
            upper_angle: 45.0,
            restitution: 0.0,
            actuator_type: ActuatorType::None,
            angular_velocity: 0.0,
            motor_max_torque: 10_000.0,
            motor_max_acceleration: f32::INFINITY,
            target_angle: 0.0,
            angular_speed: 360.0,
            servo_max_torque: 10_000.0,
            angular_responsiveness: 10.0,
        }
    }
}

/// `PrismaticConstraint` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prismatic {
    /// Whether the travel limits are enforced.
    pub limits_enabled: bool,
    /// Lower travel limit in studs.
    pub lower_limit: f32,
    /// Upper travel limit in studs.
    pub upper_limit: f32,
    /// Bounce at a limit.
    pub restitution: f32,
    /// Actuator mode.
    pub actuator_type: ActuatorType,
    /// Motor target velocity in studs per second.
    pub velocity: f32,
    /// Motor force cap.
    pub motor_max_force: f32,
    /// Motor acceleration cap in studs per second squared; infinite means
    /// uncapped.
    pub motor_max_acceleration: f32,
    /// Servo target position in studs.
    pub target_position: f32,
    /// Servo speed in studs per second.
    pub speed: f32,
    /// Servo force cap.
    pub servo_max_force: f32,
    /// Servo responsiveness in reciprocal seconds.
    pub linear_responsiveness: f32,
}

impl Default for Prismatic {
    fn default() -> Self {
        Self {
            limits_enabled: false,
            lower_limit: -10.0,
            upper_limit: 10.0,
            restitution: 0.0,
            actuator_type: ActuatorType::None,
            velocity: 0.0,
            motor_max_force: 10_000.0,
            motor_max_acceleration: f32::INFINITY,
            target_position: 0.0,
            speed: 10.0,
            servo_max_force: 10_000.0,
            linear_responsiveness: 10.0,
        }
    }
}

/// `RopeConstraint` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rope {
    /// Maximum separation in studs.
    pub length: f32,
    /// Bounce when the rope becomes taut.
    pub restitution: f32,
    /// Whether the winch dominates the rope.
    pub winch_enabled: bool,
    /// Winch target distance in studs.
    pub winch_target: f32,
    /// Winch speed in studs per second; negative assignments become zero.
    pub winch_speed: f32,
    /// Winch responsiveness in reciprocal seconds.
    pub winch_responsiveness: f32,
    /// Winch force cap.
    pub winch_force: f32,
}

impl Default for Rope {
    fn default() -> Self {
        Self {
            length: 10.0,
            restitution: 0.0,
            winch_enabled: false,
            winch_target: 0.0,
            winch_speed: 0.0,
            winch_responsiveness: 10.0,
            winch_force: 1000.0,
        }
    }
}

/// `RodConstraint` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rod {
    /// Fixed separation in studs.
    pub length: f32,
    /// Whether the tilt cones are enforced.
    pub limits_enabled: bool,
    /// Tilt limit of `Attachment0` in degrees.
    pub limit_angle0: f32,
    /// Tilt limit of `Attachment1` in degrees.
    pub limit_angle1: f32,
}

impl Default for Rod {
    fn default() -> Self {
        Self {
            length: 10.0,
            limits_enabled: false,
            limit_angle0: 0.0,
            limit_angle1: 0.0,
        }
    }
}

/// `SpringConstraint` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    /// Rest length in studs.
    pub free_length: f32,
    /// Spring constant.
    pub stiffness: f32,
    /// Damping constant.
    pub damping: f32,
    /// Force cap; infinite means uncapped.
    pub max_force: f32,
    /// Whether `min_length`/`max_length` are enforced.
    pub limits_enabled: bool,
    /// Minimum length in studs.
    pub min_length: f32,
    /// Maximum length in studs.
    pub max_length: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self {
            free_length: 10.0,
            stiffness: 100.0,
            damping: 5.0,
            max_force: f32::INFINITY,
            limits_enabled: false,
            min_length: 0.0,
            max_length: f32::INFINITY,
        }
    }
}

/// `AlignPosition` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlignPosition {
    /// One- or two-attachment mode.
    pub mode: AlignMode,
    /// Target position for one-attachment mode.
    pub position: Vector3,
    /// Force cap.
    pub max_force: f32,
    /// Speed cap in studs per second.
    pub max_velocity: f32,
    /// Servo responsiveness in reciprocal seconds.
    pub responsiveness: f32,
    /// Satisfy the alignment as fast as possible.
    pub rigidity_enabled: bool,
    /// Force cap mode.
    pub force_limit_mode: ForceLimitMode,
    /// Per-axis force cap for `ForceLimitMode::PerAxis`.
    pub max_axes_force: Vector3,
    /// Frame of `position`.
    pub force_relative_to: RelativeTo,
    /// Apply the force at the assembly centre of mass instead of the
    /// attachment point.
    pub apply_at_center_of_mass: bool,
    /// Apply the equal and opposite force to `Attachment1`'s assembly.
    pub reaction_force_enabled: bool,
}

impl Default for AlignPosition {
    fn default() -> Self {
        Self {
            mode: AlignMode::TwoAttachment,
            position: Vector3::ZERO,
            max_force: 10_000.0,
            max_velocity: 1_000.0,
            responsiveness: 10.0,
            rigidity_enabled: false,
            force_limit_mode: ForceLimitMode::Magnitude,
            max_axes_force: Vector3::new(10_000.0, 10_000.0, 10_000.0),
            force_relative_to: RelativeTo::World,
            apply_at_center_of_mass: false,
            reaction_force_enabled: false,
        }
    }
}

/// `AlignOrientation` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlignOrientation {
    /// One- or two-attachment mode.
    pub mode: AlignMode,
    /// Which axes are aligned.
    pub align_type: AlignType,
    /// Target frame for one-attachment mode.
    pub cframe: CFrame,
    /// Primary axis for the axis-based align types.
    pub primary_axis: Vector3,
    /// Secondary axis for the axis-based align types.
    pub secondary_axis: Vector3,
    /// Look-at position for `AlignType::PrimaryAxisLookAt`.
    pub look_at_position: Vector3,
    /// Torque cap.
    pub max_torque: f32,
    /// Angular speed cap in radians per second.
    pub max_angular_velocity: f32,
    /// Servo responsiveness in reciprocal seconds.
    pub responsiveness: f32,
    /// Satisfy the alignment as fast as possible.
    pub rigidity_enabled: bool,
    /// Apply the equal and opposite torque to `Attachment1`'s assembly.
    pub reaction_torque_enabled: bool,
}

impl Default for AlignOrientation {
    fn default() -> Self {
        Self {
            mode: AlignMode::TwoAttachment,
            align_type: AlignType::AllAxes,
            cframe: CFrame::IDENTITY,
            primary_axis: Vector3::X_AXIS,
            secondary_axis: Vector3::Y_AXIS,
            look_at_position: Vector3::ZERO,
            max_torque: 10_000.0,
            max_angular_velocity: 1_000.0,
            responsiveness: 10.0,
            rigidity_enabled: false,
            reaction_torque_enabled: false,
        }
    }
}

/// `LinearVelocity` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinearVelocity {
    /// Line, plane or vector mode.
    pub velocity_constraint_mode: VelocityConstraintMode,
    /// Direction of `line_velocity`.
    pub line_direction: Vector3,
    /// Target speed along `line_direction`.
    pub line_velocity: f32,
    /// Target planar velocity.
    pub plane_velocity: Vector3,
    /// First tangent axis of the plane.
    pub primary_tangent_axis: Vector3,
    /// Second tangent axis of the plane.
    pub secondary_tangent_axis: Vector3,
    /// Target world velocity in vector mode.
    pub vector_velocity: Vector3,
    /// Frame the direction and velocity parameters are expressed in.
    pub relative_to: RelativeTo,
    /// Whether a force limit applies.
    pub force_limits_enabled: bool,
    /// Force cap mode.
    pub force_limit_mode: ForceLimitMode,
    /// Scalar force cap.
    pub max_force: f32,
    /// Per-axis force cap.
    pub max_axes_force: Vector3,
    /// Per-axis force cap within the plane.
    pub max_planar_axes_force: Vector3,
    /// Apply the equal and opposite force to `Attachment1`'s assembly.
    pub reaction_force_enabled: bool,
}

impl Default for LinearVelocity {
    fn default() -> Self {
        Self {
            velocity_constraint_mode: VelocityConstraintMode::Vector,
            line_direction: Vector3::X_AXIS,
            line_velocity: 0.0,
            plane_velocity: Vector3::ZERO,
            primary_tangent_axis: Vector3::X_AXIS,
            secondary_tangent_axis: Vector3::Y_AXIS,
            vector_velocity: Vector3::ZERO,
            relative_to: RelativeTo::World,
            force_limits_enabled: true,
            force_limit_mode: ForceLimitMode::Magnitude,
            max_force: 10_000.0,
            max_axes_force: Vector3::new(10_000.0, 10_000.0, 10_000.0),
            max_planar_axes_force: Vector3::new(10_000.0, 10_000.0, 0.0),
            reaction_force_enabled: false,
        }
    }
}

/// `AngularVelocity` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AngularVelocity {
    /// Target angular velocity in radians per second.
    pub angular_velocity: Vector3,
    /// Torque cap.
    pub max_torque: f32,
    /// Frame of `angular_velocity`.
    pub relative_to: RelativeTo,
    /// Apply the equal and opposite torque to `Attachment1`'s assembly.
    pub reaction_torque_enabled: bool,
}

impl Default for AngularVelocity {
    fn default() -> Self {
        Self {
            angular_velocity: Vector3::ZERO,
            max_torque: 10_000.0,
            relative_to: RelativeTo::World,
            reaction_torque_enabled: false,
        }
    }
}

/// `VectorForce` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VectorForce {
    /// Constant force.
    pub force: Vector3,
    /// Frame of `force`.
    pub relative_to: RelativeTo,
    /// Apply at the assembly centre of mass instead of the attachment point.
    pub apply_at_center_of_mass: bool,
    /// Apply the equal and opposite force to `Attachment1`'s assembly.
    pub reaction_force_enabled: bool,
}

impl Default for VectorForce {
    fn default() -> Self {
        Self {
            force: Vector3::ZERO,
            relative_to: RelativeTo::World,
            apply_at_center_of_mass: false,
            reaction_force_enabled: false,
        }
    }
}

/// `Torque` parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Torque {
    /// Constant torque.
    pub torque: Vector3,
    /// Frame of `torque`.
    pub relative_to: RelativeTo,
    /// Apply the equal and opposite torque to `Attachment1`'s assembly.
    pub reaction_torque_enabled: bool,
}

impl Default for Torque {
    fn default() -> Self {
        Self {
            torque: Vector3::ZERO,
            relative_to: RelativeTo::World,
            reaction_torque_enabled: false,
        }
    }
}

/// The parameters of one constraint class.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConstraintKind {
    /// Coincident attachment origins with free rotation.
    BallSocket(BallSocket),
    /// One rotational degree of freedom with optional limits and actuator.
    Hinge(Hinge),
    /// One translational degree of freedom with optional limits and
    /// actuator.
    Prismatic(Prismatic),
    /// Maximum-separation distance constraint.
    Rope(Rope),
    /// Fixed-separation distance constraint.
    Rod(Rod),
    /// Soft distance spring with damping.
    Spring(Spring),
    /// Position servo.
    AlignPosition(AlignPosition),
    /// Orientation servo.
    AlignOrientation(AlignOrientation),
    /// Velocity servo.
    LinearVelocity(LinearVelocity),
    /// Angular-velocity servo.
    AngularVelocity(AngularVelocity),
    /// Constant force.
    VectorForce(VectorForce),
    /// Constant torque.
    Torque(Torque),
}

impl ConstraintKind {
    /// The class name used by the script API.
    pub fn class_name(self) -> &'static str {
        match self {
            ConstraintKind::BallSocket(_) => "BallSocketConstraint",
            ConstraintKind::Hinge(_) => "HingeConstraint",
            ConstraintKind::Prismatic(_) => "PrismaticConstraint",
            ConstraintKind::Rope(_) => "RopeConstraint",
            ConstraintKind::Rod(_) => "RodConstraint",
            ConstraintKind::Spring(_) => "SpringConstraint",
            ConstraintKind::AlignPosition(_) => "AlignPosition",
            ConstraintKind::AlignOrientation(_) => "AlignOrientation",
            ConstraintKind::LinearVelocity(_) => "LinearVelocity",
            ConstraintKind::AngularVelocity(_) => "AngularVelocity",
            ConstraintKind::VectorForce(_) => "VectorForce",
            ConstraintKind::Torque(_) => "Torque",
        }
    }

    /// Whether the class needs a second attachment to be active.
    pub fn needs_second_attachment(self) -> bool {
        match self {
            ConstraintKind::BallSocket(_)
            | ConstraintKind::Hinge(_)
            | ConstraintKind::Prismatic(_)
            | ConstraintKind::Rope(_)
            | ConstraintKind::Rod(_)
            | ConstraintKind::Spring(_) => true,
            ConstraintKind::AlignPosition(align) => align.mode == AlignMode::TwoAttachment,
            ConstraintKind::AlignOrientation(align) => align.mode == AlignMode::TwoAttachment,
            ConstraintKind::LinearVelocity(_)
            | ConstraintKind::AngularVelocity(_)
            | ConstraintKind::VectorForce(_)
            | ConstraintKind::Torque(_) => false,
        }
    }

    /// Whether the class is a mover. Movers always keep their assemblies
    /// awake and use the stricter actuated sleep thresholds.
    pub fn is_mover(self) -> bool {
        matches!(
            self,
            ConstraintKind::AlignPosition(_)
                | ConstraintKind::AlignOrientation(_)
                | ConstraintKind::LinearVelocity(_)
                | ConstraintKind::AngularVelocity(_)
                | ConstraintKind::VectorForce(_)
                | ConstraintKind::Torque(_)
                | ConstraintKind::Spring(_)
        )
    }
}

/// A description of a constraint to add to a world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConstraintDesc {
    /// The constraint class and its parameters.
    pub kind: ConstraintKind,
    /// The first attachment frame.
    pub attachment0: Option<AttachmentId>,
    /// The second attachment frame.
    pub attachment1: Option<AttachmentId>,
    /// Whether the constraint is enabled.
    pub enabled: bool,
}

impl ConstraintDesc {
    /// An enabled constraint of `kind` between two attachments.
    pub fn new(
        kind: ConstraintKind,
        attachment0: Option<AttachmentId>,
        attachment1: Option<AttachmentId>,
    ) -> Self {
        Self {
            kind,
            attachment0,
            attachment1,
            enabled: true,
        }
    }
}

/// A constraint in a world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Constraint {
    pub(crate) id: ConstraintId,
    pub(crate) kind: ConstraintKind,
    pub(crate) attachment0: Option<AttachmentId>,
    pub(crate) attachment1: Option<AttachmentId>,
    pub(crate) enabled: bool,
    pub(crate) active: bool,
}

impl Constraint {
    pub(crate) const fn new(id: ConstraintId, desc: &ConstraintDesc) -> Self {
        Self {
            id,
            kind: desc.kind,
            attachment0: desc.attachment0,
            attachment1: desc.attachment1,
            enabled: desc.enabled,
            active: false,
        }
    }

    /// The constraint's id.
    pub fn id(&self) -> ConstraintId {
        self.id
    }

    /// The constraint class and its parameters.
    pub fn kind(&self) -> ConstraintKind {
        self.kind
    }

    /// The class and parameters, mutably.
    pub fn kind_mut(&mut self) -> &mut ConstraintKind {
        &mut self.kind
    }

    /// The first attachment.
    pub fn attachment0(&self) -> Option<AttachmentId> {
        self.attachment0
    }

    /// The second attachment.
    pub fn attachment1(&self) -> Option<AttachmentId> {
        self.attachment1
    }

    /// Whether the constraint is enabled.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether the solver currently applies the constraint.
    pub fn active(&self) -> bool {
        self.active
    }

    /// The class name used by the script API.
    pub fn class_name(&self) -> &'static str {
        self.kind.class_name()
    }
}
