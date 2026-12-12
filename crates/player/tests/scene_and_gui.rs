//! End-to-end tests for the DOM-to-subsystem mappers.
//!
//! The render fixture builds a workspace with an opaque part, a transparent
//! part, a point light and a camera, and checks the snapshot's pass order,
//! light list and projection. The GUI fixture builds a `ScreenGui` with a
//! laid-out frame, a text label and a scrolling frame, then checks the written
//! absolute properties and the ordered hit list.

use player::engine::{
    GuiScene, MonospaceFontMetrics, SceneSettings, build_frame_input, build_snapshot,
};
use rbx_dom::{Dom, Instance};
use rbx_gui::{GuiLayout, Insets as GuiInsets, Viewport as GuiViewport};
use rbx_input::{GuiHitTest, GuiPointer, GuiPointerKind};
use rbx_math::{CFrame, Color3, UDim, UDim2, Vector2, Vector3};
use rbx_render::{LocalLightKind, Viewport};
use rbx_variant::{EnumValue, Variant};

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom.new_instance(class).expect("class is creatable");
    instance.set_name(name).expect("name is writable");
    instance
        .set_parent(Some(parent))
        .expect("pointer is writable");
    instance
}

fn set_enum(instance: &Instance, name: &str, value: u32) {
    instance
        .set_property(name, Variant::Enum(EnumValue(value)))
        .expect("enum property is writable");
}

fn scene_settings() -> SceneSettings {
    SceneSettings {
        frame_index: 7,
        frame_delta: 1.0 / 60.0,
        viewport: Viewport::new(Vector2::new(1920.0, 1080.0)),
        ..SceneSettings::default()
    }
}

fn build_render_dom() -> (Dom, Instance, Instance, Instance, Instance) {
    let dom = Dom::with_reflection();
    let root = dom.root();
    let workspace = root
        .get_service("Workspace")
        .expect("create Workspace")
        .expect("Workspace is a service");

    let opaque = make(&dom, "Part", &workspace, "Opaque");
    opaque
        .set_property("Size", Variant::Vector3(Vector3::new(4.0, 2.0, 2.0)))
        .expect("size is writable");
    opaque
        .set_property("CFrame", Variant::CFrame(CFrame::new(0.0, 0.0, -10.0)))
        .expect("cframe is writable");
    opaque
        .set_property("Color", Variant::Color3(Color3::new(1.0, 0.0, 0.0)))
        .expect("colour is writable");
    set_enum(&opaque, "Shape", 1);
    set_enum(&opaque, "Material", 256);

    let light = make(&dom, "PointLight", &opaque, "Light");
    light
        .set_property("Enabled", Variant::Bool(true))
        .expect("enabled is writable");
    light
        .set_property("Brightness", Variant::Float32(2.0))
        .expect("brightness is writable");
    light
        .set_property("Range", Variant::Float32(16.0))
        .expect("range is writable");
    light
        .set_property("Color", Variant::Color3(Color3::new(1.0, 1.0, 1.0)))
        .expect("colour is writable");

    let clear = make(&dom, "Part", &workspace, "Clear");
    clear
        .set_property("Size", Variant::Vector3(Vector3::new(2.0, 2.0, 2.0)))
        .expect("size is writable");
    clear
        .set_property("CFrame", Variant::CFrame(CFrame::new(0.0, 0.0, -20.0)))
        .expect("cframe is writable");
    clear
        .set_property("Transparency", Variant::Float32(0.5))
        .expect("transparency is writable");

    let camera = make(&dom, "Camera", &workspace, "Camera");
    camera
        .set_property(
            "CFrame",
            Variant::CFrame(CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO)),
        )
        .expect("cframe is writable");
    camera
        .set_property("FieldOfView", Variant::Float32(70.0))
        .expect("field of view is writable");
    workspace
        .set_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .expect("CurrentCamera is writable");

    (dom, opaque, clear, light, camera)
}

#[test]
fn render_snapshot_contains_parts_light_and_camera() {
    let (dom, opaque, clear, light, camera) = build_render_dom();
    let settings = scene_settings();
    let input = build_frame_input(&dom, &settings);
    assert_eq!(input.scene.parts.len(), 2);
    assert_eq!(input.scene.lights.len(), 1);
    assert_eq!(
        input.camera.map(|camera| camera.cframe.position()),
        Some(Vector3::new(0.0, 0.0, 10.0))
    );

    let snapshot = build_snapshot(&dom, &settings).expect("the current camera is set");
    assert_eq!(snapshot.frame_index, 7);
    assert!((snapshot.frame_delta - 1.0 / 60.0).abs() < 1e-6);
    assert_eq!(snapshot.viewport.full_size, Vector2::new(1920.0, 1080.0));
    assert_eq!(snapshot.draw_item_count(), 2);
    assert_eq!(snapshot.opaque.len(), 1);
    assert_eq!(snapshot.transparent.len(), 1);
    assert_eq!(snapshot.opaque[0].path, "Workspace.Opaque");
    assert_eq!(snapshot.transparent[0].path, "Workspace.Clear");
    assert_eq!(
        snapshot
            .draw_items()
            .map(|item| item.path.as_str())
            .collect::<Vec<_>>(),
        ["Workspace.Opaque", "Workspace.Clear"],
        "opaque items draw before transparent items"
    );

    let item = &snapshot.opaque[0];
    assert_eq!(item.id.0, opaque.referent().get());
    assert_eq!(item.creation_order, opaque.referent().get());
    assert_eq!(item.cframe, CFrame::new(0.0, 0.0, -10.0));
    assert_eq!(item.appearance.color, Color3::new(1.0, 0.0, 0.0));
    assert_eq!(item.appearance.material, rbx_render::Material::Plastic);
    assert_eq!(item.appearance.transparency, 0.0);
    assert_eq!(item.geometry.size(), Vector3::new(4.0, 2.0, 2.0));

    assert_eq!(snapshot.lights.len(), 1);
    let local = snapshot.lights[0];
    assert_eq!(local.id.0, light.referent().get());
    assert_eq!(local.kind, LocalLightKind::Point);
    assert_eq!(local.range_value(), 16.0);
    assert_eq!(local.brightness_value(), 2.0);
    assert_eq!(local.position(), Vector3::new(0.0, 0.0, -10.0));

    // The camera looks at the origin from `+10` on Z, so the origin projects
    // to the exact centre of the 1920x1080 viewport.
    let projected = snapshot.camera.world_to_viewport_point(Vector3::ZERO);
    assert!((projected.x - 960.0).abs() < 1e-3, "{projected:?}");
    assert!((projected.y - 540.0).abs() < 1e-3, "{projected:?}");
    assert!(projected.on_screen);

    // The camera is the one in the tree, not a copy bound to the wrong slot.
    assert_eq!(
        snapshot.camera.cframe,
        CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO)
    );
    assert_eq!(camera.class_name(), "Camera");
    assert_eq!(clear.referent().get(), snapshot.transparent[0].id.0);
}

#[test]
fn gui_layout_writes_absolute_properties_and_hits() {
    let dom = Dom::with_reflection();
    let root = dom.root();
    let screen = make(&dom, "ScreenGui", &root, "Screen");
    screen
        .set_property("Enabled", Variant::Bool(true))
        .expect("enabled is writable");

    let panel = make(&dom, "Frame", &screen, "Panel");
    panel
        .set_property("Size", Variant::UDim2(UDim2::from_offset(200.0, 100.0)))
        .expect("size is writable");
    panel
        .set_property("Position", Variant::UDim2(UDim2::from_offset(10.0, 20.0)))
        .expect("position is writable");
    panel
        .set_property("ZIndex", Variant::Int32(1))
        .expect("z index is writable");

    let list = make(&dom, "UIListLayout", &panel, "List");
    list.set_property("Padding", Variant::UDim(UDim::new(0.0, 5.0)))
        .expect("padding is writable");

    let first = make(&dom, "Frame", &panel, "First");
    first
        .set_property("Size", Variant::UDim2(UDim2::from_offset(50.0, 30.0)))
        .expect("size is writable");
    let second = make(&dom, "Frame", &panel, "Second");
    second
        .set_property("Size", Variant::UDim2(UDim2::from_offset(50.0, 30.0)))
        .expect("size is writable");

    let label = make(&dom, "TextLabel", &screen, "Label");
    label
        .set_property("Size", Variant::UDim2(UDim2::from_offset(100.0, 50.0)))
        .expect("size is writable");
    label
        .set_property("Position", Variant::UDim2(UDim2::from_offset(0.0, 200.0)))
        .expect("position is writable");
    label
        .set_property("Text", Variant::String("abc".to_owned()))
        .expect("text is writable");
    label
        .set_property("TextSize", Variant::Float32(20.0))
        .expect("text size is writable");
    label
        .set_property("Rotation", Variant::Float32(30.0))
        .expect("rotation is writable");

    let scroll = make(&dom, "ScrollingFrame", &screen, "Scroll");
    scroll
        .set_property("Size", Variant::UDim2(UDim2::from_offset(200.0, 100.0)))
        .expect("size is writable");
    scroll
        .set_property("Position", Variant::UDim2(UDim2::from_offset(0.0, 300.0)))
        .expect("position is writable");
    scroll
        .set_property(
            "CanvasSize",
            Variant::UDim2(UDim2::new(0.0, 400.0, 0.0, 500.0)),
        )
        .expect("canvas size is writable");

    let scene = GuiScene::from_roots(std::slice::from_ref(&screen));
    let viewport = GuiViewport::new(Vector2::new(1920.0, 1080.0), GuiInsets::default());
    let layout: GuiLayout = scene.layout(&viewport, &MonospaceFontMetrics::default());
    assert_eq!(layout.nodes.len(), 5);
    assert_eq!(layout.layers.len(), 1);

    let written = scene
        .sync_absolute_properties(&layout)
        .expect("computed properties are writable through the loader path");
    assert!(written > 0);

    assert_eq!(
        panel.get_property("AbsolutePosition"),
        Some(Variant::Vector2(Vector2::new(10.0, 20.0)))
    );
    assert_eq!(
        panel.get_property("AbsoluteSize"),
        Some(Variant::Vector2(Vector2::new(200.0, 100.0)))
    );
    assert_eq!(
        first.get_property("AbsolutePosition"),
        Some(Variant::Vector2(Vector2::new(10.0, 20.0)))
    );
    assert_eq!(
        second.get_property("AbsolutePosition"),
        Some(Variant::Vector2(Vector2::new(10.0, 55.0)))
    );
    assert_eq!(
        second.get_property("AbsoluteSize"),
        Some(Variant::Vector2(Vector2::new(50.0, 30.0)))
    );
    assert_eq!(
        label.get_property("AbsolutePosition"),
        Some(Variant::Vector2(Vector2::new(0.0, 200.0)))
    );
    assert_eq!(
        label.get_property("AbsoluteRotation"),
        Some(Variant::Float32(30.0))
    );
    assert_eq!(
        label.get_property("TextBounds"),
        Some(Variant::Vector2(Vector2::new(30.0, 20.0)))
    );
    assert_eq!(
        scroll.get_property("AbsoluteCanvasSize"),
        Some(Variant::Vector2(Vector2::new(400.0, 500.0)))
    );

    // A second pass with the same layout changes no stored value.
    assert_eq!(
        scene
            .sync_absolute_properties(&layout)
            .expect("a steady pass still succeeds"),
        0
    );

    let mut tester = scene.hit_tester(layout);
    let hits = tester.hit_test(GuiPointer {
        position: Vector2::new(12.0, 22.0),
        kind: GuiPointerKind::Mouse,
    });
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].id.get(), first.referent().get());
    assert_eq!(hits[1].id.get(), panel.referent().get());
    assert_eq!(hits[0].screen_gui, screen.referent().get());
    assert!(!tester.has_modal_button());

    // A point below the panel's children only hits the panel.
    let hits = tester.hit_test(GuiPointer {
        position: Vector2::new(12.0, 100.0),
        kind: GuiPointerKind::Mouse,
    });
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id.get(), panel.referent().get());
}

#[test]
fn gui_scene_finds_player_gui_in_the_tree() {
    let dom = Dom::with_reflection();
    let root = dom.root();
    let player_gui = dom
        .create_for_load("PlayerGui")
        .expect("PlayerGui is loadable");
    player_gui
        .set_parent(Some(&root))
        .expect("player gui is parentable");

    let screen = make(&dom, "ScreenGui", &player_gui, "Hud");
    screen
        .set_property("Enabled", Variant::Bool(true))
        .expect("enabled is writable");
    let frame = make(&dom, "Frame", &screen, "Panel");
    frame
        .set_property("Size", Variant::UDim2(UDim2::from_offset(100.0, 40.0)))
        .expect("size is writable");

    let scene = GuiScene::from_dom(&dom);
    assert_eq!(scene.gui().layers.len(), 1);
    let layout = scene.layout(
        &GuiViewport::new(Vector2::new(800.0, 600.0), GuiInsets::default()),
        &MonospaceFontMetrics::default(),
    );
    assert_eq!(layout.nodes.len(), 1);
    assert_eq!(
        frame.get_property("AbsoluteSize"),
        Some(Variant::Vector2(Vector2::ZERO)),
        "mapping alone does not write the tree"
    );
    scene
        .sync_absolute_properties(&layout)
        .expect("the loader write path accepts the computed rect");
    assert_eq!(
        frame.get_property("AbsoluteSize"),
        Some(Variant::Vector2(Vector2::new(100.0, 40.0)))
    );
}

#[test]
fn core_gui_paints_above_player_gui_regardless_of_display_order() {
    let dom = Dom::with_reflection();
    let root = dom.root();
    let player_gui = dom
        .create_for_load("PlayerGui")
        .expect("PlayerGui is loadable");
    player_gui
        .set_parent(Some(&root))
        .expect("player gui is parentable");
    let place = make(&dom, "ScreenGui", &player_gui, "PlaceHud");
    place
        .set_property("DisplayOrder", Variant::Int32(i32::MAX))
        .expect("display order is writable");
    make(&dom, "Frame", &place, "PlacePanel");

    let core_gui = root
        .get_service("CoreGui")
        .expect("CoreGui service lookup")
        .expect("CoreGui is a service");
    let menu = make(&dom, "ScreenGui", &core_gui, "Menu");
    menu.set_property("DisplayOrder", Variant::Int32(i32::MIN))
        .expect("display order is writable");
    make(&dom, "Frame", &menu, "MenuPanel");

    let scene = GuiScene::from_roots(&[player_gui, core_gui]);
    let layout = scene.layout(
        &GuiViewport::new(Vector2::new(800.0, 600.0), GuiInsets::default()),
        &MonospaceFontMetrics::default(),
    );
    assert_eq!(layout.layers.len(), 2);
    assert_eq!(layout.layers[0].id.0, place.referent().get());
    assert_eq!(layout.layers[1].id.0, menu.referent().get());
}

#[test]
fn text_wrap_alias_wraps_text() {
    let dom = Dom::with_reflection();
    let root = dom.root();
    let screen = make(&dom, "ScreenGui", &root, "Screen");
    let label = make(&dom, "TextLabel", &screen, "Label");
    label
        .set_property("Size", Variant::UDim2(UDim2::from_offset(100.0, 100.0)))
        .expect("size is writable");
    label
        .set_property("TextSize", Variant::Float32(20.0))
        .expect("text size is writable");
    label
        .set_property(
            "Text",
            Variant::String("a long line that has to wrap inside one hundred pixels".to_owned()),
        )
        .expect("text is writable");
    label
        .set_property("TextWrapped", Variant::Bool(false))
        .expect("wrapped is writable");
    label
        .set_property("TextWrap", Variant::Bool(true))
        .expect("the legacy wrap alias is writable");

    let scene = GuiScene::from_roots(std::slice::from_ref(&screen));
    let layout = scene.layout(
        &GuiViewport::new(Vector2::new(800.0, 600.0), GuiInsets::default()),
        &MonospaceFontMetrics::default(),
    );
    let node = layout
        .node(rbx_gui::NodeId(label.referent().get()))
        .expect("the label is laid out");
    let text = node.text.as_ref().expect("the label has text");
    assert!(
        text.lines.len() > 1,
        "TextWrap = true must wrap even when TextWrapped keeps its false default"
    );
}

#[test]
fn missing_camera_builds_no_snapshot() {
    let dom = Dom::with_reflection();
    assert!(build_snapshot(&dom, &scene_settings()).is_none());
}

#[test]
fn legacy_borders_respect_background_transparency_and_mode() {
    let dom = Dom::with_reflection();
    let root = dom.root();
    let starter_gui = root
        .get_service("StarterGui")
        .expect("create StarterGui")
        .expect("StarterGui service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Screen");
    let frame = make(&dom, "Frame", &screen, "Border");
    frame
        .set_property("Size", Variant::UDim2(UDim2::from_offset(100.0, 100.0)))
        .expect("size");
    frame
        .set_property("BorderSizePixel", Variant::Int32(2))
        .expect("border size");
    frame
        .set_property(
            "BackgroundColor3",
            Variant::Color3(Color3::new(0.2, 0.2, 0.2)),
        )
        .expect("background");

    let strokes = |scenario: &str| {
        let scene = GuiScene::from_roots(std::slice::from_ref(&screen));
        let viewport = GuiViewport::desktop(Vector2::new(200.0, 200.0), Vector2::ZERO);
        let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
        layout
            .draws
            .iter()
            .filter_map(|draw| match draw {
                rbx_gui::DrawCommand::Stroke(stroke) => Some((stroke.outer, stroke.inner)),
                _ => None,
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(outer, inner)| {
                assert_eq!(outer.half_size.x, inner.half_size.x + 2.0, "{scenario}");
                outer.half_size.x
            })
            .collect::<Vec<_>>()
    };

    frame
        .set_property("BackgroundTransparency", Variant::Float32(1.0))
        .expect("transparent");
    assert!(strokes("transparent").is_empty());

    frame
        .set_property("BackgroundTransparency", Variant::Float32(0.5))
        .expect("opaque");
    set_enum(&frame, "BorderMode", 0); // Outline
    assert_eq!(strokes("outline"), vec![52.0]);
    set_enum(&frame, "BorderMode", 1); // Middle
    assert_eq!(strokes("middle"), vec![51.0]);
    set_enum(&frame, "BorderMode", 2); // Inset
    assert_eq!(strokes("inset"), vec![50.0]);
}
