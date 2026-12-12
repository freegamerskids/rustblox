//! Numerical vectors from `docs/spec/gui-layout.md` section 11.

use rbx_gui::{
    AutomaticSize, BillboardGui, BorderStrokePosition, Content, Corner, FillDirection, FontFace,
    FontFamily, FontWeight, GridLayout, Gui, HorizontalAlignment, ImageProps, Insets, Layer,
    ListLayout, Node, NodeId, ObjectNode, Padding, PageLayout, ResampleMode, ResolvedObject,
    RichText, ScaleType, ScreenGui, ScrollingProps, SizeConstraint, StrokeGeometry, SurfaceGui,
    SurfaceGuiSizingMode, TableLayout, TextBoxProps, TextProps, TextStyle, TextTruncate,
    TextXAlignment, TextYAlignment, VerticalAlignment, Viewport, ZIndexBehavior, draw::DrawCommand,
    layout::GuiLayout, text::FontMetrics,
};
use rbx_math::{Color3, NormalId, Rect, UDim, UDim2, Vector2, Vector3};

const EPSILON: f32 = 1e-3;

#[derive(Debug, Default)]
struct Monospace;

impl FontMetrics for Monospace {
    fn advance(&self, cluster: &str, style: &TextStyle) -> f32 {
        let size = style.size.unwrap_or(8.0);
        cluster.chars().count() as f32 * size * 0.5
    }
}

fn close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= EPSILON,
        "expected {expected}, got {actual}"
    );
}

fn close_vec(actual: Vector2, expected: Vector2) {
    close(actual.x, expected.x);
    close(actual.y, expected.y);
}

fn full_viewport() -> Viewport {
    Viewport::new(Vector2::new(1920.0, 1080.0), Insets::default())
}

fn frame(id: u64, x: f32, y: f32, width: f32, height: f32) -> ObjectNode {
    let mut node = ObjectNode::frame(NodeId(id));
    node.position = UDim2::from_offset(x, y);
    node.size = UDim2::from_offset(width, height);
    node
}

fn at_scale(id: u64, position: (f32, f32), size: (f32, f32)) -> ObjectNode {
    let mut node = ObjectNode::frame(NodeId(id));
    node.position = UDim2::new(position.0, 0.0, position.1, 0.0);
    node.size = UDim2::new(size.0, 0.0, size.1, 0.0);
    node
}

fn screen(id: u64, children: Vec<Node>) -> Gui {
    let mut layer = ScreenGui::new(NodeId(id));
    layer.children = children;
    Gui {
        layers: vec![Layer::Screen(layer)],
    }
}

fn layout(gui: &Gui) -> GuiLayout {
    gui.layout(&full_viewport(), &Monospace)
}

fn node(layout: &GuiLayout, id: u64) -> &ResolvedObject {
    layout
        .node(NodeId(id))
        .unwrap_or_else(|| panic!("missing node {id}"))
}

fn object(node: ObjectNode) -> Node {
    Node::Object(node)
}

fn assert_abs(layout: &GuiLayout, id: u64, position: (f32, f32), size: (f32, f32)) {
    let resolved = node(layout, id);
    close_vec(
        resolved.absolute_position,
        Vector2::new(position.0, position.1),
    );
    close_vec(resolved.absolute_size, Vector2::new(size.0, size.1));
}

#[test]
fn g1_object_geometry() {
    let mut a = frame(1, 100.0, 50.0, 800.0, 400.0);
    a.children.push(object(at_scale(2, (0.5, 0.5), (0.5, 0.5))));
    let mut c = frame(3, 0.0, 0.0, 100.0, 50.0);
    c.position = UDim2::new(1.0, 0.0, 1.0, 0.0);
    c.anchor_point = Vector2::ONE;
    a.children.push(object(c));
    let gui = screen(1, vec![object(a)]);
    let laid = layout(&gui);
    assert_abs(&laid, 1, (100.0, 50.0), (800.0, 400.0));
    assert_abs(&laid, 2, (500.0, 250.0), (400.0, 200.0));
    assert_abs(&laid, 3, (800.0, 400.0), (100.0, 50.0));
}

#[test]
fn g2_and_g3_nested_anchor_and_rotation() {
    let mut d = at_scale(4, (0.5, 0.5), (0.5, 0.5));
    d.anchor_point = Vector2::new(0.5, 0.5);
    d.rotation = 45.0;
    let mut b = at_scale(2, (0.5, 0.5), (0.5, 0.5));
    b.children.push(object(d));
    let mut a = frame(1, 100.0, 50.0, 800.0, 400.0);
    a.children.push(object(b));
    let gui = screen(1, vec![object(a)]);
    let laid = layout(&gui);
    assert_abs(&laid, 4, (600.0, 300.0), (200.0, 100.0));
    close(node(&laid, 4).absolute_rotation, 45.0);
    let bounds = node(&laid, 4).rendered_bounds();
    close(bounds.min().x, 593.934);
    close(bounds.min().y, 243.934);
    close(bounds.max().x, 806.066);
    close(bounds.max().y, 456.066);
}

#[test]
fn g9_ui_padding_insets_manual_children() {
    let mut parent = frame(1, 10.0, 20.0, 200.0, 100.0);
    parent.children.push(Node::Padding(Padding {
        id: NodeId(9),
        left: UDim::new(0.0, 10.0),
        right: UDim::new(0.0, 6.0),
        top: UDim::new(0.0, 5.0),
        bottom: UDim::new(0.0, 4.0),
    }));
    parent.children.push(object(frame(2, 0.0, 0.0, 50.0, 40.0)));
    let mut centred = frame(3, 0.0, 0.0, 50.0, 40.0);
    centred.position = UDim2::new(0.5, 0.0, 0.5, 0.0);
    centred.anchor_point = Vector2::new(0.5, 0.5);
    parent.children.push(object(centred));
    let mut corner = frame(4, 0.0, 0.0, 30.0, 20.0);
    corner.position = UDim2::new(1.0, 0.0, 1.0, 0.0);
    corner.anchor_point = Vector2::ONE;
    parent.children.push(object(corner));
    let mut full = frame(5, 0.0, 0.0, 0.0, 0.0);
    full.size = UDim2::new(1.0, 0.0, 1.0, 0.0);
    parent.children.push(object(full));
    let laid = layout(&screen(1, vec![object(parent)]));
    // `Position` and `Size` scales resolve against the padded content
    // rectangle, so padding insets all four sides.
    assert_abs(&laid, 1, (10.0, 20.0), (200.0, 100.0));
    assert_abs(&laid, 2, (20.0, 25.0), (50.0, 40.0));
    assert_abs(&laid, 3, (87.0, 50.5), (50.0, 40.0));
    assert_abs(&laid, 4, (174.0, 96.0), (30.0, 20.0));
    assert_abs(&laid, 5, (20.0, 25.0), (184.0, 91.0));
    let parent = node(&laid, 1);
    close_vec(parent.content_origin, Vector2::new(20.0, 25.0));
    close_vec(parent.content_size, Vector2::new(184.0, 91.0));
}

#[test]
fn padded_content_is_the_child_coordinate_space() {
    let mut parent = frame(1, 0.0, 0.0, 100.0, 100.0);
    parent.children.push(Node::Padding(Padding {
        id: NodeId(9),
        left: UDim::new(0.0, 6.0),
        right: UDim::new(0.0, 6.0),
        top: UDim::new(0.0, 6.0),
        bottom: UDim::new(0.0, 6.0),
    }));
    let mut full = frame(2, 0.0, 0.0, 0.0, 0.0);
    full.size = UDim2::new(1.0, 0.0, 1.0, 0.0);
    parent.children.push(object(full));
    let laid = layout(&screen(1, vec![object(parent)]));
    // A scale-1 child is the padded content rectangle, 88x88, not the
    // parent's 100x100 box.
    assert_abs(&laid, 2, (6.0, 6.0), (88.0, 88.0));
}

#[test]
fn list_items_fill_the_padded_content_width() {
    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.padding = UDim::new(0.0, 5.0);
    let mut parent = list_parent(1, 200.0, 100.0, layout_node);
    parent.children.push(Node::Padding(Padding {
        id: NodeId(20),
        left: UDim::new(0.0, 10.0),
        right: UDim::new(0.0, 10.0),
        top: UDim::new(0.0, 10.0),
        bottom: UDim::new(0.0, 10.0),
    }));
    for id in 2..=4 {
        let mut item = frame(id, 0.0, 0.0, 0.0, 20.0);
        item.size = UDim2::new(1.0, 0.0, 0.0, 20.0);
        parent.children.push(object(item));
    }
    let laid = layout(&screen(1, vec![object(parent)]));
    for (id, y) in [(2, 10.0), (3, 35.0), (4, 60.0)] {
        assert_abs(&laid, id, (10.0, y), (180.0, 20.0));
    }
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(180.0, 70.0)
    );
}

#[test]
fn automatic_size_adds_padding_around_offset_children() {
    let mut panel = frame(1, 0.0, 0.0, 0.0, 0.0);
    panel.automatic_size = AutomaticSize::XY;
    panel.children.push(Node::Padding(Padding {
        id: NodeId(9),
        left: UDim::new(0.0, 6.0),
        right: UDim::new(0.0, 6.0),
        top: UDim::new(0.0, 6.0),
        bottom: UDim::new(0.0, 6.0),
    }));
    panel.children.push(object(frame(2, 0.0, 0.0, 120.0, 30.0)));
    panel.children.push(object(frame(3, 0.0, 30.0, 40.0, 10.0)));
    let laid = layout(&screen(1, vec![object(panel)]));
    // The automatic size is the children's extent plus the padding, once.
    assert_abs(&laid, 1, (0.0, 0.0), (132.0, 52.0));
    assert_abs(&laid, 2, (6.0, 6.0), (120.0, 30.0));
    assert_abs(&laid, 3, (6.0, 36.0), (40.0, 10.0));
}

#[test]
fn ui_scale_composes_with_padded_content() {
    let mut parent = frame(1, 100.0, 50.0, 100.0, 100.0);
    parent.children.push(Node::Scale(rbx_gui::Scale {
        id: NodeId(9),
        scale: 2.0,
    }));
    // Scale-based padding (3% of the scaled 200 px box = 6 px) so the test
    // checks the composition, not the offset-scaling rule.
    parent.children.push(Node::Padding(Padding {
        id: NodeId(8),
        left: UDim::new(0.03, 0.0),
        right: UDim::new(0.03, 0.0),
        top: UDim::new(0.03, 0.0),
        bottom: UDim::new(0.03, 0.0),
    }));
    let mut full = frame(2, 0.0, 0.0, 0.0, 0.0);
    full.size = UDim2::new(1.0, 0.0, 1.0, 0.0);
    parent.children.push(object(full));
    let laid = layout(&screen(1, vec![object(parent)]));
    // The scale doubles the parent box; padding insets the scaled content.
    assert_abs(&laid, 1, (100.0, 50.0), (200.0, 200.0));
    assert_abs(&laid, 2, (106.0, 56.0), (188.0, 188.0));
}

#[test]
fn padded_clipping_keeps_descendants_inside_the_content_box() {
    let mut parent = frame(1, 0.0, 0.0, 100.0, 100.0);
    parent.clips_descendants = true;
    parent.children.push(Node::Corner(Corner {
        id: NodeId(9),
        top_left: UDim::new(0.0, 12.0),
        top_right: UDim::new(0.0, 12.0),
        bottom_right: UDim::new(0.0, 12.0),
        bottom_left: UDim::new(0.0, 12.0),
    }));
    parent.children.push(Node::Padding(Padding {
        id: NodeId(20),
        left: UDim::new(0.0, 8.0),
        right: UDim::new(0.0, 8.0),
        top: UDim::new(0.0, 8.0),
        bottom: UDim::new(0.0, 8.0),
    }));
    let mut inside = frame(2, 0.0, 0.0, 20.0, 20.0);
    inside.position = UDim2::new(1.0, 0.0, 1.0, 0.0);
    inside.anchor_point = Vector2::ONE;
    parent.children.push(object(inside));
    let mut spilling = frame(3, 0.0, 0.0, 40.0, 40.0);
    spilling.position = UDim2::new(1.0, 0.0, 1.0, 0.0);
    parent.children.push(object(spilling));
    let laid = layout(&screen(1, vec![object(parent)]));
    // An anchored child ends at the content rectangle's bottom-right.
    assert_abs(&laid, 2, (72.0, 72.0), (20.0, 20.0));
    assert_abs(&laid, 3, (92.0, 92.0), (40.0, 40.0));
    let hit = laid.hit_test(Vector2::new(80.0, 80.0));
    assert!(hit.iter().any(|node| node.id == NodeId(2)));
    let outside = laid.hit_test(Vector2::new(105.0, 105.0));
    assert!(outside.iter().all(|node| node.id != NodeId(3)));
}

#[test]
fn g4_g5_ui_scale() {
    let mut a = frame(1, 100.0, 50.0, 400.0, 200.0);
    a.children.push(Node::Scale(rbx_gui::Scale {
        id: NodeId(9),
        scale: 2.0,
    }));
    let mut b = at_scale(2, (0.5, 0.5), (0.5, 0.5));
    b.anchor_point = Vector2::new(0.5, 0.5);
    a.children.push(object(b));
    let gui = screen(1, vec![object(a)]);
    let laid = layout(&gui);
    assert_abs(&laid, 1, (100.0, 50.0), (800.0, 400.0));
    assert_abs(&laid, 2, (300.0, 150.0), (400.0, 200.0));

    let mut a = frame(1, 0.0, 0.0, 400.0, 200.0);
    a.position = UDim2::new(0.5, 0.0, 0.5, 0.0);
    a.anchor_point = Vector2::new(0.5, 0.5);
    a.children.push(Node::Scale(rbx_gui::Scale {
        id: NodeId(9),
        scale: 2.0,
    }));
    let mut b = at_scale(2, (0.5, 0.5), (0.5, 0.5));
    b.anchor_point = Vector2::new(0.5, 0.5);
    a.children.push(object(b));
    let gui = screen(1, vec![object(a)]);
    let laid = layout(&gui);
    assert_abs(&laid, 1, (560.0, 340.0), (800.0, 400.0));
    assert_abs(&laid, 2, (760.0, 440.0), (400.0, 200.0));
}

#[test]
fn g6_screen_inset_geometry() {
    let mut viewport = Viewport::desktop(Vector2::new(1920.0, 1080.0), Vector2::new(0.0, 36.0));
    viewport.device_safe_inset = Insets::default();
    let root = frame(2, 0.0, 0.0, 100.0, 100.0);
    let mut child = ObjectNode::new(NodeId(3), rbx_gui::GuiKind::Frame);
    child.position = UDim2::new(0.5, 0.0, 0.5, 0.0);
    child.size = UDim2::new(0.25, 0.0, 0.25, 0.0);
    child.anchor_point = Vector2::new(0.5, 0.5);
    let gui = screen(1, vec![object(root), object(child)]);
    let laid = gui.layout(&viewport, &Monospace);
    assert_abs(&laid, 2, (0.0, 36.0), (100.0, 100.0));
    assert_abs(&laid, 3, (720.0, 427.5), (480.0, 261.0));
}

#[test]
fn g7_clipping_and_hit_area() {
    let mut a = frame(1, 100.0, 100.0, 200.0, 100.0);
    a.clips_descendants = true;
    let b = frame(2, 150.0, 50.0, 100.0, 100.0);
    a.children.push(object(b));
    let gui = screen(1, vec![object(a)]);
    let laid = layout(&gui);
    assert_abs(&laid, 2, (250.0, 150.0), (100.0, 100.0));
    assert!(
        !laid
            .hit_ids(Vector2::new(320.0, 180.0))
            .contains(&NodeId(2))
    );
    let hits = laid.hit_ids(Vector2::new(280.0, 180.0));
    assert_eq!(hits.first(), Some(&NodeId(2)));
}

#[test]
fn g8_uicorner_radius_and_hit() {
    for (offset, expected) in [(0.25, 25.0), (60.0, 50.0)] {
        let mut a = frame(1, 0.0, 0.0, 100.0, 200.0);
        a.children.push(Node::Corner(Corner::uniform(
            NodeId(9),
            UDim::new(if offset == 0.25 { 0.25 } else { 0.0 }, offset),
        )));
        let gui = screen(1, vec![object(a)]);
        let laid = layout(&gui);
        let corner = node(&laid, 1).corner.expect("corner");
        close(corner.top_left, expected);
        assert!(node(&laid, 1).contains(Vector2::new(50.0, 100.0)));
        assert!(!node(&laid, 1).contains(Vector2::new(1.0, 1.0)));
    }
}

fn list_parent(id: u64, width: f32, height: f32, layout: ListLayout) -> ObjectNode {
    let mut parent = frame(id, 0.0, 0.0, width, height);
    parent.children.push(Node::ListLayout(layout));
    parent
}

#[test]
fn l1_through_l5_list_layout() {
    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.padding = UDim::new(0.0, 10.0);
    let mut parent = list_parent(1, 200.0, 300.0, layout_node);
    for (id, order) in [(2, 2), (3, 0), (4, 1)] {
        let mut child = frame(id, 0.0, 0.0, 100.0, 50.0);
        child.layout_order = order;
        parent.children.push(object(child));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_abs(&laid, 3, (0.0, 0.0), (100.0, 50.0));
    assert_abs(&laid, 4, (0.0, 60.0), (100.0, 50.0));
    assert_abs(&laid, 2, (0.0, 120.0), (100.0, 50.0));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(100.0, 170.0)
    );

    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.padding = UDim::new(0.0, 10.0);
    layout_node.horizontal_alignment = HorizontalAlignment::Center;
    layout_node.vertical_alignment = VerticalAlignment::Bottom;
    let mut parent = list_parent(1, 200.0, 300.0, layout_node);
    for id in 2..=4 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 100.0, 50.0)));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_abs(&laid, 2, (50.0, 130.0), (100.0, 50.0));
    assert_abs(&laid, 3, (50.0, 190.0), (100.0, 50.0));
    assert_abs(&laid, 4, (50.0, 250.0), (100.0, 50.0));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(100.0, 170.0)
    );

    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.fill_direction = FillDirection::Horizontal;
    layout_node.padding = UDim::new(0.1, 0.0);
    layout_node.vertical_alignment = VerticalAlignment::Center;
    layout_node.horizontal_alignment = HorizontalAlignment::Right;
    let mut parent = list_parent(1, 300.0, 100.0, layout_node);
    for id in 2..=4 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 50.0, 20.0)));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_abs(&laid, 2, (90.0, 40.0), (50.0, 20.0));
    assert_abs(&laid, 3, (170.0, 40.0), (50.0, 20.0));
    assert_abs(&laid, 4, (250.0, 40.0), (50.0, 20.0));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(210.0, 20.0)
    );

    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.padding = UDim::new(0.0, 10.0);
    layout_node.horizontal_alignment = HorizontalAlignment::Right;
    layout_node.vertical_alignment = VerticalAlignment::Center;
    let mut parent = list_parent(1, 200.0, 300.0, layout_node);
    parent.children.push(Node::Padding(Padding {
        id: NodeId(20),
        left: UDim::new(0.0, 10.0),
        right: UDim::new(0.0, 20.0),
        top: UDim::new(0.0, 5.0),
        bottom: UDim::new(0.0, 15.0),
    }));
    for id in 2..=4 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 100.0, 50.0)));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_abs(&laid, 2, (80.0, 60.0), (100.0, 50.0));
    assert_abs(&laid, 3, (80.0, 120.0), (100.0, 50.0));
    assert_abs(&laid, 4, (80.0, 180.0), (100.0, 50.0));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(100.0, 170.0)
    );

    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.padding = UDim::new(0.0, 10.0);
    let mut parent = list_parent(1, 200.0, 300.0, layout_node);
    parent
        .children
        .push(object(frame(2, 0.0, 0.0, 100.0, 50.0)));
    let mut hidden = frame(3, 0.0, 0.0, 100.0, 50.0);
    hidden.visible = false;
    parent.children.push(object(hidden));
    parent
        .children
        .push(object(frame(4, 0.0, 0.0, 100.0, 50.0)));
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_abs(&laid, 2, (0.0, 0.0), (100.0, 50.0));
    assert_abs(&laid, 4, (0.0, 60.0), (100.0, 50.0));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(100.0, 110.0)
    );
}

#[test]
fn hidden_objects_keep_observable_absolute_geometry() {
    // `Visible = false` removes a subtree from layout, paint order and hit
    // testing, but the engine still resolves `AbsolutePosition` and
    // `AbsoluteSize` for it: core scripts read those values for pages they
    // are about to show.
    let mut parent = frame(1, 100.0, 50.0, 400.0, 200.0);
    let mut hidden = frame(2, 10.0, 20.0, 100.0, 50.0);
    hidden.visible = false;
    hidden.children.push(object(frame(3, 5.0, 5.0, 40.0, 20.0)));
    parent.children.push(object(hidden));
    parent.children.push(object(frame(4, 0.0, 0.0, 50.0, 40.0)));
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_abs(&laid, 2, (110.0, 70.0), (100.0, 50.0));
    assert_abs(&laid, 3, (115.0, 75.0), (40.0, 20.0));
    assert!(!node(&laid, 2).visible);
    assert!(!node(&laid, 3).visible);
    let hidden_index = laid
        .nodes
        .iter()
        .position(|resolved| resolved.id == NodeId(2))
        .expect("hidden node resolved");
    assert!(!laid.paint_order.contains(&hidden_index));
    assert!(
        laid.hit_test(Vector2::new(120.0, 80.0))
            .iter()
            .all(|resolved| resolved.id != NodeId(2) && resolved.id != NodeId(3))
    );
}

#[derive(Debug, Default)]
struct CountingMonospace {
    calls: std::cell::Cell<u32>,
}

impl FontMetrics for CountingMonospace {
    fn advance(&self, cluster: &str, style: &TextStyle) -> f32 {
        self.calls.set(self.calls.get() + 1);
        let size = style.size.unwrap_or(8.0);
        cluster.chars().count() as f32 * size * 0.5
    }
}

#[test]
fn hidden_text_is_not_shaped_for_painting() {
    // Hidden pages keep their observable absolute geometry but contribute
    // nothing to paint, so their text must not be shaped every frame.
    let mut hidden = text_label(2, TextProps::new("hidden text"));
    hidden.visible = false;
    let font = CountingMonospace::default();
    let laid = screen(1, vec![object(hidden)]).layout(&full_viewport(), &font);
    assert_abs(&laid, 2, (0.0, 0.0), (200.0, 50.0));
    assert_eq!(font.calls.get(), 0);
}

#[test]
fn hidden_automatic_text_still_measures_its_bounds() {
    // AbsoluteSize stays observable for hidden objects, so an automatic
    // axis still measures the text even though no glyphs are placed.
    let mut props = TextProps::new("abc");
    props.text_size = 10.0;
    let mut hidden = text_label(2, props);
    hidden.visible = false;
    hidden.automatic_size = AutomaticSize::X;
    hidden.size = UDim2::from_offset(0.0, 50.0);
    let font = CountingMonospace::default();
    let laid = screen(1, vec![object(hidden)]).layout(&full_viewport(), &font);
    assert_abs(&laid, 2, (0.0, 0.0), (15.0, 50.0));
    assert!(font.calls.get() > 0);
}

#[test]
fn wrapped_automatic_text_wraps_inside_the_parent_width() {
    // A Foundation text column: an auto-height frame holding an auto-xy,
    // wrapped label. Measuring the label against the parent's tentative
    // zero width used to wrap every character into a one-column box.
    let mut outer = frame(1, 0.0, 0.0, 200.0, 0.0);
    outer.automatic_size = AutomaticSize::Y;
    let mut props = TextProps::new("one two three four five six seven eight nine ten");
    props.text_size = 10.0;
    props.wrapped = true;
    let mut label = text_label(2, props);
    label.automatic_size = AutomaticSize::XY;
    label.size = UDim2::default();
    outer.children.push(object(label));
    let laid = layout(&screen(1, vec![object(outer)]));
    let label = node(&laid, 2);
    assert!(
        label.absolute_size.x > 50.0,
        "wrapped auto text width: {:?}",
        label.absolute_size
    );
    assert!(
        label.absolute_size.y > 10.0,
        "wrapped auto text height: {:?}",
        label.absolute_size
    );
}

#[test]
fn hidden_parents_still_lay_out_their_visibly_flagged_children() {
    let mut parent = frame(1, 0.0, 0.0, 200.0, 100.0);
    parent.visible = false;
    let mut list = ListLayout::new(NodeId(9));
    list.fill_direction = FillDirection::Horizontal;
    list.padding = UDim::new(0.0, 10.0);
    parent.children.push(Node::ListLayout(list));
    parent.children.push(object(frame(2, 0.0, 0.0, 20.0, 20.0)));
    parent
        .children
        .push(object(frame(3, 20.0, 0.0, 30.0, 20.0)));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_abs(&laid, 2, (0.0, 0.0), (20.0, 20.0));
    assert_abs(&laid, 3, (30.0, 0.0), (30.0, 20.0));
}

#[test]
fn flex_fill_items_keep_their_basis_during_automatic_measurement() {
    // A UIBlox snackbar: an AutomaticSize.XY row with a fixed icon and a
    // Fill text label. Measuring against the tentative zero width used to
    // shrink the Fill item to zero, collapsing the whole snackbar.
    let mut outer = frame(1, 0.0, 0.0, 0.0, 0.0);
    outer.automatic_size = AutomaticSize::X;
    let mut list = ListLayout::new(NodeId(9));
    list.fill_direction = FillDirection::Horizontal;
    list.padding = UDim::new(0.0, 10.0);
    outer.children.push(Node::ListLayout(list));
    outer.children.push(object(frame(2, 0.0, 0.0, 20.0, 20.0)));
    let mut props = TextProps::new("abc");
    props.text_size = 10.0;
    let mut label = text_label(3, props);
    label.size = UDim2::from_offset(0.0, 50.0);
    label.automatic_size = AutomaticSize::X;
    label.children.push(Node::FlexItem(rbx_gui::FlexItem {
        id: NodeId(4),
        flex_mode: rbx_gui::UIFlexMode::Fill,
        grow_ratio: 0.0,
        shrink_ratio: 0.0,
        item_line_alignment: rbx_gui::ItemLineAlignment::Automatic,
    }));
    outer.children.push(object(label));
    let laid = layout(&screen(1, vec![object(outer)]));
    assert_abs(&laid, 1, (0.0, 0.0), (45.0, 0.0));
    assert_abs(&laid, 3, (30.0, 0.0), (15.0, 50.0));
}

#[test]
fn l6_through_l8_flex() {
    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.fill_direction = FillDirection::Horizontal;
    layout_node.horizontal_flex = rbx_gui::UIFlexAlignment::Fill;
    let mut parent = list_parent(1, 300.0, 100.0, layout_node);
    for id in 2..=4 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 50.0, 20.0)));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    for (id, x) in [(2, 0.0), (3, 100.0), (4, 200.0)] {
        assert_abs(&laid, id, (x, 0.0), (100.0, 20.0));
    }

    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.fill_direction = FillDirection::Horizontal;
    let mut parent = list_parent(1, 300.0, 100.0, layout_node);
    for id in 2..=4 {
        let mut child = frame(id, 0.0, 0.0, 50.0, 20.0);
        if id != 4 {
            child.children.push(Node::FlexItem(rbx_gui::FlexItem {
                id: NodeId(100 + id),
                flex_mode: rbx_gui::UIFlexMode::Grow,
                ..rbx_gui::FlexItem::new(NodeId(100 + id))
            }));
        }
        parent.children.push(object(child));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_abs(&laid, 2, (0.0, 0.0), (125.0, 20.0));
    assert_abs(&laid, 3, (125.0, 0.0), (125.0, 20.0));
    assert_abs(&laid, 4, (250.0, 0.0), (50.0, 20.0));

    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.fill_direction = FillDirection::Horizontal;
    layout_node.horizontal_flex = rbx_gui::UIFlexAlignment::SpaceBetween;
    let mut parent = list_parent(1, 300.0, 100.0, layout_node);
    for id in 2..=4 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 50.0, 20.0)));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    for (id, x) in [(2, 0.0), (3, 125.0), (4, 250.0)] {
        assert_abs(&laid, id, (x, 0.0), (50.0, 20.0));
    }
}

fn grid_parent(id: u64, width: f32, height: f32, layout: GridLayout) -> ObjectNode {
    let mut parent = frame(id, 0.0, 0.0, width, height);
    parent.children.push(Node::GridLayout(layout));
    parent
}

#[test]
fn gr1_through_gr6_grid_layout() {
    let mut grid = GridLayout::new(NodeId(9));
    grid.cell_size = UDim2::from_offset(50.0, 50.0);
    grid.cell_padding = UDim2::from_offset(10.0, 10.0);
    let mut parent = grid_parent(1, 200.0, 200.0, grid.clone());
    for id in 2..=6 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 10.0, 10.0)));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_eq!(node(&laid, 1).grid_cell_count, Some((3, 2)));
    assert_eq!(
        node(&laid, 1).grid_cell_size,
        Some(Vector2::new(50.0, 50.0))
    );
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(170.0, 110.0)
    );
    for (id, x, y) in [
        (2, 0.0, 0.0),
        (3, 60.0, 0.0),
        (4, 120.0, 0.0),
        (5, 0.0, 60.0),
        (6, 60.0, 60.0),
    ] {
        assert_abs(&laid, id, (x, y), (50.0, 50.0));
    }

    let mut grid = GridLayout::new(NodeId(9));
    grid.cell_size = UDim2::from_offset(50.0, 50.0);
    grid.cell_padding = UDim2::from_offset(10.0, 10.0);
    grid.horizontal_alignment = HorizontalAlignment::Center;
    grid.vertical_alignment = VerticalAlignment::Center;
    let mut parent = grid_parent(1, 200.0, 200.0, grid);
    for id in 2..=6 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 10.0, 10.0)));
    }
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    for (id, x, y) in [
        (2, 15.0, 45.0),
        (3, 75.0, 45.0),
        (4, 135.0, 45.0),
        (5, 15.0, 105.0),
        (6, 75.0, 105.0),
    ] {
        assert_abs(&laid, id, (x, y), (50.0, 50.0));
    }

    let mut grid = GridLayout::new(NodeId(9));
    grid.cell_size = UDim2::new(0.25, 0.0, 0.25, 0.0);
    grid.cell_padding = UDim2::new(0.05, 0.0, 0.05, 0.0);
    let mut parent = grid_parent(1, 200.0, 200.0, grid);
    for id in 2..=6 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 10.0, 10.0)));
    }
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_eq!(node(&laid, 1).grid_cell_count, Some((3, 2)));
    assert_eq!(
        node(&laid, 1).grid_cell_size,
        Some(Vector2::new(50.0, 50.0))
    );

    let mut grid = GridLayout::new(NodeId(9));
    grid.cell_size = UDim2::from_offset(50.0, 50.0);
    grid.cell_padding = UDim2::from_offset(10.0, 10.0);
    grid.max_cells = 2;
    let mut parent = grid_parent(1, 200.0, 200.0, grid);
    for id in 2..=6 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 10.0, 10.0)));
    }
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_eq!(node(&laid, 1).grid_cell_count, Some((2, 3)));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(110.0, 170.0)
    );
    for (id, x, y) in [
        (2, 0.0, 0.0),
        (3, 60.0, 0.0),
        (4, 0.0, 60.0),
        (5, 60.0, 60.0),
        (6, 0.0, 120.0),
    ] {
        assert_abs(&laid, id, (x, y), (50.0, 50.0));
    }

    let mut grid = GridLayout::new(NodeId(9));
    grid.cell_size = UDim2::from_offset(50.0, 50.0);
    grid.cell_padding = UDim2::from_offset(10.0, 10.0);
    grid.fill_direction = FillDirection::Vertical;
    let mut parent = grid_parent(1, 200.0, 200.0, grid);
    for id in 2..=6 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 10.0, 10.0)));
    }
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_eq!(node(&laid, 1).grid_cell_count, Some((2, 3)));
    for (id, x, y) in [
        (2, 0.0, 0.0),
        (3, 0.0, 60.0),
        (4, 0.0, 120.0),
        (5, 60.0, 0.0),
        (6, 60.0, 60.0),
    ] {
        assert_abs(&laid, id, (x, y), (50.0, 50.0));
    }

    let mut grid = GridLayout::new(NodeId(9));
    grid.cell_size = UDim2::from_offset(50.0, 50.0);
    grid.cell_padding = UDim2::from_offset(10.0, 10.0);
    grid.horizontal_alignment = HorizontalAlignment::Center;
    grid.vertical_alignment = VerticalAlignment::Center;
    let mut parent = grid_parent(1, 200.0, 200.0, grid);
    parent.children.push(Node::Padding(Padding {
        id: NodeId(20),
        left: UDim::new(0.0, 10.0),
        right: UDim::new(0.0, 10.0),
        top: UDim::new(0.0, 10.0),
        bottom: UDim::new(0.0, 10.0),
    }));
    for id in 2..=6 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 10.0, 10.0)));
    }
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_eq!(node(&laid, 1).grid_cell_count, Some((3, 2)));
    for (id, x, y) in [
        (2, 15.0, 45.0),
        (3, 75.0, 45.0),
        (4, 135.0, 45.0),
        (5, 15.0, 105.0),
        (6, 75.0, 105.0),
    ] {
        assert_abs(&laid, id, (x, y), (50.0, 50.0));
    }
}

fn table_parent(id: u64, width: f32, height: f32, layout: TableLayout) -> ObjectNode {
    let mut parent = frame(id, 0.0, 0.0, width, height);
    parent.children.push(Node::TableLayout(layout));
    parent
}

fn row(id: u64, widths: &[(f32, f32)]) -> ObjectNode {
    let mut row = frame(id, 0.0, 0.0, 10.0, 10.0);
    for (index, (width, height)) in widths.iter().enumerate() {
        row.children.push(object(frame(
            id * 10 + index as u64,
            0.0,
            0.0,
            *width,
            *height,
        )));
    }
    row
}

#[test]
fn t1_through_t3_table_layout() {
    let mut table = TableLayout::new(NodeId(9));
    table.padding = UDim2::from_offset(10.0, 10.0);
    let mut parent = table_parent(1, 300.0, 200.0, table);
    parent
        .children
        .push(object(row(2, &[(60.0, 40.0), (60.0, 40.0), (60.0, 40.0)])));
    parent
        .children
        .push(object(row(3, &[(60.0, 40.0), (60.0, 40.0), (60.0, 40.0)])));
    let gui = screen(1, vec![object(parent)]);
    let laid = layout(&gui);
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(200.0, 90.0)
    );
    for (id, x, y) in [
        (20, 0.0, 0.0),
        (21, 70.0, 0.0),
        (22, 140.0, 0.0),
        (30, 0.0, 50.0),
        (31, 70.0, 50.0),
        (32, 140.0, 50.0),
    ] {
        assert_abs(&laid, id, (x, y), (60.0, 40.0));
    }

    let mut table = TableLayout::new(NodeId(9));
    table.padding = UDim2::from_offset(10.0, 10.0);
    let mut parent = table_parent(1, 300.0, 200.0, table);
    parent
        .children
        .push(object(row(2, &[(60.0, 40.0), (80.0, 40.0), (60.0, 40.0)])));
    parent
        .children
        .push(object(row(3, &[(60.0, 60.0), (40.0, 40.0), (100.0, 40.0)])));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(260.0, 110.0)
    );
    for (id, x, y, width, height) in [
        (20, 0.0, 0.0, 60.0, 40.0),
        (21, 70.0, 0.0, 80.0, 40.0),
        (22, 160.0, 0.0, 100.0, 40.0),
        (30, 0.0, 50.0, 60.0, 60.0),
        (31, 70.0, 50.0, 80.0, 60.0),
        (32, 160.0, 50.0, 100.0, 60.0),
    ] {
        assert_abs(&laid, id, (x, y), (width, height));
    }

    let mut table = TableLayout::new(NodeId(9));
    table.padding = UDim2::from_offset(10.0, 10.0);
    table.fill_empty_space_columns = true;
    table.fill_empty_space_rows = true;
    let mut parent = table_parent(1, 320.0, 200.0, table);
    parent
        .children
        .push(object(row(2, &[(60.0, 40.0), (60.0, 40.0), (60.0, 40.0)])));
    parent
        .children
        .push(object(row(3, &[(60.0, 40.0), (60.0, 40.0), (60.0, 40.0)])));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(320.0, 200.0)
    );
    for (id, x, y) in [(20, 0.0, 0.0), (21, 110.0, 0.0), (22, 220.0, 0.0)] {
        assert_abs(&laid, id, (x, y), (100.0, 95.0));
    }
    for (id, x, y) in [(30, 0.0, 105.0), (31, 110.0, 105.0), (32, 220.0, 105.0)] {
        assert_abs(&laid, id, (x, y), (100.0, 95.0));
    }
}

fn page(
    id: u64,
    current: Option<u64>,
    fill: FillDirection,
    padding: f32,
    children: &[u64],
) -> ObjectNode {
    let mut node = frame(id, 0.0, 0.0, 300.0, 200.0);
    let mut layout = PageLayout::new(NodeId(9));
    layout.current_page = current.map(NodeId);
    layout.fill_direction = fill;
    layout.padding = UDim::new(0.0, padding);
    node.children.push(Node::PageLayout(layout));
    for &child in children {
        node.children
            .push(object(frame(child, 0.0, 0.0, 10.0, 10.0)));
    }
    node
}

#[test]
fn p1_through_p3_page_layout() {
    let laid = layout(&screen(
        1,
        vec![object(page(
            1,
            Some(3),
            FillDirection::Horizontal,
            10.0,
            &[2, 3, 4],
        ))],
    ));
    assert_abs(&laid, 2, (-310.0, 0.0), (300.0, 200.0));
    assert_abs(&laid, 3, (0.0, 0.0), (300.0, 200.0));
    assert_abs(&laid, 4, (310.0, 0.0), (300.0, 200.0));
    assert!(node(&laid, 3).page_current);

    let laid = layout(&screen(
        1,
        vec![object(page(
            1,
            Some(2),
            FillDirection::Vertical,
            10.0,
            &[2, 3, 4],
        ))],
    ));
    assert_abs(&laid, 2, (0.0, 0.0), (300.0, 200.0));
    assert_abs(&laid, 3, (0.0, 310.0), (300.0, 200.0));
    assert_abs(&laid, 4, (0.0, 620.0), (300.0, 200.0));

    assert_eq!(rbx_gui::next_page_index(2, 3, true), Some(0));
    assert_eq!(rbx_gui::shortest_page_delta(2, 0, 3), 1);
    let laid = layout(&screen(
        1,
        vec![object(page(
            1,
            Some(2),
            FillDirection::Horizontal,
            10.0,
            &[2, 3, 4],
        ))],
    ));
    assert_abs(&laid, 2, (0.0, 0.0), (300.0, 200.0));
    assert_abs(&laid, 3, (310.0, 0.0), (300.0, 200.0));
    assert_abs(&laid, 4, (620.0, 0.0), (300.0, 200.0));
}

#[test]
fn sc1_through_sc6_constraints() {
    let mut parent = frame(1, 0.0, 0.0, 500.0, 300.0);
    parent.children.push(Node::SizeConstraint(SizeConstraint {
        id: NodeId(9),
        min_size: Vector2::new(100.0, 100.0),
        max_size: Vector2::new(200.0, 150.0),
    }));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_abs(&laid, 1, (0.0, 0.0), (200.0, 150.0));

    let mut parent = frame(1, 0.0, 0.0, 200.0, 100.0);
    parent.children.push(Node::AspectRatioConstraint(
        rbx_gui::AspectRatioConstraint {
            id: NodeId(9),
            ratio: 4.0,
            ..rbx_gui::AspectRatioConstraint::new(NodeId(9))
        },
    ));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_abs(&laid, 1, (0.0, 0.0), (200.0, 50.0));

    let mut parent = frame(1, 0.0, 0.0, 200.0, 100.0);
    parent.children.push(Node::AspectRatioConstraint(
        rbx_gui::AspectRatioConstraint {
            id: NodeId(9),
            ratio: 1.0,
            ..rbx_gui::AspectRatioConstraint::new(NodeId(9))
        },
    ));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_abs(&laid, 1, (0.0, 0.0), (100.0, 100.0));

    let mut parent = frame(1, 0.0, 0.0, 400.0, 300.0);
    let mut child = frame(2, 0.0, 0.0, 50.0, 50.0);
    child.children.push(Node::AspectRatioConstraint(
        rbx_gui::AspectRatioConstraint {
            id: NodeId(9),
            ratio: 2.0,
            aspect_type: rbx_gui::AspectType::ScaleWithParentSize,
            dominant_axis: rbx_gui::DominantAxis::Width,
        },
    ));
    parent.children.push(object(child));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_abs(&laid, 2, (0.0, 0.0), (400.0, 200.0));

    let mut parent = frame(1, 0.0, 0.0, 400.0, 300.0);
    let mut child = frame(2, 0.0, 0.0, 50.0, 50.0);
    child.children.push(Node::AspectRatioConstraint(
        rbx_gui::AspectRatioConstraint {
            id: NodeId(9),
            ratio: 0.5,
            aspect_type: rbx_gui::AspectType::ScaleWithParentSize,
            dominant_axis: rbx_gui::DominantAxis::Width,
        },
    ));
    parent.children.push(object(child));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_abs(&laid, 2, (0.0, 0.0), (150.0, 300.0));

    let mut parent = frame(1, 0.0, 0.0, 100.0, 100.0);
    parent.children.push(Node::Scale(rbx_gui::Scale {
        id: NodeId(8),
        scale: 2.0,
    }));
    parent.children.push(Node::SizeConstraint(SizeConstraint {
        id: NodeId(9),
        min_size: Vector2::ZERO,
        max_size: Vector2::new(150.0, 150.0),
    }));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_abs(&laid, 1, (0.0, 0.0), (200.0, 200.0));
}

fn text_label(id: u64, text: TextProps) -> ObjectNode {
    let mut node = ObjectNode::new(NodeId(id), rbx_gui::GuiKind::TextLabel);
    node.size = UDim2::from_offset(200.0, 50.0);
    node.content = Content::Text(text);
    node
}

#[test]
fn unwrapped_text_overflows_its_own_label_bounds() {
    // Core UI name labels are zero-height and zero-width by design; the text
    // renders outside the rectangle, so the engine must not drop lines or clip
    // glyphs to the label's own bounds.
    let mut props = TextProps::new("@Player1");
    props.text_size = 8.0;
    let mut label = text_label(2, props);
    label.size = UDim2::from_offset(0.0, 0.0);
    let laid = layout(&screen(1, vec![object(label)]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert_eq!(text.lines.len(), 1);
    assert!(text.text_bounds.x > 0.0);
    assert!(!text.text_fits, "text taller and wider than the label");
    let mut draws = laid.draws.iter().filter_map(|draw| match draw {
        DrawCommand::Text(text) => Some(text),
        _ => None,
    });
    let command = draws
        .next()
        .expect("text draw emitted for a zero-size label");
    assert!(
        command.clip.half_size.x >= 1024.0,
        "the glyph element clip must not shrink to the label"
    );
    assert_eq!(command.runs[0].text, "@Player1");

    // Two explicit lines taller than a short unwrapped label are both kept.
    let mut props = TextProps::new("a\nb");
    props.text_size = 20.0;
    let mut label = text_label(2, props);
    label.size = UDim2::from_offset(100.0, 10.0);
    let laid = layout(&screen(1, vec![object(label)]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert_eq!(text.lines.len(), 2);
    close(text.text_bounds.y, 40.0);
    assert!(!text.text_fits);
    assert_eq!(
        laid.draws
            .iter()
            .filter(|draw| matches!(draw, DrawCommand::Text(_)))
            .count(),
        2
    );
}

#[test]
fn tx1_through_tx9_text_layout() {
    let mut props = TextProps::new("abc");
    props.text_size = 20.0;
    props.line_height = 1.0;
    props.x_alignment = TextXAlignment::Left;
    props.y_alignment = TextYAlignment::Top;
    let laid = layout(&screen(1, vec![object(text_label(2, props))]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert_eq!(text.text_bounds, Vector2::new(30.0, 20.0));
    assert!(text.text_fits);

    for (alignment, expected_y) in [
        (TextYAlignment::Top, 0.0),
        (TextYAlignment::Center, 5.0),
        (TextYAlignment::Bottom, 10.0),
    ] {
        let mut props = TextProps::new("a\nbc");
        props.text_size = 20.0;
        props.line_height = 1.0;
        props.y_alignment = alignment;
        let laid = layout(&screen(1, vec![object(text_label(2, props))]));
        let text = node(&laid, 2).text.as_ref().expect("text");
        assert_eq!(text.text_bounds, Vector2::new(20.0, 40.0));
        close(text.lines[0].origin.y, expected_y);
        close(text.lines[1].origin.y, expected_y + 20.0);
    }

    let mut props = TextProps::new("aaaa bbbb cccc dddd eeee ffff");
    props.text_size = 20.0;
    props.line_height = 1.0;
    props.wrapped = true;
    let mut label = text_label(2, props);
    label.size = UDim2::from_offset(100.0, 50.0);
    let laid = layout(&screen(1, vec![object(label)]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert_eq!(text.lines.len(), 2);
    assert_eq!(text.text_bounds.y, 40.0);
    assert!(!text.text_fits);
    assert_eq!(text.dropped_lines, 1);

    let mut props = TextProps::new("abcdefghijklmnopqrstuvwxyzabcd");
    props.text_size = 20.0;
    props.line_height = 1.0;
    props.truncate = TextTruncate::AtEnd;
    let laid = layout(&screen(1, vec![object(text_label(2, props))]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert!(text.truncated);
    assert!(text.text_bounds.x <= 200.0);
    assert!(!text.text_fits);
    assert!(
        text.lines[0]
            .runs
            .last()
            .expect("run")
            .text
            .ends_with("...")
    );

    let mut props = TextProps::new("abcdef");
    props.text_size = 20.0;
    props.line_height = 1.0;
    props.wrapped = true;
    props.max_visible_graphemes = 2;
    let mut label = text_label(2, props);
    label.size = UDim2::from_offset(100.0, 50.0);
    let laid = layout(&screen(1, vec![object(label)]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert_eq!(text.text_bounds, Vector2::new(60.0, 20.0));
    let drawn: String = text.lines[0]
        .runs
        .iter()
        .map(|run| run.text.as_str())
        .collect();
    assert_eq!(drawn, "ab");

    let mut props = TextProps::new("<b>Hi</b> <font color=\"#FF0000\">there</font>");
    props.text_size = 20.0;
    props.line_height = 1.0;
    props.rich_text = true;
    let laid = layout(&screen(1, vec![object(text_label(2, props))]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert_eq!(text.content_text, "Hi there");
    assert_eq!(text.text_bounds.x, 80.0);
    assert_eq!(text.lines[0].runs[0].style.font.weight, FontWeight::BOLD);
    assert_eq!(
        text.lines[0].runs[2].style.color,
        Some(Color3::new(1.0, 0.0, 0.0))
    );

    let mut props = TextProps::new("10 &lt; 100");
    props.text_size = 20.0;
    props.rich_text = true;
    let laid = layout(&screen(1, vec![object(text_label(2, props))]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert_eq!(text.content_text, "10 < 100");
    assert_eq!(text.lines.len(), 1);

    let mut props = TextProps::new("aaaa");
    props.text_size = 8.0;
    props.line_height = 1.0;
    props.text_scaled = true;
    let mut label = text_label(2, props);
    label.size = UDim2::from_offset(200.0, 50.0);
    label
        .children
        .push(Node::TextSizeConstraint(rbx_gui::TextSizeConstraint {
            id: NodeId(9),
            min_text_size: 1.0,
            max_text_size: 100.0,
        }));
    let laid = layout(&screen(1, vec![object(label)]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert!(text.text_fits);
    assert!(text.text_bounds.x <= 200.0);
    assert!(text.text_bounds.y <= 50.0);
    assert!(text.effective_text_size >= 8.0);

    let mut props = TextProps::new("aaaa bbbb cccc dddd eeee ffff");
    props.text_size = 20.0;
    props.line_height = 1.0;
    props.wrapped = true;
    let mut label = text_label(2, props);
    label.size = UDim2::new(0.0, 200.0, 0.0, 0.0);
    label.automatic_size = AutomaticSize::Y;
    label.children.push(Node::Padding(Padding {
        id: NodeId(9),
        left: UDim::new(0.0, 10.0),
        right: UDim::new(0.0, 10.0),
        top: UDim::new(0.0, 10.0),
        bottom: UDim::new(0.0, 10.0),
    }));
    let laid = layout(&screen(1, vec![object(label)]));
    let resolved = node(&laid, 2);
    close_vec(resolved.absolute_size, Vector2::new(200.0, 60.0));
    let text = resolved.text.as_ref().expect("text");
    assert_eq!(text.text_bounds, Vector2::new(140.0, 40.0));
}

#[test]
fn im1_through_im6_images() {
    let image = |scale_type| ImageProps {
        image_size: Vector2::new(100.0, 50.0),
        scale_type,
        ..ImageProps::default()
    };
    let stretch =
        rbx_gui::ImageLayout::compute(&image(ScaleType::Stretch), Vector2::new(200.0, 200.0));
    assert_eq!(
        stretch.placements[0].dest,
        Rect::from_corners(0.0, 0.0, 200.0, 200.0)
    );
    let fit = rbx_gui::ImageLayout::compute(&image(ScaleType::Fit), Vector2::new(200.0, 200.0));
    assert_eq!(
        fit.placements[0].dest,
        Rect::from_corners(0.0, 50.0, 200.0, 150.0)
    );
    let crop = rbx_gui::ImageLayout::compute(&image(ScaleType::Crop), Vector2::new(200.0, 200.0));
    assert_eq!(
        crop.placements[0].dest,
        Rect::from_corners(-100.0, 0.0, 300.0, 200.0)
    );
    assert_eq!(
        crop.placements[0].visible_source(),
        Rect::from_corners(25.0, 0.0, 75.0, 50.0)
    );

    let mut tile = image(ScaleType::Tile);
    tile.tile_size = UDim2::from_offset(64.0, 48.0);
    let tiled = rbx_gui::ImageLayout::compute(&tile, Vector2::new(200.0, 150.0));
    assert_eq!(
        tiled
            .placements
            .iter()
            .take(4)
            .map(|placement| placement.dest.min().x)
            .collect::<Vec<_>>(),
        vec![0.0, 64.0, 128.0, 192.0]
    );
    assert_eq!(tiled.placements[12].dest.min().y, 144.0);
    assert_eq!(tiled.placements[3].visible_dest().width(), 8.0);
    assert_eq!(tiled.placements[12].visible_dest().height(), 6.0);

    let mut slice = image(ScaleType::Slice);
    slice.image_size = Vector2::new(100.0, 100.0);
    slice.slice_center = Rect::from_corners(20.0, 20.0, 80.0, 80.0);
    let sliced = rbx_gui::ImageLayout::compute(&slice, Vector2::new(200.0, 100.0));
    let size = |rect: Rect| Vector2::new(rect.width(), rect.height());
    assert_eq!(size(sliced.placements[0].dest), Vector2::new(20.0, 20.0));
    assert_eq!(size(sliced.placements[1].dest), Vector2::new(160.0, 20.0));
    assert_eq!(size(sliced.placements[3].dest), Vector2::new(20.0, 60.0));
    assert_eq!(size(sliced.placements[4].dest), Vector2::new(160.0, 60.0));
    slice.slice_scale = 2.0;
    let sliced = rbx_gui::ImageLayout::compute(&slice, Vector2::new(200.0, 100.0));
    assert_eq!(size(sliced.placements[0].dest), Vector2::new(40.0, 40.0));
    assert_eq!(size(sliced.placements[1].dest), Vector2::new(120.0, 40.0));
    assert_eq!(size(sliced.placements[3].dest), Vector2::new(40.0, 20.0));
    assert_eq!(size(sliced.placements[4].dest), Vector2::new(120.0, 20.0));
}

#[test]
fn am1_through_am6_appearance() {
    let size = Vector2::new(100.0, 50.0);
    let centre = size * 0.5;
    let outer = StrokeGeometry::new(centre, size, 0.0, 4.0, BorderStrokePosition::Outer, 0.0);
    assert_eq!(outer.silhouette.width(), 108.0);
    assert_eq!(outer.silhouette.height(), 58.0);
    assert_eq!(size, Vector2::new(100.0, 50.0));
    let inner = StrokeGeometry::new(centre, size, 0.0, 4.0, BorderStrokePosition::Inner, 0.0);
    assert_eq!(inner.silhouette.width(), 100.0);
    let centred = StrokeGeometry::new(centre, size, 0.0, 4.0, BorderStrokePosition::Center, 0.0);
    assert_eq!(centred.silhouette.width(), 104.0);
    assert_eq!(centred.silhouette.height(), 54.0);

    let gradient = rbx_gui::Gradient::linear(
        NodeId(9),
        Color3::new(0.0, 0.0, 0.0),
        Color3::new(1.0, 1.0, 1.0),
    );
    let paint = rbx_gui::GradientPaint::from(&gradient);
    let element = Vector2::new(200.0, 100.0);
    close(paint.parameter(Vector2::new(0.0, 50.0), element), 0.0);
    close(paint.parameter(Vector2::new(100.0, 50.0), element), 0.5);
    close(paint.parameter(Vector2::new(200.0, 50.0), element), 1.0);
    let mut rotated = paint.clone();
    rotated.rotation = 90.0;
    close(rotated.parameter(Vector2::new(100.0, 0.0), element), 0.0);
    close(rotated.parameter(Vector2::new(100.0, 50.0), element), 0.5);
    close(rotated.parameter(Vector2::new(100.0, 100.0), element), 1.0);
    let mut offset = paint;
    offset.offset = Vector2::new(0.25, 0.0);
    close(offset.parameter(Vector2::new(0.0, 50.0), element), 0.0);
    close(offset.parameter(Vector2::new(150.0, 50.0), element), 0.5);
    close(offset.parameter(Vector2::new(200.0, 50.0), element), 0.75);

    let mut pill = ObjectNode::frame(NodeId(2));
    pill.size = UDim2::from_offset(200.0, 100.0);
    pill.children.push(Node::Corner(Corner::uniform(
        NodeId(9),
        UDim::new(0.0, 50.0),
    )));
    let laid = layout(&screen(1, vec![object(pill)]));
    close(node(&laid, 2).corner.expect("corner").top_left, 50.0);
}

fn scrolling(id: u64, canvas: (f32, f32), position: (f32, f32), auto: AutomaticSize) -> ObjectNode {
    let mut node = ObjectNode::new(NodeId(id), rbx_gui::GuiKind::ScrollingFrame);
    node.size = UDim2::from_offset(200.0, 100.0);
    node.content = Content::Scrolling(ScrollingProps {
        canvas_size: UDim2::from_offset(canvas.0, canvas.1),
        canvas_position: Vector2::new(position.0, position.1),
        automatic_canvas_size: auto,
        ..ScrollingProps::default()
    });
    node
}

#[test]
fn sf1_through_sf4_scrolling_frames() {
    let mut frame_node = scrolling(1, (400.0, 500.0), (0.0, 0.0), AutomaticSize::None);
    frame_node
        .children
        .push(object(frame(2, 50.0, 60.0, 10.0, 10.0)));
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_abs(&laid, 2, (50.0, 60.0), (10.0, 10.0));

    let mut frame_node = scrolling(1, (400.0, 500.0), (20.0, 30.0), AutomaticSize::None);
    frame_node
        .children
        .push(object(frame(2, 50.0, 60.0, 10.0, 10.0)));
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_abs(&laid, 2, (30.0, 30.0), (10.0, 10.0));

    let mut frame_node = scrolling(1, (400.0, 500.0), (250.0, 450.0), AutomaticSize::None);
    frame_node
        .children
        .push(object(frame(2, 50.0, 60.0, 10.0, 10.0)));
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_eq!(
        node(&laid, 1).canvas_position,
        Some(Vector2::new(200.0, 400.0))
    );
    assert_abs(&laid, 2, (-150.0, -340.0), (10.0, 10.0));

    let frame_node = scrolling(1, (400.0, 500.0), (0.0, 0.0), AutomaticSize::None);
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_eq!(node(&laid, 1).canvas_size, Some(Vector2::new(400.0, 500.0)));
    assert_eq!(node(&laid, 1).window_size, Some(Vector2::new(200.0, 100.0)));

    let mut frame_node = scrolling(1, (0.0, 100.0), (0.0, 0.0), AutomaticSize::Y);
    let mut list = ListLayout::new(NodeId(9));
    list.padding = UDim::new(0.0, 10.0);
    frame_node.children.push(Node::ListLayout(list));
    for id in 10..20 {
        frame_node
            .children
            .push(object(frame(id, 0.0, 0.0, 100.0, 50.0)));
    }
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_eq!(node(&laid, 1).canvas_size, Some(Vector2::new(0.0, 590.0)));

    let mut frame_node = scrolling(1, (0.0, 100.0), (0.0, 0.0), AutomaticSize::XY);
    let mut list = ListLayout::new(NodeId(9));
    list.padding = UDim::new(0.0, 10.0);
    frame_node.children.push(Node::ListLayout(list));
    for id in 10..20 {
        frame_node
            .children
            .push(object(frame(id, 0.0, 0.0, 100.0, 50.0)));
    }
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_eq!(node(&laid, 1).canvas_size, Some(Vector2::new(100.0, 590.0)));

    // A manually positioned child contributes its rendered rectangle, so an
    // anchor point moves the automatic canvas extent.
    let mut frame_node = scrolling(1, (0.0, 0.0), (0.0, 0.0), AutomaticSize::X);
    let mut child = frame(2, 0.0, 0.0, 100.0, 20.0);
    child.anchor_point = Vector2::new(0.5, 0.0);
    frame_node.children.push(object(child));
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_eq!(node(&laid, 1).canvas_size, Some(Vector2::new(50.0, 0.0)));
}

#[test]
fn sg1_through_sg3_surface_canvases() {
    let mut layer = SurfaceGui::new(NodeId(1));
    layer.part_size = Vector3::new(10.0, 4.0, 2.0);
    layer.face = NormalId::Front;
    layer.sizing_mode = SurfaceGuiSizingMode::PixelsPerStud;
    layer.pixels_per_stud = 50.0;
    let mut child = at_scale(2, (0.5, 0.5), (0.5, 0.5));
    child.anchor_point = Vector2::new(0.5, 0.5);
    layer.children.push(object(child));
    let gui = Gui {
        layers: vec![Layer::Surface(layer)],
    };
    let laid = gui.layout(&full_viewport(), &Monospace);
    assert_eq!(laid.layers[0].canvas.width(), 500.0);
    assert_eq!(laid.layers[0].canvas.height(), 200.0);
    assert_abs(&laid, 2, (125.0, 50.0), (250.0, 100.0));

    let mut layer = SurfaceGui::new(NodeId(1));
    layer.part_size = Vector3::new(10.0, 4.0, 2.0);
    layer.sizing_mode = SurfaceGuiSizingMode::FixedSize;
    layer.canvas_size = Vector2::new(800.0, 600.0);
    layer
        .children
        .push(object(frame(2, 0.0, 0.0, 400.0, 300.0)));
    let gui = Gui {
        layers: vec![Layer::Surface(layer)],
    };
    let laid = gui.layout(&full_viewport(), &Monospace);
    assert_eq!(laid.layers[0].canvas.width(), 800.0);
    assert_eq!(laid.layers[0].canvas.height(), 600.0);
    assert_abs(&laid, 2, (0.0, 0.0), (400.0, 300.0));

    assert_eq!(
        SurfaceGui::face_extent(Vector3::new(10.0, 4.0, 2.0), NormalId::Top) * 50.0,
        Vector2::new(500.0, 100.0)
    );
    assert_eq!(
        SurfaceGui::face_extent(Vector3::new(10.0, 4.0, 2.0), NormalId::Right) * 50.0,
        Vector2::new(100.0, 200.0)
    );
}

#[test]
fn bb1_through_bb3_billboard_canvas_and_anchor() {
    let mut billboard = BillboardGui::new(NodeId(1));
    billboard.size = UDim2::new(2.0, 10.0, 1.0, 5.0);
    billboard.pixels_per_stud = 10.0;
    assert_eq!(billboard.canvas_size(), Vector2::new(30.0, 15.0));
    close_vec(billboard.canvas_size() / 10.0, Vector2::new(3.0, 1.5));
    billboard.size_offset = Vector2::new(0.5, 0.5);
    assert_eq!(billboard.anchor_point(), Vector2::new(0.0, 1.0));
    billboard.size_offset = Vector2::new(-0.5, -0.5);
    assert_eq!(billboard.anchor_point(), Vector2::new(1.0, 0.0));
}

#[test]
fn in1_in2_and_ordering_z1_through_z3() {
    let viewport = Viewport::desktop(Vector2::new(1920.0, 1080.0), Vector2::new(0.0, 36.0));
    let gui = screen(1, vec![object(frame(2, 0.0, 0.0, 100.0, 100.0))]);
    let laid = gui.layout(&viewport, &Monospace);
    assert_eq!(laid.layers[0].canvas.min(), Vector2::new(0.0, 36.0));
    assert_eq!(laid.layers[0].canvas.max(), Vector2::new(1920.0, 1080.0));
    assert_abs(&laid, 2, (0.0, 36.0), (100.0, 100.0));
    let mut full = ObjectNode::new(NodeId(3), rbx_gui::GuiKind::Frame);
    full.size = UDim2::from_scale(1.0, 1.0);
    let mut gui = screen(1, vec![object(full)]);
    if let Layer::Screen(layer) = &mut gui.layers[0] {
        layer.ignore_gui_inset = true;
    }
    let laid = gui.layout(&viewport, &Monospace);
    assert_eq!(laid.layers[0].canvas.min(), Vector2::ZERO);
    assert_eq!(laid.layers[0].canvas.max(), Vector2::new(1920.0, 1080.0));
    assert_abs(&laid, 3, (0.0, 0.0), (1920.0, 1080.0));

    let mut p = frame(1, 0.0, 0.0, 100.0, 100.0);
    p.z_index = 1;
    let mut a = frame(2, 0.0, 0.0, 100.0, 100.0);
    a.z_index = 5;
    let mut b = frame(3, 0.0, 0.0, 100.0, 100.0);
    b.z_index = 2;
    p.children.push(object(a));
    p.children.push(object(b));
    let mut q = frame(4, 0.0, 0.0, 100.0, 100.0);
    q.z_index = 3;
    let laid = layout(&screen(1, vec![object(p), object(q)]));
    assert_eq!(node_ids(&laid.layers[0].paint, &laid), vec![1, 3, 2, 4]);
    assert_eq!(
        laid.hit_ids(Vector2::new(50.0, 50.0)),
        vec![NodeId(4), NodeId(2), NodeId(3), NodeId(1)]
    );

    let mut p = frame(1, 0.0, 0.0, 100.0, 100.0);
    p.z_index = 1;
    let mut a = frame(2, 0.0, 0.0, 100.0, 100.0);
    a.z_index = 5;
    let mut b = frame(3, 0.0, 0.0, 100.0, 100.0);
    b.z_index = 2;
    p.children.push(object(a));
    p.children.push(object(b));
    let mut q = frame(4, 0.0, 0.0, 100.0, 100.0);
    q.z_index = 3;
    let mut gui = screen(1, vec![object(p), object(q)]);
    if let Layer::Screen(layer) = &mut gui.layers[0] {
        layer.z_index_behavior = ZIndexBehavior::Global;
    }
    let laid = layout(&gui);
    assert_eq!(node_ids(&laid.layers[0].paint, &laid), vec![1, 3, 4, 2]);
    assert_eq!(
        laid.hit_ids(Vector2::new(50.0, 50.0)),
        vec![NodeId(2), NodeId(4), NodeId(3), NodeId(1)]
    );

    let low = {
        let mut layer = ScreenGui::new(NodeId(1));
        layer.display_order = 0;
        layer.children = vec![object(frame(2, 0.0, 0.0, 100.0, 100.0))];
        Layer::Screen(layer)
    };
    let high = {
        let mut layer = ScreenGui::new(NodeId(3));
        layer.display_order = 1;
        layer.children = vec![object(frame(4, 0.0, 0.0, 100.0, 100.0))];
        Layer::Screen(layer)
    };
    let gui = Gui {
        layers: vec![low, high],
    };
    let laid = layout(&gui);
    assert_eq!(
        laid.hit_ids(Vector2::new(50.0, 50.0)),
        vec![NodeId(4), NodeId(2)]
    );
}

fn node_ids(indices: &[usize], layout: &GuiLayout) -> Vec<u64> {
    indices
        .iter()
        .map(|&index| layout.nodes[index].id.0)
        .collect()
}

#[test]
fn h1_through_h4_hit_order() {
    let mut p = frame(1, 0.0, 0.0, 100.0, 100.0);
    let mut a = frame(2, 0.0, 0.0, 100.0, 100.0);
    a.z_index = 5;
    let mut b = frame(3, 0.0, 0.0, 100.0, 100.0);
    b.z_index = 2;
    p.children.push(object(a));
    p.children.push(object(b));
    let mut q = frame(4, 0.0, 0.0, 100.0, 100.0);
    q.z_index = 3;
    let laid = layout(&screen(1, vec![object(p), object(q)]));
    assert_eq!(
        laid.hit_ids(Vector2::new(50.0, 50.0)),
        vec![NodeId(4), NodeId(2), NodeId(3), NodeId(1)]
    );

    let mut p = frame(1, 0.0, 0.0, 100.0, 100.0);
    p.z_index = 5;
    let mut child = frame(2, 0.0, 0.0, 100.0, 100.0);
    child.z_index = 5;
    p.children.push(object(child));
    let mut gui = screen(1, vec![object(p)]);
    if let Layer::Screen(layer) = &mut gui.layers[0] {
        layer.z_index_behavior = ZIndexBehavior::Global;
    }
    let laid = layout(&gui);
    assert_eq!(
        laid.hit_ids(Vector2::new(50.0, 50.0)),
        vec![NodeId(2), NodeId(1)]
    );

    let low = {
        let mut layer = ScreenGui::new(NodeId(1));
        layer.display_order = 0;
        layer.children = vec![object(frame(2, 0.0, 0.0, 100.0, 100.0))];
        Layer::Screen(layer)
    };
    let high = {
        let mut layer = ScreenGui::new(NodeId(3));
        layer.display_order = 1;
        layer.children = vec![object(frame(4, 0.0, 0.0, 100.0, 100.0))];
        Layer::Screen(layer)
    };
    let gui = Gui {
        layers: vec![low, high],
    };
    let laid = layout(&gui);
    assert_eq!(
        laid.hit_ids(Vector2::new(50.0, 50.0)),
        vec![NodeId(4), NodeId(2)]
    );
}

#[test]
fn draw_list_has_clip_and_primitives() {
    let mut frame_node = frame(2, 10.0, 20.0, 100.0, 50.0);
    frame_node.clips_descendants = true;
    let mut label = text_label(3, TextProps::new("hi"));
    label.position = UDim2::from_offset(5.0, 5.0);
    frame_node.children.push(object(label));
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert!(
        laid.draws
            .iter()
            .any(|command| matches!(command, DrawCommand::Clip(_)))
    );
    assert!(
        laid.draws
            .iter()
            .any(|command| matches!(command, DrawCommand::Rect(_)))
    );
    let text = laid
        .draws
        .iter()
        .find_map(|command| match command {
            DrawCommand::Text(text) => Some(text),
            _ => None,
        })
        .expect("text command");
    assert!(text.clip.half_size.x > 0.0 && text.clip.half_size.y > 0.0);
}

#[test]
fn image_draw_carries_source_rect_and_resample() {
    let mut label = ObjectNode::new(NodeId(3), rbx_gui::GuiKind::ImageLabel);
    label.size = UDim2::from_offset(40.0, 40.0);
    label.content = Content::Image(ImageProps {
        image_size: Vector2::new(64.0, 64.0),
        rect_offset: Vector2::new(8.0, 8.0),
        rect_size: Vector2::new(16.0, 16.0),
        resample: ResampleMode::Pixelated,
        ..ImageProps::default()
    });
    let laid = layout(&screen(1, vec![object(label)]));
    let image = laid
        .draws
        .iter()
        .find_map(|command| match command {
            DrawCommand::Image(image) => Some(image),
            _ => None,
        })
        .expect("image command");
    assert_eq!(image.source, Rect::from_corners(8.0, 8.0, 24.0, 24.0));
    assert_eq!(image.resample, ResampleMode::Pixelated);
    assert_eq!(image.clip.center, Vector2::new(20.0, 20.0));
}

#[test]
fn text_box_placeholder_and_rich_text_types_are_exported() {
    let mut props = TextProps::new("");
    props.text_box = Some(TextBoxProps {
        placeholder_text: "type".to_string(),
        ..TextBoxProps::default()
    });
    assert_eq!(props.displayed_text(), "type");
    let rich: RichText = rbx_gui::parse_rich_text("a", true, &TextStyle::default(), (1.0, 100.0));
    assert_eq!(rich.content_text, "a");
    let _ = FontFace {
        family: FontFamily::Default,
        weight: FontWeight::REGULAR,
        italic: false,
    };
}

#[test]
fn layout_extensions_wrap_flex_cross_and_column_major() {
    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.wraps = true;
    let mut parent = list_parent(1, 100.0, 100.0, layout_node);
    parent.children.push(object(frame(2, 0.0, 0.0, 60.0, 60.0)));
    parent.children.push(object(frame(3, 0.0, 0.0, 60.0, 60.0)));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_abs(&laid, 2, (0.0, 0.0), (60.0, 60.0));
    assert_abs(&laid, 3, (60.0, 0.0), (60.0, 60.0));

    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.fill_direction = FillDirection::Horizontal;
    layout_node.vertical_flex = rbx_gui::UIFlexAlignment::Fill;
    let mut parent = list_parent(1, 300.0, 100.0, layout_node);
    for id in 2..=4 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 50.0, 20.0)));
    }
    let laid = layout(&screen(1, vec![object(parent)]));
    for (id, x) in [(2, 0.0), (3, 50.0), (4, 100.0)] {
        assert_abs(&laid, id, (x, 0.0), (50.0, 100.0));
    }

    let mut layout_node = ListLayout::new(NodeId(9));
    layout_node.fill_direction = FillDirection::Horizontal;
    layout_node.horizontal_flex = rbx_gui::UIFlexAlignment::SpaceEvenly;
    let mut parent = list_parent(1, 300.0, 100.0, layout_node);
    for id in 2..=4 {
        parent
            .children
            .push(object(frame(id, 0.0, 0.0, 50.0, 20.0)));
    }
    let laid = layout(&screen(1, vec![object(parent)]));
    for (id, x) in [(2, 37.5), (3, 125.0), (4, 212.5)] {
        assert_abs(&laid, id, (x, 0.0), (50.0, 20.0));
    }

    let mut table = TableLayout::new(NodeId(9));
    table.major_axis = rbx_gui::TableMajorAxis::ColumnMajor;
    table.fill_direction = FillDirection::Horizontal;
    table.padding = UDim2::from_offset(10.0, 10.0);
    let mut parent = table_parent(1, 300.0, 200.0, table);
    parent
        .children
        .push(object(row(2, &[(60.0, 40.0), (60.0, 40.0), (60.0, 40.0)])));
    parent
        .children
        .push(object(row(3, &[(60.0, 40.0), (60.0, 40.0), (60.0, 40.0)])));
    let laid = layout(&screen(1, vec![object(parent)]));
    assert_eq!(
        node(&laid, 1).layout_content_size,
        Vector2::new(130.0, 140.0)
    );
    for (id, x, y) in [
        (20, 0.0, 0.0),
        (21, 0.0, 50.0),
        (22, 0.0, 100.0),
        (30, 70.0, 0.0),
        (31, 70.0, 50.0),
        (32, 70.0, 100.0),
    ] {
        assert_abs(&laid, id, (x, y), (60.0, 40.0));
    }
}

#[test]
fn rotated_ancestor_composes_render_and_hit() {
    let mut parent = frame(1, 0.0, 0.0, 100.0, 100.0);
    parent.rotation = 90.0;
    let child = frame(2, 0.0, 0.0, 100.0, 20.0);
    parent.children.push(object(child));
    let laid = layout(&screen(1, vec![object(parent)]));
    // The child layout centre starts above the parent centre and is rotated
    // a quarter turn, ending 40 px to the right of the parent centre.
    assert_abs(&laid, 2, (0.0, 0.0), (100.0, 20.0));
    for n in &laid.nodes {
        eprintln!(
            "id {} render {:?} quad {:?} size {:?}",
            n.id.0,
            n.render_center,
            n.quad().center,
            n.absolute_size
        );
    }
    assert_eq!(node(&laid, 2).quad().center, Vector2::new(90.0, 50.0));
    assert!(laid.hit_ids(Vector2::new(90.0, 50.0)).contains(&NodeId(2)));
    assert!(!laid.hit_ids(Vector2::new(50.0, 50.0)).contains(&NodeId(2)));
}

#[test]
fn ui_scale_scales_text_glyphs() {
    let mut label = text_label(2, {
        let mut props = TextProps::new("abc");
        props.text_size = 20.0;
        props.line_height = 1.0;
        props
    });
    label.children.push(Node::Scale(rbx_gui::Scale {
        id: NodeId(9),
        scale: 2.0,
    }));
    let laid = layout(&screen(1, vec![object(label)]));
    let text = node(&laid, 2).text.as_ref().expect("text");
    assert_eq!(text.effective_text_size, 40.0);
    assert_eq!(text.text_bounds, Vector2::new(60.0, 40.0));
}

#[test]
fn scrolling_window_clips_hits() {
    let mut frame_node = scrolling(1, (400.0, 500.0), (0.0, 0.0), AutomaticSize::None);
    frame_node
        .children
        .push(object(frame(2, 150.0, 50.0, 100.0, 100.0)));
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_abs(&laid, 2, (150.0, 50.0), (100.0, 100.0));
    assert!(laid.hit_ids(Vector2::new(180.0, 80.0)).contains(&NodeId(2)));
    assert!(!laid.hit_ids(Vector2::new(280.0, 80.0)).contains(&NodeId(2)));
}

#[test]
fn nested_automatic_size_measures_inner_children() {
    let mut label = frame(4, 0.0, 0.0, 840.0, 642.0);
    label.name = "Page".to_owned();
    let mut inner = frame(3, 0.0, 0.0, 0.0, 0.0);
    inner.automatic_size = AutomaticSize::XY;
    inner.children = vec![object(label)];
    let mut middle = frame(2, 0.0, 0.0, 0.0, 0.0);
    middle.automatic_size = AutomaticSize::XY;
    middle.children = vec![object(inner)];
    let laid = layout(&screen(1, vec![object(middle)]));
    close_vec(node(&laid, 2).absolute_size, Vector2::new(840.0, 642.0));
    close_vec(node(&laid, 3).absolute_size, Vector2::new(840.0, 642.0));
}

#[test]
fn nested_automatic_size_with_list_and_padding() {
    let mut bar = frame(4, 0.0, 0.0, 800.0, 60.0);
    bar.name = "HubBar".to_owned();
    let mut page = frame(3, 100.0, 100.0, 0.0, 0.0);
    page.name = "Page".to_owned();
    page.automatic_size = AutomaticSize::XY;
    page.children = vec![
        object(bar),
        Node::ListLayout({
            let mut layout = ListLayout::new(NodeId(5));
            layout.fill_direction = FillDirection::Vertical;
            layout
        }),
        Node::Padding(Padding {
            id: NodeId(6),
            left: UDim::new(0.0, 20.0),
            right: UDim::new(0.0, 20.0),
            top: UDim::new(0.0, 0.0),
            bottom: UDim::new(0.0, 48.0),
        }),
    ];
    let mut container = frame(2, 0.0, 0.0, 0.0, 0.0);
    container.name = "MenuContainer".to_owned();
    container.automatic_size = AutomaticSize::XY;
    container.children = vec![object(page)];
    let laid = layout(&screen(1, vec![object(container)]));
    close_vec(node(&laid, 2).absolute_size, Vector2::new(940.0, 208.0));
    close_vec(node(&laid, 3).absolute_size, Vector2::new(840.0, 108.0));
    close_vec(node(&laid, 3).absolute_position, Vector2::new(100.0, 100.0));
}

#[test]
fn scrolled_clip_rectangles_stay_in_canvas_space() {
    let mut frame_node = scrolling(1, (200.0, 400.0), (0.0, 200.0), AutomaticSize::None);
    let mut inner = frame(2, 0.0, 0.0, 200.0, 100.0);
    inner.clips_descendants = true;
    inner
        .children
        .push(object(frame(3, 0.0, 250.0, 200.0, 20.0)));
    frame_node.children.push(object(inner));
    let laid = layout(&screen(1, vec![object(frame_node)]));
    assert_abs(&laid, 2, (0.0, -200.0), (200.0, 100.0));
    assert_abs(&laid, 3, (0.0, 50.0), (200.0, 20.0));
    assert!(
        laid.hit_ids(Vector2::new(10.0, 60.0)).contains(&NodeId(3)),
        "a row below the viewport-sized content frame must stay hittable after scrolling"
    );
}

#[test]
fn canvas_group_transparency_composes_down_the_subtree() {
    let mut group = frame(2, 0.0, 0.0, 100.0, 100.0);
    group.group_transparency = Some(0.5);
    let mut child = frame(3, 0.0, 0.0, 100.0, 100.0);
    child.background.as_mut().expect("background").transparency = 0.0;
    let mut nested = frame(4, 0.0, 0.0, 100.0, 100.0);
    nested.group_transparency = Some(0.5);
    nested.children.push(object(child));
    group.children.push(object(nested));
    let laid = layout(&screen(1, vec![object(group)]));
    let rects: Vec<f32> = laid
        .draws
        .iter()
        .filter_map(|command| match command {
            DrawCommand::Rect(rect) => Some(rect.transparency),
            _ => None,
        })
        .collect();
    // The group's own background and the nested content both flatten through
    // 0.5 and then 0.5 again: 1 - (1 - 0.5) * (1 - 0.5) = 0.75.
    assert!(
        rects
            .iter()
            .any(|transparency| (transparency - 0.5).abs() <= EPSILON),
        "{rects:?}"
    );
    assert!(
        rects
            .iter()
            .any(|transparency| (transparency - 0.75).abs() <= EPSILON),
        "{rects:?}"
    );
}

#[test]
fn ui_shadow_draws_layers_behind_its_owner() {
    let mut owner = frame(2, 20.0, 20.0, 100.0, 40.0);
    owner.background.as_mut().expect("background").color = Color3::new(1.0, 1.0, 1.0);
    let mut shadow = rbx_gui::Shadow::new(NodeId(3));
    shadow.blur = UDim::new(0.0, 8.0);
    shadow.transparency = 0.75;
    owner.children.push(Node::Shadow(shadow));
    let laid = layout(&screen(1, vec![object(owner)]));
    let rects: Vec<_> = laid
        .draws
        .iter()
        .filter_map(|command| match command {
            DrawCommand::Rect(rect) => Some(rect),
            _ => None,
        })
        .collect();
    assert_eq!(rects.len(), 9, "eight shadow layers and the background");
    // Layers precede the owner's background and grow outwards.
    let background = rects.last().expect("background");
    assert_eq!(background.color, Color3::new(1.0, 1.0, 1.0));
    for layer in &rects[..8] {
        assert!(
            layer.transparency > 0.5,
            "one shadow layer: {}",
            layer.transparency
        );
        assert!(
            layer.rect.half_size.x >= background.rect.half_size.x,
            "a shadow layer never sits inside the owner"
        );
    }
    assert!(
        rects[0].rect.half_size.x > rects[7].rect.half_size.x,
        "the outermost layer is drawn first"
    );
}
