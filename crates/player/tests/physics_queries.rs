//! End-to-end physics query tests through `player::engine` and `player run`.
//!
//! The fixture places query parts in `Workspace` and runs one Luau script that
//! exercises raycasts, filtering, an overlap query and a welded assembly. The
//! same place is serialized to `rbxlx` and run through the binary as well.

use std::process::{Command, Output};

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{EnumValue, ProtectedString, Variant};

const SOURCE: &str = r#"
local block = workspace.Block
local hit = workspace:Raycast(Vector3.new(0, 10, 0), Vector3.new(0, -20, 0))
print("ray", hit ~= nil, hit.Instance == block,
    hit.Position.X, hit.Position.Y, hit.Position.Z,
    hit.Normal.X, hit.Normal.Y, hit.Normal.Z,
    hit.Distance, hit.Material.Name)

local near_group = workspace.NearGroup
local far = workspace.Far
local excluded = RaycastParams.new()
excluded.ExcludeInstances = { near_group }
local hit2 = workspace:Raycast(Vector3.new(100, 10, 0), Vector3.new(0, -20, 0), excluded)
print("exclude", hit2 ~= nil, hit2.Instance == far, hit2.Distance)

local included = RaycastParams.new()
included.IncludeInstances = { far }
local hit3 = workspace:Raycast(Vector3.new(100, 10, 0), Vector3.new(0, -20, 0), included)
print("include", hit3 ~= nil, hit3.Instance == far, hit3.Distance)

local empty = RaycastParams.new()
empty.IncludeInstances = {}
print("empty", workspace:Raycast(Vector3.new(100, 10, 0), Vector3.new(0, -20, 0), empty) == nil)

local parts = workspace:GetPartsInPart(workspace.Q)
print("inside", #parts, parts[1] == workspace.P1)

local blockcast = workspace:Blockcast(CFrame.new(0, 10, 0), Vector3.new(2, 2, 2), Vector3.new(0, -20, 0))
print("blockcast", blockcast.Instance == block, blockcast.Position.Y,
    blockcast.Normal.Y, math.abs(blockcast.Distance - 8) < 1e-3)

local spherecast = workspace:Spherecast(Vector3.new(0, 10, 0), 1, Vector3.new(0, -20, 0))
print("spherecast", spherecast.Instance == block, spherecast.Position.Y,
    spherecast.Normal.Y, math.abs(spherecast.Distance - 8) < 1e-3)

local shapecast = workspace:Shapecast(workspace.Shaper, Vector3.new(0, -20, 0))
print("shapecast", shapecast.Instance == block, shapecast.Position.Y,
    shapecast.Normal.Y, math.abs(shapecast.Distance - 8) < 1e-3)

local bounds_box = workspace:GetPartBoundsInBox(CFrame.new(200, 0, 0), Vector3.new(2, 2, 2))
print("boundsbox", #bounds_box, bounds_box[1] == workspace.Q, bounds_box[2] == workspace.P1)

local bounds_radius = workspace:GetPartBoundsInRadius(Vector3.new(200, 0, 0), 2)
print("boundsradius", #bounds_radius, bounds_radius[1] == workspace.Q, bounds_radius[2] == workspace.P1)

local runtime = Instance.new("Part")
runtime.Name = "Runtime"
runtime.Size = Vector3.new(2, 2, 2)
runtime.CFrame = CFrame.new(500, 0, 0)
runtime.Anchored = true
runtime.Parent = workspace
local runtime_hit = workspace:Raycast(Vector3.new(500, 10, 0), Vector3.new(0, -20, 0))
print("runtime", runtime_hit ~= nil, runtime_hit.Instance == runtime,
    runtime_hit.Position.Y, runtime_hit.Distance)

local weld_a = workspace.WeldA
local weld_b = workspace.WeldB
print("assembly", math.abs(weld_a.AssemblyMass - 11.2) < 1e-4,
    math.abs(weld_a:GetMass() - 5.6) < 1e-4,
    math.abs(weld_a.Mass - 5.6) < 1e-4,
    weld_a.AssemblyRootPart == weld_a or weld_a.AssemblyRootPart == weld_b,
    math.abs(weld_a.AssemblyCenterOfMass.X - 400) < 1e-3)

workspace.Block.CFrame = CFrame.new(0, 100, 0)
local moved = workspace:Raycast(Vector3.new(0, 110, 0), Vector3.new(0, -20, 0))
print("moved", moved ~= nil, moved.Instance == block, moved.Position.Y, moved.Distance)

block.CanQuery = false
print("hidden", workspace:Raycast(Vector3.new(0, 110, 0), Vector3.new(0, -20, 0)) == nil)
block.CanQuery = true

"#;

const EXPECTED: [&str; 14] = [
    "ray true true 0 1 0 0 1 0 9 Plastic",
    "exclude true true 9",
    "include true true 9",
    "empty true",
    "inside 1 true",
    "blockcast true 1 1 true",
    "spherecast true 1 1 true",
    "shapecast true 1 1 true",
    "boundsbox 2 true true",
    "boundsradius 2 true true",
    "runtime true true 1 9",
    "assembly true true true true true",
    "moved true true 101 9",
    "hidden true",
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

    make_part(
        &dom,
        &workspace,
        "Block",
        Vector3::new(4.0, 2.0, 2.0),
        CFrame::new(0.0, 0.0, 0.0),
    );
    let near_group = dom
        .new_instance_with_parent("Folder", Some(&workspace))
        .expect("create NearGroup");
    near_group.set_name("NearGroup").expect("name NearGroup");
    make_part(
        &dom,
        &near_group,
        "Near",
        Vector3::new(4.0, 2.0, 2.0),
        CFrame::new(100.0, 4.0, 0.0),
    );
    make_part(
        &dom,
        &workspace,
        "Far",
        Vector3::new(4.0, 2.0, 2.0),
        CFrame::new(100.0, 0.0, 0.0),
    );

    make_part(
        &dom,
        &workspace,
        "Q",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(200.0, 0.0, 0.0),
    );
    make_part(
        &dom,
        &workspace,
        "P1",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(202.0, 0.0, 0.0),
    );
    make_part(
        &dom,
        &workspace,
        "P2",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(300.0, 0.0, 0.0),
    );
    let shaper = make_part(
        &dom,
        &workspace,
        "Shaper",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 10.0, 0.0),
    );
    set(&shaper, "Shape", Variant::Enum(EnumValue(0)));

    let weld_a = make_movable_part(
        &dom,
        &workspace,
        "WeldA",
        Vector3::new(4.0, 1.0, 2.0),
        CFrame::new(400.0, 0.0, 0.0),
    );
    let weld_b = make_movable_part(
        &dom,
        &workspace,
        "WeldB",
        Vector3::new(4.0, 1.0, 2.0),
        CFrame::new(400.0, 0.0, 0.0),
    );
    let weld = dom
        .new_instance_with_parent("Weld", Some(&weld_a))
        .expect("create Weld");
    set(&weld, "Part0", Variant::Ref(Some(weld_a.referent())));
    set(&weld, "Part1", Variant::Ref(Some(weld_b.referent())));

    make_script(&dom, &service, "PhysicsProbe", SOURCE);
    dom
}

fn make_part(dom: &Dom, parent: &Instance, name: &str, size: Vector3, cframe: CFrame) -> Instance {
    let part = make_movable_part(dom, parent, name, size, cframe);
    set(&part, "Anchored", Variant::Bool(true));
    part
}

fn make_movable_part(
    dom: &Dom,
    parent: &Instance,
    name: &str,
    size: Vector3,
    cframe: CFrame,
) -> Instance {
    let part = dom
        .new_instance_with_parent("Part", Some(parent))
        .expect("create Part");
    part.set_name(name).expect("name Part");
    set(&part, "Size", Variant::Vector3(size));
    set(&part, "CFrame", Variant::CFrame(cframe));
    set(&part, "Material", Variant::Enum(EnumValue(256)));
    part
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

fn encode_xml(dom: &Dom) -> Vec<u8> {
    let roots = dom.root().children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export place");
    let mut bytes = Vec::new();
    rbx_formats::xml::write(&tree, &mut bytes).expect("write XML place");
    bytes
}

fn run_library(bytes: &[u8]) -> Vec<String> {
    let loaded = engine::load_place(bytes).expect("load place");
    let mut engine = Engine::new(loaded.dom, ScriptContextKind::Server).expect("script host");
    engine.run(1, 0.0);
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
    engine
        .output()
        .into_iter()
        .map(|record| {
            assert_eq!(record.kind, OutputKind::Print);
            record.text
        })
        .collect()
}

#[test]
fn luau_queries_hit_the_expected_parts() {
    let bytes = encode_xml(&build_place());
    assert_eq!(run_library(&bytes), EXPECTED);
}

#[test]
fn missing_provider_raises_a_typed_error() {
    let loaded = engine::load_place(&encode_xml(&build_place())).expect("load place");
    let mut engine = Engine::new(loaded.dom, ScriptContextKind::Server).expect("script host");
    engine.context_mut().clear_world_provider();
    engine.run(1, 0.0);
    let errors = engine.errors();
    assert_eq!(errors.len(), 1, "expected one uncaught error: {errors:?}");
    assert!(
        errors[0].message.contains("physics provider"),
        "{}",
        errors[0].message
    );
}

#[test]
fn rbxlx_fixture_runs_through_player_binary() {
    let bytes = encode_xml(&build_place());
    let path = std::env::temp_dir().join(format!("rustblox-physics-{}.rbxlx", std::process::id()));
    std::fs::write(&path, bytes).expect("write fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_player"))
        .arg("run")
        .arg(&path)
        .args(["--frames", "1"])
        .output()
        .expect("spawn player");
    let _ = std::fs::remove_file(&path);
    assert!(
        output.status.success(),
        "player failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(stdout_lines(&output), EXPECTED);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

fn stdout_lines(output: &Output) -> Vec<String> {
    String::from_utf8(output.stdout.clone())
        .expect("stdout is UTF-8")
        .lines()
        .map(str::to_owned)
        .collect()
}
