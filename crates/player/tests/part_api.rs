//! End-to-end tests for the `BasePart` family's joint, contact, geometry and
//! solid-modeling members and for the legacy `Instance` method spellings.
//!
//! The fixture places the parts in `Workspace` and runs one Luau script that
//! exercises the members through `player::engine`; one frame is advanced so
//! the physics mirror reconciles the joints and the per-frame collision
//! summaries fire.

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, Vector3};
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{EnumValue, ProtectedString, Variant};

const SOURCE: &str = r##"
local A, B = workspace.A, workspace.B

-- Joints through MakeJoints / BreakJoints and the physics mirror.
assert(#A:GetJoints() == 0)
assert(#(A:GetConnectedParts(true)) == 0)
A:MakeJoints()
local joints = A:GetJoints()
assert(#joints == 1, "expected one surface joint, got " .. #joints)
assert(joints[1]:IsA("JointInstance"))
local connected = A:GetConnectedParts(true)
assert(#connected == 1 and connected[1] == B, "the weld did not join the assembly")
A:BreakJoints()
assert(#A:GetJoints() == 0)
assert(#(A:GetConnectedParts(true)) == 0)

-- Contact and geometry read-backs.
assert(A:CanCollideWith(B))
B.CanCollide = false
assert(not A:CanCollideWith(B))
B.CanCollide = true
local close = A:GetClosestPointOnSurface(Vector3.new(10, 0, 0))
assert(math.abs(close.X - 2) < 1e-4 and math.abs(close.Y) < 1e-4
    and math.abs(close.Z) < 1e-4)
local inside = A:GetClosestPointOnSurface(Vector3.new(0, 0, 0))
assert(inside.X == 0 and inside.Y == 0 and inside.Z == 0)
assert(A:GetRenderCFrame().Position.X == A.CFrame.Position.X)
assert(A:GetRenderCFrame().Position.Y == A.CFrame.Position.Y)
assert(workspace.Sizer:IsGrounded())
assert(not workspace.Spinner:IsGrounded())

-- Inertia round-trip and anchored infinity.
local alpha = Vector3.new(0.5, 0, 0)
local torque = workspace.Spinner:AngularAccelerationToTorque(alpha)
assert(torque.Magnitude > 0)
local back = workspace.Spinner:TorqueToAngularAcceleration(torque)
assert(math.abs(back.X - 0.5) < 1e-3)
assert(math.abs(back.Y) < 1e-3 and math.abs(back.Z) < 1e-3)
assert(workspace.Sizer:AngularAccelerationToTorque(alpha).X == math.huge)
assert(workspace.Spinner:AngularAccelerationToTorque(alpha).X < math.huge)

-- Studio-style resize.
assert(workspace.Sizer:Resize(Enum.NormalId.Right, 2))
assert(math.abs(workspace.Sizer.Size.X - 6) < 1e-4)
assert(math.abs(workspace.Sizer.Position.X - 201) < 1e-4)
assert(workspace.Sizer:resize(Enum.NormalId.Right, -2))
assert(math.abs(workspace.Sizer.Size.X - 4) < 1e-4)
assert(math.abs(workspace.Sizer.Position.X - 200) < 1e-4)

-- Lower-case mass spelling shares GetMass.
assert(math.abs(workspace.Sizer:getMass() - workspace.Sizer:GetMass()) < 1e-6)

-- Per-frame collision summaries.
local summary_seen = false
local connection = workspace.Over1:BindToCollisionSummaries(function(list)
    assert(#list > 0, "no contact summaries")
    local saw_pair = false
    for _, summary in list do
        assert(summary.Part0 == workspace.Over1)
        assert(summary.Normal.Magnitude > 0)
        assert(summary.Area > 0)
        if summary.Part1 == workspace.Over2 then
            saw_pair = true
        end
    end
    assert(saw_pair, "the overlapping pair was not summarised")
    assert(summary_seen == false)
    summary_seen = true
    print("summaries-ok")
end)
local dropped = workspace.Over1:BindToCollisionSummaries(function()
    error("a disconnected subscription fired")
end)
dropped:Disconnect()
assert(connection.Connected)
assert(not dropped.Connected)

-- Seat, skateboard, mesh and solid-modeling members.
local seat = workspace.SeatProbe
local humanoid = workspace.HumanoidProbe
seat:Sit(humanoid)
assert(seat.Occupant == humanoid and humanoid.Sit and humanoid.SeatPart == seat)

local board = workspace.Board
board:ApplySpecificImpulse(Vector3.new(1, 2, 3))
local velocity = board.AssemblyLinearVelocity
assert(math.abs(velocity.X - 1) < 1e-6 and math.abs(velocity.Y - 2) < 1e-6
    and math.abs(velocity.Z - 3) < 1e-6)

workspace.MeshTarget:ApplyMesh(workspace.MeshSource)
assert(math.abs(workspace.MeshTarget.MeshSize.X - 5) < 1e-6)
assert(workspace.MeshTarget.RenderFidelity.Value == 1)
assert(not pcall(function() workspace.MeshTarget:ApplyMesh(A) end))

workspace.OpTarget:SubstituteGeometry(workspace.OpSource)
assert(math.abs(workspace.OpTarget.MeshSize.X - 8) < 1e-6)
assert(not pcall(function() workspace.OpTarget:SubstituteGeometry(A) end))
assert(not pcall(function() workspace.MeshTarget:GetSurfaceSlotsAsync() end))

-- Union / subtract / intersect produce the documented unparented operations.
local main, other = workspace.CsgMain, workspace.CsgOther
local union = main:UnionAsync({ other })
assert(union.ClassName == "UnionOperation")
assert(union.Name == "Union")
assert(union.Parent == nil)
assert(math.abs(union.Size.X - 7) < 1e-4)
assert(math.abs(union.Size.Y - 2) < 1e-4)
assert(union.Color == main.Color)
assert(union.Anchored == main.Anchored)
assert(union.CanCollide == main.CanCollide)
assert(union.CollisionFidelity.Value == 0)
assert(union.RenderFidelity.Value == 0)
local subtract = main:SubtractAsync({ other })
assert(subtract.ClassName == "UnionOperation" and subtract.Name == "Union")
assert(math.abs(subtract.Size.X - 4) < 1e-4)
local intersect = main:IntersectAsync({ other })
assert(intersect.ClassName == "IntersectOperation" and intersect.Name == "Intersect")
assert(math.abs(intersect.Size.X - 1) < 1e-4)
assert(main.Name == "CsgMain" and other.Name == "CsgOther")
assert(main.Parent == workspace and other.Parent == workspace)
assert(not pcall(function() main:UnionAsync({ workspace.MeshSource }) end))

-- Deprecated Instance spellings.
local legacy = workspace.Legacy
assert(#legacy:children() == 1)
assert(#legacy:getChildren() == 1)
local copy = legacy:clone()
assert(copy ~= nil and copy.Parent == nil)
assert(legacy:isA("Folder"))
assert(legacy:findFirstChild("Child") ~= nil)
assert(legacy:isDescendantOf(workspace))
local child = legacy:findFirstChild("Child")
child:remove()
assert(child.Parent == nil)
child.Parent = legacy
child:destroy()
assert(child.Parent == nil)
assert(not pcall(function() legacy:FindFirstDescendant("Child") end))

-- IsPropertyModified and GetActor.
local fresh = Instance.new("Part")
assert(not fresh:IsPropertyModified("Transparency"))
assert(not fresh:IsPropertyModified("Name"))
fresh.Transparency = 0.5
assert(fresh:IsPropertyModified("Transparency"))
local actor = workspace.ActorProbe
assert(actor.Child:GetActor() == actor)
assert(workspace.Legacy:GetActor() == nil)

-- QueryDescendants grammar.
local selector = workspace.Selector
local function names(list)
    local out = {}
    for _, item in list do
        out[#out + 1] = item.Name
    end
    table.sort(out)
    return table.concat(out, ",")
end
assert(names(selector:QueryDescendants("#Alpha")) == "Alpha")
assert(names(selector:QueryDescendants("Part, Model")) == "Alpha,Basket,Beta,Gamma")
assert(names(selector:QueryDescendants(".Fruit")) == "Alpha,Gamma")
assert(names(selector:QueryDescendants("[CanCollide = false]")) == "Alpha")
assert(names(selector:QueryDescendants("[$FuelCapacity = 75]")) == "Alpha")
assert(names(selector:QueryDescendants("[$FuelCapacity]")) == "Alpha")
assert(names(selector:QueryDescendants("Model > Part")) == "Beta")
assert(names(selector:QueryDescendants("Model >> #Beta")) == "Beta")
assert(names(selector:QueryDescendants(":not([$FuelCapacity])")) == "Basket,Beta,Gamma")
assert(#selector:QueryDescendants("WedgePart") == 0)
assert(not pcall(function() selector:QueryDescendants("[") end))

print("part-api-ok")
"##;

/// Builds the test place.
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

    // A and B touch on A's right face and B's left face; both are weld
    // surfaces, so MakeJoints creates one Weld.
    let a = make_movable_part(
        &dom,
        &workspace,
        "A",
        Vector3::new(4.0, 2.0, 2.0),
        CFrame::new(0.0, 0.0, 0.0),
    );
    let b = make_movable_part(
        &dom,
        &workspace,
        "B",
        Vector3::new(4.0, 2.0, 2.0),
        CFrame::new(4.0, 0.0, 0.0),
    );
    set(&a, "RightSurface", Variant::Enum(EnumValue(2)));
    set(&b, "LeftSurface", Variant::Enum(EnumValue(2)));

    make_movable_part(
        &dom,
        &workspace,
        "Spinner",
        Vector3::new(2.0, 2.0, 2.0),
        CFrame::new(100.0, 0.0, 0.0),
    );

    make_part(
        &dom,
        &workspace,
        "Sizer",
        Vector3::new(4.0, 2.0, 2.0),
        CFrame::new(200.0, 0.0, 0.0),
    );

    make_part(
        &dom,
        &workspace,
        "Over1",
        Vector3::new(4.0, 4.0, 4.0),
        CFrame::new(300.0, 0.0, 0.0),
    );
    make_part(
        &dom,
        &workspace,
        "Over2",
        Vector3::new(4.0, 4.0, 4.0),
        CFrame::new(301.0, 0.0, 0.0),
    );

    let seat = make_class_part(
        &dom,
        &workspace,
        "Seat",
        "SeatProbe",
        Vector3::new(2.0, 1.0, 2.0),
        CFrame::new(400.0, 0.0, 0.0),
    );
    set(&seat, "Anchored", Variant::Bool(true));
    dom.new_instance_with_parent("Humanoid", Some(&workspace))
        .expect("create Humanoid")
        .set_name("HumanoidProbe")
        .expect("name Humanoid");

    let board = make_class_part(
        &dom,
        &workspace,
        "SkateboardPlatform",
        "Board",
        Vector3::new(2.0, 1.0, 2.0),
        CFrame::new(500.0, 0.0, 0.0),
    );
    set(&board, "Anchored", Variant::Bool(true));

    let mesh_source = dom
        .new_instance_with_parent("MeshPart", Some(&workspace))
        .expect("create MeshPart");
    mesh_source.set_name("MeshSource").expect("name MeshSource");
    load(
        &mesh_source,
        "MeshSize",
        Variant::Vector3(Vector3::new(5.0, 5.0, 5.0)),
    );
    set(&mesh_source, "RenderFidelity", Variant::Enum(EnumValue(1)));
    let mesh_target = dom
        .new_instance_with_parent("MeshPart", Some(&workspace))
        .expect("create MeshPart");
    mesh_target.set_name("MeshTarget").expect("name MeshTarget");
    load(
        &mesh_target,
        "MeshSize",
        Variant::Vector3(Vector3::new(1.0, 1.0, 1.0)),
    );

    let op_source = dom
        .new_instance_with_parent("UnionOperation", Some(&workspace))
        .expect("create UnionOperation");
    op_source.set_name("OpSource").expect("name OpSource");
    load(
        &op_source,
        "MeshSize",
        Variant::Vector3(Vector3::new(8.0, 8.0, 8.0)),
    );
    let op_target = dom
        .new_instance_with_parent("UnionOperation", Some(&workspace))
        .expect("create UnionOperation");
    op_target.set_name("OpTarget").expect("name OpTarget");
    load(
        &op_target,
        "MeshSize",
        Variant::Vector3(Vector3::new(1.0, 1.0, 1.0)),
    );

    let csg_main = make_part(
        &dom,
        &workspace,
        "CsgMain",
        Vector3::new(4.0, 2.0, 2.0),
        CFrame::new(700.0, 0.0, 0.0),
    );
    set(
        &csg_main,
        "Color",
        Variant::Color3(Color3::new(1.0, 0.0, 0.0)),
    );
    make_part(
        &dom,
        &workspace,
        "CsgOther",
        Vector3::new(4.0, 2.0, 2.0),
        CFrame::new(703.0, 0.0, 0.0),
    );

    let legacy = dom
        .new_instance_with_parent("Folder", Some(&workspace))
        .expect("create Legacy");
    legacy.set_name("Legacy").expect("name Legacy");
    dom.new_instance_with_parent("Part", Some(&legacy))
        .expect("create Child")
        .set_name("Child")
        .expect("name Child");

    let actor = dom
        .new_instance_with_parent("Actor", Some(&workspace))
        .expect("create Actor");
    actor.set_name("ActorProbe").expect("name ActorProbe");
    dom.new_instance_with_parent("Part", Some(&actor))
        .expect("create actor child")
        .set_name("Child")
        .expect("name actor child");

    let selector = dom
        .new_instance_with_parent("Folder", Some(&workspace))
        .expect("create Selector");
    selector.set_name("Selector").expect("name Selector");
    let alpha = dom
        .new_instance_with_parent("Part", Some(&selector))
        .expect("create Alpha");
    alpha.set_name("Alpha").expect("name Alpha");
    set(&alpha, "CanCollide", Variant::Bool(false));
    alpha.add_tag("Fruit").expect("tag Alpha");
    alpha
        .set_attribute("FuelCapacity", Variant::Float64(75.0))
        .expect("attribute Alpha");
    let basket = dom
        .new_instance_with_parent("Model", Some(&selector))
        .expect("create Basket");
    basket.set_name("Basket").expect("name Basket");
    dom.new_instance_with_parent("Part", Some(&basket))
        .expect("create Beta")
        .set_name("Beta")
        .expect("name Beta");
    let gamma = dom
        .new_instance_with_parent("Part", Some(&selector))
        .expect("create Gamma");
    gamma.set_name("Gamma").expect("name Gamma");
    gamma.add_tag("Fruit").expect("tag Gamma");

    make_script(&dom, &service, "PartApiProbe", SOURCE);
    dom.drain_events();
    dom
}

fn make_part(dom: &Dom, parent: &Instance, name: &str, size: Vector3, cframe: CFrame) -> Instance {
    let part = make_movable_part(dom, parent, name, size, cframe);
    set(&part, "Anchored", Variant::Bool(true));
    part
}

/// Creates a specific `BasePart` subclass, anchored.
fn make_class_part(
    dom: &Dom,
    parent: &Instance,
    class: &str,
    name: &str,
    size: Vector3,
    cframe: CFrame,
) -> Instance {
    let part = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class}: {error}"));
    part.set_name(name).expect("name subclass part");
    set(&part, "Size", Variant::Vector3(size));
    set(&part, "CFrame", Variant::CFrame(cframe));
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

/// Writes a read-only engine property the way the engine itself does.
fn load(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("load {property} on {}: {error}", instance.name()));
}

#[test]
fn part_family_members_have_engine_behaviour() {
    let dom = build_place();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.run(1, 1.0 / 60.0);
    let errors = engine
        .errors()
        .into_iter()
        .map(|error| error.message)
        .collect::<Vec<_>>();
    let output = engine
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
        .collect::<Vec<_>>();
    assert!(
        errors.is_empty(),
        "unexpected errors: {errors:?}; output: {output:?}"
    );
    assert_eq!(output, ["part-api-ok", "summaries-ok"]);
}
