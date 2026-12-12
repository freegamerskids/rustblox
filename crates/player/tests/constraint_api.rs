//! End-to-end tests for the constraint, attachment, bone and inverse
//! kinematics members.
//!
//! The fixture is a deterministic place: an anchored base and a free body
//! joined by a stretched `SpringConstraint`, an `Attachment` and a `Bone` with
//! an animated offset, and a three-part arm driven by an `IKControl`. The
//! script prints its observations after two simulation frames, so the physics
//! solver has recorded a constraint impulse by the time it reads one.

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{EnumValue, ProtectedString, Variant};

const SOURCE: &str = r#"
local RunService = game:GetService("RunService")

local base = workspace.Base
local attach = base.BaseAttach
local spring = workspace.Spring

-- Attachment axes: X and Y of the attachment's CFrame, kept orthogonal.
print("axes", attach:GetAxis().X, attach:GetAxis().Y,
    attach:GetSecondaryAxis().X, attach:GetSecondaryAxis().Y)
print("world", attach.WorldPosition.X, attach.WorldPosition.Y, attach.WorldPosition.Z)

attach:SetAxis(Vector3.new(0, 1, 0))
local axis = attach:GetAxis()
local secondary = attach:GetSecondaryAxis()
print("setaxis", math.abs(axis.Y - 1) < 1e-6, math.abs(secondary.Y) < 1e-6,
    math.abs(secondary.Magnitude - 1) < 1e-6,
    math.abs(attach.WorldPosition.Y - 1) < 1e-6)

attach:SetSecondaryAxis(Vector3.new(0, 0, 1))
secondary = attach:GetSecondaryAxis()
print("setsecondary", math.abs(secondary.Z - 1) < 1e-6,
    math.abs(secondary.Magnitude - 1) < 1e-6)

local linked = attach:GetConstraints()
print("constraints", #linked, linked[1] == spring)

-- A bone's rest frame, its animation offset and their combinations.
local bone = base.Bone
local rest = bone.WorldCFrame.Position
local local_pose = bone.TransformedCFrame.Position
local world_pose = bone.TransformedWorldCFrame.Position
print("bone",
    math.abs(rest.X - 10) < 1e-5, math.abs(rest.Y - 2) < 1e-5,
    math.abs(rest.Z) < 1e-5,
    math.abs(local_pose.X - 1) < 1e-5, math.abs(local_pose.Y - 2) < 1e-5,
    math.abs(local_pose.Z) < 1e-5,
    math.abs(world_pose.X - 11) < 1e-5, math.abs(world_pose.Y - 2) < 1e-5,
    math.abs(world_pose.Z) < 1e-5)
local bone_axis = bone:GetAxis()
print("boneaxis", math.abs(bone_axis.Z + 1) < 1e-6,
    math.abs(bone.Transform.Position.Z - 1) < 1e-6)

-- Writing the transformed world frame rewrites the animation offset; the
-- inherited rest world frame does not move.
bone.TransformedWorldCFrame = CFrame.new(12, 3, 0)
local written = bone.TransformedWorldCFrame.Position
print("bonewrite", math.abs(written.X - 12) < 1e-4, math.abs(written.Y - 3) < 1e-4,
    math.abs(written.Z) < 1e-4, math.abs(bone.WorldCFrame.Position.X - 10) < 1e-5)

-- The IK chain resolves through the Motor6D links: two segments.
local ik = workspace.IK
print("ikchain", ik:GetChainCount(), math.abs(ik:GetChainLength() - 4) < 1e-4)
print("ikidentity", ik:GetNodeWorldCFrame(99).Position.Magnitude == 0,
    ik:GetNodeWorldCFrame(0).Position.Magnitude == 0)

local broken = workspace.BrokenIK
print("broken", broken:GetChainCount(), broken:GetChainLength())

-- Give the frame pass and the physics solver two frames, then read what they
-- applied.
for _ = 1, 2 do
    RunService.Heartbeat:Wait()
end

local target = workspace.GoalPart.Goal
local tip = ik:GetNodeWorldCFrame(3).Position
local goal = target.WorldPosition
print("iksolve", math.abs(tip.X - goal.X) < 1e-2, math.abs(tip.Y - goal.Y) < 1e-2,
    math.abs(tip.Z - goal.Z) < 1e-2)
local root = ik:GetNodeWorldCFrame(1).Position
print("ikroot", math.abs(root.X) < 1e-6, math.abs(root.Y) < 1e-6, math.abs(root.Z) < 1e-6)
local elbow = ik:GetNodeLocalCFrame(2).Position
print("iklocal", math.abs(elbow.Magnitude - 2) < 1e-4)
local raw = ik:GetRawFinalTarget()
print("ikraw", math.abs(raw.Position.X - goal.X) < 1e-4,
    math.abs(raw.Position.Y - goal.Y) < 1e-4,
    math.abs(raw.Position.Z - goal.Z) < 1e-4)

local on_base = spring:GetDebugAppliedForce(0)
local on_body = spring:GetDebugAppliedForce(1)
local no_argument = spring:GetDebugAppliedForce()
local unknown = spring:GetDebugAppliedForce(5)
local torque = spring:GetDebugAppliedTorque(0)
print("force", on_base.Y > 0, on_body.Y < 0, math.abs(on_base.Y + on_body.Y) < 1e-2,
    no_argument.Y == on_base.Y, unknown.Magnitude == 0)
print("torque", math.abs(torque.Magnitude) < 1e-3)
"#;

const EXPECTED: [&str; 17] = [
    "axes 1 0 0 1",
    "world 10 1 0",
    "setaxis true true true true",
    "setsecondary true true",
    "constraints 1 true",
    "bone true true true true true true true true true",
    "boneaxis true true",
    "bonewrite true true true true",
    "ikchain 2 true",
    "ikidentity true true",
    "broken 0 0",
    "iksolve true true true",
    "ikroot true true true",
    "iklocal true",
    "ikraw true true true",
    "force true true true true true",
    "torque true",
];

fn build_place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let workspace = root
        .get_service("Workspace")
        .expect("create Workspace")
        .expect("Workspace is a service");
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");

    let base = make_part(&dom, &workspace, "Base", CFrame::new(10.0, 0.0, 0.0));
    let base_attach = make_attachment(&dom, &base, "BaseAttach", CFrame::new(0.0, 1.0, 0.0));
    let body = make_movable_part(&dom, &workspace, "Body", CFrame::new(10.0, 7.0, 0.0));
    let body_attach = make_attachment(&dom, &body, "BodyAttach", CFrame::new(0.0, -1.0, 0.0));

    let spring = dom
        .new_instance_with_parent("SpringConstraint", Some(&workspace))
        .expect("create SpringConstraint");
    spring.set_name("Spring").expect("name Spring");
    set(
        &spring,
        "Attachment0",
        Variant::Ref(Some(base_attach.referent())),
    );
    set(
        &spring,
        "Attachment1",
        Variant::Ref(Some(body_attach.referent())),
    );
    set(&spring, "FreeLength", Variant::Float32(2.0));
    set(&spring, "Stiffness", Variant::Float32(100.0));
    set(&spring, "Damping", Variant::Float32(0.0));
    set(&spring, "MaxForce", Variant::Float32(1.0e9));

    // A bone whose rest frame sits two studs up and whose animated offset
    // moves it one stud along its own X axis.
    let bone = dom
        .new_instance_with_parent("Bone", Some(&base))
        .expect("create Bone");
    bone.set_name("Bone").expect("name Bone");
    set(
        &bone,
        "CFrame",
        Variant::CFrame(
            CFrame::new(0.0, 2.0, 0.0) * CFrame::from_axis_angle(Vector3::Y_AXIS, 1.5707964),
        ),
    );
    set(
        &bone,
        "Transform",
        Variant::CFrame(CFrame::new(0.0, 0.0, 1.0)),
    );

    build_ik(&dom, &workspace);
    make_script(&dom, &service, "ConstraintProbe", SOURCE);
    dom
}

/// A three-part arm linked by two `Motor6D` joints, plus its target and a
/// control without the required properties.
fn build_ik(dom: &Dom, workspace: &Instance) {
    let upper = make_part(dom, workspace, "UpperArm", CFrame::new(0.0, 0.0, 0.0));
    let lower = make_part(dom, workspace, "LowerArm", CFrame::new(0.0, 2.0, 0.0));
    let hand = make_part(dom, workspace, "Hand", CFrame::new(0.0, 4.0, 0.0));
    let shoulder = dom
        .new_instance_with_parent("Motor6D", Some(&upper))
        .expect("create Motor6D");
    shoulder.set_name("Shoulder").expect("name Shoulder");
    set(&shoulder, "Part0", Variant::Ref(Some(upper.referent())));
    set(&shoulder, "Part1", Variant::Ref(Some(lower.referent())));
    let elbow = dom
        .new_instance_with_parent("Motor6D", Some(&lower))
        .expect("create Motor6D");
    elbow.set_name("Elbow").expect("name Elbow");
    set(&elbow, "Part0", Variant::Ref(Some(lower.referent())));
    set(&elbow, "Part1", Variant::Ref(Some(hand.referent())));

    let goal_part = make_part(dom, workspace, "GoalPart", CFrame::new(2.0, 2.5, 0.0));
    let goal = make_attachment(dom, &goal_part, "Goal", CFrame::IDENTITY);

    let control = dom
        .new_instance_with_parent("IKControl", Some(workspace))
        .expect("create IKControl");
    control.set_name("IK").expect("name IK");
    set(&control, "ChainRoot", Variant::Ref(Some(upper.referent())));
    set(&control, "EndEffector", Variant::Ref(Some(hand.referent())));
    set(&control, "Target", Variant::Ref(Some(goal.referent())));
    set(&control, "Type", Variant::Enum(EnumValue(1)));
    set(&control, "Weight", Variant::Float32(1.0));
    set(&control, "SmoothTime", Variant::Float32(0.0));

    let broken = dom
        .new_instance_with_parent("IKControl", Some(workspace))
        .expect("create IKControl");
    broken.set_name("BrokenIK").expect("name BrokenIK");
}

fn make_part(dom: &Dom, parent: &Instance, name: &str, cframe: CFrame) -> Instance {
    let part = make_movable_part(dom, parent, name, cframe);
    set(&part, "Anchored", Variant::Bool(true));
    part
}

fn make_movable_part(dom: &Dom, parent: &Instance, name: &str, cframe: CFrame) -> Instance {
    let part = dom
        .new_instance_with_parent("Part", Some(parent))
        .expect("create Part");
    part.set_name(name).expect("name Part");
    set(&part, "Size", Variant::Vector3(Vector3::new(1.0, 1.0, 1.0)));
    set(&part, "CFrame", Variant::CFrame(cframe));
    set(&part, "Material", Variant::Enum(EnumValue(256)));
    part
}

fn make_attachment(dom: &Dom, parent: &Instance, name: &str, cframe: CFrame) -> Instance {
    let attachment = dom
        .new_instance_with_parent("Attachment", Some(parent))
        .expect("create Attachment");
    attachment.set_name(name).expect("name Attachment");
    set(&attachment, "CFrame", Variant::CFrame(cframe));
    attachment
}

fn make_script(dom: &Dom, parent: &Instance, name: &str, source: &str) {
    let script = dom
        .new_instance_with_parent("Script", Some(parent))
        .expect("create Script");
    script.set_name(name).expect("name Script");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .set_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn run(frames: u64) -> Vec<String> {
    let mut engine = Engine::new(build_place(), ScriptContextKind::Server).expect("script host");
    engine.run(frames, 1.0 / 60.0);
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
    engine
        .output()
        .into_iter()
        .map(|record| {
            assert_eq!(
                record.kind,
                OutputKind::Print,
                "unexpected warn: {}",
                record.text
            );
            record.text
        })
        .collect()
}

#[test]
fn attachment_bone_and_ik_members_have_engine_behaviour() {
    let output = run(3);
    assert_eq!(output, EXPECTED);
}

/// The physics read-backs need simulation frames; the settled lines show the
/// spring still stretching the pair together.
#[test]
fn constraint_debug_force_reports_the_solver_impulse() {
    let output = run(3);
    let force = output
        .iter()
        .find(|line| line.starts_with("force "))
        .expect("force line");
    assert_eq!(force, "force true true true true true");
    let torque = output
        .iter()
        .find(|line| line.starts_with("torque "))
        .expect("torque line");
    assert_eq!(torque, "torque true");
}
