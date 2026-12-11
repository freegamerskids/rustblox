//! End-to-end simulation tests through `player::engine` and `player run`.
//!
//! Each test builds a small place, drives the engine frame loop and asserts the
//! tree-visible result: a dropped block resting on an anchored baseplate, one
//! `Touched` dispatch, a motorised hinge, gravity and velocity changes, an
//! impulse, and the fall plane. The last test serializes a place to `rbxlx` and
//! runs it through the `player` binary.

use std::process::{Command, Output};

use player::engine::{self, Engine, Session};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_script::ScriptContextKind;
use rbx_variant::{EnumValue, ProtectedString, Variant};

/// One scheduler frame at the default 60 Hz target: four worldsteps.
const DT: f64 = 1.0 / 60.0;

fn engine(dom: Dom) -> Engine {
    Engine::new(dom, ScriptContextKind::Server).expect("script host")
}

fn workspace(dom: &Dom) -> Instance {
    dom.root()
        .get_service("Workspace")
        .expect("create Workspace")
        .expect("Workspace is a service")
}

fn service(dom: &Dom, name: &str) -> Instance {
    dom.root()
        .get_service(name)
        .unwrap_or_else(|error| panic!("create {name}: {error}"))
        .unwrap_or_else(|| panic!("{name} is a service"))
}

fn make_part(
    dom: &Dom,
    parent: &Instance,
    name: &str,
    size: Vector3,
    cframe: CFrame,
    anchored: bool,
) -> Instance {
    let part = dom
        .new_instance_with_parent("Part", Some(parent))
        .expect("create Part");
    part.set_name(name).expect("name Part");
    set(&part, "Size", Variant::Vector3(size));
    set(&part, "CFrame", Variant::CFrame(cframe));
    set(&part, "Anchored", Variant::Bool(anchored));
    part
}

/// Sets zero elasticity so a dropped block makes one exact contact and rests
/// without the bounce that Plastic's blended elasticity would produce.
fn inelastic(part: &Instance) {
    set(
        part,
        "CustomPhysicalProperties",
        Variant::PhysicalProperties(Some(rbx_variant::CustomPhysicalProperties {
            density: 0.7,
            friction: 0.3,
            elasticity: 0.0,
            friction_weight: 1.0,
            elasticity_weight: 1.0,
            acoustic_absorption: 1.0,
        })),
    );
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .set_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn cframe_of(instance: &Instance) -> CFrame {
    match instance.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        other => panic!("CFrame of {}: {other:?}", instance.name()),
    }
}

fn vector_of(instance: &Instance, property: &str) -> Vector3 {
    match instance.get_property(property) {
        Some(Variant::Vector3(vector)) => vector,
        None => Vector3::ZERO,
        other => panic!("{property} of {}: {other:?}", instance.name()),
    }
}

/// The scene of physics.md T1: a `(20,1,20)` anchored floor centred at
/// `(0,-0.5,0)` and an inelastic `(2,2,2)` block dropped from `(0,4,0)`.
fn drop_scene(dom: &Dom) -> (Instance, Instance) {
    let workspace = workspace(dom);
    let floor = make_part(
        dom,
        &workspace,
        "Baseplate",
        Vector3::new(20.0, 1.0, 20.0),
        CFrame::new(0.0, -0.5, 0.0),
        true,
    );
    inelastic(&floor);
    let block = make_part(
        dom,
        &workspace,
        "Block",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 4.0, 0.0),
        false,
    );
    inelastic(&block);
    (floor, block)
}

fn make_script(dom: &Dom, parent: &Instance, name: &str, source: &str) {
    let script = dom
        .new_instance_with_parent("Script", Some(parent))
        .expect("create Script");
    script.set_name(name).expect("name Script");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("set Source");
}

fn make_local_script(dom: &Dom, parent: &Instance, name: &str, source: &str) {
    let script = dom
        .new_instance_with_parent("LocalScript", Some(parent))
        .expect("create LocalScript");
    script.set_name(name).expect("name LocalScript");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("set Source");
}

fn encode_xml(dom: &Dom) -> Vec<u8> {
    let roots = dom.root().children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export place");
    let mut bytes = Vec::new();
    rbx_formats::xml::write(&tree, &mut bytes).expect("write XML place");
    bytes
}

#[test]
fn dropped_block_lands_and_rests() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let (_floor, block) = drop_scene(&dom);
    let mut engine = engine(dom);
    engine.run(240, DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());

    let resting = cframe_of(&block).position().y;
    assert!(
        (resting - 1.0).abs() < 0.02,
        "block came to rest at Y = {resting}, expected the floor top plus half its height"
    );
    let velocity = vector_of(&block, "AssemblyLinearVelocity");
    assert!(
        velocity.magnitude() < 0.05,
        "a resting block still moves at {velocity:?}"
    );
    let angular = vector_of(&block, "AssemblyAngularVelocity");
    assert!(
        angular.magnitude() < 0.05,
        "a resting block still spins at {angular:?}"
    );

    // The written-back pose is what a script reads, and a later frame does
    // not mistake it for a teleport: the block stays put.
    engine.advance(DT);
    let again = cframe_of(&block).position().y;
    assert!(
        (again - resting).abs() < 1e-4,
        "rest pose drifted to {again}"
    );
}

#[test]
fn touched_handler_fires_once_per_contact() {
    let dom = Dom::new(engine::PlaceClasses::default());
    drop_scene(&dom);
    make_script(
        &dom,
        &service(&dom, "ServerScriptService"),
        "TouchProbe",
        r#"
local block = workspace.Block
local count = 0
local ended = 0
block.Touched:Connect(function(other)
    if other == workspace.Baseplate then
        count += 1
        print("touch", count)
    end
end)
block.TouchEnded:Connect(function(other)
    if other == workspace.Baseplate then
        ended += 1
    end
end)
for _ = 1, 180 do task.wait() end
-- A velocity write takes effect at the next physics step and lifts the block
-- clear of the floor, so one TouchEnded follows the one Touched.
block.AssemblyLinearVelocity = Vector3.new(0, 150, 0)
for _ = 1, 60 do task.wait() end
print("touches", count, "ended", ended)
"#,
    );
    let mut engine = engine(dom);
    engine.run(240, DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let lines: Vec<String> = engine
        .output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(
        lines,
        vec!["touch 1".to_owned(), "touches 1 ended 1".to_owned()]
    );
}

#[test]
fn hinge_motor_spins_a_part() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = workspace(&dom);
    let base = make_part(
        &dom,
        &workspace,
        "HingeBase",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 10.0, 0.0),
        true,
    );
    let rotor = make_part(
        &dom,
        &workspace,
        "Rotor",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 10.0, 0.0),
        false,
    );
    set(&rotor, "CanCollide", Variant::Bool(false));

    let attachment0 = dom
        .new_instance_with_parent("Attachment", Some(&base))
        .expect("create Attachment0");
    attachment0.set_name("Attachment0").expect("name");
    let attachment1 = dom
        .new_instance_with_parent("Attachment", Some(&rotor))
        .expect("create Attachment1");
    attachment1.set_name("Attachment1").expect("name");

    let hinge = dom
        .new_instance_with_parent("HingeConstraint", Some(&base))
        .expect("create HingeConstraint");
    set(
        &hinge,
        "Attachment0",
        Variant::Ref(Some(attachment0.referent())),
    );
    set(
        &hinge,
        "Attachment1",
        Variant::Ref(Some(attachment1.referent())),
    );
    set(&hinge, "ActuatorType", Variant::Enum(EnumValue(1)));
    set(&hinge, "AngularVelocity", Variant::Float32(5.0));
    set(&hinge, "MotorMaxTorque", Variant::Float32(10_000.0));

    let mut engine = engine(dom);
    engine.run(60, DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());

    let angular = vector_of(&rotor, "AssemblyAngularVelocity");
    assert!(
        angular.x > 4.0,
        "the hinge motor should turn the rotor about X at ~5 rad/s, got {angular:?}"
    );
    let up = cframe_of(&rotor).up_vector();
    assert!(
        up.y < 0.9,
        "the rotor orientation did not change: up = {up:?}"
    );
}

#[test]
fn gravity_writes_take_effect() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = workspace(&dom);
    let part = make_part(
        &dom,
        &workspace,
        "Floater",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 100.0, 0.0),
        false,
    );
    let mut engine = engine(dom);
    set(&workspace, "Gravity", Variant::Float32(0.0));
    engine.run(120, DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let resting = cframe_of(&part).position().y;
    assert!(
        (resting - 100.0).abs() < 1e-4,
        "zero gravity still fell to {resting}"
    );

    set(&workspace, "Gravity", Variant::Float32(196.2));
    engine.run(30, DT);
    let falling = cframe_of(&part).position().y;
    assert!(
        falling < 99.0,
        "gravity change did not take effect: Y = {falling}"
    );
}

#[test]
fn impulses_and_velocity_writes_reach_the_assembly() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = workspace(&dom);
    make_part(
        &dom,
        &workspace,
        "Impulsee",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 100.0, 0.0),
        false,
    );
    make_script(
        &dom,
        &service(&dom, "ServerScriptService"),
        "ImpulseProbe",
        r#"
local part = workspace.Impulsee
part.AssemblyLinearVelocity = Vector3.new(0, 0, 10)
print("velocity", part.AssemblyLinearVelocity.Z)
local mass = part:GetMass()
part:ApplyImpulse(Vector3.new(0, mass * 2, 0))
print("impulse", part.AssemblyLinearVelocity.Y)
part:ApplyAngularImpulse(Vector3.new(0, 0, mass))
print("angular", part.AssemblyAngularVelocity.Z ~= 0)
part:ApplyImpulseAtPosition(Vector3.new(mass, 0, 0), part.CFrame.Position + Vector3.new(0, 1, 0))
print("offset", part.AssemblyLinearVelocity.X)
"#,
    );
    let mut engine = engine(dom);
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let lines: Vec<String> = engine
        .output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(lines[0], "velocity 10");
    assert_eq!(lines[1], "impulse 2");
    assert_eq!(lines[2], "angular true");
    assert_eq!(lines[3], "offset 1");
}

#[test]
fn fallen_parts_and_their_emptied_models_are_removed() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = workspace(&dom);
    let model = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .expect("create Model");
    model.set_name("Container").expect("name Model");
    let faller = make_part(
        &dom,
        &model,
        "Faller",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, -600.0, 0.0),
        true,
    );
    let keeper = make_part(
        &dom,
        &workspace,
        "Keeper",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 0.0, 0.0),
        true,
    );

    let mut engine = engine(dom);
    // Both fall-plane settings are read from the tree before each step.
    set(&workspace, "FallHeightEnabled", Variant::Bool(false));
    engine.run(1, DT);
    assert!(
        faller.parent().is_some(),
        "a disabled fall plane removed the part"
    );
    set(
        &workspace,
        "FallenPartsDestroyHeight",
        Variant::Float32(-700.0),
    );
    engine.run(1, DT);
    assert!(
        faller.parent().is_some(),
        "a lowered fall plane removed the part"
    );
    set(
        &workspace,
        "FallenPartsDestroyHeight",
        Variant::Float32(-500.0),
    );
    set(&workspace, "FallHeightEnabled", Variant::Bool(true));
    engine.run(1, DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    assert!(
        faller.parent().is_none(),
        "the part below the fall plane was not detached"
    );
    assert!(
        model.parent().is_none(),
        "the model emptied by the fall was not detached"
    );
    assert!(keeper.parent().is_some(), "an unrelated part was removed");
}

#[test]
fn session_server_simulates_and_clients_receive_poses() {
    let dom = Dom::new(engine::PlaceClasses::default());
    drop_scene(&dom);
    make_script(
        &dom,
        &service(&dom, "ServerScriptService"),
        "ServerProbe",
        r#"
local block = workspace.Block
for _ = 1, 10 do task.wait() end
print("falling", block.CFrame.Y, block.AssemblyLinearVelocity.Y)
for _ = 1, 190 do task.wait() end
print("landed", block.CFrame.Y)
"#,
    );
    let starter_player = service(&dom, "StarterPlayer");
    let starter_scripts = dom
        .new_instance_with_parent("StarterPlayerScripts", Some(&starter_player))
        .expect("create StarterPlayerScripts");
    make_local_script(
        &dom,
        &starter_scripts,
        "ClientProbe",
        r#"
local block = workspace.Block
for _ = 1, 10 do task.wait() end
print("cfalling", block.CFrame.Y, block.AssemblyLinearVelocity.Y)
for _ = 1, 190 do task.wait() end
print("clanded", block.CFrame.Y)
"#,
    );

    let mut session = Session::new(dom, 1, DT).expect("session");
    session.run(260);
    let mut server = Vec::new();
    let mut client = Vec::new();
    for record in session.take_outputs() {
        if record.context == "server" {
            server.push(record.text);
        } else {
            client.push(record.text);
        }
    }
    let errors = session.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(server.len(), 2, "{server:?}");
    assert_eq!(client.len(), 2, "{client:?}");

    let server_falling: Vec<f64> = server[0]
        .split_whitespace()
        .skip(1)
        .map(|field| field.parse().expect("number"))
        .collect();
    let client_falling: Vec<f64> = client[0]
        .split_whitespace()
        .skip(1)
        .map(|field| field.parse().expect("number"))
        .collect();
    assert!(
        server_falling[0] < 3.0 && server_falling[1] < -20.0,
        "the server did not simulate the fall: {server_falling:?}"
    );
    assert!(
        client_falling[1] == 0.0,
        "the client wrote a simulated velocity: {client_falling:?}"
    );
    assert!(
        (client_falling[0] - server_falling[0]).abs() < 0.02,
        "the client pose did not follow the server: {client_falling:?} vs {server_falling:?}"
    );

    let server_landed: f64 = server[1]
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let client_landed: f64 = client[1]
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    assert!((server_landed - 1.0).abs() < 0.02, "{server_landed}");
    assert!((client_landed - 1.0).abs() < 0.02, "{client_landed}");
}

#[test]
fn rbxlx_fixture_runs_through_player_binary_and_prints_landed_y() {
    let dom = Dom::new(engine::PlaceClasses::default());
    drop_scene(&dom);
    make_script(
        &dom,
        &service(&dom, "ServerScriptService"),
        "LandingProbe",
        r#"
local block = workspace.Block
for _ = 1, 200 do task.wait() end
print("landed", block.CFrame.Y)
"#,
    );
    let bytes = encode_xml(&dom);
    let path = std::env::temp_dir().join(format!("rustblox-sim-{}.rbxlx", std::process::id()));
    std::fs::write(&path, bytes).expect("write fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_player"))
        .arg("run")
        .arg(&path)
        .args(["--frames", "260"])
        .output()
        .expect("spawn player");
    let _ = std::fs::remove_file(&path);
    assert!(
        output.status.success(),
        "player failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines = stdout_lines(&output);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let mut fields = lines[0].split_whitespace();
    assert_eq!(fields.next(), Some("landed"));
    let y: f64 = fields
        .next()
        .expect("landed Y")
        .parse()
        .expect("landed Y is a number");
    assert!((y - 1.0).abs() < 0.02, "player reported landed Y = {y}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

fn stdout_lines(output: &Output) -> Vec<String> {
    String::from_utf8(output.stdout.clone())
        .expect("stdout is UTF-8")
        .lines()
        .map(str::to_owned)
        .collect()
}
