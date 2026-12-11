//! Transform properties are live views of the authoritative `CFrame`.
//!
//! `BasePart.Position`/`Orientation`/`Rotation`, the `Attachment` (and
//! `Bone`) locals and the `Camera` aliases all derive from `CFrame`; a write
//! changes only the `CFrame`, so the render frame input and the physics mirror
//! observe the same single transform update.

use player::engine::{self, Engine, SceneSettings, Session};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn service(dom: &Dom, class: &str) -> Instance {
    dom.root()
        .get_service(class)
        .unwrap_or_else(|error| panic!("create {class}: {error}"))
        .unwrap_or_else(|| panic!("{class} is a service"))
}

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    instance
        .set_name(name)
        .unwrap_or_else(|error| panic!("name {class} {name}: {error}"));
    instance
}

fn set(instance: &Instance, name: &str, value: Variant) {
    instance
        .set_property(name, value)
        .unwrap_or_else(|error| panic!("set {name} on {}: {error}", instance.name()));
}

fn make_script(dom: &Dom, parent: &Instance, name: &str, class: &str, source: &str) {
    let script = make(dom, class, parent, name);
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .unwrap_or_else(|error| panic!("source for {name}: {error}"));
}

fn cframe_of(instance: &Instance) -> CFrame {
    match instance.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        other => panic!("CFrame of {}: {other:?}", instance.name()),
    }
}

fn vector_of(instance: &Instance, name: &str) -> Vector3 {
    match instance.get_property(name) {
        Some(Variant::Vector3(vector)) => vector,
        other => panic!("{name} of {}: {other:?}", instance.name()),
    }
}

/// A server place with one anchored part at `cframe` and one `Script`.
fn server_place(source: &str, cframe: CFrame) -> (Dom, Instance) {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
    let part = make(&dom, "Part", &workspace, "Body");
    set(&part, "Anchored", Variant::Bool(true));
    set(&part, "CFrame", Variant::CFrame(cframe));
    let scripts = service(&dom, "ServerScriptService");
    make_script(&dom, &scripts, "Probe", "Script", source);
    (dom, part)
}

fn run_server(dom: Dom, frames: u64) -> Engine {
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.run(frames, DT);
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
    engine
}

fn output_lines(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

fn assert_near(actual: f32, expected: f32, tolerance: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: {actual} != {expected}"
    );
}

/// Compares all twelve CFrame components within `tolerance`.
fn assert_cframe_near(actual: CFrame, expected: CFrame, tolerance: f32, label: &str) {
    let actual = actual.get_components();
    let expected = expected.get_components();
    for (index, (left, right)) in actual.iter().zip(expected.iter()).enumerate() {
        assert!(
            (left - right).abs() <= tolerance,
            "{label}: component {index} is {left}, expected {right}"
        );
    }
}

const POSITION_WRITE: &str = r#"
local part = workspace.Body
part.Position = Vector3.new(10, 5, -2)
print("position", part.Position.X, part.Position.Y, part.Position.Z)
"#;

#[test]
fn position_write_moves_the_part_in_the_frame_input_and_physics_world() {
    let (dom, part) = server_place(POSITION_WRITE, CFrame::new(0.0, 0.0, 0.0));
    let mut engine = run_server(dom, 2);

    let lines = output_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line == "position 10 5 -2"),
        "missing the script read in {lines:?}"
    );

    let target = Vector3::new(10.0, 5.0, -2.0);
    let cframe = cframe_of(&part);
    assert_eq!(cframe.position(), target, "the tree stores the new CFrame");
    assert_eq!(
        cframe.rotation(),
        CFrame::IDENTITY.rotation(),
        "a Position write keeps the rotation"
    );

    let settings = SceneSettings::default();
    let input = engine.build_frame_input(&settings);
    let rendered = input
        .scene
        .parts
        .iter()
        .find(|scene_part| scene_part.id.0 == part.referent().get())
        .expect("the part is in the frame input");
    assert_eq!(
        rendered.cframe.position(),
        target,
        "the next frame input renders the part at its written Position"
    );

    let (initial, later) = {
        let provider = engine.physics();
        let provider = provider.borrow();
        let id = provider
            .part_id(part.referent())
            .expect("the part is mirrored");
        let world_part = provider.world().part(id).expect("the world part exists");
        let initial = world_part.cframe();
        drop(provider);
        engine.advance(DT);
        let provider = engine.physics();
        let provider = provider.borrow();
        let id = provider
            .part_id(part.referent())
            .expect("the part stays mirrored");
        let world_part = provider.world().part(id).expect("the world part exists");
        (initial, world_part.cframe())
    };
    assert_eq!(
        initial.position(),
        target,
        "the physics mirror observes the written Position"
    );
    assert_eq!(
        later, initial,
        "the mirror does not echo a second transform after the write"
    );
    assert_eq!(
        cframe_of(&part).position(),
        target,
        "the tree keeps the written transform across frames"
    );
}

const ORIENTATION_WRITE: &str = r#"
local part = workspace.Body
part.Orientation = Vector3.new(30, 45, 60)
print("orientation", math.abs(part.Orientation.X - 30) < 1e-2,
    math.abs(part.Orientation.Y - 45) < 1e-2,
    math.abs(part.Orientation.Z - 60) < 1e-2)
"#;

#[test]
fn orientation_write_rotates_the_part_and_keeps_its_position() {
    let start = CFrame::new(4.0, 6.0, 8.0);
    let (dom, part) = server_place(ORIENTATION_WRITE, start);
    let mut engine = run_server(dom, 2);

    let lines = output_lines(&mut engine);
    assert!(
        lines
            .iter()
            .any(|line| line == "orientation true true true"),
        "missing the script read in {lines:?}"
    );

    let expected = CFrame::from_orientation(
        30.0_f32.to_radians(),
        45.0_f32.to_radians(),
        60.0_f32.to_radians(),
    ) + Vector3::new(4.0, 6.0, 8.0);
    let actual = cframe_of(&part);
    assert_cframe_near(
        actual,
        expected,
        1.0e-5,
        "the Orientation write uses the YXZ (ToOrientation) rotation order",
    );
    assert_eq!(
        actual.position(),
        start.position(),
        "an Orientation write keeps the position"
    );
}

const ROTATION_WRITE: &str = r#"
local part = workspace.Body
part.Rotation = Vector3.new(30, 45, 60)
print("rotation", math.abs(part.Rotation.X - 30) < 1e-2,
    math.abs(part.Rotation.Y - 45) < 1e-2,
    math.abs(part.Rotation.Z - 60) < 1e-2)
"#;

#[test]
fn rotation_write_uses_the_xyz_euler_order() {
    let start = CFrame::new(-2.0, 3.0, 1.0);
    let (dom, part) = server_place(ROTATION_WRITE, start);
    let mut engine = run_server(dom, 2);

    let lines = output_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line == "rotation true true true"),
        "missing the script read in {lines:?}"
    );

    let expected = CFrame::from_euler_angles_xyz(
        30.0_f32.to_radians(),
        45.0_f32.to_radians(),
        60.0_f32.to_radians(),
    ) + Vector3::new(-2.0, 3.0, 1.0);
    let actual = cframe_of(&part);
    assert_cframe_near(
        actual,
        expected,
        1.0e-5,
        "the Rotation write uses the XYZ (CFrame.Angles) rotation order",
    );
    assert_eq!(actual.position(), start.position());
}

const CFRAME_WRITE: &str = r#"
local part = workspace.Body
part.CFrame = CFrame.new(3, 4, 5) * CFrame.Angles(0, math.rad(45), 0)
print("position", part.Position.X, part.Position.Y, part.Position.Z)
print("orientation", math.abs(part.Orientation.Y - 45) < 1e-3)
print("rotation", math.abs(part.Rotation.Y - 45) < 1e-3)
"#;

#[test]
fn cframe_write_updates_the_position_and_orientation_reads() {
    let (dom, part) = server_place(CFRAME_WRITE, CFrame::IDENTITY);
    let mut engine = run_server(dom, 2);

    let lines = output_lines(&mut engine);
    for expected in ["position 3 4 5", "orientation true", "rotation true"] {
        assert!(
            lines.iter().any(|line| line == expected),
            "missing {expected:?} in {lines:?}"
        );
    }

    let cframe = cframe_of(&part);
    assert_eq!(cframe.position(), Vector3::new(3.0, 4.0, 5.0));
    assert_near(
        cframe.look_vector().x,
        -45.0_f32.to_radians().sin(),
        1.0e-6,
        "the CFrame write rotates the part",
    );
}

const POSITION_ROUND_TRIP: &str = r#"
local part = workspace.Body
local target = Vector3.new(1.25, -3.5, 7.75)
part.Position = target
local read = part.Position
print("read", read.X == target.X, read.Y == target.Y, read.Z == target.Z)
part.Position = read
print("stable", part.Position.X == target.X, part.Position.Y == target.Y,
    part.Position.Z == target.Z)
"#;

#[test]
fn position_reads_are_a_stable_round_trip() {
    let (dom, _) = server_place(POSITION_ROUND_TRIP, CFrame::IDENTITY);
    let mut engine = run_server(dom, 2);

    let lines = output_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line == "read true true true"),
        "the first read differs from the written Position: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line == "stable true true true"),
        "a second write of the read value moved the part: {lines:?}"
    );
}

const ATTACHMENT_ROUND_TRIP: &str = r#"
local attachment = workspace.Body.Attachment
local target = Vector3.new(1.5, -2.25, 3.75)
attachment.Position = target
local read = attachment.Position
print("position", read.X == target.X, read.Y == target.Y, read.Z == target.Z)
print("cframe_position", math.abs(attachment.CFrame.Position.X - 1.5) < 1e-6,
    math.abs(attachment.CFrame.Position.Y + 2.25) < 1e-6,
    math.abs(attachment.CFrame.Position.Z - 3.75) < 1e-6)
attachment.Orientation = Vector3.new(0, 90, 0)
print("orientation", math.abs(attachment.Orientation.Y - 90) < 1e-3)
print("kept_position", math.abs(attachment.CFrame.Position.X - 1.5) < 1e-6,
    math.abs(attachment.CFrame.Position.Y + 2.25) < 1e-6,
    math.abs(attachment.CFrame.Position.Z - 3.75) < 1e-6)
"#;

#[test]
fn attachment_position_and_orientation_round_trip_through_cframe() {
    let (dom, part) = server_place(ATTACHMENT_ROUND_TRIP, CFrame::new(4.0, 6.0, 8.0));
    let attachment = make(&dom, "Attachment", &part, "Attachment");
    let mut engine = run_server(dom, 2);

    let lines = output_lines(&mut engine);
    for expected in [
        "position true true true",
        "cframe_position true true true",
        "orientation true",
        "kept_position true true true",
    ] {
        assert!(
            lines.iter().any(|line| line == expected),
            "missing {expected:?} in {lines:?}"
        );
    }

    let expected =
        CFrame::from_orientation(0.0, 90.0_f32.to_radians(), 0.0) + Vector3::new(1.5, -2.25, 3.75);
    let actual = cframe_of(&attachment);
    assert_eq!(actual.get_components(), expected.get_components());
    assert_eq!(
        vector_of(&attachment, "Position"),
        Vector3::new(0.0, 0.0, 0.0),
        "the stale stored alias is ignored"
    );
}

/// A client place with one `LocalScript` and a default current camera.
fn camera_session(source: &str) -> Session {
    let dom = Dom::new(engine::PlaceClasses::default());
    let starter_player = service(&dom, "StarterPlayer");
    let starter_scripts = make(
        &dom,
        "StarterPlayerScripts",
        &starter_player,
        "StarterPlayerScripts",
    );
    make_script(&dom, &starter_scripts, "Probe", "LocalScript", source);
    Session::new(dom, 1, DT).expect("session")
}

const CAMERA_POSITION_WRITE: &str = r#"
local camera = workspace.CurrentCamera
camera.CameraType = Enum.CameraType.Scriptable
camera.Position = Vector3.new(5, 6, 7)
print("camera", camera.CFrame.Position.X, camera.CFrame.Position.Y,
    camera.CFrame.Position.Z)
print("read", camera.Position.X, camera.Position.Y, camera.Position.Z)
"#;

#[test]
fn camera_position_write_updates_its_cframe() {
    let mut session = camera_session(CAMERA_POSITION_WRITE);
    for _ in 0..5 {
        session.advance();
    }
    let lines: Vec<String> = session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect();
    for expected in ["camera 5 6 7", "read 5 6 7"] {
        assert!(
            lines.iter().any(|line| line == expected),
            "missing {expected:?} in {lines:?}"
        );
    }
    assert!(
        session.take_errors().is_empty(),
        "the camera script raised an error"
    );

    let client = session.client_mut(0).expect("client 1");
    let dom = client.context().dom();
    let workspace = service(&dom, "Workspace");
    let camera = match workspace.get_property("CurrentCamera") {
        Some(Variant::Ref(Some(referent))) => dom.instance(referent).expect("current camera"),
        other => panic!("CurrentCamera = {other:?}"),
    };
    assert_eq!(cframe_of(&camera).position(), Vector3::new(5.0, 6.0, 7.0));

    let settings = SceneSettings::default();
    let input = client.build_frame_input(&settings);
    let rendered = input.camera.expect("the frame input carries a camera");
    assert_eq!(
        rendered.cframe.position(),
        Vector3::new(5.0, 6.0, 7.0),
        "the renderer uses the Camera.CFrame the Position write produced"
    );
}

const BONE_WRITE: &str = r#"
local bone = workspace.Body.Bone
bone.Position = Vector3.new(2, 3, 4)
print("bone", bone.Position.X, bone.Position.Y, bone.Position.Z)
"#;

#[test]
fn bone_inherits_the_attachment_transform_views() {
    let (dom, part) = server_place(BONE_WRITE, CFrame::new(4.0, 6.0, 8.0));
    let bone = make(&dom, "Bone", &part, "Bone");
    let mut engine = run_server(dom, 2);

    let lines = output_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line == "bone 2 3 4"),
        "missing the bone read in {lines:?}"
    );
    assert_eq!(
        cframe_of(&bone).position(),
        Vector3::new(2.0, 3.0, 4.0),
        "Bone inherits the Attachment Position view"
    );
}

#[test]
fn mesh_part_inherits_the_base_part_transform_views() {
    const SOURCE: &str = r#"
local part = workspace.Mesh
part.Position = Vector3.new(-4, 2, 9)
print("mesh", part.Position.X, part.Position.Y, part.Position.Z)
"#;
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
    let part = make(&dom, "MeshPart", &workspace, "Mesh");
    set(&part, "Anchored", Variant::Bool(true));
    set(&part, "CFrame", Variant::CFrame(CFrame::IDENTITY));
    let scripts = service(&dom, "ServerScriptService");
    make_script(&dom, &scripts, "Probe", "Script", SOURCE);
    let mut engine = run_server(dom, 2);

    let lines = output_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line == "mesh -4 2 9"),
        "missing the mesh read in {lines:?}"
    );
    assert_eq!(
        cframe_of(&part).position(),
        Vector3::new(-4.0, 2.0, 9.0),
        "MeshPart inherits the BasePart Position view"
    );
}
