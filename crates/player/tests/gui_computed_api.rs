//! Computed `GuiObject` properties read from a script match the frame driver.
//!
//! A client engine lays out a `ScreenGui` with the deterministic monospace
//! font, a `LocalScript` prints the values of `AbsolutePosition`,
//! `AbsoluteSize`, `AbsoluteRotation`, `TextBounds` and
//! `AbsoluteCanvasSize` on its second frame, and the test compares each one
//! with the same layout and draw list the client frame driver produces.

use player::client::overlay::GuiFrame;
use player::engine::{Engine, GuiScene, MonospaceFontMetrics, PlaceClasses};
use rbx_dom::{Dom, Instance};
use rbx_gui::{DrawCommand, Insets, NodeId, Viewport as GuiViewport};
use rbx_math::{UDim2, Vector2};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;
const CLIENT_SIZE: Vector2 = Vector2::new(1920.0, 1080.0);

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    instance.set_name(name).expect("name");
    instance
}

#[test]
fn script_reads_the_frame_drivers_computed_geometry() {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let starter_gui = root
        .get_service("StarterGui")
        .expect("create StarterGui")
        .expect("StarterGui is a service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Screen");
    let panel = make(&dom, "Frame", &screen, "Panel");
    set(
        &panel,
        "Size",
        Variant::UDim2(UDim2::from_offset(210.0, 90.0)),
    );
    set(
        &panel,
        "Position",
        Variant::UDim2(UDim2::from_offset(10.0, 20.0)),
    );
    let label = make(&dom, "TextLabel", &screen, "Caption");
    set(
        &label,
        "Size",
        Variant::UDim2(UDim2::from_offset(100.0, 50.0)),
    );
    set(
        &label,
        "Position",
        Variant::UDim2(UDim2::from_offset(0.0, 120.0)),
    );
    set(&label, "Text", Variant::String("abc".to_owned()));
    set(&label, "TextSize", Variant::Float32(20.0));
    set(&label, "Rotation", Variant::Float32(30.0));
    let scroll = make(&dom, "ScrollingFrame", &screen, "Scroll");
    set(
        &scroll,
        "Size",
        Variant::UDim2(UDim2::from_offset(200.0, 100.0)),
    );
    set(
        &scroll,
        "Position",
        Variant::UDim2(UDim2::from_offset(0.0, 300.0)),
    );
    set(
        &scroll,
        "CanvasSize",
        Variant::UDim2(UDim2::new(0.0, 400.0, 0.0, 500.0)),
    );

    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts is parentable");
    let script = make(&dom, "LocalScript", &player_scripts, "Client");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            r#"
task.wait()
task.wait()
local screen = game:GetService("StarterGui"):FindFirstChild("Screen")
local panel = screen.Panel
local label = screen.Caption
local scroll = screen.Scroll
print("computed", panel.AbsolutePosition.X, panel.AbsolutePosition.Y,
    panel.AbsoluteSize.X, panel.AbsoluteSize.Y)
print("rotation", label.AbsoluteRotation)
print("text-bounds", label.TextBounds.X, label.TextBounds.Y)
print("canvas", scroll.AbsoluteCanvasSize.X, scroll.AbsoluteCanvasSize.Y)
"#
            .to_owned(),
        )),
    );

    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine
        .set_client_size(CLIENT_SIZE)
        .expect("client size is writable");
    engine.set_gui_inset(Vector2::ZERO);
    engine.advance(DT);
    engine.advance(DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    assert_eq!(engine.gui_sync_error(), None);

    let output: Vec<String> = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    let computed = output
        .iter()
        .find_map(|line| line.strip_prefix("computed "))
        .expect("computed line");
    let values: Vec<f32> = computed
        .split_whitespace()
        .map(|value| value.parse::<f32>().expect("numeric component"))
        .collect();
    assert_eq!(values.len(), 4, "{computed:?}");

    let dom = engine.context().dom();
    let viewport = GuiViewport::desktop(CLIENT_SIZE, Vector2::ZERO);
    let scene = GuiScene::from_dom(&dom);
    let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
    let panel_node = layout
        .nodes
        .iter()
        .find(|node| node.id == NodeId(panel.referent().get()))
        .expect("panel laid out");
    let label_node = layout
        .nodes
        .iter()
        .find(|node| node.id == NodeId(label.referent().get()))
        .expect("label laid out");
    let scroll_node = layout
        .nodes
        .iter()
        .find(|node| node.id == NodeId(scroll.referent().get()))
        .expect("scrolling frame laid out");
    let label_text = label_node.text.as_ref().expect("label text laid out");
    assert_eq!(label_text.text_bounds, Vector2::new(30.0, 20.0));

    let frame = GuiFrame::build(
        &dom,
        &MonospaceFontMetrics::default(),
        &viewport,
        Vector2::ZERO,
    )
    .expect("frame driver builds the GUI");
    let rect = frame
        .draw_list
        .commands
        .iter()
        .find_map(|command| match command {
            DrawCommand::Rect(rect) if rect.rect.size() == Vector2::new(210.0, 90.0) => Some(rect),
            _ => None,
        })
        .expect("panel rectangle in the draw list");

    let draw_position = rect.rect.center - rect.rect.half_size;
    let draw_size = rect.rect.size();
    assert_eq!(values[0], draw_position.x);
    assert_eq!(values[1], draw_position.y);
    assert_eq!(values[2], draw_size.x);
    assert_eq!(values[3], draw_size.y);
    assert_eq!(draw_position, panel_node.absolute_position);
    assert_eq!(draw_size, panel_node.absolute_size);
    assert_eq!(rect.rect.rotation, panel_node.absolute_rotation);

    let rotation = output
        .iter()
        .find_map(|line| line.strip_prefix("rotation "))
        .and_then(|value| value.parse::<f32>().ok())
        .expect("rotation line");
    assert_eq!(rotation, label_node.absolute_rotation);
    let text_bounds = output
        .iter()
        .find_map(|line| line.strip_prefix("text-bounds "))
        .expect("text-bounds line");
    let bounds: Vec<f32> = text_bounds
        .split_whitespace()
        .map(|value| value.parse::<f32>().expect("numeric text bound"))
        .collect();
    assert_eq!(bounds, [label_text.text_bounds.x, label_text.text_bounds.y]);
    let canvas = output
        .iter()
        .find_map(|line| line.strip_prefix("canvas "))
        .expect("canvas line");
    let canvas: Vec<f32> = canvas
        .split_whitespace()
        .map(|value| value.parse::<f32>().expect("numeric canvas component"))
        .collect();
    let canvas_size = scroll_node.canvas_size.expect("canvas size laid out");
    assert_eq!(canvas, [canvas_size.x, canvas_size.y]);
}

#[test]
fn script_reads_content_sized_geometry_under_uipadding() {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let starter_gui = root
        .get_service("StarterGui")
        .expect("create StarterGui")
        .expect("StarterGui is a service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Screen");
    let panel = make(&dom, "Frame", &screen, "Panel");
    set(
        &panel,
        "Size",
        Variant::UDim2(UDim2::from_offset(200.0, 100.0)),
    );
    set(
        &panel,
        "Position",
        Variant::UDim2(UDim2::from_offset(10.0, 20.0)),
    );
    let padding = make(&dom, "UIPadding", &panel, "Padding");
    for (side, value) in [
        ("PaddingLeft", 6.0),
        ("PaddingRight", 6.0),
        ("PaddingTop", 6.0),
        ("PaddingBottom", 6.0),
    ] {
        set(
            &padding,
            side,
            Variant::UDim(rbx_math::UDim::new(0.0, value)),
        );
    }
    let fill = make(&dom, "Frame", &panel, "Fill");
    set(
        &fill,
        "Size",
        Variant::UDim2(UDim2::new(1.0, 0.0, 1.0, 0.0)),
    );

    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts is parentable");
    let script = make(&dom, "LocalScript", &player_scripts, "Client");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            r#"
task.wait()
task.wait()
local fill = game:GetService("StarterGui"):FindFirstChild("Screen").Panel.Fill
print("fill-abs", fill.AbsolutePosition.X, fill.AbsolutePosition.Y,
    fill.AbsoluteSize.X, fill.AbsoluteSize.Y)
"#
            .to_owned(),
        )),
    );

    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine
        .set_client_size(CLIENT_SIZE)
        .expect("client size is writable");
    engine.set_gui_inset(Vector2::ZERO);
    engine.advance(DT);
    engine.advance(DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    assert_eq!(engine.gui_sync_error(), None);

    let output: Vec<String> = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    let line = output
        .iter()
        .find_map(|line| line.strip_prefix("fill-abs "))
        .expect("fill-abs line");
    let values: Vec<f32> = line
        .split_whitespace()
        .map(|value| value.parse::<f32>().expect("numeric component"))
        .collect();
    // The panel's padded content rectangle: origin (16,26), size 188x88.
    assert_eq!(values, [16.0, 26.0, 188.0, 88.0]);

    let dom = engine.context().dom();
    let scene = GuiScene::from_dom(&dom);
    let layout = scene.layout(
        &GuiViewport::desktop(CLIENT_SIZE, Vector2::ZERO),
        &MonospaceFontMetrics::default(),
    );
    let fill_node = layout
        .nodes
        .iter()
        .find(|node| node.id == NodeId(fill.referent().get()))
        .expect("fill laid out");
    assert_eq!(fill_node.absolute_position, Vector2::new(16.0, 26.0));
    assert_eq!(fill_node.absolute_size, Vector2::new(188.0, 88.0));
}

#[test]
fn canvas_group_clips_its_descendants() {
    let dom = Dom::new(PlaceClasses::default());
    let starter_gui = dom
        .root()
        .get_service("StarterGui")
        .expect("create StarterGui")
        .expect("StarterGui is a service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Screen");
    let group = make(&dom, "CanvasGroup", &screen, "Group");
    set(
        &group,
        "Size",
        Variant::UDim2(UDim2::from_offset(100.0, 100.0)),
    );
    set(
        &group,
        "Position",
        Variant::UDim2(UDim2::from_offset(10.0, 20.0)),
    );
    let child = make(&dom, "Frame", &group, "Child");
    set(
        &child,
        "Size",
        Variant::UDim2(UDim2::from_offset(100.0, 100.0)),
    );
    set(
        &child,
        "Position",
        Variant::UDim2(UDim2::from_offset(150.0, 0.0)),
    );
    let frame = GuiFrame::build(
        &dom,
        &MonospaceFontMetrics::default(),
        &GuiViewport::new(CLIENT_SIZE, Insets::default()),
        Vector2::ZERO,
    )
    .expect("gui frame");
    let expected_center = Vector2::new(60.0, 70.0);
    let mut active_clip = None;
    let mut saw_child = false;
    for command in &frame.draw_list.commands {
        match command {
            DrawCommand::Clip(clip) => active_clip = Some(*clip),
            DrawCommand::Rect(rect)
                if (rect.rect.center.x - 210.0).abs() < 1e-3
                    && (rect.rect.center.y - 70.0).abs() < 1e-3 =>
            {
                let clip = active_clip.expect("the child has an active clip");
                let region = &frame.draw_list.clips[clip.0.0];
                assert!(region.shapes.iter().any(|shape| {
                    (shape.center.x - expected_center.x).abs() < 1e-3
                        && (shape.center.y - expected_center.y).abs() < 1e-3
                }));
                saw_child = true;
            }
            _ => {}
        }
    }
    assert!(saw_child, "the out-of-bounds child still emits its fill");
}

#[test]
fn scripts_read_text_bounds_immediately_after_setting_text() {
    // ExpChat sizes a bubble by creating a sizing label, assigning its text
    // and reading `TextBounds` in the same execution. The property must be
    // computed on read, not only when the next GUI layout writes it back.
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let starter_gui = root
        .get_service("StarterGui")
        .expect("create StarterGui")
        .expect("StarterGui is a service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Sizing");
    set(&screen, "Enabled", Variant::Bool(false));
    let label = make(&dom, "TextLabel", &screen, "SizingLabel");
    set(
        &label,
        "Size",
        Variant::UDim2(UDim2::from_offset(800.0, 10_000.0)),
    );
    set(&label, "TextSize", Variant::Float32(16.0));
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts is parentable");
    let script = make(&dom, "LocalScript", &player_scripts, "Client");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            r#"
task.wait()
local label = game:GetService("StarterGui").Sizing.SizingLabel
label.Text = "hello bubbles"
label.TextWrapped = true
label.RichText = true
local bounds = label.TextBounds
print("bounds", bounds.X, bounds.Y)
"#
            .to_owned(),
        )),
    );

    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    engine
        .set_client_size(CLIENT_SIZE)
        .expect("client size is writable");
    engine.set_gui_inset(Vector2::ZERO);
    engine.advance(DT);
    engine.advance(DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let line = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .find(|line| line.starts_with("bounds "))
        .expect("bounds line");
    let values: Vec<f32> = line
        .split_whitespace()
        .skip(1)
        .map(|value| value.parse::<f32>().expect("numeric bounds"))
        .collect();
    assert_eq!(values.len(), 2, "{line:?}");
    assert!(
        values[0] > 100.0,
        "immediate TextBounds is too narrow: {line:?}"
    );
    assert!(values[1] > 0.0, "immediate TextBounds is empty: {line:?}");
}

#[test]
fn text_bounds_uses_the_width_constraint_independently_of_the_box_size() {
    // A wrapped zero-size label (the sizing-label idiom) measures at its
    // UISizeConstraint max width; an unwrapped label reports the full text
    // extent even when its box is narrower.
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let starter_gui = root
        .get_service("StarterGui")
        .expect("create StarterGui")
        .expect("StarterGui is a service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Sizing");
    set(&screen, "Enabled", Variant::Bool(false));
    let wrapped = make(&dom, "TextLabel", &screen, "Wrapped");
    set(
        &wrapped,
        "Size",
        Variant::UDim2(UDim2::from_offset(0.0, 0.0)),
    );
    set(&wrapped, "TextSize", Variant::Float32(16.0));
    set(&wrapped, "TextWrapped", Variant::Bool(true));
    let constraint = make(&dom, "UISizeConstraint", &wrapped, "Constraint");
    set(
        &constraint,
        "MaxSize",
        Variant::Vector2(Vector2::new(200.0, 200.0)),
    );
    let unwrapped = make(&dom, "TextLabel", &screen, "Unwrapped");
    set(
        &unwrapped,
        "Size",
        Variant::UDim2(UDim2::from_offset(10.0, 10.0)),
    );
    set(&unwrapped, "TextSize", Variant::Float32(16.0));

    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts is parentable");
    let script = make(&dom, "LocalScript", &player_scripts, "Client");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            r#"
task.wait()
local sizing = game:GetService("StarterGui").Sizing
sizing.Wrapped.Text = "hello bubbles"
sizing.Unwrapped.Text = "hello bubbles"
print("wrapped", sizing.Wrapped.TextBounds.X, sizing.Wrapped.TextBounds.Y)
print("unwrapped", sizing.Unwrapped.TextBounds.X, sizing.Unwrapped.TextBounds.Y)
"#
            .to_owned(),
        )),
    );

    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    engine
        .set_client_size(CLIENT_SIZE)
        .expect("client size is writable");
    engine.set_gui_inset(Vector2::ZERO);
    engine.advance(DT);
    engine.advance(DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let output: Vec<String> = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    let values = |prefix: &str| -> Vec<f32> {
        let line = output
            .iter()
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing {prefix}: {output:?}"));
        line.split_whitespace()
            .skip(1)
            .map(|value| value.parse::<f32>().expect("numeric bounds"))
            .collect()
    };
    let wrapped_bounds = values("wrapped ");
    assert!(
        wrapped_bounds[0] > 100.0 && wrapped_bounds[0] <= 200.0,
        "wrapped TextBounds did not use the max width: {wrapped_bounds:?}"
    );
    assert!(wrapped_bounds[1] > 0.0);
    let unwrapped_bounds = values("unwrapped ");
    assert!(
        unwrapped_bounds[0] > 100.0,
        "unwrapped TextBounds was clamped to the box: {unwrapped_bounds:?}"
    );
}
