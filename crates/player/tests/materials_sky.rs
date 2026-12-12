//! Sky and material texture capture.
//!
//! The test builds a small place with Grass, Brick, Slate and WoodPlanks parts
//! and a default `Sky`, runs the headless player and keeps the capture under
//! `target/`. It is ignored by default because it needs a GPU adapter.

use std::path::Path;
use std::process::Command;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, Vector3};
use rbx_variant::{EnumValue, Variant};

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root")
}

fn set(instance: &Instance, name: &str, value: Variant) {
    instance
        .set_property(name, value.clone())
        .or_else(|_| instance.load_property(name, value))
        .unwrap_or_else(|error| panic!("set {name} on {}: {error}", instance.name()));
}

fn part(
    dom: &Dom,
    workspace: &Instance,
    name: &str,
    size: Vector3,
    position: Vector3,
    material: u32,
    color: Color3,
) {
    let instance = dom
        .new_instance_with_parent("Part", Some(workspace))
        .expect("part");
    set(&instance, "Name", Variant::String(name.to_owned()));
    set(&instance, "Anchored", Variant::Bool(true));
    set(&instance, "Size", Variant::Vector3(size));
    set(
        &instance,
        "CFrame",
        Variant::CFrame(CFrame::new(position.x, position.y, position.z)),
    );
    set(&instance, "Material", Variant::Enum(EnumValue(material)));
    set(&instance, "Color", Variant::Color3(color));
}

fn materials_place() -> Vec<u8> {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    let root = dom.root();
    let workspace = root.get_service("Workspace").unwrap().unwrap();
    let camera = dom
        .new_instance_with_parent("Camera", Some(&workspace))
        .expect("camera");
    set(
        &camera,
        "CFrame",
        Variant::CFrame(CFrame::look_at(
            Vector3::new(0.0, 14.0, 42.0),
            Vector3::new(0.0, 4.0, 0.0),
        )),
    );
    set(&camera, "FieldOfView", Variant::Float32(65.0));
    workspace
        .load_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .expect("current camera");
    // Terrain: a grass field, a slate outcrop and a pond, serialised
    // directly into the `Terrain` instance so the real voxel mesher and
    // terrain material path are exercised.
    let mut terrain_data = rbx_terrain::Terrain::new();
    terrain_data
        .fill_block(
            CFrame::new(0.0, -4.0, 0.0),
            Vector3::new(220.0, 8.0, 220.0),
            rbx_terrain::Material::Grass,
        )
        .expect("grass terrain");
    terrain_data
        .fill_block(
            CFrame::new(35.0, 0.0, 0.0),
            Vector3::new(24.0, 8.0, 70.0),
            rbx_terrain::Material::Slate,
        )
        .expect("slate terrain");
    terrain_data
        .fill_block(
            CFrame::new(0.0, 1.0, -28.0),
            Vector3::new(44.0, 4.0, 40.0),
            rbx_terrain::Material::Water,
        )
        .expect("pond");
    let serialized = terrain_data.to_serialized();
    let terrain = dom
        .new_instance_with_parent("Terrain", Some(&workspace))
        .expect("terrain");
    set(
        &terrain,
        "SmoothGrid",
        Variant::BinaryString(serialized.smooth_grid),
    );
    set(
        &terrain,
        "PhysicsGrid",
        Variant::BinaryString(serialized.physics_grid),
    );
    set(
        &terrain,
        "MaterialColors",
        Variant::BinaryString(serialized.material_colors),
    );
    part(
        &dom,
        &workspace,
        "BrickWall",
        Vector3::new(28.0, 16.0, 2.0),
        Vector3::new(-8.0, 8.0, -6.0),
        848,
        Color3::from_rgb(168.0, 96.0, 63.0),
    );
    part(
        &dom,
        &workspace,
        "SlatePillar",
        Vector3::new(5.0, 20.0, 5.0),
        Vector3::new(12.0, 10.0, 2.0),
        800,
        Color3::from_rgb(90.0, 108.0, 118.0),
    );
    part(
        &dom,
        &workspace,
        "WoodPlatform",
        Vector3::new(18.0, 1.0, 10.0),
        Vector3::new(8.0, 3.0, 10.0),
        528,
        Color3::from_rgb(150.0, 110.0, 70.0),
    );
    let tree = rbx_formats::dom::dom_to_tree(&root.children()).expect("place tree");
    let mut bytes = Vec::new();
    rbx_formats::xml::write(&tree, &mut bytes).expect("place XML");
    bytes
}

/// Captures the sky and the textured materials.
#[test]
#[ignore = "requires a GPU adapter and Roblox content packages; writes target/headless/materials/"]
fn headless_materials_and_sky_capture() {
    let directory = repo_root().join("target/headless/materials");
    std::fs::create_dir_all(&directory).expect("headless directory");
    let place = materials_place();
    let place_path = directory.join("materials-demo.rbxlx");
    std::fs::write(&place_path, &place).expect("demo place written");
    let capture = directory.join("materials-after.png");
    let _ = std::fs::remove_file(&capture);
    let output = Command::new(env!("CARGO_BIN_EXE_player"))
        .args([
            "play",
            place_path.to_str().unwrap(),
            "--headless",
            "--size",
            "1280x720",
            "--mute",
            "--frames",
            "60",
            "--dt",
            "0.0166667",
            "--capture",
            &format!("55:{}", capture.display()),
        ])
        .current_dir(repo_root())
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("player spawns");
    assert!(
        output.status.success(),
        "player failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(capture.exists(), "capture was not written");
    let metadata = std::fs::metadata(&capture).expect("capture metadata");
    assert!(metadata.len() > 10_000, "capture is implausibly small");
}
