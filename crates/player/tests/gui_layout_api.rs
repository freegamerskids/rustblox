//! End-to-end tests for `LayerCollector:GetGuiObjectsAtPosition`,
//! `LayerCollector:GetLayoutNodeTree` and the `UIPageLayout` navigation
//! members through the player engine.
//!
//! The fixtures lay the GUI out with the deterministic monospace metrics the
//! client uses before a window installs system fonts, so every rectangle is
//! exact.

use player::engine::{Engine, PlaceClasses};
use rbx_dom::{Dom, Instance};
use rbx_math::{UDim, UDim2, Vector2};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;
const CLIENT_SIZE: Vector2 = Vector2::new(800.0, 600.0);

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn service(dom: &Dom, name: &str) -> Instance {
    dom.root()
        .get_service(name)
        .unwrap_or_else(|error| panic!("create {name}: {error}"))
        .unwrap_or_else(|| panic!("{name} is a service"))
}

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    instance.set_name(name).expect("name");
    instance
}

/// Adds the client `LocalScript` that runs `source`.
fn local_script(dom: &Dom, source: &str) {
    let root = dom.root();
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts is parentable");
    let script = make(dom, "LocalScript", &player_scripts, "Client");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
}

/// Boots a client engine, fixes the viewport and runs two frames so a script
/// that waits twice observes the fixed size and inset.
fn run_client(dom: Dom, inset: Vector2) -> Vec<String> {
    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine
        .set_client_size(CLIENT_SIZE)
        .expect("client size is writable");
    engine.set_gui_inset(inset);
    engine.advance(DT);
    engine.advance(DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

fn screen(dom: &Dom) -> Instance {
    let starter = service(dom, "StarterGui");
    let screen = make(dom, "ScreenGui", &starter, "Screen");
    set(&screen, "IgnoreGuiInset", Variant::Bool(true));
    screen
}

fn frame(dom: &Dom, parent: &Instance, name: &str, x: f32, y: f32, w: f32, h: f32) -> Instance {
    let frame = make(dom, "Frame", parent, name);
    set(&frame, "Position", Variant::UDim2(UDim2::from_offset(x, y)));
    set(&frame, "Size", Variant::UDim2(UDim2::from_offset(w, h)));
    frame
}

const HITS: &str = r#"
task.wait()
task.wait()
local starter = game:GetService("StarterGui")
local screen = starter:FindFirstChild("Screen")
local function names(hits)
    local out = {}
    for _, hit in ipairs(hits) do
        out[#out + 1] = hit.Name
    end
    return table.concat(out, ",")
end
print("center", names(screen:GetGuiObjectsAtPosition(60, 60)))
print("flat", names(screen:GetGuiObjectsAtPosition(5, 5)))
print("clip-in", names(screen:GetGuiObjectsAtPosition(210, 10)))
print("clip-child", names(screen:GetGuiObjectsAtPosition(245, 10)))
print("clip-away", names(screen:GetGuiObjectsAtPosition(255, 10)))
print("hidden", names(screen:GetGuiObjectsAtPosition(300, 300)))
local player = starter:GetGuiObjectsAtPosition(60, 60)
print("player-gui", #player, player[1] and player[1].Name or "none")
"#;

#[test]
fn gui_objects_at_position_respects_order_clipping_and_visibility() {
    let dom = Dom::new(PlaceClasses::default());
    let screen = screen(&dom);
    let back = frame(&dom, &screen, "Back", 0.0, 0.0, 100.0, 100.0);
    set(&back, "ZIndex", Variant::Int32(1));
    let front = frame(&dom, &screen, "Front", 50.0, 50.0, 100.0, 100.0);
    set(&front, "ZIndex", Variant::Int32(2));
    let flat = make(&dom, "TextButton", &screen, "Flat");
    set(
        &flat,
        "Position",
        Variant::UDim2(UDim2::from_offset(0.0, 0.0)),
    );
    set(
        &flat,
        "Size",
        Variant::UDim2(UDim2::from_offset(10.0, 10.0)),
    );
    set(&flat, "ZIndex", Variant::Int32(5));
    set(&flat, "Active", Variant::Bool(false));
    let clip = frame(&dom, &screen, "Clip", 200.0, 0.0, 50.0, 50.0);
    set(&clip, "ClipsDescendants", Variant::Bool(true));
    let outside = frame(&dom, &clip, "Outside", 40.0, 0.0, 20.0, 20.0);
    drop(outside);
    let hidden = frame(&dom, &screen, "Hidden", 0.0, 0.0, 400.0, 400.0);
    set(&hidden, "Visible", Variant::Bool(false));
    frame(&dom, &hidden, "HiddenChild", 0.0, 0.0, 400.0, 400.0);
    local_script(&dom, HITS);
    let lines = run_client(dom, Vector2::new(0.0, 36.0));
    assert_eq!(
        lines,
        [
            "center Front,Back",
            "flat Flat,Back",
            "clip-in Clip",
            "clip-child Outside,Clip",
            "clip-away ",
            "hidden ",
            // The screen ignores the inset, but `BasePlayerGui` takes the
            // point after the inset: 60 + 36 = 96 stays inside both frames.
            "player-gui 2 Front",
        ]
    );
}

const WORLD_HITS: &str = r#"
task.wait()
task.wait()
local starter = game:GetService("StarterGui")
local function names(hits)
    local out = {}
    for _, hit in ipairs(hits) do
        out[#out + 1] = hit.Name
    end
    return table.concat(out, ",")
end
local billboard = starter:FindFirstChild("BoardGui")
print("billboard", names(billboard:GetGuiObjectsAtPosition(5, 5)),
    names(billboard:GetGuiObjectsAtPosition(150, 150)))
local surface = starter:FindFirstChild("Surface")
print("surface", names(surface:GetGuiObjectsAtPosition(5, 5)),
    names(surface:GetGuiObjectsAtPosition(150, 150)))
"#;

#[test]
fn world_layer_positions_use_the_layer_canvas() {
    let dom = Dom::new(PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
    let part = make(&dom, "Part", &workspace, "Board");
    set(&part, "CFrame", Variant::CFrame(rbx_math::CFrame::IDENTITY));
    set(
        &part,
        "Size",
        Variant::Vector3(rbx_math::Vector3::new(4.0, 2.0, 1.0)),
    );
    let starter = service(&dom, "StarterGui");
    let billboard = make(&dom, "BillboardGui", &starter, "BoardGui");
    set(
        &billboard,
        "Size",
        Variant::UDim2(UDim2::from_offset(200.0, 200.0)),
    );
    set(&billboard, "Adornee", Variant::Ref(Some(part.referent())));
    let billboard_child = frame(&dom, &billboard, "BillboardChild", 0.0, 0.0, 50.0, 50.0);
    drop(billboard_child);
    let surface = make(&dom, "SurfaceGui", &starter, "Surface");
    set(&surface, "Adornee", Variant::Ref(Some(part.referent())));
    set(
        &surface,
        "SizingMode",
        Variant::Enum(rbx_variant::EnumValue(1)),
    );
    set(
        &surface,
        "CanvasSize",
        Variant::Vector2(Vector2::new(200.0, 200.0)),
    );
    frame(&dom, &surface, "SurfaceChild", 0.0, 0.0, 50.0, 50.0);
    local_script(&dom, WORLD_HITS);
    let lines = run_client(dom, Vector2::ZERO);
    assert_eq!(
        lines,
        ["billboard BillboardChild ", "surface SurfaceChild ",]
    );
}

const TREE: &str = r#"
task.wait()
task.wait()
local screen = game:GetService("StarterGui"):FindFirstChild("Screen")
local tree = screen:GetLayoutNodeTree()
print("root", tree.Instance == screen,
    tree.AbsoluteSize.X, tree.AbsoluteSize.Y, #tree.Children)
local panel = tree.Children[1]
print("panel", panel.Instance.Name, panel.AbsolutePosition.X,
    panel.AbsolutePosition.Y, panel.AbsoluteContentSize.X,
    panel.AbsoluteContentSize.Y, #panel.Children)
local first = panel.Children[1]
local second = panel.Children[2]
print("children", first.Instance.Name, first.AbsolutePosition.X,
    first.AbsolutePosition.Y, first.AbsoluteSize.X, first.AbsoluteSize.Y,
    second.Instance.Name, second.AbsolutePosition.Y, first.Visible)
"#;

#[test]
fn layout_node_tree_reports_the_resolved_layout() {
    let dom = Dom::new(PlaceClasses::default());
    let screen = screen(&dom);
    let panel = frame(&dom, &screen, "Panel", 10.0, 20.0, 200.0, 100.0);
    let list = make(&dom, "UIListLayout", &panel, "List");
    set(&list, "Padding", Variant::UDim(UDim::new(0.0, 10.0)));
    frame(&dom, &panel, "First", 0.0, 0.0, 200.0, 20.0);
    frame(&dom, &panel, "Second", 0.0, 0.0, 200.0, 30.0);
    local_script(&dom, TREE);
    let lines = run_client(dom, Vector2::ZERO);
    assert_eq!(
        lines,
        [
            "root true 800 600 1",
            "panel Panel 10 20 200 60 2",
            "children First 10 20 200 20 Second 50 true",
        ]
    );
}

/// Builds the paged fixture: a 300x200 clipping panel with one `UIPageLayout`
/// and three 300x200 pages.
fn pages(dom: &Dom, name: &str) -> (Instance, Instance) {
    let screen = screen(dom);
    let panel = frame(dom, &screen, name, 0.0, 0.0, 300.0, 200.0);
    set(&panel, "ClipsDescendants", Variant::Bool(true));
    let layout = make(dom, "UIPageLayout", &panel, "Pages");
    set(&layout, "Padding", Variant::UDim(UDim::new(0.0, 10.0)));
    set(&layout, "Animated", Variant::Bool(false));
    for name in ["P1", "P2", "P3"] {
        frame(dom, &panel, name, 0.0, 0.0, 0.0, 0.0);
    }
    (panel, layout)
}

const PAGES: &str = r#"
task.wait()
task.wait()
local starter = game:GetService("StarterGui")
local layout = starter:FindFirstChild("Screen"):FindFirstChild("Panel")
    :FindFirstChildOfClass("UIPageLayout")
local parent = layout.Parent
local p1, p2, p3 = parent.P1, parent.P2, parent.P3
local log = {}
layout.PageLeave:Connect(function(page) log[#log + 1] = "leave " .. page.Name end)
layout.PageEnter:Connect(function(page) log[#log + 1] = "enter " .. page.Name end)
layout.Stopped:Connect(function(page) log[#log + 1] = "stopped " .. page.Name end)
local function step(name, expected)
    print(name, layout.CurrentPage == expected, table.concat(log, "|"))
    log = {}
end
layout:JumpToIndex(1)
step("jump", p2)
layout:Next()
step("next", p3)
layout:Next()
step("clamp", p3)
layout:Previous()
step("previous", p2)
layout:JumpTo(p1)
step("jump-to", p1)
layout.Circular = true
layout:JumpTo(p3)
step("to-last", p3)
layout:Next()
step("wrap", p1)
layout:ApplyLayout()
print("apply", p1.AbsolutePosition.X, p1.AbsolutePosition.Y,
    p1.AbsoluteSize.X, p1.AbsoluteSize.Y)
"#;

#[test]
fn page_layout_navigates_and_fires_page_events() {
    let dom = Dom::new(PlaceClasses::default());
    pages(&dom, "Panel");
    local_script(&dom, PAGES);
    let lines = run_client(dom, Vector2::ZERO);
    assert_eq!(
        lines,
        [
            "jump true leave P1|enter P2|stopped P2",
            "next true leave P2|enter P3|stopped P3",
            "clamp true ",
            "previous true leave P3|enter P2|stopped P2",
            "jump-to true leave P2|enter P1|stopped P1",
            "to-last true leave P1|enter P3|stopped P3",
            "wrap true leave P3|enter P1|stopped P1",
            "apply 0 0 300 200",
        ]
    );
}

const CUSTOM_SORT: &str = r#"
task.wait()
task.wait()
local starter = game:GetService("StarterGui")
local layout = starter:FindFirstChild("Screen"):FindFirstChild("Panel")
    :FindFirstChildOfClass("UIPageLayout")
local parent = layout.Parent
layout.SortOrder = Enum.SortOrder.Custom
layout:SetCustomSortFunction(function(left, right)
    return left.Name > right.Name
end)
local log = {}
layout.PageEnter:Connect(function(page) log[#log + 1] = page.Name end)
layout:JumpToIndex(0)
print("custom", layout.CurrentPage == parent.P3, table.concat(log, ","))
layout:SetCustomSortFunction(nil)
layout:JumpToIndex(0)
print("reset", layout.CurrentPage == parent.P1, table.concat(log, ","))
"#;

#[test]
fn page_layout_custom_sort_function_orders_navigation() {
    let dom = Dom::new(PlaceClasses::default());
    pages(&dom, "Panel");
    local_script(&dom, CUSTOM_SORT);
    let lines = run_client(dom, Vector2::ZERO);
    // Without a comparator the engine order is the name order P1, P2, P3;
    // the descending comparator picks P3 first.
    assert_eq!(lines, ["custom true P3", "reset true P3,P1"]);
}
