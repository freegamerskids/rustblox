//! Real Roblox CoreScripts boot tests.
//!
//! The repository never carries Roblox code. These tests read the generated
//! `rbx-corescripts-cache/<version>/source` tree and are ignored by default.

use std::path::PathBuf;

use player::engine::{Engine, PlaceClasses, Session};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostButtonState, HostEvent, HostKey};
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn source_root() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RUSTBLOX_CORESCRIPTS_SOURCE") {
        return Some(PathBuf::from(path));
    }
    let cache = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../rbx-corescripts-cache/0.750.0.7502041/source");
    cache.is_dir().then_some(cache)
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

fn core_gui(engine: &Engine) -> Instance {
    rbx_coregui::core_gui_root(&engine.context().dom()).expect("CoreGui is installed")
}

fn find(instance: &Instance, name: &str) -> Option<Instance> {
    instance
        .descendants()
        .into_iter()
        .find(|candidate| candidate.name() == name)
}

/// A source session with the desktop client-settings bucket applied before
/// the client boots.
///
/// The player list's initial visibility depends on the
/// `FFlagPlayerListPersistVisibility` setting turning on only when the
/// `AddPlayerListVisibleSettings` engine feature is also present, so a test
/// of the desktop visibility needs both halves of the desktop environment.
fn desktop_session() -> Session {
    source_session_with_settings(true)
}

fn source_session() -> Session {
    source_session_with_settings(false)
}

/// A desktop session whose server creates leaderstats for the joining player
/// before the client snapshot, so the player list has stat columns.
fn desktop_session_with_leaderstats() -> Session {
    let dom = camera_dom();
    let server = dom
        .root()
        .get_service("ServerScriptService")
        .expect("ServerScriptService")
        .expect("ServerScriptService is a service");
    let script = dom
        .new_instance_with_parent("Script", Some(&server))
        .expect("Script is loadable");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(
                r#"
game:GetService("Players").PlayerAdded:Connect(function(player)
    local stats = Instance.new("Folder")
    stats.Name = "leaderstats"
    stats.Parent = player
    local wins = Instance.new("IntValue")
    wins.Name = "Wins"
    wins.Value = 7
    wins.Parent = stats
    local coins = Instance.new("IntValue")
    coins.Name = "Coins"
    coins.Value = 42
    coins.Parent = stats
end)
"#
                .to_owned(),
            )),
        )
        .expect("Source");
    session_with_dom(dom, true)
}

fn camera_dom() -> Dom {
    let dom = Dom::new(PlaceClasses::default());
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("workspace lookup")
        .expect("workspace service");
    let camera = dom.new_instance("Camera").expect("camera");
    camera.set_parent(Some(&workspace)).expect("camera parent");
    workspace
        .load_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .expect("current camera");
    dom
}

fn source_session_with_settings(desktop: bool) -> Session {
    session_with_dom(camera_dom(), desktop)
}

fn session_with_dom(dom: Dom, desktop: bool) -> Session {
    let Some(root) = source_root() else {
        panic!("no CoreScripts source tree; run `player corescripts fetch-source`");
    };
    let settings = desktop.then(|| {
        let cache = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../rbx-corescripts-cache/0.750.0.7502041/cache/client-settings");
        rbx_script::ClientSettings::load(
            &rbx_script::SettingsOptions::new(cache, rbx_script::PC_DESKTOP_CLIENT),
            None,
        )
    });
    let mut session = Session::with_content_and_setups(
        dom,
        1,
        DT,
        None,
        |_| {},
        |client| {
            client.set_core_scripts_source(Some(root.clone()));
            if let Some(settings) = &settings {
                client.context_mut().apply_client_settings(settings);
            }
        },
    )
    .expect("session");
    session
        .client_mut(0)
        .expect("client")
        .set_client_size(rbx_math::Vector2::new(1280.0, 720.0))
        .expect("client size");
    session
}

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn boots_roblox_core_scripts_without_errors() {
    let mut session = source_session();
    for _ in 0..120 {
        session.advance();
    }
    let core = core_gui(session.client(0).expect("client"));
    let roblox_gui = core
        .find_first_child("RobloxGui", false)
        .expect("RobloxGui child");
    assert!(
        roblox_gui.find_first_child("Modules", false).is_some(),
        "RobloxGui.Modules"
    );
    let errors = session.take_errors();
    for error in &errors {
        eprintln!("error: {:?}", error.record.message);
        if let Some(instance) = &error.record.script {
            eprintln!("  script: {}", instance.get_full_name());
        }
    }
    assert!(errors.is_empty(), "boot errors: {errors:?}");
}

/// The pinned desktop profile persists `PlayerListVisible` and its default is
/// on, so the compact player card is on screen at join instead of starting
/// hidden. The CoreScripts' `RbxPlayerListToggle` action then toggles the very
/// same `PlayerScrollList` panel: the first Tab closes the card and the second
/// Tab opens the full leaderboard overlay.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn player_list_card_is_visible_on_join_and_tab_toggles_the_leaderboard() {
    let mut session = desktop_session_with_leaderstats();
    for _ in 0..200 {
        session.advance();
    }
    let width = 1280.0;
    let card = |session: &Session| {
        let core = core_gui(session.client(0).expect("client"));
        let screen = core.find_first_child("PlayerList", false)?;
        let list = find(&screen, "PlayerScrollList")?;
        let visible = matches!(list.get_property("Visible"), Some(Variant::Bool(true)));
        let position = match list.get_property("AbsolutePosition") {
            Some(Variant::Vector2(value)) => value,
            _ => return None,
        };
        let size = match list.get_property("AbsoluteSize") {
            Some(Variant::Vector2(value)) => value,
            _ => return None,
        };
        visible.then_some((position, size))
    };
    let (position, size) = card(&session).expect("the compact card is present on join");
    assert!(
        position.x < width && size.x > 0.0 && size.y > 0.0,
        "the compact card is on screen, position={position:?} size={size:?}"
    );
    let core = core_gui(session.client(0).expect("client"));
    let screen = core
        .find_first_child("PlayerList", false)
        .expect("PlayerList ScreenGui");
    let stat_texts = |screen: &Instance| -> Vec<String> {
        screen
            .descendants()
            .into_iter()
            .filter_map(|instance| match instance.get_property("Text") {
                Some(Variant::String(value)) => Some(value),
                _ => None,
            })
            .collect()
    };
    let header = stat_texts(&screen);
    assert!(
        header.iter().any(|text| text == "Coins") && header.iter().any(|text| text == "Wins"),
        "the leaderstats columns are laid out: {header:?}"
    );
    assert!(
        header.iter().any(|text| text == "42"),
        "the stat values are present: {header:?}"
    );

    press(session.client_mut(0).expect("client"), HostKey::Tab);
    for _ in 0..40 {
        session.advance();
    }
    assert!(
        card(&session).is_none(),
        "Tab hides the compact card (the panel unmounts)"
    );

    press(session.client_mut(0).expect("client"), HostKey::Tab);
    for _ in 0..40 {
        session.advance();
    }
    let (position, size) = card(&session).expect("Tab opens the leaderboard overlay");
    assert!(
        position.x < width && size.x > 0.0 && size.y > 0.0,
        "the leaderboard overlay is on screen, position={position:?} size={size:?}"
    );
    let core = core_gui(session.client(0).expect("client"));
    let screen = core
        .find_first_child("PlayerList", false)
        .expect("PlayerList ScreenGui");
    let texts = stat_texts(&screen);
    assert!(
        texts.iter().any(|text| text == "Coins")
            && texts.iter().any(|text| text == "Wins")
            && texts.iter().any(|text| text == "42"),
        "the reopened overlay keeps the stat columns: {texts:?}"
    );
    for error in session.take_errors() {
        assert!(
            !error.record.message.contains("PlayerList"),
            "player list error: {:?}",
            error.record.message
        );
    }
}

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn escape_opens_the_roblox_menu() {
    let mut session = source_session();
    for _ in 0..120 {
        session.advance();
    }
    let before: Vec<String> = core_gui(session.client(0).expect("client"))
        .children()
        .iter()
        .map(|child| format!("{}:{}", child.class_name(), child.name()))
        .collect();
    press(session.client_mut(0).expect("client"), HostKey::Escape);
    for _ in 0..30 {
        session.advance();
    }
    let after: Vec<String> = core_gui(session.client(0).expect("client"))
        .children()
        .iter()
        .map(|child| format!("{}:{}", child.class_name(), child.name()))
        .collect();
    // The voice manager spawns an avatar-chat task whose settings handle is
    // nil under the pinned platform flags. It does not touch the menu; the
    // burn-down in docs/spec/corescripts-runtime.md tracks it.
    let errors: Vec<_> = session
        .take_errors()
        .into_iter()
        .filter(|error| !error.record.message.contains("CoreVoiceManager"))
        .collect();
    let client = session.client(0).expect("client");
    let roblox_gui = core_gui(client)
        .find_first_child("RobloxGui", false)
        .expect("RobloxGui");
    let menu = find(&roblox_gui, "MenuContainer").expect("SettingsHub menu container");
    let size = match menu.get_property("AbsoluteSize") {
        Some(Variant::Vector2(size)) => size,
        other => panic!("menu size: {other:?}"),
    };
    assert!(
        size.x > 0.0 && size.y > 0.0,
        "Escape must open the SettingsHub sheet (size {size:?}, layers changed: {})",
        before != after
    );
    assert!(errors.is_empty(), "escape errors: {errors:?}");
}

#[test]
#[ignore = "needs Roblox CoreScripts and a GPU adapter; writes target/roblox-coregui.png"]
fn gpu_screenshots_the_roblox_topbar_and_escape_menu() {
    use std::io::Cursor;

    use player::client::overlay::{GuiFrame, GuiOverlay, NullImageResolver};
    use player::engine::MonospaceFontMetrics;
    use rbx_gui::Viewport as GuiViewport;
    use rbx_render::gpu::{GpuOptions, GpuRenderer, open_default_device};
    use rbx_render::{QualityLevel, Viewport};

    const WIDTH: u32 = 1280;
    const HEIGHT: u32 = 720;
    let size = rbx_math::Vector2::new(WIDTH as f32, HEIGHT as f32);

    let mut session = source_session();
    for _ in 0..120 {
        session.advance();
    }
    assert!(session.take_errors().is_empty(), "boot errors");
    press(session.client_mut(0).expect("client"), HostKey::Escape);
    for _ in 0..30 {
        session.advance();
    }

    let client = session.client_mut(0).expect("client");
    let settings = player::engine::SceneSettings {
        frame_index: 0,
        frame_delta: DT as f32,
        viewport: Viewport::new(size),
        quality: QualityLevel::AUTOMATIC,
        light_grid: false,
    };
    let snapshot = client
        .build_snapshot(&settings)
        .expect("the camera produces a snapshot");
    let inset = client.gui_inset();
    let dom = client.context().dom();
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
        eprintln!("no GPU adapter available; skipping the ignored CoreScripts screenshot");
        return;
    };
    let mut renderer = GpuRenderer::new(device, queue);
    let pixels = renderer
        .render_to_rgba_with_overlay(&snapshot, WIDTH, HEIGHT, Some(overlay.submission()))
        .expect("offscreen render succeeds");
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut encoder = png::Encoder::new(&mut cursor, WIDTH, HEIGHT);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(&pixels).expect("png data");
        writer.finish().expect("png finish");
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/roblox-coregui.png");
    std::fs::write(&path, cursor.into_inner()).expect("screenshot written");
    eprintln!("roblox-coregui screenshot: {}", path.display());
}

/// A worst-case place `ScreenGui` paints below every CoreGui layer.
///
/// The place `ScreenGui` uses `DisplayOrder = i32::MAX` and the real
/// CoreScripts carry their own `DisplayOrder` values (including
/// `i32::MIN` on the scrim). The CoreGui paint band must still put the whole
/// place on the bottom while CoreGui keeps its own order.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn place_gui_paints_below_every_core_gui_layer_at_max_display_order() {
    use player::engine::{GuiScene, MonospaceFontMetrics};
    use rbx_gui::{Insets as GuiInsets, LayerClass, Viewport as GuiViewport};
    use rbx_math::{UDim2, Vector2};

    let mut session = source_session();
    for _ in 0..120 {
        session.advance();
    }
    press(session.client_mut(0).expect("client"), HostKey::Escape);
    for _ in 0..40 {
        session.advance();
    }
    let client = session.client(0).expect("client");
    let dom = client.context().dom();
    let players = dom
        .root()
        .find_first_child("Players", true)
        .expect("Players service");
    let player_gui = players
        .descendants()
        .into_iter()
        .find(|instance| instance.class_name() == "PlayerGui")
        .expect("PlayerGui");
    let screen = dom
        .new_instance_with_parent("ScreenGui", Some(&player_gui))
        .expect("ScreenGui is loadable");
    screen.set_name("WorstCaseHud").expect("name");
    screen
        .load_property("DisplayOrder", Variant::Int32(2_147_483_647))
        .expect("DisplayOrder");
    let frame = dom
        .new_instance_with_parent("Frame", Some(&screen))
        .expect("Frame is loadable");
    frame
        .load_property("Size", Variant::UDim2(UDim2::from_offset(720.0, 200.0)))
        .expect("Size");

    let core = core_gui(client);
    let scene = GuiScene::from_roots(&[player_gui.clone(), core.clone()]);
    let viewport = GuiViewport::new(Vector2::new(1280.0, 720.0), GuiInsets::default());
    let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
    let place_id = screen.referent().get();
    let place_index = layout
        .layers
        .iter()
        .position(|layer| layer.id.0 == place_id)
        .expect("the place ScreenGui is laid out");
    let first_screen = layout
        .layers
        .iter()
        .position(|layer| layer.class == LayerClass::Screen)
        .expect("a screen layer");
    assert_eq!(
        place_index, first_screen,
        "the place paints before every other screen layer"
    );
    let core_layers = player::engine::collect_screen_guis(std::slice::from_ref(&core));
    assert!(!core_layers.is_empty(), "CoreGui has screen layers");
    for layer in &core_layers {
        if matches!(layer.get_property("Enabled"), Some(Variant::Bool(false))) {
            continue;
        }
        let index = layout
            .layers
            .iter()
            .position(|candidate| candidate.id.0 == layer.referent().get())
            .unwrap_or_else(|| panic!("{} is not laid out", layer.get_full_name()));
        assert!(
            index > place_index,
            "{} must paint above the place HUD",
            layer.get_full_name()
        );
    }
    // CoreGui's own order is the scripts' DisplayOrder order: the menu host
    // (`RobloxGui`, DisplayOrder 0) paints below the topbar (DisplayOrder 6).
    let roblox_gui = core
        .find_first_child("RobloxGui", false)
        .expect("RobloxGui ScreenGui");
    let topbar_screen = core
        .find_first_child("TopBarApp", false)
        .expect("TopBarApp folder")
        .find_first_child("TopBarApp", false)
        .expect("TopBarApp ScreenGui");
    let index_of = |instance: &Instance| {
        layout
            .layers
            .iter()
            .position(|layer| layer.id.0 == instance.referent().get())
            .unwrap_or_else(|| panic!("{} is not laid out", instance.get_full_name()))
    };
    assert!(
        index_of(&roblox_gui) < index_of(&topbar_screen),
        "CoreGui keeps its own DisplayOrder"
    );
}

/// The Settings rail row mounts the Settings page instead of dismissing the
/// sheet.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn settings_rail_row_mounts_the_settings_page() {
    use rbx_input::HostMouseButton;

    let mut session = desktop_session();
    for _ in 0..120 {
        session.advance();
    }
    press(session.client_mut(0).expect("client"), HostKey::Escape);
    for _ in 0..40 {
        session.advance();
    }
    let core = core_gui(session.client(0).expect("client"));
    let rail_row = core
        .descendants()
        .into_iter()
        .find(|instance| {
            instance.get_property("Text") == Some(Variant::String("Settings".to_owned()))
                && position_of(instance).is_some_and(|position| {
                    position.x < 320.0 && (140.0..260.0).contains(&position.y)
                })
        })
        .expect("the Settings rail row");
    let position = position_of(&rail_row).expect("rail row position");
    let size = size_of(&rail_row).expect("rail row size");
    let point = position + size * 0.5;
    let engine = session.client_mut(0).expect("client");
    engine.push_input(vec![HostEvent::CursorMove {
        x: point.x,
        y: point.y,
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
    for _ in 0..40 {
        session.advance();
    }
    let core = core_gui(session.client(0).expect("client"));
    assert!(
        find(&core, "VolumeFrame").is_some(),
        "the Settings page's audio section mounted"
    );
    let menu = find(&core, "MenuContainer").expect("SettingsHub menu container");
    assert_eq!(
        menu.get_property("Visible"),
        Some(Variant::Bool(true)),
        "the side sheet stays open"
    );
    let rail_people = core
        .descendants()
        .into_iter()
        .find(|instance| {
            instance.get_property("Text") == Some(Variant::String("People".to_owned()))
                && position_of(instance).is_some_and(|position| {
                    position.x < 320.0 && (120.0..190.0).contains(&position.y)
                })
        })
        .expect("the rail is still mounted");
    assert!(position_of(&rail_people).is_some());
}

/// Slash and the topbar chat control open the real chat, text reaches its
/// input, Enter sends and Escape closes the window.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn slash_opens_chat_enter_sends_escape_closes_and_the_topbar_opens_it() {
    use player::client::FrameDriver;
    use player::client::host::{PlayHost, SessionClientView};
    use player::engine::MonospaceFontMetrics;
    use rbx_input::HostMouseButton;
    use rbx_math::Vector2;

    let mut view = SessionClientView::new(source_session());
    let mut driver = FrameDriver::new(Vector2::new(1280.0, 720.0));
    let font = MonospaceFontMetrics::default();
    let mut step = |view: &mut SessionClientView, events: Vec<HostEvent>| {
        driver.advance(view, DT, events, &font).expect("frame");
    };
    for _ in 0..120 {
        step(&mut view, Vec::new());
    }

    let chat_visible = |view: &SessionClientView| {
        let core = core_gui(view.engine());
        let chat = find(&core, "ExperienceChat").expect("ExperienceChat ScreenGui");
        let window = find(&chat, "chatWindow").expect("chat window");
        matches!(window.get_property("Visible"), Some(Variant::Bool(true)))
    };
    let click_icon =
        |view: &mut SessionClientView,
         step: &mut dyn FnMut(&mut SessionClientView, Vec<HostEvent>)| {
            let core = core_gui(view.engine());
            let topbar = core
                .find_first_child("TopBarApp", false)
                .expect("TopBarApp folder")
                .find_first_child("TopBarApp", false)
                .expect("TopBarApp ScreenGui");
            let icon = find(&topbar, "ChatIcon").expect("topbar chat button");
            let position = position_of(&icon).expect("chat icon position");
            let size = size_of(&icon).expect("chat icon size");
            let point = position + size * 0.5;
            step(
                view,
                vec![HostEvent::CursorMove {
                    x: point.x,
                    y: point.y,
                    dx: 0.0,
                    dy: 0.0,
                }],
            );
            for state in [HostButtonState::Down, HostButtonState::Up] {
                step(
                    view,
                    vec![HostEvent::MouseButton {
                        button: HostMouseButton::Left,
                        state,
                    }],
                );
            }
        };

    // The topbar chat control toggles the window: closed, then opened.
    assert!(chat_visible(&view), "the chat window shows at join");
    click_icon(&mut view, &mut step);
    for _ in 0..20 {
        step(&mut view, Vec::new());
    }
    assert!(
        !chat_visible(&view),
        "the topbar chat control closes the open chat window"
    );
    click_icon(&mut view, &mut step);
    for _ in 0..20 {
        step(&mut view, Vec::new());
    }
    assert!(
        chat_visible(&view),
        "the topbar chat control opens the chat window"
    );

    // Slash opens and focuses the input.
    step(&mut view, vec![key(HostKey::Slash, true)]);
    step(&mut view, vec![key(HostKey::Slash, false)]);
    for _ in 0..6 {
        step(&mut view, Vec::new());
    }
    let focused = view
        .engine()
        .window_input_state()
        .expect("client input")
        .text_box
        .is_some();
    assert!(focused, "/ focuses the chat input");

    step(
        &mut view,
        vec![HostEvent::Text {
            text: "hello from slash".to_owned(),
        }],
    );
    let text = view
        .engine()
        .window_input_state()
        .expect("client input")
        .text_box
        .map(|state| state.text);
    assert_eq!(text.as_deref(), Some("hello from slash"));

    // Enter releases and submits the message.
    step(&mut view, vec![key(HostKey::Enter, true)]);
    step(&mut view, vec![key(HostKey::Enter, false)]);
    for _ in 0..10 {
        step(&mut view, Vec::new());
    }
    let core = core_gui(view.engine());
    let chat = find(&core, "ExperienceChat").expect("ExperienceChat ScreenGui");
    let window = find(&chat, "chatWindow").expect("chat window");
    let matches: Vec<Instance> = window
        .descendants()
        .into_iter()
        .filter(|instance| {
            matches!(
                instance.get_property("Text"),
                Some(Variant::String(value)) if value.contains("hello from slash")
            )
        })
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "the sent message appears once in the message list: {:?}",
        matches
            .iter()
            .map(Instance::get_full_name)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        window.get_property("Visible"),
        Some(Variant::Bool(true)),
        "the chat window stays open for the sent message"
    );

    // Escape closes the window.
    step(&mut view, vec![key(HostKey::Escape, true)]);
    step(&mut view, vec![key(HostKey::Escape, false)]);
    for _ in 0..40 {
        step(&mut view, Vec::new());
    }
    assert!(!chat_visible(&view), "Escape closes the chat window");

    let engine = view.session_mut().client_mut(0).expect("client");
    for error in engine.take_errors() {
        assert!(
            !error.message.contains("ExperienceChat") && !error.message.contains("JSONEncode"),
            "chat error: {:?}",
            error.message
        );
    }
}

fn position_of(instance: &Instance) -> Option<rbx_math::Vector2> {
    match instance.get_property("AbsolutePosition") {
        Some(Variant::Vector2(value)) => Some(value),
        _ => None,
    }
}

fn size_of(instance: &Instance) -> Option<rbx_math::Vector2> {
    match instance.get_property("AbsoluteSize") {
        Some(Variant::Vector2(value)) => Some(value),
        _ => None,
    }
}
