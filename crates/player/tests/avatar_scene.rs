//! The avatar presentation reaches the renderer's scene description.
//!
//! These use a synthetic content directory (the crate's test fixture rule):
//! `rbxasset://` paths resolve from the place's `content/` overlay, so no
//! network and no Roblox-owned files are involved.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_math::Color3;
use rbx_script::ScriptContextKind;
use rbx_variant::{EnumValue, Variant};

/// A one-pixel opaque test image, PNG encoded.
fn png(rgba: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(&rgba).expect("png data");
    }
    bytes
}

/// A FileMesh 1.01 quad: destination `0..4` in texture pixels, UV `0..1`.
fn compositing_quad() -> Vec<u8> {
    let mut text = b"version 1.01\n2\n".to_vec();
    for (position, uv) in [
        ([0.0, 0.0, 0.0], [0.0, 0.0]),
        ([4.0, 0.0, 0.0], [1.0, 0.0]),
        ([4.0, 4.0, 0.0], [1.0, 1.0]),
        ([0.0, 0.0, 0.0], [0.0, 0.0]),
        ([4.0, 4.0, 0.0], [1.0, 1.0]),
        ([0.0, 4.0, 0.0], [0.0, 1.0]),
    ] {
        text.extend_from_slice(
            format!(
                "[{}, {}, {}][0, 0, 1][{}, {}, 0]",
                position[0], position[1], position[2], uv[0], uv[1]
            )
            .as_bytes(),
        );
    }
    text
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

/// Builds a temporary place whose content overlay carries the fixtures.
struct Fixture {
    root: std::path::PathBuf,
    dom: Dom,
    content: Rc<RefCell<engine::ContentHost>>,
}

impl Fixture {
    fn new(label: &str, with_avatar_mesh: bool) -> Self {
        let root = std::env::temp_dir().join(format!(
            "rustblox-avatar-scene-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("content/rbxasset/textures")).unwrap();
        fs::write(
            root.join("content/rbxasset/textures/avatar-probe.png"),
            png([0, 255, 0, 255]),
        )
        .unwrap();
        if with_avatar_mesh {
            fs::create_dir_all(root.join("content/rbxasset/avatar/compositing")).unwrap();
            fs::write(
                root.join("content/rbxasset/avatar/compositing/R15CompositTorsoBase.mesh"),
                compositing_quad(),
            )
            .unwrap();
        }
        let place = root.join("place.rbxlx");
        fs::write(&place, b"<roblox version=\"4\"></roblox>").unwrap();
        let config = engine::ContentConfig::resolve(&place, None).expect("content config");
        let content = Rc::new(RefCell::new(
            engine::ContentHost::new(&config).expect("content host"),
        ));
        let dom = Dom::new(engine::PlaceClasses::default());
        Self { root, dom, content }
    }

    fn finish(&self) -> Engine {
        let mut engine = Engine::with_content(
            self.dom.clone(),
            ScriptContextKind::Client,
            Rc::clone(&self.content),
        )
        .unwrap();
        engine.boot();
        for _ in 0..4 {
            engine.advance(1.0 / 60.0);
        }
        engine
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Attaches a `Shirt` whose atlas resolves to the fixture image.
fn add_shirt(dom: &Dom, model: &Instance) {
    let shirt = dom.create_for_load("Shirt").unwrap();
    set(&shirt, "Name", Variant::String("Shirt".to_owned()));
    set(
        &shirt,
        "ShirtTemplate",
        Variant::ContentId(rbx_variant::ContentId(
            "rbxasset://textures/avatar-probe.png".to_owned(),
        )),
    );
    shirt.set_parent(Some(model)).unwrap();
}

#[test]
fn r15_clothing_bakes_a_torso_texture_from_the_atlas() {
    let fixture = Fixture::new("r15", true);
    let workspace = fixture
        .dom
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let model = engine::native_r15_rig(&fixture.dom, "Rig").unwrap();
    add_shirt(&fixture.dom, &model);
    set(
        &model
            .find_first_child_of_class("Humanoid")
            .expect("Humanoid"),
        "RigType",
        Variant::Enum(EnumValue(1)),
    );
    model.set_parent(Some(&workspace)).unwrap();
    let mut engine = fixture.finish();
    // The first build requests the atlases; the next content phase decodes
    // them and the following build sees the textures.
    let _ = engine.build_frame_input(&Default::default());
    engine.advance(1.0 / 60.0);
    let input = engine.build_frame_input(&Default::default());
    let torso = input
        .scene
        .parts
        .iter()
        .find(|part| part.path.ends_with("Rig.UpperTorso"))
        .expect("the torso reaches the scene");
    let texture = torso.texture.as_ref().expect("the baked clothing texture");
    assert_eq!((texture.width, texture.height), (4, 4));
    assert_eq!(
        &texture.rgba[..4],
        &[0, 255, 0, 255],
        "the atlas covers the unwrap quad"
    );
}

#[test]
fn r6_clothing_overlays_carry_the_atlas_rectangles() {
    let fixture = Fixture::new("r6", false);
    let workspace = fixture
        .dom
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let model = engine::native_r6_rig(&fixture.dom, "Rig").unwrap();
    add_shirt(&fixture.dom, &model);
    model.set_parent(Some(&workspace)).unwrap();
    let mut engine = fixture.finish();
    // The first build requests the atlases; the next content phase decodes
    // them and the following build sees the textures.
    let _ = engine.build_frame_input(&Default::default());
    engine.advance(1.0 / 60.0);
    let input = engine.build_frame_input(&Default::default());
    let torso = input
        .scene
        .parts
        .iter()
        .find(|part| part.path.ends_with("Rig.Torso"))
        .expect("the torso reaches the scene");
    assert_eq!(torso.decals.len(), 6, "one overlay per block face");
    for decal in &torso.decals {
        assert!(decal.texture.is_some(), "the shirt atlas loads");
        assert_eq!(decal.color, Color3::new(1.0, 1.0, 1.0));
    }
    let rbx_render::OverlayPlacement::Decal(params) = torso.decals[0].placement else {
        panic!("a decal placement");
    };
    assert!((params.uv_scale.x - 0.219).abs() < 1e-3);
    assert!((params.uv_scale.y - 0.229).abs() < 1e-3);
}

#[test]
fn arms_and_legs_have_their_own_atlas_columns() {
    let fixture = Fixture::new("limbs", false);
    let workspace = fixture
        .dom
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    let model = engine::native_r6_rig(&fixture.dom, "Rig").unwrap();
    add_shirt(&fixture.dom, &model);
    model.set_parent(Some(&workspace)).unwrap();
    let mut engine = fixture.finish();
    // The first build requests the atlases; the next content phase decodes
    // them and the following build sees the textures.
    let _ = engine.build_frame_input(&Default::default());
    engine.advance(1.0 / 60.0);
    let input = engine.build_frame_input(&Default::default());
    let left_arm = input
        .scene
        .parts
        .iter()
        .find(|part| part.path.ends_with("Rig.Left Arm"))
        .expect("the left arm reaches the scene");
    let right_arm = input
        .scene
        .parts
        .iter()
        .find(|part| part.path.ends_with("Rig.Right Arm"))
        .expect("the right arm reaches the scene");
    let rbx_render::OverlayPlacement::Decal(left) = left_arm.decals[0].placement else {
        panic!("a decal placement");
    };
    let rbx_render::OverlayPlacement::Decal(right) = right_arm.decals[0].placement else {
        panic!("a decal placement");
    };
    assert!((right.uv_offset.x - left.uv_offset.x - 0.494).abs() < 1e-3);
}

/// A `Part` with a `SpecialMesh` child, for the mesh-type tests.
fn add_special_mesh(
    dom: &Dom,
    workspace: &Instance,
    name: &str,
    mesh_type: u32,
    scale: f32,
    mesh_id: Option<&str>,
    texture_id: Option<&str>,
) -> Instance {
    let part = dom.create_for_load("Part").unwrap();
    set(&part, "Name", Variant::String(name.to_owned()));
    set(
        &part,
        "Size",
        Variant::Vector3(rbx_math::Vector3::new(2.0, 1.0, 1.0)),
    );
    set(
        &part,
        "CFrame",
        Variant::CFrame(rbx_math::CFrame::new(0.0, 5.0, 0.0)),
    );
    part.set_parent(Some(workspace)).unwrap();
    let mesh = dom.create_for_load("SpecialMesh").unwrap();
    set(&mesh, "Name", Variant::String("Mesh".to_owned()));
    set(&mesh, "MeshType", Variant::Enum(EnumValue(mesh_type)));
    set(
        &mesh,
        "Scale",
        Variant::Vector3(rbx_math::Vector3::new(scale, scale, scale)),
    );
    if let Some(mesh_id) = mesh_id {
        set(
            &mesh,
            "MeshId",
            Variant::ContentId(rbx_variant::ContentId(mesh_id.to_owned())),
        );
    }
    if let Some(texture_id) = texture_id {
        set(
            &mesh,
            "TextureId",
            Variant::ContentId(rbx_variant::ContentId(texture_id.to_owned())),
        );
    }
    mesh.set_parent(Some(&part)).unwrap();
    part
}

#[test]
fn special_mesh_types_replace_and_scale_the_part_geometry() {
    let fixture = Fixture::new("mesh-types", false);
    let workspace = fixture
        .dom
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    // `Head` (0) is the canonical rounded block scaled only by `Scale`, so
    // the 2×1×1 parent part must not stretch it to 2.5 studs.
    add_special_mesh(&fixture.dom, &workspace, "HeadProbe", 0, 1.25, None, None);
    // The deprecated `Torso` (1) scales the same way.
    add_special_mesh(&fixture.dom, &workspace, "TorsoProbe", 1, 1.0, None, None);
    // `Cylinder` (4) keeps its cross-section circular.
    add_special_mesh(
        &fixture.dom,
        &workspace,
        "CylinderProbe",
        4,
        2.0,
        None,
        None,
    );
    // `Wedge` (2) maps to the wedge primitive; `RightAngleRamp` (10) is the
    // deprecated name for the same silhouette.
    add_special_mesh(&fixture.dom, &workspace, "WedgeProbe", 2, 1.0, None, None);
    add_special_mesh(
        &fixture.dom,
        &workspace,
        "RightRampProbe",
        10,
        1.0,
        None,
        None,
    );
    // `Prism` (7) is a generated unit mesh scaled by the part's `Size`.
    add_special_mesh(&fixture.dom, &workspace, "PrismProbe", 7, 2.0, None, None);
    let mut engine = fixture.finish();
    let input = engine.build_frame_input(&Default::default());
    let part = |name: &str| {
        input
            .scene
            .parts
            .iter()
            .find(|part| part.path.ends_with(name))
            .unwrap_or_else(|| panic!("{name} reaches the scene"))
    };
    use rbx_render::{Bounds, Geometry, PartShape};
    let Geometry::Mesh { mesh, size } = part("HeadProbe").geometry.clone() else {
        panic!("the head is a generated mesh");
    };
    assert_eq!(size, rbx_math::Vector3::new(1.25, 1.25, 1.25));
    assert_eq!(
        mesh.bounds,
        Bounds::from_center_size(rbx_math::Vector3::ZERO, rbx_math::Vector3::ONE)
    );
    assert!(mesh.triangle_count() > 300);
    let Geometry::Mesh { size, .. } = part("TorsoProbe").geometry.clone() else {
        panic!("the torso is a generated mesh");
    };
    assert_eq!(size, rbx_math::Vector3::ONE);
    assert_eq!(
        part("CylinderProbe").geometry,
        Geometry::Primitive {
            shape: PartShape::Cylinder,
            size: rbx_math::Vector3::new(4.0, 2.0, 2.0),
        }
    );
    assert_eq!(
        part("WedgeProbe").geometry,
        Geometry::Primitive {
            shape: PartShape::Wedge,
            size: rbx_math::Vector3::new(2.0, 1.0, 1.0),
        }
    );
    assert_eq!(
        part("RightRampProbe").geometry,
        Geometry::Primitive {
            shape: PartShape::Wedge,
            size: rbx_math::Vector3::new(2.0, 1.0, 1.0),
        }
    );
    let Geometry::Mesh { size, .. } = part("PrismProbe").geometry.clone() else {
        panic!("the prism is a generated mesh");
    };
    assert_eq!(size, rbx_math::Vector3::new(4.0, 2.0, 2.0));
}

#[test]
fn a_file_mesh_special_mesh_uses_its_texture_and_a_missing_mesh_falls_back() {
    let fixture = Fixture::new("file-mesh", false);
    fs::create_dir_all(fixture.root.join("content/rbxasset/avatar")).unwrap();
    fs::write(
        fixture.root.join("content/rbxasset/avatar/probe.mesh"),
        compositing_quad(),
    )
    .unwrap();
    let workspace = fixture
        .dom
        .root()
        .get_service("Workspace")
        .unwrap()
        .unwrap();
    add_special_mesh(
        &fixture.dom,
        &workspace,
        "FileMeshProbe",
        5,
        1.0,
        Some("rbxasset://avatar/probe.mesh"),
        Some("rbxasset://textures/avatar-probe.png"),
    );
    // A `FileMesh` with no loadable asset keeps the parent primitive shape
    // and does not apply its texture.
    add_special_mesh(
        &fixture.dom,
        &workspace,
        "MissingMeshProbe",
        5,
        1.0,
        Some("rbxasset://avatar/missing.mesh"),
        Some("rbxasset://textures/avatar-probe.png"),
    );
    let mut engine = fixture.finish();
    // The first build requests the mesh; the next content phase decodes it.
    let _ = engine.build_frame_input(&Default::default());
    engine.advance(1.0 / 60.0);
    let input = engine.build_frame_input(&Default::default());
    let part = |name: &str| {
        input
            .scene
            .parts
            .iter()
            .find(|part| part.path.ends_with(name))
            .unwrap_or_else(|| panic!("{name} reaches the scene"))
    };
    let file_mesh = part("FileMeshProbe");
    assert!(matches!(
        file_mesh.geometry,
        rbx_render::Geometry::Mesh { .. }
    ));
    assert!(file_mesh.texture.is_some(), "the FileMesh texture loads");
    let missing = part("MissingMeshProbe");
    assert!(matches!(
        missing.geometry,
        rbx_render::Geometry::Primitive {
            shape: rbx_render::PartShape::Block,
            ..
        }
    ));
    assert!(missing.texture.is_none(), "a missing mesh has no texture");
}
