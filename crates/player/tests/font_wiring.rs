//! The windowed GUI measurement and glyph path use one package font set.

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use player::client::overlay::{GuiFrame, GuiOverlay, NullImageResolver};
use player::engine::{ContentConfig, ContentHost, Engine, PlaceClasses};
use rbx_dom::{Dom, Instance};
use rbx_gui::{FontWeight, Viewport as GuiViewport};
use rbx_math::{UDim2, Vector2};
use rbx_script::ScriptContextKind;
use rbx_variant::Variant;

const DT: f64 = 1.0 / 60.0;

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    instance.set_name(name).expect("name");
    instance
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn write_layout(directory: &Path) {
    let fonts = directory.join("rbxasset/fonts");
    fs::create_dir_all(fonts.join("families")).expect("font dirs");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rbx-gui/testdata");
    fs::copy(
        source.join("OpenTestSans-Regular.ttf"),
        fonts.join("OpenTestSans-Regular.ttf"),
    )
    .expect("regular");
    fs::copy(
        source.join("OpenTestSans-Bold.ttf"),
        fonts.join("OpenTestSans-Bold.ttf"),
    )
    .expect("bold");
    fs::write(
        fonts.join("families/BuilderSans.json"),
        r#"{
            "name": "Builder Sans",
            "faces": [
                {"name": "Regular", "weight": 400, "style": "normal",
                 "assetId": "rbxasset://fonts/OpenTestSans-Regular.ttf"},
                {"name": "Bold", "weight": 700, "style": "normal",
                 "assetId": "rbxasset://fonts/OpenTestSans-Bold.ttf"}
            ]
        }"#,
    )
    .expect("family");
}

#[test]
fn text_bounds_and_glyphs_use_the_same_package_fonts() {
    let root = std::env::temp_dir().join(format!("rbx-player-font-wiring-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("content")).expect("temp root");
    write_layout(&root.join("content"));
    let place = root.join("place.rbxlx");
    fs::write(&place, b"<roblox version=\"4\"></roblox>").expect("place");

    let dom = Dom::new(PlaceClasses::default());
    let starter_gui = dom
        .root()
        .get_service("StarterGui")
        .expect("StarterGui")
        .expect("service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Hud");
    let label = make(&dom, "TextLabel", &screen, "Title");
    set(
        &label,
        "Size",
        Variant::UDim2(UDim2::from_offset(400.0, 100.0)),
    );
    set(&label, "Text", Variant::String("Hello".to_owned()));
    set(&label, "TextSize", Variant::Float32(32.0));

    let config = ContentConfig::resolve(&place, Some(root.join("content"))).expect("config");
    let content = Rc::new(RefCell::new(ContentHost::new(&config).expect("content")));
    let mut engine =
        Engine::with_content(dom, ScriptContextKind::Client, Rc::clone(&content)).expect("engine");
    assert!(engine.install_package_fonts());
    engine.boot();
    engine.advance(DT);

    let fonts = engine.gui_font().expect("installed fonts");
    assert_eq!(fonts.default_family_name().as_deref(), Some("Builder Sans"));
    let resolved = fonts
        .registry()
        .resolve(&rbx_gui::FontFace::default())
        .expect("default face");
    assert_eq!(resolved.weight, FontWeight::REGULAR);

    let dom = engine.context().dom();
    let viewport = GuiViewport::desktop(Vector2::new(1280.0, 720.0), Vector2::ZERO);
    let frame = GuiFrame::build(&dom, fonts.as_ref(), &viewport, Vector2::ZERO).expect("gui frame");
    let bounds = label.get_property("TextBounds").expect("TextBounds");
    let Variant::Vector2(bounds) = bounds else {
        panic!("TextBounds is not a Vector2: {bounds:?}");
    };
    let expected = fonts
        .registry()
        .advance("Hello", &rbx_gui::FontFace::default(), 32.0)
        .expect("advance");
    assert!(
        (bounds.x - expected).abs() < 1e-3,
        "{bounds:?} vs {expected}"
    );

    let mut overlay = GuiOverlay::with_fonts(Box::new(NullImageResolver), fonts.as_ref().clone())
        .expect("overlay");
    overlay
        .prepare(
            frame.draw_list(),
            &frame.image_owners,
            1.0,
            Vector2::new(1280.0, 720.0),
        )
        .expect("prepare");
    assert!(!overlay.glyphs().is_empty(), "no glyphs reached the atlas");
    assert!(!overlay.draw_list().commands.is_empty());

    let _ = fs::remove_dir_all(root);
}
