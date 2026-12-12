//! Synthetic contracts for the world-query, legacy joint and terrain members.
//!
//! Each test builds a tiny place, runs one Luau probe and compares its print
//! lines. The probes assert the documented behaviour of the legacy
//! `WorldRoot`/`Model`/`Instance` members and the terrain cell API:
//!
//! - a raycast hits a wall at the documented distance, and filters and
//!   collision groups remove or restore the hit;
//! - `GetPartBoundsInBox` and the legacy Region3 queries return the
//!   overlapping parts in a stable order;
//! - `BulkMoveTo` moves a part array with CFrame accuracy;
//! - `WriteVoxels`/`ReadVoxels` round-trip exactly, `FillBall` raises
//!   occupancy, and the legacy cell and material-slot members answer their
//!   documented tuples.

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Vector3};
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{EnumValue, ProtectedString, Variant};

const WORLD_SOURCE: &str = r##"
local function near(a, b) return math.abs(a - b) < 1e-4 end

-- Raycast against a wall whose near face is 18 studs from the origin.
local wall = workspace.Wall
local hit = workspace:Raycast(Vector3.new(0, 0, 0), Vector3.new(0, 0, 20))
print("ray", hit ~= nil, hit.Instance == wall, near(hit.Distance, 18),
    near(hit.Position.Z, 18), near(hit.Normal.Z, -1))

local exclude = RaycastParams.new()
exclude.ExcludeInstances = { wall }
print("rayexclude", workspace:Raycast(Vector3.new(0, 0, 0), Vector3.new(0, 0, 20), exclude) == nil)

local include = RaycastParams.new()
include.FilterType = Enum.RaycastFilterType.Include
include.FilterDescendantsInstances = { wall }
print("rayinclude", workspace:Raycast(Vector3.new(0, 0, 0), Vector3.new(0, 0, 20), include).Instance == wall)

-- Legacy `FindPartOnRay` order and its miss value.
local part, position, normal, material = workspace:FindPartOnRay(Ray.new(Vector3.new(0, 0, 0), Vector3.new(0, 0, 20)))
print("legacyray", part == wall, near(position.Z, 18), near(normal.Z, -1), material == Enum.Material.Plastic)
local miss_part, miss_position = workspace:findPartOnRay(Ray.new(Vector3.new(0, 0, 0), Vector3.new(0, 0, -20)))
print("legacyraymiss", miss_part == nil, near(miss_position.Z, -20))

-- Collision groups filter queries and the pair predicate.
print("groupsdefault", #workspace:GetRegisteredCollisionGroups() == 1,
    workspace:GetMaxCollisionGroups() == 32)
workspace:RegisterCollisionGroup("Ghost")
print("groupsregistered", workspace:IsCollisionGroupRegistered("Ghost"),
    #workspace:GetRegisteredCollisionGroups() == 2)
workspace:CollisionGroupSetCollidable("Ghost", "Default", false)
print("groupscollide", workspace:CollisionGroupsAreCollidable("Ghost", "Default") == false)
wall.CollisionGroup = "Ghost"
print("groupshidden", workspace:Raycast(Vector3.new(0, 0, 0), Vector3.new(0, 0, 20)) == nil)
print("groupspair", workspace.Wall:CanCollideWith(workspace.Anchor) == false)
workspace:CollisionGroupSetCollidable("Ghost", "Default", true)
print("groupsvisible", workspace:Raycast(Vector3.new(0, 0, 0), Vector3.new(0, 0, 20)).Instance == wall)
workspace:UnregisterCollisionGroup("Ghost")
print("groupsunregistered", workspace:IsCollisionGroupRegistered("Ghost") == false)

-- Bounds and Region3 queries share one stable part order.
local bounds = workspace:GetPartBoundsInBox(CFrame.new(101, 0, 0), Vector3.new(4, 4, 4))
print("bounds", #bounds, bounds[1] == workspace.A, bounds[2] == workspace.B)

local region = Region3.new(Vector3.new(99, -2, -2), Vector3.new(105, 2, 2))
local found = workspace:FindPartsInRegion3(region)
print("region3", #found, found[1] == workspace.A, found[2] == workspace.B)
print("region3lowercase", #workspace:findPartsInRegion3(region) == 2)
print("region3limit", #workspace:FindPartsInRegion3(region, nil, 1) == 1,
    #workspace:FindPartsInRegion3(region, nil, 0) == 0)
print("region3empty", workspace:IsRegion3Empty(Region3.new(Vector3.new(1000, -2, -2), Vector3.new(1010, 2, 2))))
local ignored = workspace:FindPartsInRegion3WithIgnoreList(region, { workspace.A })
print("region3ignore", #ignored, ignored[1] == workspace.B)
local whitelisted = workspace:FindPartsInRegion3WithWhiteList(region, { workspace.B })
print("region3white", #whitelisted, whitelisted[1] == workspace.B)
print("region3emptyignore", workspace:IsRegion3EmptyWithIgnoreList(region, { workspace.A, workspace.B }))

-- BulkMoveTo moves arrays with exact CFrames.
local m1, m2 = workspace.M1, workspace.M2
workspace:BulkMoveTo({ m1, m2 }, { CFrame.new(10, 1, 2), CFrame.new(11, 2, 3) })
print("bulk", near(m1.CFrame.X, 10), near(m1.CFrame.Y, 1), near(m1.CFrame.Z, 2),
    near(m2.CFrame.X, 11), near(m2.CFrame.Y, 2), near(m2.CFrame.Z, 3))
workspace:BulkMoveTo({ m1 }, { CFrame.new(13, 4, 5) }, Enum.BulkMoveMode.FireCFrameChanged)
print("bulk2", near(m1.CFrame.X, 13), near(m1.CFrame.Y, 4))

-- Legacy Model members.
local legacy = workspace.LegacyModel
print("modelc", near(legacy:GetModelCFrame().X, 300))
print("modelsize", near(legacy:GetModelSize().X, 6), near(legacy:GetModelSize().Y, 4))
print("primaryc", near(legacy:GetPrimaryPartCFrame().X, 300))
legacy:SetPrimaryPartCFrame(CFrame.new(310, 0, 0))
print("setprimary", near(legacy.PrimaryPart.CFrame.X, 310), near(legacy.Child.CFrame.X, 312))
legacy:ResetOrientationToIdentity()
legacy:SetIdentityOrientation()
legacy:moveTo(Vector3.new(320, 0, 0))
print("moveto", near(legacy.PrimaryPart.CFrame.X, 320))
legacy:move(Vector3.new(330, 0, 0))
print("move", near(legacy.PrimaryPart.CFrame.X, 330))
print("persistent", #legacy:GetPersistentPlayers() == 0)

-- Deprecated surface joints: a Studs top against an Inlet bottom.
local joiner = workspace.JoinModel
joiner:MakeJoints()
local snaps = 0
for _, child in ipairs(joiner:GetDescendants()) do
    if child.ClassName == "Snap" then snaps += 1 end
end
print("makejoints", snaps == 1)
joiner:BreakJoints()
local remaining = 0
for _, child in ipairs(joiner:GetDescendants()) do
    if child.ClassName == "Snap" then remaining += 1 end
end
print("breakjoints", remaining == 0)

-- Deprecated Instance aliases and QueryDescendants.
local folder = workspace.LegacyFolder
print("legacy", #folder:children() == 1, #folder:getChildren() == 1,
    folder:findFirstChild("Only") ~= nil, folder:isA("Folder"),
    folder:isDescendantOf(workspace))
local copy = folder:clone()
print("clone", copy ~= nil, copy.Parent == nil, copy:FindFirstChild("Only") ~= nil)
print("disabled", pcall(function() return folder:FindFirstDescendant("Only") end) == false)
print("actor", folder:GetActor() == nil)

local query = workspace.QueryRoot
query.Part:AddTag("Tagged")
query.Part:SetAttribute("Variety", "Fuji")
print("query", #query:QueryDescendants("Model") == 1, #query:QueryDescendants(".Tagged") == 1,
    #query:QueryDescendants("#ByQuery") == 1, #query:QueryDescendants("[$Variety = Fuji]") == 1)
print("querycombo", #query:QueryDescendants("Model > Part") == 2,
    #query:QueryDescendants("Model >> Part") == 2,
    #query:QueryDescendants("Model:has(Part)") == 1,
    #query:QueryDescendants("Part:not(#ByQuery)") == 3)
local enum_ok, enum_error = pcall(function() return query:QueryDescendants("[Shape = 1]") end)
print("queryenum", enum_ok == false,
    string.find(tostring(enum_error), "not supported for comparison", 1, true) ~= nil)
print("queryinvalid", pcall(function() return query:QueryDescendants("Part/") end) == false)
print("modified", workspace.Folder:IsPropertyModified("Name") == false,
    query.Part:IsPropertyModified("Anchored") == true)
"##;

const WORLD_EXPECTED: [&str; 40] = [
    "ray true true true true true",
    "rayexclude true",
    "rayinclude true",
    "legacyray true true true true",
    "legacyraymiss true true",
    "groupsdefault true true",
    "groupsregistered true true",
    "groupscollide true",
    "groupshidden true",
    "groupspair true",
    "groupsvisible true",
    "groupsunregistered true",
    "bounds 2 true true",
    "region3 2 true true",
    "region3lowercase true",
    "region3limit true true",
    "region3empty true",
    "region3ignore 1 true",
    "region3white 1 true",
    "region3emptyignore true",
    "bulk true true true true true true",
    "bulk2 true true",
    "modelc true",
    "modelsize true true",
    "primaryc true",
    "setprimary true true",
    "moveto true",
    "move true",
    "persistent true",
    "makejoints true",
    "breakjoints true",
    "legacy true true true true true",
    "clone true true true",
    "disabled true",
    "actor true",
    "query true true true true",
    "querycombo true true true true",
    "queryenum true true",
    "queryinvalid true",
    "modified true true",
];

const TERRAIN_SOURCE: &str = r##"
local function near(a, b) return math.abs(a - b) < 1e-4 end
local terrain = workspace.Terrain

-- Aligned 2 x 1 x 1 region: WriteVoxels then ReadVoxels round-trips exactly.
local region = Region3.new(Vector3.new(0, 0, 0), Vector3.new(8, 4, 4))
local materials = { { { Enum.Material.Grass } }, { { Enum.Material.Sand } } }
local occupancies = { { { 0.5 } }, { { 1 } } }
terrain:WriteVoxels(region, 4, materials, occupancies)
local read_materials, read_occupancies = terrain:ReadVoxels(region, 4)
print("voxels", read_materials[1][1][1] == Enum.Material.Grass,
    read_materials[2][1][1] == Enum.Material.Sand,
    near(read_occupancies[1][1][1], 0.5), near(read_occupancies[2][1][1], 1),
    read_materials.Size == Vector3.new(2, 1, 1))

-- FillBall raises occupancy in the cells it covers.
local before = terrain:CountCells()
terrain:FillBall(Vector3.new(100, 0, 0), 8, Enum.Material.Grass)
print("fillball", terrain:CountCells() > before)
local ball_region = Region3.new(Vector3.new(96, -4, -4), Vector3.new(104, 4, 4))
local ball_materials, ball_occupancies = terrain:ReadVoxels(ball_region, 4)
local filled = 0
for x = 1, #ball_materials do
    for y = 1, #ball_materials[x] do
        for z = 1, #ball_materials[x][y] do
            if ball_occupancies[x][y][z] > 0 then filled += 1 end
        end
    end
end
print("fillballcells", filled > 0)

-- Legacy cell members.
terrain:SetCell(40, 0, 0, Enum.CellMaterial.Brick, Enum.CellBlock.Solid, Enum.CellOrientation.NegZ)
local cell, block, orientation = terrain:GetCell(40, 0, 0)
print("cell", cell == Enum.CellMaterial.Brick, block == Enum.CellBlock.Solid,
    orientation == Enum.CellOrientation.NegZ)
print("watercell", (terrain:GetWaterCell(41, 0, 0)) == false)
terrain:SetWaterCell(41, 0, 0, Enum.WaterForce.None, Enum.WaterDirection.NegX)
print("watercell2", (terrain:GetWaterCell(41, 0, 0)) == true)
print("autowedge", terrain:AutowedgeCell(42, 0, 0) == true)
print("autowedges", pcall(function()
    terrain:AutowedgeCells(Region3int16.new(Vector3int16.new(0, 0, 0), Vector3int16.new(1, 1, 1)))
end))

-- Material slots.
terrain:SetMaterialSlot(2, Enum.Material.Grass, "", Color3.fromRGB(51, 102, 153))
local base, variant, color = terrain:GetMaterialSlot(2)
print("slot", base == Enum.Material.Grass, variant == "", near(color.R, 0.2), near(color.B, 0.6))
terrain:ResetMaterialSlot(2)
print("slotreset", terrain:GetMaterialSlot(2) == nil)
print("slotreserved", pcall(function()
    terrain:SetMaterialSlot(0, Enum.Material.Grass, "", Color3.new())
end) == false)
print("slotrange", pcall(function() return terrain:GetMaterialSlot(64) end) == false)
print("slotreservedread", terrain:GetMaterialSlot(0) == nil)
"##;

const TERRAIN_EXPECTED: [&str; 13] = [
    "voxels true true true true true",
    "fillball true",
    "fillballcells true",
    "cell true true true",
    "watercell true",
    "watercell2 true",
    "autowedge true",
    "autowedges true",
    "slot true true true true",
    "slotreset true",
    "slotreserved true",
    "slotrange true",
    "slotreservedread true",
];

fn build_world_place() -> Dom {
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

    let wall = make_part(&dom, &workspace, "Wall", (4.0, 4.0, 4.0), (0.0, 0.0, 20.0));
    set(&wall, "Anchored", Variant::Bool(true));
    let anchor = make_part(
        &dom,
        &workspace,
        "Anchor",
        (4.0, 4.0, 4.0),
        (0.0, 0.0, 24.0),
    );
    set(&anchor, "Anchored", Variant::Bool(true));

    for (name, x) in [("A", 100.0), ("B", 102.0)] {
        let part = make_part(&dom, &workspace, name, (2.0, 2.0, 2.0), (x, 0.0, 0.0));
        set(&part, "Anchored", Variant::Bool(true));
    }
    for (name, x) in [("M1", 200.0), ("M2", 204.0)] {
        let part = make_part(&dom, &workspace, name, (2.0, 2.0, 2.0), (x, 0.0, 0.0));
        set(&part, "Anchored", Variant::Bool(true));
    }

    let legacy_model = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .expect("create Model");
    legacy_model
        .set_name("LegacyModel")
        .expect("name LegacyModel");
    let primary = make_part(
        &dom,
        &legacy_model,
        "PrimaryPart",
        (4.0, 4.0, 4.0),
        (300.0, 0.0, 0.0),
    );
    set(&primary, "Anchored", Variant::Bool(true));
    let child = make_part(
        &dom,
        &legacy_model,
        "Child",
        (4.0, 4.0, 4.0),
        (302.0, 0.0, 0.0),
    );
    set(&child, "Anchored", Variant::Bool(true));
    set(
        &legacy_model,
        "PrimaryPart",
        Variant::Ref(Some(primary.referent())),
    );

    let joiner = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .expect("create Model");
    joiner.set_name("JoinModel").expect("name JoinModel");
    let lower = make_part(&dom, &joiner, "A", (4.0, 4.0, 4.0), (500.0, 0.0, 0.0));
    set(&lower, "Anchored", Variant::Bool(true));
    set(&lower, "TopSurface", Variant::Enum(EnumValue(3)));
    let upper = make_part(&dom, &joiner, "B", (4.0, 4.0, 4.0), (500.0, 4.0, 0.0));
    set(&upper, "Anchored", Variant::Bool(true));
    set(&upper, "BottomSurface", Variant::Enum(EnumValue(4)));

    let folder = dom
        .new_instance_with_parent("Folder", Some(&workspace))
        .expect("create Folder");
    folder.set_name("LegacyFolder").expect("name LegacyFolder");
    let only = dom
        .new_instance_with_parent("Folder", Some(&folder))
        .expect("create Folder");
    only.set_name("Only").expect("name Only");

    // A newly created instance keeps every declared default, so its `Name`
    // is not a modified property.
    dom.new_instance_with_parent("Folder", Some(&workspace))
        .expect("create default Folder");

    let query = dom
        .new_instance_with_parent("Folder", Some(&workspace))
        .expect("create Folder");
    query.set_name("QueryRoot").expect("name QueryRoot");
    let model = dom
        .new_instance_with_parent("Model", Some(&query))
        .expect("create Model");
    model.set_name("M").expect("name M");
    for name in ["InsideA", "InsideB"] {
        let part = make_part(&dom, &model, name, (2.0, 2.0, 2.0), (600.0, 0.0, 0.0));
        set(&part, "Anchored", Variant::Bool(true));
    }
    let tagged = make_part(&dom, &query, "Part", (2.0, 2.0, 2.0), (610.0, 0.0, 0.0));
    set(&tagged, "Anchored", Variant::Bool(true));
    let by_query = make_part(&dom, &query, "ByQuery", (2.0, 2.0, 2.0), (620.0, 0.0, 0.0));
    set(&by_query, "Anchored", Variant::Bool(true));

    make_script(&dom, &service, "WorldProbe", WORLD_SOURCE);
    dom
}

fn build_terrain_place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let _workspace = root
        .get_service("Workspace")
        .expect("create Workspace")
        .expect("Workspace is a service");
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    make_script(&dom, &service, "TerrainProbe", TERRAIN_SOURCE);
    dom
}

fn make_part(
    dom: &Dom,
    parent: &Instance,
    name: &str,
    size: (f32, f32, f32),
    position: (f32, f32, f32),
) -> Instance {
    let part = dom
        .new_instance_with_parent("Part", Some(parent))
        .expect("create Part");
    part.set_name(name).expect("name Part");
    set(
        &part,
        "Size",
        Variant::Vector3(Vector3::new(size.0, size.1, size.2)),
    );
    set(
        &part,
        "CFrame",
        Variant::CFrame(CFrame::new(position.0, position.1, position.2)),
    );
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

fn run(dom: Dom) -> Vec<String> {
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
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
fn world_members_follow_the_documented_contract() {
    assert_eq!(run(build_world_place()), WORLD_EXPECTED);
}

#[test]
fn terrain_legacy_and_voxel_members_round_trip() {
    assert_eq!(run(build_terrain_place()), TERRAIN_EXPECTED);
}
