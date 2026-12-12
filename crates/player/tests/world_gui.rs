//! World-space GUI mapping: `SurfaceGui` face placement and `BillboardGui`
//! projection from the instance tree.
//!
//! The placement math itself is covered by `rbx-gui`'s world tests; these
//! tests exercise the DOM mapping, the canvas sizes the layout sees and the
//! pointer hit path through the player GUI host.

use std::path::Path;
use std::process::Command;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, UDim2, Vector2, Vector3};
use rbx_variant::{EnumValue, Variant};

use player::client::overlay::GuiFrame;
use player::engine::MonospaceFontMetrics;

fn set(instance: &Instance, name: &str, value: Variant) {
    instance
        .set_property(name, value.clone())
        .or_else(|_| instance.load_property(name, value))
        .unwrap_or_else(|error| panic!("set {name} on {}: {error}", instance.name()));
}

fn camera(dom: &Dom, workspace: &Instance, cframe: CFrame) -> Instance {
    let camera = dom
        .new_instance_with_parent("Camera", Some(workspace))
        .expect("camera");
    set(&camera, "CFrame", Variant::CFrame(cframe));
    set(&camera, "FieldOfView", Variant::Float32(70.0));
    workspace
        .load_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .expect("current camera");
    camera
}

fn part(dom: &Dom, workspace: &Instance, name: &str, size: Vector3) -> Instance {
    let part = dom
        .new_instance_with_parent("Part", Some(workspace))
        .expect("part");
    set(&part, "Name", Variant::String(name.to_owned()));
    set(&part, "Anchored", Variant::Bool(true));
    set(&part, "Size", Variant::Vector3(size));
    set(&part, "CFrame", Variant::CFrame(CFrame::new(0.0, 0.0, 0.0)));
    set(&part, "Color", Variant::Color3(Color3::new(0.2, 0.4, 0.8)));
    part
}

fn frame(dom: &Dom, parent: &Instance, name: &str, size: UDim2, position: UDim2) -> Instance {
    let frame = dom
        .new_instance_with_parent("Frame", Some(parent))
        .expect("frame");
    set(&frame, "Name", Variant::String(name.to_owned()));
    set(&frame, "Size", Variant::UDim2(size));
    set(&frame, "Position", Variant::UDim2(position));
    set(
        &frame,
        "AnchorPoint",
        Variant::Vector2(Vector2::new(0.5, 0.5)),
    );
    set(
        &frame,
        "BackgroundColor3",
        Variant::Color3(Color3::new(0.9, 0.1, 0.1)),
    );
    frame
}

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root")
}

fn viewport() -> rbx_gui::Viewport {
    rbx_gui::Viewport::desktop(Vector2::new(1280.0, 720.0), Vector2::ZERO)
}

fn gui_frame(dom: &Dom) -> GuiFrame {
    GuiFrame::build(
        dom,
        &MonospaceFontMetrics::default(),
        &viewport(),
        Vector2::ZERO,
    )
    .expect("GUI frame")
}

#[test]
fn a_surface_gui_maps_the_face_size_and_pixels_per_stud_canvas() {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    camera(
        &dom,
        &workspace,
        CFrame::look_at(Vector3::new(0.0, 0.0, -10.0), Vector3::ZERO),
    );
    let board = part(&dom, &workspace, "Board", Vector3::new(10.0, 4.0, 2.0));
    let surface = dom
        .new_instance_with_parent("SurfaceGui", Some(&board))
        .expect("surface");
    set(&surface, "Face", Variant::Enum(EnumValue(5))); // Front (-Z)
    set(
        &surface,
        "SizingMode",
        Variant::Enum(EnumValue(1)), // PixelsPerStud
    );
    set(&surface, "PixelsPerStud", Variant::Float32(50.0));
    set(&surface, "AlwaysOnTop", Variant::Bool(true));
    frame(
        &dom,
        &surface,
        "Child",
        UDim2::from_offset(100.0, 100.0),
        UDim2::from_offset(250.0, 100.0),
    );

    let gui = gui_frame(&dom);
    assert_eq!(gui.world_layers.len(), 1);
    let layer = &gui.world_layers[0];
    assert_eq!(layer.canvas_size, Vector2::new(500.0, 200.0));
    // The front face is the plane z = -1; its top-left corner is
    // (5, 2, -1) because +u runs along -X and +v along -Y.
    assert!((layer.corners[0][0] - 5.0).abs() < 1e-5);
    assert!((layer.corners[0][1] - 2.0).abs() < 1e-5);
    assert!((layer.corners[0][2] + 1.0).abs() < 1e-5);
    assert!((layer.corners[2][0] + 5.0).abs() < 1e-5);
    assert!((layer.corners[2][1] + 2.0).abs() < 1e-5);
    assert!(layer.always_on_top);
    assert!(
        !layer.draw_list.commands.is_empty(),
        "surface child produced no commands"
    );
}

#[test]
fn a_billboard_gui_uses_its_adornee_even_when_parented_elsewhere() {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let starter_gui = dom.root().get_service("StarterGui").unwrap().unwrap();
    camera(
        &dom,
        &workspace,
        CFrame::look_at(Vector3::new(0.0, 0.0, 10.0), Vector3::ZERO),
    );
    let post = part(&dom, &workspace, "Post", Vector3::new(1.0, 1.0, 1.0));
    let screen = dom
        .new_instance_with_parent("ScreenGui", Some(&starter_gui))
        .expect("screen");
    let billboard = dom
        .new_instance_with_parent("BillboardGui", Some(&screen))
        .expect("billboard");
    set(&billboard, "Name", Variant::String("Label".to_owned()));
    set(&billboard, "Adornee", Variant::Ref(Some(post.referent())));
    set(
        &billboard,
        "Size",
        Variant::UDim2(UDim2::from_offset(200.0, 100.0)),
    );
    set(
        &billboard,
        "StudsOffset",
        Variant::Vector3(Vector3::new(0.0, 2.0, 0.0)),
    );
    set(&billboard, "Active", Variant::Bool(true));
    set(&billboard, "AlwaysOnTop", Variant::Bool(true));
    frame(
        &dom,
        &billboard,
        "Child",
        UDim2::from_scale(1.0, 1.0),
        UDim2::from_scale(0.5, 0.5),
    );

    let gui = gui_frame(&dom);
    assert_eq!(gui.world_layers.len(), 1);
    let layer = &gui.world_layers[0];
    assert_eq!(layer.canvas_size, Vector2::new(200.0, 100.0));
    // The anchor is the post's centre plus two studs; the quad is
    // camera-facing and centred on it (SizeOffset is zero).
    let centre = [
        (layer.corners[0][0] + layer.corners[2][0]) * 0.5,
        (layer.corners[0][1] + layer.corners[2][1]) * 0.5,
        (layer.corners[0][2] + layer.corners[2][2]) * 0.5,
    ];
    assert!((centre[0]).abs() < 1e-5, "centre {centre:?}");
    assert!((centre[1] - 2.0).abs() < 1e-5, "centre {centre:?}");
    assert!((centre[2]).abs() < 1e-5, "centre {centre:?}");
    assert!((layer.distance - 10.0_f32.hypot(2.0)).abs() < 1e-4);
}

#[test]
fn a_billboard_gui_adorns_an_attachment_world_frame() {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let starter_gui = dom.root().get_service("StarterGui").unwrap().unwrap();
    camera(
        &dom,
        &workspace,
        CFrame::look_at(Vector3::new(0.0, 10.0, 20.0), Vector3::new(0.0, 10.0, 0.0)),
    );
    let post = part(&dom, &workspace, "Post", Vector3::new(2.0, 2.0, 2.0));
    let attachment = dom
        .new_instance_with_parent("Attachment", Some(&post))
        .expect("attachment");
    set(
        &attachment,
        "WorldCFrame",
        Variant::CFrame(CFrame::new(0.0, 10.0, 0.0)),
    );
    let screen = dom
        .new_instance_with_parent("ScreenGui", Some(&starter_gui))
        .expect("screen");
    let billboard = dom
        .new_instance_with_parent("BillboardGui", Some(&screen))
        .expect("billboard");
    set(
        &billboard,
        "Adornee",
        Variant::Ref(Some(attachment.referent())),
    );
    set(
        &billboard,
        "Size",
        Variant::UDim2(UDim2::from_offset(100.0, 50.0)),
    );
    set(
        &billboard,
        "StudsOffset",
        Variant::Vector3(Vector3::new(0.0, 1.0, 0.0)),
    );
    set(
        &billboard,
        "StudsOffsetWorldSpace",
        Variant::Vector3(Vector3::new(0.0, 0.0, 2.0)),
    );
    frame(
        &dom,
        &billboard,
        "Child",
        UDim2::from_scale(1.0, 1.0),
        UDim2::from_scale(0.5, 0.5),
    );

    let gui = gui_frame(&dom);
    assert_eq!(gui.world_layers.len(), 1);
    let centre = [
        (gui.world_layers[0].corners[0][0] + gui.world_layers[0].corners[2][0]) * 0.5,
        (gui.world_layers[0].corners[0][1] + gui.world_layers[0].corners[2][1]) * 0.5,
        (gui.world_layers[0].corners[0][2] + gui.world_layers[0].corners[2][2]) * 0.5,
    ];
    assert!((centre[0]).abs() < 1e-5, "centre {centre:?}");
    assert!((centre[1] - 11.0).abs() < 1e-5, "centre {centre:?}");
    assert!((centre[2] - 2.0).abs() < 1e-5, "centre {centre:?}");
}

#[test]
fn world_gui_pointers_hit_surface_and_billboard_targets() {
    use rbx_input::{GuiHitTest, GuiPointer, GuiPointerKind, GuiTargetId};

    let dom = Dom::new(player::engine::PlaceClasses::default());
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let starter_gui = dom.root().get_service("StarterGui").unwrap().unwrap();
    camera(
        &dom,
        &workspace,
        CFrame::look_at(Vector3::new(0.0, 0.0, -10.0), Vector3::ZERO),
    );
    let board = part(&dom, &workspace, "Board", Vector3::new(10.0, 4.0, 2.0));
    let surface = dom
        .new_instance_with_parent("SurfaceGui", Some(&board))
        .expect("surface");
    set(&surface, "Face", Variant::Enum(EnumValue(5)));
    set(&surface, "SizingMode", Variant::Enum(EnumValue(1)));
    set(&surface, "PixelsPerStud", Variant::Float32(50.0));
    set(&surface, "Active", Variant::Bool(true));
    let surface_button = dom
        .new_instance_with_parent("TextButton", Some(&surface))
        .expect("surface button");
    set(
        &surface_button,
        "Size",
        Variant::UDim2(UDim2::from_offset(100.0, 100.0)),
    );
    set(
        &surface_button,
        "Position",
        Variant::UDim2(UDim2::from_offset(250.0, 100.0)),
    );
    set(
        &surface_button,
        "AnchorPoint",
        Variant::Vector2(Vector2::new(0.5, 0.5)),
    );

    let screen = dom
        .new_instance_with_parent("ScreenGui", Some(&starter_gui))
        .expect("screen");
    let billboard = dom
        .new_instance_with_parent("BillboardGui", Some(&screen))
        .expect("billboard");
    set(&billboard, "Adornee", Variant::Ref(Some(board.referent())));
    set(
        &billboard,
        "Size",
        Variant::UDim2(UDim2::from_offset(100.0, 100.0)),
    );
    set(&billboard, "Active", Variant::Bool(true));
    let billboard_button = dom
        .new_instance_with_parent("TextButton", Some(&billboard))
        .expect("billboard button");
    set(
        &billboard_button,
        "Size",
        Variant::UDim2(UDim2::from_scale(1.0, 1.0)),
    );

    let mut gui = gui_frame(&dom);
    let hits = gui.hit_test.hit_test(GuiPointer {
        position: Vector2::new(640.0, 360.0),
        kind: GuiPointerKind::Mouse,
    });
    let ids: Vec<GuiTargetId> = hits.iter().map(|target| target.id).collect();
    assert!(
        ids.contains(&GuiTargetId::new(surface_button.referent().get())),
        "surface button not hit: {ids:?}"
    );
    assert!(
        ids.contains(&GuiTargetId::new(billboard_button.referent().get())),
        "billboard button not hit: {ids:?}"
    );

    // `PlayerToHideFrom` hides the whole layer from the local player.
    let players = dom.root().get_service("Players").unwrap().unwrap();
    let player = dom
        .new_instance_with_parent("Player", Some(&players))
        .expect("player");
    players
        .load_property("LocalPlayer", Variant::Ref(Some(player.referent())))
        .expect("local player");
    set(
        &billboard,
        "PlayerToHideFrom",
        Variant::Ref(Some(player.referent())),
    );
    let mut gui = gui_frame(&dom);
    let ids: Vec<GuiTargetId> = gui
        .hit_test
        .hit_test(GuiPointer {
            position: Vector2::new(640.0, 360.0),
            kind: GuiPointerKind::Mouse,
        })
        .iter()
        .map(|target| target.id)
        .collect();
    assert!(!ids.contains(&GuiTargetId::new(billboard_button.referent().get())));
    assert!(
        gui.world_layers
            .iter()
            .all(|layer| layer.canvas_size != Vector2::new(100.0, 100.0))
    );
}

/// Captures the demo place with a `SurfaceGui` and a `BillboardGui`.
///
/// The binary is run through the headless player; both the generated place and
/// the capture stay under `target/`.
#[test]
#[ignore = "requires a GPU adapter; writes target/headless/world-gui-demo.png"]
fn headless_world_gui_demo_capture() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless");
    std::fs::create_dir_all(&directory).expect("headless directory");
    let place = demo_place();
    let place_path = directory.join("world-gui-demo.rbxlx");
    std::fs::write(&place_path, &place).expect("demo place written");
    let input_path = directory.join("world-gui-demo.input");
    std::fs::write(&input_path, "0ms mark demo\n").expect("input written");
    let output = Command::new(env!("CARGO_BIN_EXE_player"))
        .args([
            "play",
            place_path.to_str().unwrap(),
            "--headless",
            "--size",
            "1280x720",
            "--mute",
            "--until-input-done",
            "--dt",
            "0.0166667",
            "--input-script",
            input_path.to_str().unwrap(),
            "--capture-on-input-mark",
            "--capture-dir",
            directory.to_str().unwrap(),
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
    let capture = directory.join("demo.png");
    assert!(capture.exists(), "capture was not written");
}

/// Captures the Roblox ExpChat bubble over the avatar.
///
/// Sends `/`, the text and `Return` through the input timeline, with Roblox's
/// own CoreScripts. Needs the local CoreScripts source cache and a GPU adapter,
/// so it is ignored by default.
#[test]
#[ignore = "requires Roblox CoreScripts and a GPU adapter; writes target/headless/bubble.png"]
fn headless_exp_chat_bubble_capture() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/headless");
    std::fs::create_dir_all(&directory).expect("headless directory");
    let place = bubble_place();
    let place_path = directory.join("world-gui-bubble.rbxlx");
    let _ = std::fs::remove_file(directory.join("bubble.png"));
    std::fs::write(&place_path, &place).expect("bubble place written");
    let input_path = directory.join("world-gui-bubble.input");
    std::fs::write(
        &input_path,
        "1800ms key Slash press\n2300ms text \"hello bubbles\"\n2600ms key Return press\n4000ms mark bubble\n",
    )
    .expect("bubble input written");
    let output = Command::new(env!("CARGO_BIN_EXE_player"))
        .args([
            "play",
            place_path.to_str().unwrap(),
            "--headless",
            "--size",
            "1280x720",
            "--mute",
            "--corescripts",
            "roblox",
            "--frames",
            "320",
            "--dt",
            "0.0166667",
            "--input-script",
            input_path.to_str().unwrap(),
            "--capture-on-input-mark",
            "--capture-dir",
            directory.to_str().unwrap(),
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
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("captured frame"),
        "the input mark did not capture: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        directory.join("bubble.png").exists(),
        "bubble capture missing"
    );
}

/// A baseplate place for the bubble capture.
fn bubble_place() -> Vec<u8> {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    let root = dom.root();
    let workspace = root.get_service("Workspace").unwrap().unwrap();
    let base = part(
        &dom,
        &workspace,
        "Baseplate",
        Vector3::new(200.0, 2.0, 200.0),
    );
    set(
        &base,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, -1.0, 0.0)),
    );
    let spawn = dom
        .new_instance_with_parent("SpawnLocation", Some(&workspace))
        .expect("spawn");
    set(&spawn, "Anchored", Variant::Bool(true));
    set(
        &spawn,
        "Size",
        Variant::Vector3(Vector3::new(12.0, 1.0, 12.0)),
    );
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.5, 0.0)),
    );
    set(&spawn, "Transparency", Variant::Float32(1.0));
    set(&spawn, "CanCollide", Variant::Bool(false));
    let tree = rbx_formats::dom::dom_to_tree(&root.children()).expect("place tree");
    let mut bytes = Vec::new();
    rbx_formats::xml::write(&tree, &mut bytes).expect("place XML");
    bytes
}

/// The XML place used by the ignored capture: a camera, a board with a
/// `SurfaceGui`, and a `BillboardGui` adorning another part.
fn demo_place() -> Vec<u8> {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    let root = dom.root();
    let workspace = root.get_service("Workspace").unwrap().unwrap();
    let starter_gui = root.get_service("StarterGui").unwrap().unwrap();
    camera(
        &dom,
        &workspace,
        CFrame::look_at(Vector3::new(0.0, 5.0, 22.0), Vector3::new(0.0, 5.0, 0.0)),
    );
    let board = part(&dom, &workspace, "Board", Vector3::new(12.0, 6.0, 1.0));
    set(
        &board,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 5.0, 0.0)),
    );
    let surface = dom
        .new_instance_with_parent("SurfaceGui", Some(&board))
        .expect("surface");
    set(&surface, "Face", Variant::Enum(EnumValue(2))); // Back (+Z)
    set(&surface, "SizingMode", Variant::Enum(EnumValue(1)));
    set(&surface, "PixelsPerStud", Variant::Float32(40.0));
    set(&surface, "AlwaysOnTop", Variant::Bool(true));
    let label = dom
        .new_instance_with_parent("TextLabel", Some(&surface))
        .expect("surface label");
    set(&label, "Text", Variant::String("Surface GUI".to_owned()));
    set(&label, "TextSize", Variant::Float32(64.0));
    set(&label, "Size", Variant::UDim2(UDim2::from_scale(1.0, 1.0)));
    set(
        &label,
        "BackgroundColor3",
        Variant::Color3(Color3::from_rgb(200.0, 30.0, 30.0)),
    );

    let post = part(&dom, &workspace, "Post", Vector3::new(1.0, 1.0, 1.0));
    set(&post, "CFrame", Variant::CFrame(CFrame::new(6.0, 8.0, 0.0)));
    set(&post, "Transparency", Variant::Float32(1.0));
    let screen = dom
        .new_instance_with_parent("ScreenGui", Some(&starter_gui))
        .expect("screen");
    set(&screen, "ResetOnSpawn", Variant::Bool(false));
    let billboard = dom
        .new_instance_with_parent("BillboardGui", Some(&screen))
        .expect("billboard");
    set(&billboard, "Adornee", Variant::Ref(Some(post.referent())));
    set(
        &billboard,
        "Size",
        Variant::UDim2(UDim2::from_offset(320.0, 96.0)),
    );
    set(
        &billboard,
        "StudsOffset",
        Variant::Vector3(Vector3::new(0.0, 1.5, 0.0)),
    );
    set(&billboard, "AlwaysOnTop", Variant::Bool(true));
    let label = dom
        .new_instance_with_parent("TextLabel", Some(&billboard))
        .expect("billboard label");
    set(&label, "Text", Variant::String("Billboard GUI".to_owned()));
    set(&label, "TextSize", Variant::Float32(40.0));
    set(&label, "Size", Variant::UDim2(UDim2::from_scale(1.0, 1.0)));
    set(
        &label,
        "BackgroundColor3",
        Variant::Color3(Color3::from_rgb(200.0, 30.0, 30.0)),
    );

    let tree = rbx_formats::dom::dom_to_tree(&root.children()).expect("place tree");
    let mut bytes = Vec::new();
    rbx_formats::xml::write(&tree, &mut bytes).expect("place XML");
    bytes
}
