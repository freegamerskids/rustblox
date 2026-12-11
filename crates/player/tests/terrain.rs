//! End-to-end terrain tests through `player::engine`.
//!
//! fixtures exercise the Luau `Terrain` API, the physics queries and
//! contacts, water buoyancy, the Humanoid swimming sensor, a binary place
//! round trip and opaque Expanded-Terrain storage. Every assertion observes
//! the live instance tree or the script output, never a terrain internal.

use std::collections::{BTreeMap, HashMap};

use player::engine::{self, Engine};
use rbx_dom::Dom;
use rbx_formats::{Item, Tree};
use rbx_math::{CFrame, Vector3};
use rbx_script::{OutputKind, ScriptContextKind, TerrainProvider};
use rbx_variant::{AssetContentMap, AssetContentMapEntry, ProtectedString, Ref, Variant};

const DT: f64 = 1.0 / 60.0;

fn add_script(dom: &Dom, name: &str, source: &str) -> rbx_dom::Instance {
    let server = dom
        .root()
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    let script = dom.create_for_load("Script").expect("create Script");
    script.set_name(name).expect("name the script");
    script
        .set_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("set Source");
    script.set_parent(Some(&server)).expect("parent the script");
    script
}

fn outputs(engine: &Engine) -> Vec<String> {
    assert!(
        engine.errors().is_empty(),
        "unexpected script errors: {:?}",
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

fn engine_with_script(source: &str) -> Engine {
    let dom = Dom::new(engine::PlaceClasses::default());
    add_script(&dom, "TerrainProbe", source);
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.boot();
    engine
}

fn encode(dom: &Dom) -> Vec<u8> {
    let roots = dom.root().children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export place");
    let mut bytes = Vec::new();
    rbx_formats::binary::write(&tree, &mut bytes).expect("write binary place");
    bytes
}

#[test]
fn luau_api_matches_the_spec_vectors() {
    let engine = engine_with_script(
        r#"
local terrain = workspace.Terrain
print("exists", terrain ~= nil, terrain:CountCells(), terrain.MaxExtents.Min.X,
    terrain.MaxExtents.Max.X)

terrain:FillBlock(CFrame.new(8, 8, 8), Vector3.new(16, 16, 16), Enum.Material.Grass)
print("fill", terrain:CountCells())

local hit = workspace:Raycast(Vector3.new(7, 40, 7), Vector3.new(0, -40, 0))
print("ray", hit ~= nil, hit.Instance == terrain, hit.Position.X, hit.Position.Y,
    hit.Position.Z, hit.Normal.X, hit.Normal.Y, hit.Normal.Z, hit.Distance,
    hit.Material.Name)

local region = Region3.new(Vector3.new(0, 0, 0), Vector3.new(8, 4, 4))
local materials, occupancies = terrain:ReadVoxels(region, 4)
print("read", materials.Size.X, materials.Size.Y, materials.Size.Z,
    materials[1][1][1].Name, occupancies[1][1][1], materials[2][1][1].Name)

local channels = terrain:ReadVoxelChannels(region, 4,
    {"SolidMaterial", "SolidMaterialIndex", "SolidOccupancy", "LiquidOccupancy"})
print("channels", channels.Size.X, channels.SolidMaterial[1][1][1].Name,
    channels.SolidMaterialIndex[1][1][1], channels.SolidOccupancy[1][1][1],
    channels.LiquidOccupancy[1][1][1])

terrain:FillBlock(CFrame.new(8, 18, 8), Vector3.new(16, 4, 16), Enum.Material.Water)
local water_hit = workspace:Raycast(Vector3.new(7, 40, 7), Vector3.new(0, -40, 0))
print("waterhit", water_hit.Material.Name, water_hit.Position.Y, water_hit.Distance)
local dry = RaycastParams.new()
dry.IgnoreWater = true
local solid_hit = workspace:Raycast(Vector3.new(7, 40, 7), Vector3.new(0, -40, 0), dry)
print("ignorewater", solid_hit.Material.Name, solid_hit.Position.Y, solid_hit.Distance)
terrain.CanQuery = false
print("noquery", workspace:Raycast(Vector3.new(7, 40, 7), Vector3.new(0, -40, 0)) == nil)
terrain.CanQuery = true
local exclude_terrain = RaycastParams.new()
exclude_terrain.ExcludeInstances = {terrain}
print("exclude", workspace:Raycast(Vector3.new(7, 40, 7), Vector3.new(0, -40, 0),
    exclude_terrain) == nil)
local include_terrain = RaycastParams.new()
include_terrain.IncludeInstances = {terrain}
print("include", workspace:Raycast(Vector3.new(7, 40, 7), Vector3.new(0, -40, 0),
    include_terrain) ~= nil)
terrain.CanCollide = false
local respect = RaycastParams.new()
respect.RespectCanCollide = true
print("nocollide", workspace:Raycast(Vector3.new(7, 40, 7), Vector3.new(0, -40, 0),
    respect) == nil)
terrain.CanCollide = true

local copied = terrain:CopyRegion(Region3int16.new(Vector3int16.new(0, 0, 0),
    Vector3int16.new(2, 1, 1)))
print("copy", copied.ExtentsMin.X, copied.ExtentsMax.X, copied.SizeInCells.X,
    copied.IsSmooth, copied.SmoothGrid ~= nil, typeof(copied))
terrain:Clear()
print("cleared", terrain:CountCells())
terrain:PasteRegion(copied, Vector3int16.new(4, 0, 0), false)
local pasted, pasted_occupancy = terrain:ReadVoxels(Region3.new(Vector3.new(16, 0, 0),
    Vector3.new(24, 4, 4)), 4)
print("paste", terrain:CountCells(), pasted[1][1][1].Name, pasted_occupancy[1][1][1],
    pasted[2][1][1].Name, pasted_occupancy[2][1][1])

terrain:Clear()
terrain:WriteVoxels(Region3.new(Vector3.new(0, 0, 0), Vector3.new(8, 4, 4)), 4,
    {{{Enum.Material.Sand}}, {{Enum.Material.Sand}}}, {{{0.5}}, {{0.5}}})
local written, written_occupancy = terrain:ReadVoxels(
    Region3.new(Vector3.new(0, 0, 0), Vector3.new(8, 4, 4)), 4)
print("writevoxels", written[1][1][1].Name, written_occupancy[1][1][1],
    written[2][1][1].Name, written_occupancy[2][1][1])

terrain:WriteVoxelChannels(Region3.new(Vector3.new(0, 0, 0), Vector3.new(4, 4, 4)), 4, {
    SolidMaterial = {{{Enum.Material.Grass}}},
    SolidOccupancy = {{{0.5}}},
    LiquidOccupancy = {{{1}}},
})
local mixed = terrain:ReadVoxelChannels(
    Region3.new(Vector3.new(0, 0, 0), Vector3.new(4, 4, 4)), 4,
    {"SolidMaterial", "SolidOccupancy", "LiquidOccupancy"})
print("writechannels", mixed.SolidMaterial[1][1][1].Name,
    mixed.SolidOccupancy[1][1][1], mixed.LiquidOccupancy[1][1][1])

local ball = Instance.new("Part")
ball.Size = Vector3.new(1, 1, 1)
ball.CFrame = CFrame.new(0, 0, 0)
ball.Anchored = true
ball.Parent = workspace
print("cells", terrain:CellCenterToWorld(0, 0, 0).X,
    terrain:CellCornerToWorld(0, 0, 0).Y,
    terrain:WorldToCell(Vector3.new(-0.001, 3.999, 4)).X,
    terrain:WorldToCell(Vector3.new(-0.001, 3.999, 4)).Y,
    terrain:WorldToCell(Vector3.new(-0.001, 3.999, 4)).Z)

print("colors", terrain:GetMaterialColor(Enum.Material.Grass).R > 0.4,
    terrain:GetMaterialColor(Enum.Material.Grass).G > 0.4)
terrain:SetMaterialColor(Enum.Material.Grass, Color3.fromRGB(1, 2, 3))
local color = terrain:GetMaterialColor(Enum.Material.Grass)
print("setcolor", math.floor(color.R * 255 + 0.5), math.floor(color.G * 255 + 0.5),
    math.floor(color.B * 255 + 0.5))

terrain.WaterWaveSize = 2
terrain.WaterWaveSpeed = 200
terrain.WaterTransparency = -1
terrain.GrassLength = 5
print("clamped", terrain.WaterWaveSize, terrain.WaterWaveSpeed,
    terrain.WaterTransparency, terrain.GrassLength)

terrain:Clear()
terrain:FillBall(Vector3.new(2, 2, 2), 4, Enum.Material.Rock)
print("ball", terrain:CountCells())
terrain:Clear()
terrain:FillCylinder(CFrame.new(2, 2, 2), 8, 5, Enum.Material.Rock)
print("cylinder", terrain:CountCells())
terrain:Clear()
terrain:FillWedge(CFrame.new(4, 4, 4), Vector3.new(12, 12, 12), Enum.Material.Grass)
print("wedge", terrain:CountCells())
terrain:Clear()
terrain:FillRegion(Region3.new(Vector3.new(0, 0, 0), Vector3.new(8, 8, 8)), 4,
    Enum.Material.Grass)
print("region", terrain:CountCells())
"#,
    );
    let lines = outputs(&engine);
    assert_eq!(
        lines,
        vec![
            "exists true 0 -32000 32000".to_owned(),
            "fill 64".to_owned(),
            "ray true true 7 16 7 0 1 0 24 Grass".to_owned(),
            "read 2 1 1 Grass 1 Grass".to_owned(),
            "channels 2 Grass 0 1 0".to_owned(),
            "waterhit Water 20 20".to_owned(),
            "ignorewater Grass 16 24".to_owned(),
            "noquery true".to_owned(),
            "exclude true".to_owned(),
            "include true".to_owned(),
            "nocollide true".to_owned(),
            "copy 0 2 2 true true TerrainRegion".to_owned(),
            "cleared 0".to_owned(),
            "paste 2 Grass 1 Grass 1".to_owned(),
            "writevoxels Sand 0.5 Sand 0.5".to_owned(),
            "writechannels Grass 0.5 0.5".to_owned(),
            "cells 2 0 -1 0 1".to_owned(),
            "colors true true".to_owned(),
            "setcolor 1 2 3".to_owned(),
            "clamped 1 100 0 1".to_owned(),
            "ball 1".to_owned(),
            "cylinder 10".to_owned(),
            "wedge 9".to_owned(),
            "region 8".to_owned(),
        ]
    );
}

#[test]
fn dropped_part_rests_on_filled_terrain() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.boot();
    let workspace = engine
        .data_model()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let terrain = workspace
        .find_first_child_of_class("Terrain")
        .expect("terrain exists");
    let terrain_engine = engine.terrain();
    {
        let mut terrain_engine = terrain_engine.borrow_mut();
        terrain_engine
            .fill_block(
                CFrame::new(0.0, 4.0, 0.0),
                Vector3::new(32.0, 8.0, 32.0),
                1280,
            )
            .expect("fill Rock");
    }
    assert_eq!(terrain_engine.borrow_mut().count_cells(), 8 * 8 * 2);
    let dom = engine.context().dom();
    let part = dom
        .new_instance_with_parent("Part", Some(&workspace))
        .unwrap();
    part.set_name("Dropper").unwrap();
    part.set_property("Size", Variant::Vector3(Vector3::new(4.0, 4.0, 4.0)))
        .unwrap();
    part.set_property("CFrame", Variant::CFrame(CFrame::new(0.0, 20.0, 0.0)))
        .unwrap();
    part.set_property("Anchored", Variant::Bool(false)).unwrap();
    part.set_property(
        "CustomPhysicalProperties",
        Variant::PhysicalProperties(Some(rbx_variant::CustomPhysicalProperties {
            density: 0.7,
            friction: 0.3,
            elasticity: 0.0,
            friction_weight: 1.0,
            elasticity_weight: 1.0,
            acoustic_absorption: 1.0,
        })),
    )
    .unwrap();
    let _ = terrain;
    for _ in 0..180 {
        engine.advance(DT);
    }
    let position = match part.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe.position(),
        other => panic!("CFrame = {other:?}"),
    };
    assert!(
        (position.y - 10.0).abs() < 0.25,
        "the part should rest on the y=8 terrain top, got {position:?}"
    );
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
}

#[test]
fn part_floats_in_water() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.boot();
    let workspace = engine
        .data_model()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let terrain_engine = engine.terrain();
    {
        let mut terrain = terrain_engine.borrow_mut();
        terrain
            .fill_block(
                CFrame::new(0.0, 16.0, 0.0),
                Vector3::new(32.0, 32.0, 32.0),
                2048,
            )
            .expect("fill Water");
    }
    let dom = engine.context().dom();
    let part = dom
        .new_instance_with_parent("Part", Some(&workspace))
        .unwrap();
    part.set_name("Floater").unwrap();
    let properties = rbx_variant::CustomPhysicalProperties {
        density: 0.5,
        friction: 0.3,
        elasticity: 0.0,
        friction_weight: 1.0,
        elasticity_weight: 1.0,
        acoustic_absorption: 1.0,
    };
    part.set_property("Size", Variant::Vector3(Vector3::new(4.0, 4.0, 4.0)))
        .unwrap();
    part.set_property("CFrame", Variant::CFrame(CFrame::new(0.0, 10.0, 0.0)))
        .unwrap();
    part.set_property("Anchored", Variant::Bool(false)).unwrap();
    part.set_property(
        "CustomPhysicalProperties",
        Variant::PhysicalProperties(Some(properties)),
    )
    .unwrap();
    for _ in 0..600 {
        engine.advance(DT);
    }
    let position = match part.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe.position(),
        other => panic!("CFrame = {other:?}"),
    };
    assert!(
        position.y > 24.0,
        "the density-0.5 part should float near the y=32 surface, got {position:?}"
    );
    assert!(
        (position.y - 30.0).abs() < 2.0,
        "the part should settle with about half its volume submerged, got {position:?}"
    );
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
}

#[test]
fn humanoid_enters_swimming_in_water() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let model = engine::build_default_character_at(&dom, "Swimmer", CFrame::new(0.0, 10.0, 0.0))
        .expect("build character");
    model.set_parent(Some(&workspace)).unwrap();
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.boot();
    let workspace = engine
        .data_model()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    {
        let terrain_engine = engine.terrain();
        let mut terrain = terrain_engine.borrow_mut();
        terrain
            .fill_block(
                CFrame::new(0.0, 16.0, 0.0),
                Vector3::new(32.0, 32.0, 32.0),
                2048,
            )
            .expect("fill Water");
    }
    let model = workspace.find_first_child("Swimmer", false).unwrap();
    let humanoid = model.find_first_child_of_class("Humanoid").unwrap();
    for _ in 0..4 {
        engine.advance(DT);
    }
    assert_eq!(
        engine.characters().borrow().state_of(humanoid.referent()),
        Some(4),
        "the Humanoid should be in HumanoidStateType.Swimming"
    );
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
}

#[test]
fn binary_round_trip_preserves_cells() {
    let source = r#"
local terrain = workspace.Terrain
terrain:FillBlock(CFrame.new(2, 2, 2), Vector3.new(4, 4, 4), Enum.Material.Grass)
terrain:FillBlock(CFrame.new(6, 2, 2), Vector3.new(4, 4, 4), Enum.Material.Sand)
terrain:FillBlock(CFrame.new(10, 2, 2), Vector3.new(4, 4, 4), Enum.Material.Rock)
terrain:SetMaterialColor(Enum.Material.Grass, Color3.fromRGB(1, 2, 3))
terrain.WaterColor = Color3.new(0.1, 0.2, 0.3)
terrain.WaterTransparency = 0.5
print("built", terrain:CountCells())
"#;
    let engine = engine_with_script(source);
    assert_eq!(outputs(&engine), vec!["built 3".to_owned()]);
    let bytes = encode(&engine.context().dom());
    let loaded = engine::load_place(&bytes).expect("load place");
    let mut engine = Engine::new(loaded.dom, ScriptContextKind::Server).expect("script host");
    engine.boot();
    engine.run(1, 0.0);
    let workspace = engine
        .data_model()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let terrain = workspace
        .find_first_child_of_class("Terrain")
        .expect("terrain exists");
    let _ = terrain;
    let engine_terrain = engine.terrain();
    let mut terrain = engine_terrain.borrow_mut();
    assert_eq!(terrain.count_cells(), 3);
    let voxels = terrain
        .read_voxels(
            rbx_math::Region3::new(Vector3::ZERO, Vector3::new(12.0, 4.0, 4.0)),
            4.0,
        )
        .expect("read the loaded cells");
    assert_eq!(voxels.size, rbx_math::Vector3int16::new(3, 1, 1));
    assert_eq!(voxels.materials[0], 1280);
    assert_eq!(voxels.materials[1], 1296);
    assert_eq!(voxels.materials[2], 896);
    assert!((voxels.occupancies[0] - 1.0).abs() < 1e-6);
    assert!((voxels.occupancies[2] - 1.0).abs() < 1e-6);
    let grass = terrain
        .get_material_color(1280)
        .expect("the Grass palette entry");
    assert!((grass.r - 1.0 / 255.0).abs() < 1e-6);
    assert!((grass.g - 2.0 / 255.0).abs() < 1e-6);
    assert!((grass.b - 3.0 / 255.0).abs() < 1e-6);
    let water = terrain.water_properties();
    assert!((water.transparency() - 0.5).abs() < 1e-6);
    assert!((water.color().r - 0.1).abs() < 1e-6);
    drop(terrain);
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
}

#[test]
fn paste_rejects_another_worlds_region() {
    use rbx_math::{Region3int16, Vector3int16};

    let first = Engine::new(
        Dom::new(engine::PlaceClasses::default()),
        ScriptContextKind::Server,
    )
    .expect("first host");
    let second = Engine::new(
        Dom::new(engine::PlaceClasses::default()),
        ScriptContextKind::Server,
    )
    .expect("second host");
    let first_terrain = first.terrain();
    let second_terrain = second.terrain();
    {
        let mut terrain = first_terrain.borrow_mut();
        terrain
            .fill_block(
                CFrame::new(2.0, 2.0, 2.0),
                Vector3::new(4.0, 4.0, 4.0),
                1280,
            )
            .expect("fill");
    }
    let snapshot = first_terrain
        .borrow_mut()
        .copy_region(Region3int16::new(
            Vector3int16::new(0, 0, 0),
            Vector3int16::new(1, 1, 1),
        ))
        .expect("copy");
    let result =
        second_terrain
            .borrow_mut()
            .paste_region(&snapshot, Vector3int16::new(4, 0, 0), false);
    assert!(result.is_err(), "a foreign TerrainRegion must be rejected");
    assert_eq!(second_terrain.borrow_mut().count_cells(), 0);
}

#[test]
fn a_non_colliding_part_still_touches_terrain() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let source = r#"
local terrain = workspace.Terrain
terrain:FillBlock(CFrame.new(0, 4, 0), Vector3.new(32, 8, 32), Enum.Material.Rock)
local part = Instance.new("Part")
part.Name = "Sensor"
part.Size = Vector3.new(1, 1, 1)
part.CanCollide = false
part.CanTouch = true
part.CFrame = CFrame.new(0, 10, 0)
part.Touched:Connect(function(other)
    if other == terrain then print("terrain-touch true") end
end)
part.Parent = workspace
"#;
    add_script(&dom, "TouchProbe", source);
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("script host");
    engine.boot();
    for _ in 0..120 {
        engine.advance(DT);
    }
    let lines = outputs(&engine);
    assert!(
        lines.iter().any(|line| line == "terrain-touch true"),
        "expected a terrain Touched signal, got {lines:?}"
    );
    let workspace = engine
        .data_model()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let part = workspace.find_first_child("Sensor", false).expect("sensor");
    let position = match part.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => cframe.position(),
        other => panic!("CFrame = {other:?}"),
    };
    assert!(
        position.y < 8.0,
        "a CanCollide=false part should pass through, got {position:?}"
    );
}

#[test]
fn expanded_terrain_asset_map_round_trips_and_refuses_edits() {
    let workspace_ref = Ref::new(1).expect("referent");
    let terrain_ref = Ref::new(2).expect("referent");
    let map = AssetContentMap {
        bundle_asset_id: None,
        entries: vec![
            AssetContentMapEntry {
                key: "chunk".to_owned(),
                data: vec![0xDE, 0xAD, 0xBE, 0xEF],
            },
            AssetContentMapEntry {
                key: "empty".to_owned(),
                data: Vec::new(),
            },
        ],
    };

    let workspace = Item {
        referent: workspace_ref,
        class: "Workspace".to_owned(),
        properties: BTreeMap::from([("Name".to_owned(), Variant::String("Workspace".to_owned()))]),
        children: vec![terrain_ref],
        parent: None,
    };
    let terrain = Item {
        referent: terrain_ref,
        class: "Terrain".to_owned(),
        properties: BTreeMap::from([
            ("Name".to_owned(), Variant::String("Terrain".to_owned())),
            (
                "SmoothGrid".to_owned(),
                Variant::BinaryString(b"expanded-header".to_vec()),
            ),
            (
                "VoxelGridAssetContentMap".to_owned(),
                Variant::AssetContentMap(map.clone()),
            ),
        ]),
        children: Vec::new(),
        parent: Some(workspace_ref),
    };
    let tree = Tree {
        roots: vec![workspace_ref],
        items: HashMap::from([(workspace_ref, workspace), (terrain_ref, terrain)]),
        metadata: BTreeMap::new(),
    };

    let mut bytes = Vec::new();
    rbx_formats::binary::write(&tree, &mut bytes).expect("write the expanded-terrain place");
    let loaded = engine::load_place(&bytes).expect("load the expanded-terrain place");
    let mut engine = Engine::new(loaded.dom, ScriptContextKind::Server).expect("script host");
    engine.boot();

    let terrain_engine = engine.terrain();
    {
        let mut terrain = terrain_engine.borrow_mut();
        assert_eq!(terrain.count_cells(), 0, "expanded terrain reads as empty");
        assert!(
            terrain.clear().is_err(),
            "editing opaque expanded terrain must be refused"
        );
        assert!(
            terrain
                .diagnostics()
                .iter()
                .any(|line| line.to_ascii_lowercase().contains("expanded")),
            "expected an Expanded-Terrain diagnostic, got {:?}",
            terrain.diagnostics()
        );
    }

    let saved = encode(&engine.context().dom());
    let reread = rbx_formats::binary::read(&saved).expect("read the saved place");
    let saved_terrain = reread
        .items
        .values()
        .find(|item| item.class == "Terrain")
        .expect("the saved place keeps Terrain");
    assert_eq!(
        saved_terrain.properties.get("VoxelGridAssetContentMap"),
        Some(&Variant::AssetContentMap(map.clone())),
        "the opaque map survives a save unchanged"
    );

    let mut xml = Vec::new();
    rbx_formats::xml::write(&tree, &mut xml).expect("write the expanded-terrain XML place");
    let loaded = engine::load_place(&xml).expect("load the XML expanded-terrain place");
    let workspace = loaded
        .dom
        .root()
        .get_service("Workspace")
        .expect("workspace lookup")
        .expect("the XML place keeps Workspace");
    let terrain_instance = workspace
        .find_first_child_of_class("Terrain")
        .expect("the XML place keeps Terrain");
    assert_eq!(
        terrain_instance.get_property_for_load("VoxelGridAssetContentMap"),
        Some(Variant::AssetContentMap(map)),
        "the XML form carries the inline map"
    );
}
