//! End-to-end tests for the Luau core UI and the host support that boots it.
//!
//! The fixtures create a client script context, boot it, and drive normalized
//! `HostEvent` batches through the ordinary input pipeline. No window, GPU or
//! network is needed except by the ignored screenshot test.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use player::engine::{Engine, GuiScene, MonospaceFontMetrics, PlaceClasses};
use rbx_dom::{Dom, Instance};
use rbx_gui::Viewport as GuiViewport;
use rbx_input::{HostButtonState, HostEvent, HostKey, HostMouseButton};
use rbx_math::Vector2;
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn fresh_client() -> Engine {
    let dom = Dom::new(PlaceClasses::default());
    Engine::new(dom, ScriptContextKind::Client).expect("client engine")
}

fn client_with_scripts(sources: &[&str]) -> Engine {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts is parentable");
    for (index, source) in sources.iter().enumerate() {
        let script = dom
            .new_instance_with_parent("LocalScript", Some(&player_scripts))
            .expect("create LocalScript");
        script
            .set_name(&format!("Client{index}"))
            .expect("name LocalScript");
        set(
            &script,
            "Source",
            Variant::ProtectedString(ProtectedString((*source).to_owned())),
        );
    }
    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    assert!(
        engine.core_gui_error().is_none(),
        "{:?}",
        engine.core_gui_error()
    );
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine
}

fn key(physical: HostKey, down: bool) -> HostEvent {
    HostEvent::Key {
        physical,
        state: if down {
            HostButtonState::Down
        } else {
            HostButtonState::Up
        },
        repeat: false,
    }
}

fn press(engine: &mut Engine, physical: HostKey) {
    engine.push_input(vec![key(physical, true)]);
    engine.advance(DT);
    engine.push_input(vec![key(physical, false)]);
    engine.advance(DT);
}

fn lines(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

fn core_gui(engine: &Engine) -> Instance {
    rbx_coregui::core_gui_root(&engine.context().dom()).expect("CoreGui is installed")
}

fn find(instance: &Instance, name: &str) -> Option<Instance> {
    instance
        .descendants()
        .into_iter()
        .find(|candidate| candidate.name() == name)
}

fn find_direct(instance: &Instance, name: &str) -> Option<Instance> {
    instance.find_first_child(name, false)
}

fn bool_property(instance: &Instance, property: &str) -> Option<bool> {
    match instance.get_property(property) {
        Some(Variant::Bool(value)) => Some(value),
        _ => None,
    }
}

fn string_property(instance: &Instance, property: &str) -> Option<String> {
    match instance.get_property(property) {
        Some(Variant::String(value)) => Some(value),
        _ => None,
    }
}

fn chat_messages(core: &Instance) -> Vec<String> {
    let Some(screen) = find_direct(core, "CoreChat") else {
        return Vec::new();
    };
    screen
        .descendants()
        .into_iter()
        .filter(|candidate| candidate.name() == "Message")
        .filter_map(|candidate| string_property(&candidate, "Text"))
        .collect()
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rbx-coregui-{}-{}-{label}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, name: &str, source: &str) {
        std::fs::write(self.0.join(name), source).expect("synthetic core script");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn booting_a_client_creates_the_core_gui_and_topbar() {
    let engine = client_with_scripts(&[]);
    let core = core_gui(&engine);
    assert!(rbx_coregui::is_installed(&engine.context().dom()));

    let topbar = find_direct(&core, "CoreTopbar").expect("topbar ScreenGui");
    assert_eq!(topbar.class_name(), "ScreenGui");
    assert_eq!(bool_property(&topbar, "Enabled"), Some(true));
    assert!(find(&topbar, "Topbar").is_some());
    assert!(find(&topbar, "MenuButton").is_some());

    let scripts = find_direct(&core, "CoreScripts").expect("core script folder");
    assert_eq!(scripts.children().len(), rbx_corescripts::BOOT_ORDER.len());
    assert!(engine.core_gui_warnings().is_empty());
    assert_eq!(engine.gui_inset(), Vector2::new(0.0, 40.0));
    assert_eq!(
        engine.core_gui().expect("core ui").topbar_inset().height(),
        40.0
    );
}

#[test]
fn core_layers_paint_above_place_layers() {
    let mut engine = client_with_scripts(&[r#"
local screen = Instance.new("ScreenGui")
screen.Name = "PlaceHud"
screen.Parent = game:GetService("StarterGui")
local frame = Instance.new("Frame")
frame.Size = UDim2.fromOffset(64, 64)
frame.Parent = screen
"#]);
    let dom = engine.context().dom();
    let scene = GuiScene::from_dom(&dom);
    let place = find(&dom.root(), "PlaceHud").expect("place ScreenGui");
    let core = find(&core_gui(&engine), "CoreTopbar").expect("core topbar");
    let viewport = GuiViewport::desktop(Vector2::new(1280.0, 720.0), engine.gui_inset());
    let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
    let place_index = layout
        .layers
        .iter()
        .position(|layer| layer.id == rbx_gui::NodeId(place.referent().get()))
        .expect("place layer");
    let core_index = layout
        .layers
        .iter()
        .position(|layer| layer.id == rbx_gui::NodeId(core.referent().get()))
        .expect("core layer");
    assert!(
        core_index > place_index,
        "core layer {core_index} is not above place layer {place_index}"
    );
    engine.advance(DT);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn tab_opens_and_closes_the_player_list() {
    let mut engine = client_with_scripts(&[]);
    let core = core_gui(&engine);
    let screen = find_direct(&core, "CorePlayerList").expect("player list ScreenGui");
    assert_eq!(bool_property(&screen, "Enabled"), Some(false));

    press(&mut engine, HostKey::Tab);
    assert_eq!(bool_property(&screen, "Enabled"), Some(true));
    assert!(find(&screen, "Player").is_some() || find(&screen, "Empty").is_some());

    press(&mut engine, HostKey::Tab);
    assert_eq!(bool_property(&screen, "Enabled"), Some(false));
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn escape_opens_the_menu_and_reports_it() {
    let mut engine = client_with_scripts(&[]);
    let core = core_gui(&engine);
    let screen = find_direct(&core, "CoreEscapeMenu").expect("escape menu ScreenGui");
    assert_eq!(bool_property(&screen, "Enabled"), Some(false));

    press(&mut engine, HostKey::Escape);
    assert_eq!(bool_property(&screen, "Enabled"), Some(true));
    let provider = engine
        .context()
        .core_gui_service()
        .expect("core GUI registry");
    assert!(provider.menu_is_open());
    assert!(find(&screen, "Resume").is_some());
    assert!(find(&screen, "Leave").is_some());

    press(&mut engine, HostKey::Escape);
    assert_eq!(bool_property(&screen, "Enabled"), Some(false));
    assert!(!provider.menu_is_open());
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn typing_in_chat_adds_a_message() {
    let mut engine = client_with_scripts(&[]);
    let core = core_gui(&engine);
    let screen = find_direct(&core, "CoreChat").expect("chat ScreenGui");
    assert_eq!(bool_property(&screen, "Enabled"), Some(false));

    press(&mut engine, HostKey::Slash);
    assert_eq!(bool_property(&screen, "Enabled"), Some(true));

    for physical in [HostKey::KeyH, HostKey::KeyI] {
        press(&mut engine, physical);
    }
    press(&mut engine, HostKey::Enter);

    let messages = chat_messages(&core);
    assert!(
        messages.iter().any(|message| message == "You: hi"),
        "{messages:?}"
    );
    assert_eq!(bool_property(&screen, "Enabled"), Some(true));
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn set_core_gui_enabled_hides_the_chat_button_and_panel() {
    let mut engine = client_with_scripts(&[r#"
local StarterGui = game:GetService("StarterGui")
StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.Chat, false)
print("chat-enabled:" .. tostring(StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.Chat)))
"#]);
    assert_eq!(lines(&mut engine), ["chat-enabled:false"]);

    engine.advance(0.3);
    let core = core_gui(&engine);
    let topbar = find_direct(&core, "CoreTopbar").expect("topbar");
    let chat_button = find(&topbar, "ChatButton").expect("chat toggle");
    assert_eq!(bool_property(&chat_button, "Visible"), Some(false));
    let chat = find_direct(&core, "CoreChat").expect("chat ScreenGui");
    assert_eq!(bool_property(&chat, "Enabled"), Some(false));

    press(&mut engine, HostKey::Slash);
    assert_eq!(bool_property(&chat, "Enabled"), Some(false));
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn topbar_inset_pushes_a_place_screen_gui_down() {
    let mut engine = client_with_scripts(&[r#"
local GuiService = game:GetService("GuiService")
local top, bottom = GuiService:GetGuiInset()
print(string.format("inset:%.0f:%.0f:%.0f", top.Y, bottom.Y, GuiService.TopbarInset.Height))

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("StarterGui")
local probe = Instance.new("Frame")
probe.Name = "InsetProbe"
probe.Size = UDim2.fromOffset(100, 100)
probe.Parent = screen
"#]);
    assert_eq!(lines(&mut engine), ["inset:40:0:40"]);

    let inset = engine.gui_inset();
    assert_eq!(inset, Vector2::new(0.0, 40.0));
    let dom = engine.context().dom();
    let scene = GuiScene::from_dom(&dom);
    let viewport = GuiViewport::desktop(Vector2::new(1280.0, 720.0), inset);
    let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
    scene
        .sync_absolute_properties(&layout)
        .expect("absolute properties sync");
    let probe = find(&dom.root(), "InsetProbe").expect("place frame");
    assert_eq!(
        probe.get_property("AbsolutePosition"),
        Some(Variant::Vector2(Vector2::new(0.0, 40.0)))
    );
}

#[test]
fn a_core_script_directory_replaces_the_embedded_topbar() {
    let dir = TempDir::new("marker");
    dir.write(
        "marker.luau",
        r#"
local CoreGui = game:GetService("CoreGui")
local screen = Instance.new("ScreenGui")
screen.Name = "Marker"
screen.Parent = CoreGui
"#,
    );

    let mut engine = fresh_client();
    engine.set_core_scripts_dir(Some(dir.path().to_path_buf()));
    engine.boot();
    assert!(engine.core_gui_error().is_none());
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let core = core_gui(&engine);
    assert!(find_direct(&core, "Marker").is_some());
    assert!(find_direct(&core, "CoreTopbar").is_none());
    assert!(engine.core_gui_warnings().is_empty());
}

#[test]
fn a_broken_external_file_is_reported_once_and_the_rest_run() {
    let dir = TempDir::new("broken");
    dir.write(
        "good.luau",
        r#"
local CoreGui = game:GetService("CoreGui")
local screen = Instance.new("ScreenGui")
screen.Name = "GoodMarker"
screen.Parent = CoreGui
"#,
    );
    dir.write("broken.luau", "local = =");

    let mut engine = fresh_client();
    engine.set_core_scripts_dir(Some(dir.path().to_path_buf()));
    engine.boot();
    assert!(engine.core_gui_error().is_none());
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let core = core_gui(&engine);
    assert!(find_direct(&core, "GoodMarker").is_some());
    assert!(find_direct(&core, "CoreTopbar").is_none());
    let warnings = engine.core_gui_warnings();
    assert_eq!(
        warnings
            .iter()
            .filter(|warning| warning.contains("broken.luau"))
            .count(),
        1,
        "{warnings:?}"
    );
}

#[test]
fn a_wholly_broken_external_set_falls_back_to_the_embedded_scripts() {
    let dir = TempDir::new("fallback");
    dir.write("broken.luau", "local = =");

    let mut engine = fresh_client();
    engine.set_core_scripts_dir(Some(dir.path().to_path_buf()));
    engine.boot();
    assert!(engine.core_gui_error().is_none());
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let core = core_gui(&engine);
    assert!(find_direct(&core, "CoreTopbar").is_some());
    let warnings = engine.core_gui_warnings();
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("embedded set")),
        "{warnings:?}"
    );
}

#[test]
fn a_manifest_orders_the_external_scripts() {
    let dir = TempDir::new("manifest");
    dir.write("first.luau", "print(\"first\")");
    dir.write("second.luau", "print(\"second\")");
    dir.write(
        "corescripts.manifest",
        "# boot order\nsecond.luau\nfirst.luau\n",
    );

    let mut engine = fresh_client();
    engine.set_core_scripts_dir(Some(dir.path().to_path_buf()));
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    assert_eq!(lines(&mut engine), ["second", "first"]);
}

#[test]
fn send_notification_reaches_the_notification_module() {
    let mut engine = client_with_scripts(&[r#"
local StarterGui = game:GetService("StarterGui")
print("version:" .. tostring(StarterGui:GetCore("Version")))
StarterGui:SetCore("SendNotification", {Title = "Hello", Text = "World", Duration = 5})
"#]);
    let output = lines(&mut engine);
    assert!(
        output
            .iter()
            .any(|line| line.starts_with("version:rustblox")),
        "{output:?}"
    );

    engine.advance(0.3);
    let core = core_gui(&engine);
    let screen = find_direct(&core, "CoreNotifications").expect("notifications ScreenGui");
    let title = find(&screen, "Title").expect("toast title");
    assert_eq!(string_property(&title, "Text").as_deref(), Some("Hello"));
    let topbar = find_direct(&core, "CoreTopbar").expect("topbar");
    let badge = find(&topbar, "NotificationBadge").expect("badge");
    assert_eq!(bool_property(&badge, "Visible"), Some(true));
    let count = find(&badge, "Count").expect("badge count");
    assert_eq!(string_property(&count, "Text").as_deref(), Some("1"));
    assert!(matches!(
        core.get_attribute("RustbloxNotifications"),
        Some(Variant::Int32(1) | Variant::Float64(1.0))
    ));
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

/// The ignored screenshot renders the topbar and the open escape menu through
/// the same overlay pass the window uses, then writes
/// `<temp>/rustblox-coregui.png`.
#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_screenshots_the_topbar_and_escape_menu() {
    use player::client::overlay::{GuiFrame, GuiOverlay, NullImageResolver};
    use rbx_render::gpu::{GpuOptions, GpuRenderer, open_default_device};
    use rbx_render::{QualityLevel, Viewport};

    const WIDTH: u32 = 800;
    const HEIGHT: u32 = 600;
    let size = Vector2::new(WIDTH as f32, HEIGHT as f32);

    let dom = Dom::new(PlaceClasses::default());
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("workspace lookup")
        .expect("workspace service");
    let camera = dom.new_instance("Camera").expect("camera instance");
    camera.set_name("Camera").expect("camera name");
    camera.set_parent(Some(&workspace)).expect("camera parent");
    workspace
        .load_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .expect("current camera");
    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.set_client_size(size).expect("client size");
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());

    press(&mut engine, HostKey::Escape);
    engine.advance(DT);
    assert!(find_direct(&core_gui(&engine), "CoreEscapeMenu").is_some());

    let settings = player::engine::SceneSettings {
        frame_index: 0,
        frame_delta: DT as f32,
        viewport: Viewport::new(size),
        quality: QualityLevel::AUTOMATIC,
    };
    let snapshot = engine
        .build_snapshot(&settings)
        .expect("the camera produces a snapshot");
    let inset = engine.gui_inset();
    let dom = engine.context().dom();
    let frame = GuiFrame::build(
        &dom,
        &MonospaceFontMetrics::default(),
        &GuiViewport::desktop(size, inset),
        inset,
    )
    .expect("GUI frame");
    let mut overlay = GuiOverlay::new(Box::new(NullImageResolver)).expect("overlay");
    overlay
        .prepare(&frame.draw_list, &frame.image_owners, 1.0, size)
        .expect("overlay prepares");

    let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
        eprintln!("no GPU adapter available; skipping the ignored core UI screenshot");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let pixels = renderer
        .render_to_rgba_with_overlay(&snapshot, WIDTH, HEIGHT, Some(overlay.submission()))
        .expect("offscreen render succeeds");
    assert_eq!(pixels.len(), (WIDTH * HEIGHT * 4) as usize);

    let bytes = {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut encoder = png::Encoder::new(&mut cursor, WIDTH, HEIGHT);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer.write_image_data(&pixels).expect("png data");
            writer.finish().expect("png finish");
        }
        cursor.into_inner()
    };
    let path = std::env::temp_dir().join("rustblox-coregui.png");
    std::fs::write(&path, bytes).expect("screenshot written");

    let topbar = raw_pixel(&pixels, WIDTH, WIDTH / 2, 10);
    let menu = raw_pixel(&pixels, WIDTH, WIDTH / 2, HEIGHT / 2);
    assert_eq!(topbar[3], 255, "the topbar is opaque");
    assert_eq!(menu[3], 255, "the menu panel is opaque");
    assert!(
        u16::from(menu[0]) + u16::from(menu[1]) + u16::from(menu[2])
            > u16::from(topbar[0]) + u16::from(topbar[1]) + u16::from(topbar[2]),
        "the menu panel is lighter than the topbar: topbar {topbar:?} menu {menu:?}"
    );
}

fn raw_pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let index = ((y * width + x) * 4) as usize;
    [
        pixels[index],
        pixels[index + 1],
        pixels[index + 2],
        pixels[index + 3],
    ]
}

#[test]
fn the_leave_button_requests_a_session_exit() {
    let mut engine = client_with_scripts(&[]);
    press(&mut engine, HostKey::Escape);
    let core = core_gui(&engine);
    let screen = find_direct(&core, "CoreEscapeMenu").expect("escape menu ScreenGui");
    assert_eq!(bool_property(&screen, "Enabled"), Some(true));

    let size = Vector2::new(1280.0, 720.0);
    let inset = engine.gui_inset();
    engine.set_client_size(size).expect("client size");
    engine.set_gui_inset(inset);
    let scene = GuiScene::from_dom(&engine.context().dom());
    let viewport = GuiViewport::desktop(size, inset);
    let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
    let leave = find(&screen, "Leave").expect("leave button");
    let resolved = layout
        .node(rbx_gui::NodeId(leave.referent().get()))
        .expect("laid-out leave button");
    let center = resolved.absolute_position + resolved.absolute_size * 0.5;
    engine.push_input(vec![HostEvent::CursorMove {
        x: center.x,
        y: center.y,
        dx: 0.0,
        dy: 0.0,
    }]);
    engine.advance(DT);
    for state in [HostButtonState::Down, HostButtonState::Up] {
        engine.push_input(vec![HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state,
        }]);
        engine.advance(DT);
    }
    assert!(engine.core_gui_leave_requested());
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn core_bindings_outrank_place_bindings_and_survive_unbinding() {
    let mut engine = client_with_scripts(&[r#"
local ContextActionService = game:GetService("ContextActionService")
ContextActionService:BindActionAtPriority(
    "placeTab",
    function()
        print("place-tab")
        return Enum.ContextActionResult.Pass
    end,
    false,
    3000,
    Enum.KeyCode.Tab
)
ContextActionService:UnbindAllActions()
local info = ContextActionService:GetAllBoundActionInfo()
local count = 0
for _ in info do
    count = count + 1
end
print("inspectable:" .. count)
local ok = pcall(function()
    return game:GetService("CoreGui")
end)
print("coregui:" .. tostring(ok))
"#]);
    assert_eq!(lines(&mut engine), ["inspectable:0", "coregui:false"]);

    let core = core_gui(&engine);
    let screen = find_direct(&core, "CorePlayerList").expect("player list ScreenGui");
    press(&mut engine, HostKey::Tab);
    assert_eq!(bool_property(&screen, "Enabled"), Some(true));
    assert!(
        !lines(&mut engine).iter().any(|line| line == "place-tab"),
        "the core binding sinks Tab before the place binding"
    );
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}
