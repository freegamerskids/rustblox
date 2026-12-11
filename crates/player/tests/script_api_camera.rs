//! The client default camera is installed before any client script boots.

use player::engine::{self, SceneSettings, Session};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector2, Vector3};
use rbx_render::Viewport as RenderViewport;
use rbx_variant::{EnumValue, ProtectedString, Variant};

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

fn make_script(dom: &Dom, parent: &Instance, name: &str, class: &str, source: &str) {
    let script = make(dom, class, parent, name);
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .unwrap_or_else(|error| panic!("source for {name}: {error}"));
}

/// The first script line must see the current camera.
const CAMERA_SCRIPT: &str = r#"
local camera = workspace.CurrentCamera
print("camera", camera ~= nil, camera and camera.ClassName == "Camera",
    camera ~= nil and typeof(camera) == "Instance")
print("parent", camera ~= nil and camera.Parent == workspace)
"#;

#[test]
fn client_scripts_see_the_current_camera_on_their_first_line() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let starter_player = service(&dom, "StarterPlayer");
    let starter_scripts = make(
        &dom,
        "StarterPlayerScripts",
        &starter_player,
        "StarterPlayerScripts",
    );
    make_script(
        &dom,
        &starter_scripts,
        "CameraProbe",
        "LocalScript",
        CAMERA_SCRIPT,
    );

    let mut session = Session::new(dom, 1, DT).expect("session");
    session.advance();

    let lines: Vec<String> = session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect();
    for expected in ["camera true true true", "parent true"] {
        assert!(
            lines.iter().any(|line| line == expected),
            "missing {expected:?} in {lines:?}"
        );
    }
    assert!(
        session.take_errors().is_empty(),
        "the camera probe raised an error"
    );

    let dom = session.client(0).expect("client 1").context().dom();
    let workspace = dom
        .root()
        .find_service("Workspace")
        .expect("workspace lookup")
        .expect("Workspace service");
    let camera = match workspace.get_property("CurrentCamera") {
        Some(Variant::Ref(Some(referent))) => dom.instance(referent).expect("camera instance"),
        other => panic!("CurrentCamera is not set: {other:?}"),
    };
    assert_eq!(camera.class_name(), "Camera");
    assert_eq!(
        camera.parent().map(|parent| parent.referent()),
        Some(workspace.referent())
    );
    let cameras: Vec<Instance> = workspace
        .children()
        .into_iter()
        .filter(|child| child.class_name() == "Camera")
        .collect();
    assert_eq!(cameras.len(), 1, "exactly one default camera");
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

/// A place with a spawn location and one client `LocalScript`.
fn script_session(source: &str) -> Session {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
    let spawn = make(&dom, "SpawnLocation", &workspace, "Spawn");
    set(&spawn, "Neutral", Variant::Bool(true));
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.5, 0.0)),
    );
    let starter_player = service(&dom, "StarterPlayer");
    let starter_scripts = make(
        &dom,
        "StarterPlayerScripts",
        &starter_player,
        "StarterPlayerScripts",
    );
    make_script(&dom, &starter_scripts, "CameraProbe", "LocalScript", source);
    Session::new(dom, 1, DT).expect("session")
}

fn current_camera(dom: &Dom) -> Instance {
    let workspace = dom
        .root()
        .find_service("Workspace")
        .expect("workspace lookup")
        .expect("Workspace service");
    let referent = match workspace.get_property("CurrentCamera") {
        Some(Variant::Ref(Some(referent))) => referent,
        other => panic!("CurrentCamera = {other:?}"),
    };
    dom.instance(referent).expect("current camera instance")
}

fn camera_cframe(camera: &Instance) -> CFrame {
    match camera.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        other => panic!("Camera.CFrame = {other:?}"),
    }
}

fn camera_type(camera: &Instance) -> u32 {
    match camera.get_property("CameraType") {
        Some(Variant::Enum(value)) => value.0,
        other => panic!("Camera.CameraType = {other:?}"),
    }
}

fn assert_position(actual: Vector3, expected: Vector3, tolerance: f32, label: &str) {
    assert!(
        (actual - expected).magnitude() <= tolerance,
        "{label}: {actual:?} != {expected:?}"
    );
}

fn output_lines(session: &mut Session) -> Vec<String> {
    session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

const SCRIPTABLE_CAMERA: &str = r#"
local camera = workspace.CurrentCamera
camera.CameraType = Enum.CameraType.Scriptable
camera.CFrame = CFrame.lookAt(Vector3.new(100, 50, 100), Vector3.new(0, 0, 0))
print("scriptable", camera.CameraType == Enum.CameraType.Scriptable)
"#;

#[test]
fn a_scriptable_camera_write_reaches_the_render_snapshot() {
    let mut session = script_session(SCRIPTABLE_CAMERA);
    for _ in 0..5 {
        session.advance();
    }
    let lines = output_lines(&mut session);
    assert!(
        lines.iter().any(|line| line == "scriptable true"),
        "missing the script confirmation in {lines:?}"
    );
    assert!(
        session.take_errors().is_empty(),
        "the camera script raised an error"
    );

    let client = session.client_mut(0).expect("client 1");
    let dom = client.context().dom();
    let camera = current_camera(&dom);
    assert_eq!(
        camera_type(&camera),
        6,
        "the script's Scriptable choice must survive the character spawn"
    );
    let scripted = camera_cframe(&camera);
    assert_position(
        scripted.position(),
        Vector3::new(100.0, 50.0, 100.0),
        1.0e-4,
        "scripted camera position",
    );
    // The character spawned, and the controller retargeted the subject while
    // leaving the camera type alone.
    assert!(
        matches!(
            camera.get_property("CameraSubject"),
            Some(Variant::Ref(Some(_)))
        ),
        "the default controller still installs the character subject"
    );

    let settings = SceneSettings {
        viewport: RenderViewport::new(Vector2::new(800.0, 600.0)),
        ..SceneSettings::default()
    };
    let input = client.build_frame_input(&settings);
    let render_camera = input.camera.expect("the frame input carries a camera");
    assert_position(
        render_camera.cframe.position(),
        Vector3::new(100.0, 50.0, 100.0),
        1.0e-4,
        "render snapshot camera position",
    );
    assert_position(
        render_camera.cframe.look_vector(),
        scripted.look_vector(),
        1.0e-5,
        "render snapshot camera orientation",
    );
}

const RESUMING_CAMERA: &str = r#"
local camera = workspace.CurrentCamera
camera.CameraType = Enum.CameraType.Scriptable
camera.CFrame = CFrame.lookAt(Vector3.new(100, 50, 100), Vector3.new(0, 0, 0))
task.wait(0.2)
camera.CameraType = Enum.CameraType.Custom
print("resumed", camera.CameraType == Enum.CameraType.Custom)
"#;

#[test]
fn returning_to_custom_resumes_the_default_follow_camera() {
    let mut session = script_session(RESUMING_CAMERA);
    for _ in 0..40 {
        session.advance();
    }
    let lines = output_lines(&mut session);
    assert!(
        lines.iter().any(|line| line == "resumed true"),
        "missing the script confirmation in {lines:?}"
    );
    assert!(
        session.take_errors().is_empty(),
        "the camera script raised an error"
    );

    let client = session.client_mut(0).expect("client 1");
    let dom = client.context().dom();
    let camera = current_camera(&dom);
    assert_eq!(camera_type(&camera), 5, "Custom is the default follow mode");
    let following = camera_cframe(&camera);
    assert!(
        (following.position() - Vector3::new(100.0, 50.0, 100.0)).magnitude() > 1.0,
        "the controller must have written a follow CFrame, not kept the scripted one"
    );
    let character = {
        let players = dom
            .root()
            .find_service("Players")
            .expect("Players lookup")
            .expect("Players service");
        players
            .children()
            .into_iter()
            .find(|child| child.class_name() == "Player")
            .and_then(|player| match player.get_property("Character") {
                Some(Variant::Ref(Some(referent))) => dom.instance(referent),
                _ => None,
            })
            .expect("the local character spawned")
    };
    let root = character
        .find_first_child("HumanoidRootPart", false)
        .expect("HumanoidRootPart");
    let root_cframe = match root.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        other => panic!("root CFrame = {other:?}"),
    };
    let focus = root_cframe.position() + Vector3::new(0.0, 1.5, 0.0);
    assert_position(
        following.position(),
        focus + Vector3::new(0.0, 0.0, 12.5),
        0.2,
        "follow camera position",
    );
}

const PROJECTION_CAMERA: &str = r#"
local camera = workspace.CurrentCamera
local point = Vector3.new(4, 3, -10)
local viewport, viewportOn = camera:WorldToViewportPoint(point)
print(string.format("viewport %.4f %.4f %.4f %s", viewport.X, viewport.Y,
    viewport.Z, tostring(viewportOn)))
local screen, screenOn = camera:WorldToScreenPoint(point)
print(string.format("screen %.4f %.4f %.4f %s", screen.X, screen.Y,
    screen.Z, tostring(screenOn)))
local ray = camera:ViewportPointToRay(600, 300, 10)
print(string.format("ray %.6f %.6f %.6f %.6f %.6f %.6f",
    ray.Origin.X, ray.Origin.Y, ray.Origin.Z,
    ray.Direction.X, ray.Direction.Y, ray.Direction.Z))
local back, backOn = camera:WorldToViewportPoint(ray.Origin)
print(string.format("roundtrip %.4f %.4f %.4f %s", back.X, back.Y, back.Z,
    tostring(backOn)))
local screenRay = camera:ScreenPointToRay(600, 340, 10)
print(string.format("screenray %.6f %.6f %.6f %.6f %.6f %.6f",
    screenRay.Origin.X, screenRay.Origin.Y, screenRay.Origin.Z,
    screenRay.Direction.X, screenRay.Direction.Y, screenRay.Direction.Z))
print(string.format("viewportSize %.1f %.1f", camera.ViewportSize.X,
    camera.ViewportSize.Y))
local rejected = pcall(function()
    camera.ViewportSize = Vector2.new(1, 1)
end)
print("viewportWriteRejected", not rejected)
camera.FieldOfView = 200
print(string.format("fovHigh %.1f", camera.FieldOfView))
camera.FieldOfView = 0
print(string.format("fovLow %.1f", camera.FieldOfView))
"#;

#[test]
fn camera_projection_methods_match_the_spec_vectors() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
    let camera = make(&dom, "Camera", &workspace, "Camera");
    set(&camera, "CameraType", Variant::Enum(EnumValue(6)));
    set(&camera, "CFrame", Variant::CFrame(CFrame::IDENTITY));
    set(&camera, "FieldOfView", Variant::Float32(90.0));
    set(
        &camera,
        "ViewportSize",
        Variant::Vector2(Vector2::new(800.0, 600.0)),
    );
    set(
        &workspace,
        "CurrentCamera",
        Variant::Ref(Some(camera.referent())),
    );
    let probe_folder = make(&dom, "Folder", &workspace, "PlayerScripts");
    make_script(
        &dom,
        &probe_folder,
        "ProjectionProbe",
        "LocalScript",
        PROJECTION_CAMERA,
    );

    let mut engine =
        engine::Engine::new(dom, rbx_script::ScriptContextKind::Client).expect("engine");
    engine
        .set_client_size(Vector2::new(800.0, 600.0))
        .expect("client viewport");
    engine.boot();
    let lines: Vec<String> = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert!(engine.take_errors().is_empty(), "the camera probe raised");
    let line = |prefix: &str| {
        lines
            .iter()
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing {prefix:?} in {lines:?}"))
            .clone()
    };
    let check = |actual: &str, expected: &str| {
        let actual: Vec<f32> = actual
            .split_whitespace()
            .filter_map(|part| part.parse().ok())
            .collect();
        let expected: Vec<f32> = expected
            .split_whitespace()
            .filter_map(|part| part.parse().ok())
            .collect();
        assert_eq!(actual.len(), expected.len(), "{actual:?} != {expected:?}");
        for (a, e) in actual.iter().zip(&expected) {
            assert!((a - e).abs() <= 2.0e-4, "{actual:?} != {expected:?}");
        }
    };
    check(
        &line("viewport").replace("viewport ", ""),
        "520 210 10 true",
    );
    check(&line("screen").replace("screen ", ""), "520 170 10 true");
    check(
        &line("ray").replace("ray ", ""),
        "5.547002 0 -8.320503 0.554700 0 -0.832050",
    );
    assert_eq!(line("roundtrip"), "roundtrip 600.0000 300.0000 8.3205 true");
    let screen_ray = line("screenray");
    let viewport_ray = line("ray");
    assert_eq!(screen_ray, viewport_ray.replace("ray ", "screenray "));
    assert_eq!(line("viewportSize"), "viewportSize 800.0 600.0");
    assert_eq!(line("viewportWriteRejected"), "viewportWriteRejected true");
    assert_eq!(line("fovHigh"), "fovHigh 120.0");
    assert_eq!(line("fovLow"), "fovLow 1.0");
}
