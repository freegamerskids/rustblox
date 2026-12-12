//! The rustblox-original character rig and spawn placement.
//!
//! The rig in this module is defined by `docs/spec/humanoid-character.md`
//! section 3.4: seven primitive parts, six `Motor6D` joints and a visor. It
//! references no Roblox mesh, texture, face, clothing or animation asset.
//!
//! Spawn selection and placement implement section 3.11: eligible
//! `SpawnLocation` candidates, the central-half top-face spread, the 0.5-stud
//! spawn drop and the flattened-front orientation. Nothing here mutates an
//! existing instance tree except through ordinary DOM property writes.

use rbx_dom::{Dom, Instance};
use rbx_math::{BrickColor, CFrame, Color3, Vector3};
use rbx_variant::{EnumValue, Variant};

use rbx_script::CharacterError;

/// Numeric constants shared by the character controller, its tests and the
/// later camera and animation controllers.
///
/// The values are the ones fixed by `docs/spec/humanoid-character.md`; a test
/// that instantiates the controller can replace any of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterConfig {
    /// Jumping state time cap in seconds.
    pub jumping_max_time: f64,
    /// Landed state time in seconds.
    pub landed_time: f64,
    /// GettingUp state time in seconds.
    pub getting_up_time: f64,
    /// FallingDown state time in seconds.
    pub falling_down_time: f64,
    /// Ragdoll state time in seconds.
    pub ragdoll_time: f64,
    /// `MoveTo` timeout in simulated seconds.
    pub move_to_timeout: f64,
    /// `MoveTo` horizontal reach threshold in studs.
    pub move_to_reach: f32,
    /// Maximum standing step in studs.
    pub step_height: f32,
    /// Ground auto-rotation rate in radians per second.
    pub auto_rotate_rate: f32,
    /// Extra height above the spawn's top face before landing.
    pub spawn_drop: f32,
    /// Swimming speed as a fraction of `WalkSpeed`.
    pub swim_speed_factor: f32,
    /// Climbing speed as a fraction of `WalkSpeed`.
    pub climb_speed_factor: f32,
    /// Default spawn forcefield duration in seconds, used when a
    /// `SpawnLocation` does not carry one.
    pub default_forcefield_duration: i32,
    /// Width of the spawn spread as a fraction of the spawn's half size.
    pub spawn_spread_fraction: f32,
    /// Fallback spawn position when no eligible spawn exists.
    pub fallback_spawn: Vector3,
    /// Fallback gravity used when `Workspace.Gravity` is missing.
    pub gravity: f32,
}

impl Default for CharacterConfig {
    fn default() -> Self {
        Self {
            jumping_max_time: 0.3,
            landed_time: 0.1,
            getting_up_time: 0.5,
            falling_down_time: 3.0,
            ragdoll_time: 1.0,
            move_to_timeout: 8.0,
            move_to_reach: 1.0,
            step_height: 0.5,
            auto_rotate_rate: 10.0,
            spawn_drop: 0.5,
            swim_speed_factor: 0.875,
            climb_speed_factor: 0.70,
            default_forcefield_duration: 10,
            spawn_spread_fraction: 0.25,
            fallback_spawn: Vector3::new(0.0, 100.0, 0.0),
            gravity: 196.2,
        }
    }
}

/// `HumanoidStateType` values used by the controller.
pub mod state {
    /// Tripped; recovers after three seconds.
    pub const FALLING_DOWN: u32 = 0;
    /// Deprecated manual ragdoll.
    pub const RAGDOLL: u32 = 1;
    /// Brief recovery after `FallingDown` or `Ragdoll`.
    pub const GETTING_UP: u32 = 2;
    /// Takeoff notification state.
    pub const JUMPING: u32 = 3;
    /// In water.
    pub const SWIMMING: u32 = 4;
    /// Airborne.
    pub const FREEFALL: u32 = 5;
    /// Manual flight.
    pub const FLYING: u32 = 6;
    /// Brief ground-contact state.
    pub const LANDED: u32 = 7;
    /// Grounded, including standing still.
    pub const RUNNING: u32 = 8;
    /// Deprecated and never enterable.
    pub const RUNNING_NO_PHYSICS: u32 = 10;
    /// Deprecated and never enterable.
    pub const STRAFING_NO_PHYSICS: u32 = 11;
    /// On a climbable surface.
    pub const CLIMBING: u32 = 12;
    /// Sitting.
    pub const SEATED: u32 = 13;
    /// Platform standing.
    pub const PLATFORM_STANDING: u32 = 14;
    /// Dead.
    pub const DEAD: u32 = 15;
    /// Manual physics state.
    pub const PHYSICS: u32 = 16;
    /// Placeholder and never enterable.
    pub const NONE: u32 = 18;

    /// The highest state value the enabled table stores.
    pub const MAX: usize = 19;

    /// Whether a state value is defined.
    pub fn is_valid(value: u32) -> bool {
        matches!(
            value,
            0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 18
        )
    }

    /// Whether a state can ever be entered.
    pub fn is_enterable(value: u32) -> bool {
        is_valid(value) && !matches!(value, RUNNING_NO_PHYSICS | STRAFING_NO_PHYSICS | NONE)
    }
}

/// Material enum value for `SmoothPlastic`.
const SMOOTH_PLASTIC: u32 = 272;

/// The default-rig root's resting frame.
const DEFAULT_ROOT_REST: CFrame = CFrame::new(0.0, 3.0, 0.0);

/// Builds the default R6 character rig at its rest pose.
///
/// The model is not parented. The root sits at `(0, 3, 0)` and the parts,
/// sizes, colours, collision flags and joint offsets match section 3.4 of the
/// character spec. The model's `PrimaryPart` is its `Head`, its `Humanoid` is
/// named `Humanoid` and its `Animator` is parented to that Humanoid.
pub fn build_default_character(dom: &Dom, name: &str) -> Result<Instance, CharacterError> {
    build_default_character_at(dom, name, DEFAULT_ROOT_REST)
}

/// Builds the default rig with its root at `root_cframe`.
pub fn build_default_character_at(
    dom: &Dom,
    name: &str,
    root_cframe: CFrame,
) -> Result<Instance, CharacterError> {
    let model = create(dom, "Model")?;
    set(&model, "Name", Variant::String(name.to_owned()))?;

    let root = part(
        dom,
        "HumanoidRootPart",
        Vector3::new(2.0, 2.0, 1.0),
        CFrame::new(0.0, 3.0, 0.0),
        None,
    )?;
    set(&root, "Anchored", Variant::Bool(false))?;
    set(&root, "CanCollide", Variant::Bool(false))?;
    set(&root, "Transparency", Variant::Float32(1.0))?;
    set(&root, "Material", Variant::Enum(EnumValue(SMOOTH_PLASTIC)))?;
    root.set_parent(Some(&model)).map_err(reject)?;

    let torso = part(
        dom,
        "Torso",
        Vector3::new(2.0, 2.0, 1.0),
        CFrame::new(0.0, 3.0, 0.0),
        Some(Color3::new(0.18, 0.52, 0.48)),
    )?;
    torso.set_parent(Some(&model)).map_err(reject)?;

    let head = part(
        dom,
        "Head",
        Vector3::new(2.0, 1.0, 1.0),
        CFrame::new(0.0, 4.5, 0.0),
        Some(Color3::new(0.84, 0.68, 0.52)),
    )?;
    head.set_parent(Some(&model)).map_err(reject)?;

    let left_arm = part(
        dom,
        "Left Arm",
        Vector3::new(1.0, 2.0, 1.0),
        CFrame::new(-1.5, 3.0, 0.0),
        Some(Color3::new(0.30, 0.33, 0.38)),
    )?;
    set(&left_arm, "CanCollide", Variant::Bool(false))?;
    left_arm.set_parent(Some(&model)).map_err(reject)?;

    let right_arm = part(
        dom,
        "Right Arm",
        Vector3::new(1.0, 2.0, 1.0),
        CFrame::new(1.5, 3.0, 0.0),
        Some(Color3::new(0.30, 0.33, 0.38)),
    )?;
    set(&right_arm, "CanCollide", Variant::Bool(false))?;
    right_arm.set_parent(Some(&model)).map_err(reject)?;

    let left_leg = part(
        dom,
        "Left Leg",
        Vector3::new(1.0, 2.0, 1.0),
        CFrame::new(-0.5, 1.0, 0.0),
        Some(Color3::new(0.30, 0.33, 0.38)),
    )?;
    set(&left_leg, "CanCollide", Variant::Bool(false))?;
    left_leg.set_parent(Some(&model)).map_err(reject)?;

    let right_leg = part(
        dom,
        "Right Leg",
        Vector3::new(1.0, 2.0, 1.0),
        CFrame::new(0.5, 1.0, 0.0),
        Some(Color3::new(0.30, 0.33, 0.38)),
    )?;
    set(&right_leg, "CanCollide", Variant::Bool(false))?;
    right_leg.set_parent(Some(&model)).map_err(reject)?;

    create_default_joints(
        dom,
        &RigParts {
            root: &root,
            torso: &torso,
            head: &head,
            left_arm: &left_arm,
            right_arm: &right_arm,
            left_leg: &left_leg,
            right_leg: &right_leg,
        },
    )?;

    // Front marker: a primitive visor part welded to the head.
    let visor = part(
        dom,
        "Visor",
        Vector3::new(0.6, 0.2, 0.05),
        CFrame::new(0.0, 4.6, -0.525),
        Some(Color3::new(0.08, 0.10, 0.13)),
    )?;
    set(&visor, "CanCollide", Variant::Bool(false))?;
    visor.set_parent(Some(&head)).map_err(reject)?;
    let weld = create(dom, "WeldConstraint")?;
    set(&weld, "Part0", Variant::Ref(Some(head.referent())))?;
    set(&weld, "Part1", Variant::Ref(Some(visor.referent())))?;
    weld.set_parent(Some(&visor)).map_err(reject)?;

    let humanoid = create(dom, "Humanoid")?;
    set(&humanoid, "Name", Variant::String("Humanoid".to_owned()))?;
    set(&humanoid, "RigType", Variant::Enum(EnumValue(0)))?;
    set(&humanoid, "RootPart", Variant::Ref(Some(root.referent())))?;
    humanoid.set_parent(Some(&model)).map_err(reject)?;

    let animator = create(dom, "Animator")?;
    set(&animator, "Name", Variant::String("Animator".to_owned()))?;
    animator.set_parent(Some(&humanoid)).map_err(reject)?;

    set(&model, "PrimaryPart", Variant::Ref(Some(head.referent())))?;

    // Move the whole rest pose to the requested root frame.
    let delta = root_cframe * DEFAULT_ROOT_REST.inverse();
    if delta != CFrame::IDENTITY {
        transform_parts(&model, delta)?;
    }
    Ok(model)
}

/// Creates a `Part` with the default character's appearance.
fn part(
    dom: &Dom,
    name: &str,
    size: Vector3,
    cframe: CFrame,
    color: Option<Color3>,
) -> Result<Instance, CharacterError> {
    let part = create(dom, "Part")?;
    set(&part, "Name", Variant::String(name.to_owned()))?;
    set(&part, "Size", Variant::Vector3(size))?;
    set(&part, "CFrame", Variant::CFrame(cframe))?;
    set(&part, "Anchored", Variant::Bool(false))?;
    set(&part, "CanCollide", Variant::Bool(true))?;
    set(&part, "CanQuery", Variant::Bool(true))?;
    set(&part, "CanTouch", Variant::Bool(true))?;
    set(&part, "Transparency", Variant::Float32(0.0))?;
    set(&part, "Material", Variant::Enum(EnumValue(SMOOTH_PLASTIC)))?;
    if let Some(color) = color {
        set(&part, "Color", Variant::Color3(color))?;
        set(
            &part,
            "BrickColor",
            Variant::BrickColor(BrickColor::closest_color(color)),
        )?;
    }
    Ok(part)
}

/// The seven default-rig parts, grouped for joint construction.
struct RigParts<'a> {
    root: &'a Instance,
    torso: &'a Instance,
    head: &'a Instance,
    left_arm: &'a Instance,
    right_arm: &'a Instance,
    left_leg: &'a Instance,
    right_leg: &'a Instance,
}

/// Creates the six R6 joints with the rest offsets of the spec.
fn create_default_joints(dom: &Dom, parts: &RigParts<'_>) -> Result<(), CharacterError> {
    let RigParts {
        root,
        torso,
        head,
        left_arm,
        right_arm,
        left_leg,
        right_leg,
    } = *parts;
    let root_joint = joint(dom, "RootJoint", root, torso, Vector3::ZERO, Vector3::ZERO)?;
    root_joint.set_parent(Some(root)).map_err(reject)?;
    let neck = joint(
        dom,
        "Neck",
        torso,
        head,
        Vector3::new(0.0, 1.0, 0.0),
        Vector3::new(0.0, -0.5, 0.0),
    )?;
    neck.set_parent(Some(torso)).map_err(reject)?;
    let left_shoulder = joint(
        dom,
        "Left Shoulder",
        torso,
        left_arm,
        Vector3::new(-1.0, 1.0, 0.0),
        Vector3::new(0.5, 1.0, 0.0),
    )?;
    left_shoulder.set_parent(Some(torso)).map_err(reject)?;
    let right_shoulder = joint(
        dom,
        "Right Shoulder",
        torso,
        right_arm,
        Vector3::new(1.0, 1.0, 0.0),
        Vector3::new(-0.5, 1.0, 0.0),
    )?;
    right_shoulder.set_parent(Some(torso)).map_err(reject)?;
    let left_hip = joint(
        dom,
        "Left Hip",
        torso,
        left_leg,
        Vector3::new(-0.5, -1.0, 0.0),
        Vector3::new(0.0, 1.0, 0.0),
    )?;
    left_hip.set_parent(Some(torso)).map_err(reject)?;
    let right_hip = joint(
        dom,
        "Right Hip",
        torso,
        right_leg,
        Vector3::new(0.5, -1.0, 0.0),
        Vector3::new(0.0, 1.0, 0.0),
    )?;
    right_hip.set_parent(Some(torso)).map_err(reject)?;
    Ok(())
}

/// Builds one `Motor6D` with translated `C0`/`C1`.
fn joint(
    dom: &Dom,
    name: &str,
    part0: &Instance,
    part1: &Instance,
    c0: Vector3,
    c1: Vector3,
) -> Result<Instance, CharacterError> {
    let joint = create(dom, "Motor6D")?;
    set(&joint, "Name", Variant::String(name.to_owned()))?;
    set(&joint, "Part0", Variant::Ref(Some(part0.referent())))?;
    set(&joint, "Part1", Variant::Ref(Some(part1.referent())))?;
    set(&joint, "C0", Variant::CFrame(CFrame::from_position(c0)))?;
    set(&joint, "C1", Variant::CFrame(CFrame::from_position(c1)))?;
    Ok(joint)
}

/// Translates every `BasePart` below `model` by `delta`.
///
/// `BasePart` includes `MeshPart`, which a real avatar rig renders with. The
/// primitive default rig only has `Part` and `WedgePart` parts, so this is a
/// strict superset of the old filter.
fn transform_parts(model: &Instance, delta: CFrame) -> Result<(), CharacterError> {
    for descendant in model.descendants() {
        if !descendant.is_a("BasePart") {
            continue;
        }
        if let Some(Variant::CFrame(cframe)) = descendant.get_property("CFrame") {
            set(&descendant, "CFrame", Variant::CFrame(delta * cframe))?;
        }
    }
    Ok(())
}

/// Moves a built or cloned model's parts so its root lands on `root_cframe`.
pub(crate) fn place_model(
    model: &Instance,
    root: &Instance,
    root_cframe: CFrame,
) -> Result<(), CharacterError> {
    let Some(Variant::CFrame(current)) = root.get_property("CFrame") else {
        return Err(CharacterError::Rejected(
            "the character root has no CFrame".to_owned(),
        ));
    };
    transform_parts(model, root_cframe * current.inverse())
}

/// The standing height of the root centre above the floor.
///
/// R6 counts the leg length plus half the root's height; R15 counts half the
/// root's height. `HipHeight` is added in both cases.
pub(crate) fn root_height(
    rig_type: u32,
    root_size_y: f32,
    hip_height: f32,
    leg_length: f32,
) -> f32 {
    if rig_type == 1 {
        0.5 * root_size_y + hip_height
    } else {
        leg_length + 0.5 * root_size_y + hip_height
    }
}

/// The `Duration` of a `SpawnLocation`, clamped to a non-negative value.
pub(crate) fn spawn_duration(spawn: &Instance, default: i32) -> i32 {
    match spawn.get_property("Duration") {
        Some(Variant::Int32(value)) => value.max(0),
        Some(Variant::Int64(value)) => i32::try_from(value).unwrap_or(default).max(0),
        _ => default,
    }
}

/// Whether a spawn accepts a player's team colour.
pub(crate) fn spawn_team_eligible(spawn: &Instance, player_team: BrickColor) -> bool {
    let neutral = !matches!(spawn.get_property("Neutral"), Some(Variant::Bool(false)));
    if neutral {
        return true;
    }
    match spawn.get_property("TeamColor") {
        Some(Variant::BrickColor(color)) => color == player_team,
        _ => false,
    }
}

/// A `SpawnLocation`'s world frame, size, top-face centre and front yaw.
pub(crate) struct SpawnFrame {
    /// The spawn's own frame.
    pub cframe: CFrame,
    /// The spawn's size.
    pub size: Vector3,
}

impl SpawnFrame {
    /// Reads a spawn's frame and size.
    pub fn new(spawn: &Instance) -> Self {
        let cframe = match spawn.get_property("CFrame") {
            Some(Variant::CFrame(cframe)) => cframe,
            _ => CFrame::IDENTITY,
        };
        let size = match spawn.get_property("Size") {
            Some(Variant::Vector3(size)) => size,
            _ => Vector3::new(5.0, 1.0, 5.0),
        };
        Self { cframe, size }
    }

    /// The centre of the spawn's top face.
    pub fn top(&self) -> Vector3 {
        self.cframe.position() + self.cframe.up_vector() * (self.size.y * 0.5)
    }

    /// The yaw the character faces: the flattened spawn look direction, or
    /// the flattened right direction for a vertical spawn.
    pub fn yaw(&self) -> f32 {
        let mut look = self.cframe.look_vector();
        look.y = 0.0;
        if look.magnitude() <= 1.0e-6 {
            look = self.cframe.right_vector();
            look.y = 0.0;
        }
        if look.magnitude() <= 1.0e-6 {
            return 0.0;
        }
        let look = look.unit();
        (-look.x).atan2(-look.z)
    }

    /// The root frame for a character spread by `(u_x, u_z)` in `[0,1]`.
    pub fn root_frame(
        &self,
        root_height: f32,
        config: &CharacterConfig,
        u_x: f64,
        u_z: f64,
    ) -> CFrame {
        // A one-stud spawn has no spread in the spec vectors; larger spawns
        // spread over their central quarter.
        let half = if self.size.x > 1.0 {
            self.size.x * config.spawn_spread_fraction
        } else {
            0.0
        };
        let depth = if self.size.z > 1.0 {
            self.size.z * config.spawn_spread_fraction
        } else {
            0.0
        };
        let dx = ((u_x as f32) * 2.0 - 1.0) * half;
        let dz = ((u_z as f32) * 2.0 - 1.0) * depth;
        let top = self.top();
        let position = top + self.cframe.right_vector() * dx + self.cframe.look_vector() * dz;
        let position = Vector3::new(
            position.x,
            top.y + root_height + config.spawn_drop,
            position.z,
        );
        CFrame::from_orientation(0.0, self.yaw(), 0.0) + position
    }
}

/// Creates one instance through the loader's constructor path.
pub(crate) fn create(dom: &Dom, class: &str) -> Result<Instance, CharacterError> {
    dom.create_for_load(class).map_err(reject)
}

/// Writes one property on an engine-built instance.
pub(crate) fn set(
    instance: &Instance,
    property: &str,
    value: Variant,
) -> Result<(), CharacterError> {
    instance.load_property(property, value).map_err(reject)
}

/// Maps a tree failure into the character service's error type.
pub(crate) fn reject(error: rbx_dom::DomError) -> CharacterError {
    CharacterError::Rejected(error.to_string())
}

/// Reads a `BrickColor` property, falling back to `White`.
pub(crate) fn brick_color_property(instance: &Instance, property: &str) -> BrickColor {
    match instance.get_property(property) {
        Some(Variant::BrickColor(color)) => color,
        _ => BrickColor::from_name("White").unwrap_or(BrickColor::DEFAULT),
    }
}

/// Fetches the `Workspace` service of a tree.
pub(crate) fn workspace(dom: &Dom) -> Option<Instance> {
    dom.root().find_service("Workspace").ok().flatten()
}

/// The `BasePart` descendants of a model with the requested name.
pub(crate) fn find_part(model: &Instance, name: &str) -> Option<Instance> {
    model
        .descendants()
        .into_iter()
        .find(|descendant| descendant.name() == name && descendant.is_a("BasePart"))
}

/// The first `Humanoid` directly parented to `model`.
pub(crate) fn find_humanoid(model: &Instance) -> Option<Instance> {
    model
        .find_first_child_of_class("Humanoid")
        .filter(|humanoid| humanoid.is_a("Humanoid"))
}

/// The first `BasePart` descendant named `HumanoidRootPart`.
pub(crate) fn find_root(model: &Instance) -> Option<Instance> {
    find_part(model, "HumanoidRootPart")
}
