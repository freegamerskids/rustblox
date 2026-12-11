//! End-to-end tests for the spatial `Model`, `BasePart` and `Workspace`
//! members, driven through `player::engine`.
//!
//! One fixture place holds a two-part rig, a welded pair, a baseplate with
//! touching parts, an anchored part and a free part, and a `Player`. One
//! server script exercises pivots, bounding boxes, `MoveTo`, mass and
//! connections, touch snapshots, network ownership and the awake-part count.

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{EnumValue, ProtectedString, Variant};

const SOURCE: &str = r#"
local rig = workspace.Rig
local a = rig.PartA
local b = rig.PartB
rig.PrimaryPart = a

local p = rig:GetPivot()
print("pivot", math.abs(p.X) < 1e-4, math.abs(p.Y - 5) < 1e-4, math.abs(p.Z) < 1e-4)

local box, size = rig:GetBoundingBox()
print("bounds", math.abs(box.X - 2) < 1e-4, math.abs(box.Y - 5) < 1e-4,
    math.abs(size.X - 6) < 1e-4, math.abs(size.Y - 2) < 1e-4, math.abs(size.Z - 2) < 1e-4)

local extents = rig:GetExtentsSize()
print("extents", math.abs(extents.X - 6) < 1e-4, math.abs(extents.Y - 2) < 1e-4,
    math.abs(extents.Z - 2) < 1e-4)

rig:PivotTo(p * CFrame.new(0, 10, 0))
local q = rig:GetPivot()
print("pivotmoved", math.abs(q.X) < 1e-4, math.abs(q.Y - 15) < 1e-4,
    math.abs(q.Z) < 1e-4, math.abs((a.CFrame.Position - b.CFrame.Position).Magnitude - 4) < 1e-4)

local movedBox, movedSize = rig:GetBoundingBox()
print("boundsmoved", math.abs(movedBox.X - 2) < 1e-4, math.abs(movedBox.Y - 15) < 1e-4,
    math.abs(movedSize.X - 6) < 1e-4)

local wa = workspace.WeldA
local wb = workspace.WeldB
local massA = wa:GetMass()
local massB = wb:GetMass()
print("mass", math.abs(massA - 5.6) < 1e-3, math.abs(massB - 5.6) < 1e-3,
    math.abs(wa.AssemblyMass - (massA + massB)) < 1e-3)

local direct = wa:GetConnectedParts()
print("connected", #direct, direct[1] == wb)
local all = wa:GetConnectedParts(true)
print("connectedrec", #all, all[1] == wb)
print("root", wa:GetRootPart() == wa.AssemblyRootPart)

wa.AssemblyLinearVelocity = Vector3.new(0, 0, 3)
local velocity = wa:GetVelocityAtPosition(Vector3.new(400, 0, 0))
print("velocity", math.abs(velocity.X) < 1e-4, math.abs(velocity.Y) < 1e-4,
    math.abs(velocity.Z - 3) < 1e-4)

local contact = workspace.Contact
local touching = contact:GetTouchingParts()
print("touching", #touching, touching[1] == workspace.Baseplate)
local filtered = workspace.Filtered
print("filtered", #filtered:GetTouchingParts())
local baseTouching = workspace.Baseplate:GetTouchingParts()
print("basetouching", #baseTouching, baseTouching[1] == contact)

local scaled = workspace.Scaled
local body = scaled.Body
local autoPivot = scaled:GetPivot()
print("autopivot", math.abs(autoPivot.X) < 1e-4, math.abs(autoPivot.Y - 5) < 1e-4)
scaled:PivotTo(CFrame.new(0, 10, 0))
print("autopivotmoved", math.abs(scaled:GetPivot().Y - 10) < 1e-4,
    math.abs(body.CFrame.Position.Y - 10) < 1e-4)
print("scale", math.abs(scaled:GetScale() - 1) < 1e-4)
scaled:ScaleTo(2)
print("scaled", math.abs(body.Size.X - 4) < 1e-4, math.abs(scaled:GetScale() - 2) < 1e-4,
    math.abs(body.CFrame.Position.Y - 10) < 1e-4)
scaled:ScaleTo(1)
print("unscaled", math.abs(body.Size.X - 2) < 1e-4, math.abs(scaled:GetScale() - 1) < 1e-4)

rig:MoveTo(Vector3.new(20, 0, 0))
local placed = rig:GetBoundingBox()
print("moveto", math.abs(placed.X - 22) < 1e-3, placed.Y > 1.49, placed.Y < 1.52,
    math.abs(rig.PartA.CFrame.Position.Y - placed.Y) < 1e-3)

local free = workspace.NetworkFree
free.PivotOffset = CFrame.new(1, 0, 0)
print("partpivot", math.abs(free:GetPivot().X - 171) < 1e-4, math.abs(free:GetPivot().Y) < 1e-4)
free:PivotTo(CFrame.new(10, 5, 0))
print("partpivotmoved", math.abs(free:GetPivot().X - 10) < 1e-4, math.abs(free:GetPivot().Y - 5) < 1e-4,
    math.abs(free.CFrame.Position.X - 9) < 1e-4)

local Players = game:GetService("Players")
local player = Players.Owner
local anchor = workspace.NetworkAnchor
local can, reason = anchor:CanSetNetworkOwnership()
print("canset", can, string.find(reason, "Anchored") ~= nil)
local ok, err = pcall(function() anchor:SetNetworkOwner(player) end)
print("seterr", ok, string.find(tostring(err), "Anchored") ~= nil)
print("anchoredowner", anchor:GetNetworkOwner() == nil, anchor:GetNetworkOwnershipAuto())

print("netfree", free:GetNetworkOwner() == nil, free:GetNetworkOwnershipAuto())
free:SetNetworkOwner(player)
print("netowner", free:GetNetworkOwner() == player, free:GetNetworkOwnershipAuto())
free:SetNetworkOwner(nil)
print("netserver", free:GetNetworkOwner() == nil, free:GetNetworkOwnershipAuto())
free:SetNetworkOwnershipAuto()
print("netauto", free:GetNetworkOwnershipAuto())

local awake = workspace:GetNumAwakeParts()
print("awake", type(awake) == "number", awake >= 1)
"#;

const EXPECTED: [&str; 29] = [
    "pivot true true true",
    "bounds true true true true true",
    "extents true true true",
    "pivotmoved true true true true",
    "boundsmoved true true true",
    "mass true true true",
    "connected 1 true",
    "connectedrec 1 true",
    "root true",
    "velocity true true true",
    "touching 1 true",
    "filtered 0",
    "basetouching 1 true",
    "autopivot true true",
    "autopivotmoved true true",
    "scale true",
    "scaled true true true",
    "unscaled true true",
    "moveto true true true true",
    "partpivot true true",
    "partpivotmoved true true true",
    "canset false true",
    "seterr false true",
    "anchoredowner true true",
    "netfree true true",
    "netowner true false",
    "netserver true false",
    "netauto true",
    "awake true true",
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
    let players = root
        .get_service("Players")
        .expect("create Players")
        .expect("Players is a service");

    let baseplate = make_part(
        &dom,
        &workspace,
        "Baseplate",
        Vector3::new(200.0, 1.0, 200.0),
        CFrame::new(0.0, 0.0, 0.0),
    );
    set(&baseplate, "Anchored", Variant::Bool(true));
    let contact = make_part(
        &dom,
        &workspace,
        "Contact",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(60.0, 0.5, 0.0),
    );
    set(&contact, "Anchored", Variant::Bool(true));
    let filtered = make_part(
        &dom,
        &workspace,
        "Filtered",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(80.0, 0.5, 0.0),
    );
    set(&filtered, "Anchored", Variant::Bool(true));
    let no_collision = dom
        .create_for_load("NoCollisionConstraint")
        .expect("create NoCollisionConstraint");
    no_collision
        .set_parent(Some(&workspace))
        .expect("parent NoCollisionConstraint");
    set(
        &no_collision,
        "Part0",
        Variant::Ref(Some(filtered.referent())),
    );
    set(
        &no_collision,
        "Part1",
        Variant::Ref(Some(baseplate.referent())),
    );
    set(&no_collision, "Enabled", Variant::Bool(true));

    let rig = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .expect("create Rig");
    rig.set_name("Rig").expect("name Rig");
    let part_a = make_part(
        &dom,
        &rig,
        "PartA",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 5.0, 0.0),
    );
    set(&part_a, "Anchored", Variant::Bool(true));
    let part_b = make_part(
        &dom,
        &rig,
        "PartB",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(4.0, 5.0, 0.0),
    );
    set(&part_b, "Anchored", Variant::Bool(true));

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

    let anchor = make_part(
        &dom,
        &workspace,
        "NetworkAnchor",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(150.0, 0.0, 0.0),
    );
    set(&anchor, "Anchored", Variant::Bool(true));
    make_movable_part(
        &dom,
        &workspace,
        "NetworkFree",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(170.0, 0.0, 0.0),
    );

    let scaled = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .expect("create Scaled");
    scaled.set_name("Scaled").expect("name Scaled");
    make_part(
        &dom,
        &scaled,
        "Body",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(0.0, 5.0, 0.0),
    );

    let player = dom.create_for_load("Player").expect("create Player");
    set(&player, "Name", Variant::String("Owner".to_owned()));
    player.set_parent(Some(&players)).expect("parent Player");

    let script = dom
        .new_instance_with_parent("Script", Some(&service))
        .expect("create Script");
    script.set_name("SpatialProbe").expect("name Script");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(SOURCE.to_owned())),
    );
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
    set(&part, "CanCollide", Variant::Bool(true));
    set(&part, "CanQuery", Variant::Bool(true));
    part
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .set_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

#[test]
fn spatial_members_match_the_documented_behaviour() {
    let dom = build_place();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.run(1, 0.0);
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
    let output: Vec<String> = engine
        .output()
        .into_iter()
        .map(|record| {
            assert_eq!(record.kind, OutputKind::Print);
            record.text
        })
        .collect();
    assert_eq!(output, EXPECTED);
}
