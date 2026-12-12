//! Design-system and chrome tests for the rustblox core UI.
//!
//! The token and component tests boot the embedded Luau against the real
//! script host and inspect the produced instance tree (the draw-list source of
//! truth). The text test lays the default chrome out at 1280x720 and proves no
//! visible label is clipped, ellipsised or dropped. The screenshot test is
//! ignored because it needs a GPU adapter.

use std::io::Cursor;
use std::path::Path;

use player::engine::{Engine, GuiScene, MonospaceFontMetrics, PlaceClasses};
use rbx_dom::{Dom, Instance};
use rbx_gui::Viewport as GuiViewport;
use rbx_input::{HostButtonState, HostEvent, HostKey};
use rbx_math::{Color3, UDim, Vector2};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn client_with_scripts(sources: &[String]) -> Engine {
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
            Variant::ProtectedString(ProtectedString(source.clone())),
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

fn ui_source(body: &str) -> String {
    format!("{}\n{}", rbx_corescripts::ui_prelude_source(), body)
}

fn lines(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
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

fn find(instance: &Instance, name: &str) -> Option<Instance> {
    instance
        .descendants()
        .into_iter()
        .find(|candidate| candidate.name() == name)
}

fn find_direct(instance: &Instance, name: &str) -> Option<Instance> {
    instance.find_first_child(name, false)
}

fn color_property(instance: &Instance, property: &str) -> Color3 {
    match instance.get_property(property) {
        Some(Variant::Color3(value)) => value,
        other => panic!("{property} is not a Color3: {other:?}"),
    }
}

fn float_property(instance: &Instance, property: &str) -> f32 {
    match instance.get_property(property) {
        Some(Variant::Float32(value)) => value,
        Some(Variant::Float64(value)) => value as f32,
        other => panic!("{property} is not a number: {other:?}"),
    }
}

fn string_property(instance: &Instance, property: &str) -> String {
    match instance.get_property(property) {
        Some(Variant::String(value)) => value,
        other => panic!("{property} is not a string: {other:?}"),
    }
}

fn corner_offset(instance: &Instance) -> i32 {
    match instance.get_property("CornerRadius") {
        Some(Variant::UDim(UDim { offset, .. })) => offset,
        other => panic!("CornerRadius is not a UDim: {other:?}"),
    }
}

fn display_channel(value: f32) -> u8 {
    let linear = value.clamp(0.0, 1.0);
    let encoded = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

fn assert_color(instance: &Instance, property: &str, red: u8, green: u8, blue: u8) {
    let color = color_property(instance, property);
    assert_eq!(
        (
            display_channel(color.r),
            display_channel(color.g),
            display_channel(color.b)
        ),
        (red, green, blue),
        "{property} on {}",
        instance.name()
    );
}

#[test]
fn theme_tokens_match_the_published_design() {
    let body = r#"
local function decode(value)
    if value <= 0.0031308 then
        return value * 12.92
    end
    return 1.055 * value ^ (1 / 2.4) - 0.055
end
local function rgb(role)
    local c = Theme.palette[role]
    return string.format(
        "%d,%d,%d",
        math.floor(decode(c.R) * 255 + 0.5),
        math.floor(decode(c.G) * 255 + 0.5),
        math.floor(decode(c.B) * 255 + 0.5)
    )
end
for _, role in ipairs({
    "canvas", "surface", "raised", "border", "text", "textMuted",
    "accent", "success", "warning", "danger"
}) do
    print(role .. "=" .. rgb(role))
end
print("type.label=" .. tostring(Theme.type.label))
print("type.caption=" .. tostring(Theme.type.caption))
print("type.title=" .. tostring(Theme.type.title))
print("space.md=" .. tostring(Theme.space.md))
print("space.lg=" .. tostring(Theme.space.lg))
print("radius.sm=" .. tostring(Theme.radius.sm))
print("radius.md=" .. tostring(Theme.radius.md))
print("radius.lg=" .. tostring(Theme.radius.lg))
print("topbar.height=" .. tostring(Theme.topbar.height))
print("hotbar.slot=" .. tostring(Theme.hotbar.slot))
print("motion.hover=" .. tostring(Theme.motion.hover))
"#;
    let mut engine = client_with_scripts(&[ui_source(body)]);
    let expected = [
        "canvas=13,15,18",
        "surface=19,22,27",
        "raised=25,29,35",
        "border=44,50,60",
        "text=230,233,239",
        "textMuted=158,167,181",
        "accent=200,109,62",
        "success=94,170,120",
        "warning=214,166,74",
        "danger=212,88,88",
        "type.label=14",
        "type.caption=11",
        "type.title=20",
        "space.md=12",
        "space.lg=16",
        "radius.sm=4",
        "radius.md=8",
        "radius.lg=12",
        "topbar.height=40",
        "hotbar.slot=48",
        "motion.hover=0.12",
    ];
    assert_eq!(lines(&mut engine), expected);
}

#[test]
fn components_expose_the_documented_properties() {
    let body = r#"
local StarterGui = game:GetService("StarterGui")
local screen = Instance.new("ScreenGui")
screen.Name = "ComponentProbe"
screen.Parent = StarterGui

local panel = UI.Panel(screen, {
    name = "ProbePanel",
    position = UDim2.fromOffset(20, 60),
    size = UDim2.fromOffset(320, 420),
})
local button = UI.Button(panel, {
    name = "ProbeButton",
    variant = "primary",
    text = "Action",
    position = UDim2.fromOffset(12, 12),
    size = UDim2.fromOffset(140, 32),
})
local row = UI.ListRow(panel, {
    name = "ProbeRow",
    label = "Row",
    detail = "right",
    position = UDim2.fromOffset(12, 56),
    size = UDim2.fromOffset(296, 32),
})
UI.Divider(panel, {
    name = "ProbeDivider",
    position = UDim2.fromOffset(12, 96),
    size = UDim2.fromOffset(296, 1),
})
UI.Icon(panel, {
    name = "ProbeIcon",
    kind = "menu",
    position = UDim2.fromOffset(12, 112),
    size = 16,
})
UI.Toast(screen, {
    name = "ProbeToast",
    title = "Saved",
    body = "All good",
    position = UDim2.fromOffset(20, 140),
})
UI.Modal(screen, {
    name = "ProbeModal",
    title = "Menu",
    subtitle = "Section",
    position = UDim2.fromOffset(20, 200),
    size = UDim2.fromOffset(320, 220),
})
UI.VersionBadge(screen, { name = "ProbeBadge", position = UDim2.fromOffset(20, 20) })
print("components-ready")
"#;
    let mut engine = client_with_scripts(&[ui_source(body)]);
    assert_eq!(lines(&mut engine), ["components-ready"]);
    let dom = engine.context().dom();
    let screen = find(&dom.root(), "ComponentProbe").expect("probe ScreenGui");

    let panel = find_direct(&screen, "ProbePanel").expect("panel");
    assert_color(&panel, "BackgroundColor3", 19, 22, 27);
    let panel_corner = find(&panel, "Corner").expect("panel corner");
    assert_eq!(corner_offset(&panel_corner), 12);

    let button = find_direct(&panel, "ProbeButton").expect("button");
    assert_color(&button, "BackgroundColor3", 200, 109, 62);
    let label = find(&button, "Label").expect("button label");
    assert_eq!(string_property(&label, "Text"), "Action");
    assert_color(&label, "TextColor3", 22, 16, 12);
    let ring = find(&button, "FocusRing").expect("focus ring");
    assert_eq!(float_property(&ring, "Thickness"), 2.0);
    assert_eq!(float_property(&ring, "Transparency"), 1.0);

    let row = find_direct(&panel, "ProbeRow").expect("row");
    let row_name = find(&row, "Name").expect("row name");
    assert_eq!(string_property(&row_name, "Text"), "Row");
    let row_detail = find(&row, "Detail").expect("row detail");
    assert_eq!(string_property(&row_detail, "Text"), "right");

    let divider = find_direct(&panel, "ProbeDivider").expect("divider");
    match divider.get_property("Size") {
        Some(Variant::UDim2(size)) => assert_eq!(size.height().offset, 1),
        other => panic!("divider size: {other:?}"),
    }

    let icon = find_direct(&panel, "ProbeIcon").expect("icon");
    assert!(
        icon.children().len() >= 3,
        "menu icon is drawn from bars: {:?}",
        icon.children()
            .iter()
            .map(Instance::name)
            .collect::<Vec<_>>()
    );

    let toast = find_direct(&screen, "ProbeToast").expect("toast");
    assert_eq!(
        string_property(&find(&toast, "Title").expect("toast title"), "Text"),
        "Saved"
    );
    assert_eq!(
        string_property(&find(&toast, "Body").expect("toast body"), "Text"),
        "All good"
    );

    let modal = find_direct(&screen, "ProbeModal").expect("modal");
    assert_eq!(
        string_property(&find(&modal, "Title").expect("modal title"), "Text"),
        "Menu"
    );
    assert!(find(&modal, "Content").is_some());

    let badge = find_direct(&screen, "ProbeBadge").expect("version badge");
    let version = string_property(&find(&badge, "Version").expect("version text"), "Text");
    assert!(version.starts_with('v'), "version text {version:?}");
    assert!(find(&badge, "Icon").is_some());
}

#[test]
fn no_visible_text_is_hidden_at_the_default_viewport() {
    let mut engine = client_with_scripts(&[]);
    let size = Vector2::new(1280.0, 720.0);
    engine.set_client_size(size).expect("client size");
    press(&mut engine, HostKey::Tab);
    press(&mut engine, HostKey::Escape);
    engine.advance(DT);

    let dom = engine.context().dom();
    let scene = GuiScene::from_dom(&dom);
    let inset = engine.gui_inset();
    let viewport = GuiViewport::desktop(size, inset);
    let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());

    let mut instances = std::collections::HashMap::new();
    for instance in dom.root().descendants() {
        instances.insert(instance.referent().get(), instance);
    }

    let mut checked = 0;
    for node in &layout.nodes {
        let Some(measured) = &node.text else {
            continue;
        };
        if !node.visible || measured.content_text.is_empty() {
            continue;
        }
        let Some(instance) = instances.get(&node.id.0) else {
            continue;
        };
        let name = instance.name();
        assert!(
            measured.text_fits,
            "{name} text {:?} does not fit at {:?}",
            measured.content_text, node.absolute_size
        );
        assert!(
            !measured.truncated,
            "{name} text {:?} is ellipsised",
            measured.content_text
        );
        assert_eq!(
            measured.dropped_lines, 0,
            "{name} text {:?} dropped lines",
            measured.content_text
        );

        let layer = &layout.layers[node.layer];
        let min = node.absolute_position;
        let max = min + node.absolute_size;
        assert!(
            min.x >= layer.canvas.min().x - 0.5
                && min.y >= layer.canvas.min().y - 0.5
                && max.x <= layer.canvas.max().x + 0.5
                && max.y <= layer.canvas.max().y + 0.5,
            "{name} text box {min:?}..{max:?} leaves the viewport"
        );

        let clip = &layout.clips[node.clip.0];
        if !clip.is_empty() {
            for point in [
                min,
                Vector2::new(max.x, min.y),
                max,
                Vector2::new(min.x, max.y),
            ] {
                assert!(
                    clip.contains(point),
                    "{name} text point {point:?} is clipped: {clip:?}"
                );
            }
        }
        checked += 1;
    }
    assert!(checked >= 20, "only {checked} visible labels were laid out");
    assert!(find(&dom.root(), "CoreBackpack").is_some());
}

/// Renders the topbar, hotbar, open player list and open escape menu through
/// the same overlay pass the window uses and writes `target/ui-design.png`.
#[test]
#[ignore = "requires a GPU adapter; writes target/ui-design.png"]
fn gpu_screenshots_the_ui_design() {
    use player::client::overlay::{GuiFrame, GuiOverlay, NullImageResolver};
    use rbx_render::gpu::{GpuOptions, GpuRenderer, open_default_device};
    use rbx_render::{QualityLevel, Viewport};

    const WIDTH: u32 = 1280;
    const HEIGHT: u32 = 720;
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
    engine.advance(DT);

    press(&mut engine, HostKey::Tab);
    press(&mut engine, HostKey::Escape);
    engine.advance(DT);

    let settings = player::engine::SceneSettings {
        frame_index: 0,
        frame_delta: DT as f32,
        viewport: Viewport::new(size),
        quality: QualityLevel::AUTOMATIC,
        light_grid: false,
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
        eprintln!("no GPU adapter available; skipping the ignored UI-design screenshot");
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
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/ui-design.png");
    std::fs::write(&path, bytes).expect("screenshot written");
    eprintln!("ui-design screenshot: {}", path.display());

    let topbar = raw_pixel(&pixels, WIDTH, WIDTH / 2, 12);
    assert_eq!(topbar[3], 255, "the topbar is opaque");
    let hotbar = raw_pixel(&pixels, WIDTH, WIDTH / 2, HEIGHT - 36);
    assert_eq!(hotbar[3], 255, "the hotbar slot is opaque");
    let topbar_sum = u32::from(topbar[0]) + u32::from(topbar[1]) + u32::from(topbar[2]);
    let hotbar_sum = u32::from(hotbar[0]) + u32::from(hotbar[1]) + u32::from(hotbar[2]);
    assert!(
        hotbar_sum > topbar_sum,
        "the hotbar surface is lighter than the topbar: hotbar {hotbar:?} topbar {topbar:?}"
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
fn chrome_uses_the_rustblox_composition() {
    let engine = client_with_scripts(&[]);
    let core = rbx_coregui::core_gui_root(&engine.context().dom()).expect("CoreGui");

    let topbar = find_direct(&core, "CoreTopbar").expect("topbar layer");
    let bar = find_direct(&topbar, "Topbar").expect("topbar frame");
    match bar.get_property("Size") {
        Some(Variant::UDim2(size)) => assert_eq!(size.height().offset, 40),
        other => panic!("topbar size: {other:?}"),
    }
    assert_color(&bar, "BackgroundColor3", 19, 22, 27);
    let menu = find_direct(&bar, "MenuButton").expect("menu button");
    let icon = find(&menu, "Icon").expect("menu icon");
    assert!(icon.children().len() >= 3, "hamburger bars");
    let tooltip = find(&topbar, "Tooltip").expect("hover label");
    assert_eq!(
        menu.get_property("Visible"),
        Some(Variant::Bool(true)),
        "menu button is visible"
    );
    assert_eq!(tooltip.get_property("Visible"), Some(Variant::Bool(false)));
    assert_eq!(
        string_property(
            &find(&tooltip, "TooltipLabel").expect("tooltip label"),
            "Text"
        ),
        "Menu (Esc)"
    );

    let badge = find_direct(&bar, "VersionBadge").expect("version badge");
    let version = string_property(&find(&badge, "Version").expect("version text"), "Text");
    assert!(version.starts_with('v'), "version text {version:?}");

    let backpack = find_direct(&core, "CoreBackpack").expect("backpack layer");
    let hotbar = find_direct(&backpack, "Hotbar").expect("hotbar");
    let slots: Vec<Instance> = hotbar
        .children()
        .into_iter()
        .filter(|child| child.name().starts_with("Slot"))
        .collect();
    assert_eq!(slots.len(), 10, "ten hotbar slots");
    for (index, slot) in slots.iter().enumerate() {
        match slot.get_property("Size") {
            Some(Variant::UDim2(size)) => {
                assert_eq!(size.x.offset, 48);
                assert_eq!(size.y.offset, 48);
            }
            other => panic!("slot size: {other:?}"),
        }
        let number = find(slot, "Number").expect("slot number");
        assert_eq!(string_property(&number, "Text"), (index + 1).to_string());
    }

    let escape = find_direct(&core, "CoreEscapeMenu").expect("escape layer");
    let resume = find(&escape, "Resume").expect("resume row");
    let leave = find(&escape, "Leave").expect("leave row");
    assert_color(&resume, "BackgroundColor3", 25, 29, 35);
    assert_color(&leave, "BackgroundColor3", 52, 26, 28);
}

#[test]
fn loading_overlay_is_hidden_until_the_host_requests_it() {
    let engine = client_with_scripts(&[]);
    let core = rbx_coregui::core_gui_root(&engine.context().dom()).expect("CoreGui");
    let loading = find_direct(&core, "CoreLoading").expect("loading layer");
    assert_eq!(loading.get_property("Enabled"), Some(Variant::Bool(false)));
    assert_color(
        &find_direct(&loading, "Canvas").expect("canvas"),
        "BackgroundColor3",
        13,
        15,
        18,
    );
    assert!(find(&loading, "Progress").is_some());
}
