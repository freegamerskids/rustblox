//! The client default camera is installed before any client script boots.

use player::engine::{self, Session};
use rbx_dom::{Dom, Instance};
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
