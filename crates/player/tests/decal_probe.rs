//! Probe: a `Decal` texture reaches the scene after the content phase.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use player::engine::{self, Engine};
use rbx_dom::Dom;
use rbx_math::{CFrame, Vector3};
use rbx_script::ScriptContextKind;
use rbx_variant::{EnumValue, Variant};

#[test]
fn decal_texture_reaches_the_scene() {
    let root = std::env::temp_dir().join(format!("rustblox-decal-probe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("content/rbxasset/textures")).unwrap();
    // A one-pixel PNG is enough for the decoder.
    let png: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    fs::write(root.join("content/rbxasset/textures/face.png"), png).unwrap();
    let place = root.join("place.rbxlx");
    fs::write(&place, b"<roblox version=\"4\"></roblox>").unwrap();
    let config = engine::ContentConfig::resolve(&place, None).expect("content config");
    let content = Rc::new(RefCell::new(
        engine::ContentHost::new(&config).expect("content host"),
    ));
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let part = dom.create_for_load("Part").unwrap();
    part.load_property("Name", Variant::String("Board".to_owned()))
        .unwrap();
    part.load_property("Anchored", Variant::Bool(true)).unwrap();
    part.load_property("Size", Variant::Vector3(Vector3::new(4.0, 4.0, 1.0)))
        .unwrap();
    part.load_property("CFrame", Variant::CFrame(CFrame::new(0.0, 2.0, -6.0)))
        .unwrap();
    part.set_parent(Some(&workspace)).unwrap();
    let decal = dom.create_for_load("Decal").unwrap();
    decal
        .load_property("Name", Variant::String("Picture".to_owned()))
        .unwrap();
    decal
        .load_property("Face", Variant::Enum(EnumValue(5)))
        .unwrap();
    decal
        .load_property(
            "Texture",
            Variant::ContentId(rbx_variant::ContentId(
                "rbxasset://textures/face.png".to_owned(),
            )),
        )
        .unwrap();
    decal.set_parent(Some(&part)).unwrap();
    let camera = dom.create_for_load("Camera").unwrap();
    camera
        .load_property("CFrame", Variant::CFrame(CFrame::new(0.0, 2.0, 8.0)))
        .unwrap();
    camera.set_parent(Some(&workspace)).unwrap();
    workspace
        .load_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .unwrap();
    let mut engine = Engine::with_content(dom, ScriptContextKind::Client, content).unwrap();
    engine.boot();
    for _ in 0..4 {
        engine.advance(1.0 / 60.0);
    }
    let input = engine.build_frame_input(&Default::default());
    let board = input
        .scene
        .parts
        .iter()
        .find(|part| part.path.ends_with("Board"))
        .expect("the board reaches the scene");
    assert!(!board.decals.is_empty(), "the decal reaches the scene");
    assert!(
        board.decals[0].texture.is_some(),
        "the decal texture loads through the content phase"
    );
    let _ = PathBuf::from(&root);
    let _ = fs::remove_dir_all(&root);
}
