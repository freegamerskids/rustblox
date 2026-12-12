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

/// The pinned client starts with the player list hidden: `PlayerListVisible`
/// defaults off and the production new leaderboard tree (`PlayerListReskin4`)
/// is selected. The first Tab opens the V2 panel — "Leaderboard" header,
/// People/stat columns and rows — and the second Tab closes it; there is no
/// compact card to close first.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn player_list_starts_hidden_and_the_first_tab_opens_the_v2_leaderboard() {
    let mut session = desktop_session_with_leaderstats();
    for _ in 0..200 {
        session.advance();
    }
    let panel = |session: &Session| -> Option<(rbx_math::Vector2, rbx_math::Vector2)> {
        let core = core_gui(session.client(0).expect("client"));
        let screen = core.find_first_child("PlayerListReskin", false)?;
        let panel = find(&screen, "PlayerListPanel")?;
        if !matches!(panel.get_property("Visible"), Some(Variant::Bool(true))) {
            return None;
        }
        Some((position_of(&panel)?, size_of(&panel)?))
    };
    assert!(
        panel(&session).is_none(),
        "the player list is hidden at join"
    );
    let core = core_gui(session.client(0).expect("client"));
    let screen = core
        .find_first_child("PlayerListReskin", false)
        .expect("the V2 player list screen mounts");
    let texts = |screen: &Instance| -> Vec<String> {
        screen
            .descendants()
            .into_iter()
            .filter_map(|instance| match instance.get_property("Text") {
                Some(Variant::String(value)) => Some(value),
                _ => None,
            })
            .collect()
    };
    assert!(
        !texts(&screen).iter().any(|text| text == "Leaderboard"),
        "no leaderboard panel is painted at join"
    );

    press(session.client_mut(0).expect("client"), HostKey::Tab);
    for _ in 0..40 {
        session.advance();
    }
    let (position, size) = panel(&session).expect("the first Tab opens the V2 leaderboard panel");
    assert!(
        position.x > 900.0 && position.y >= 0.0 && size.x > 200.0 && size.y > 60.0,
        "the V2 panel is on screen at the top right, position={position:?} size={size:?}"
    );
    let core = core_gui(session.client(0).expect("client"));
    let screen = core
        .find_first_child("PlayerListReskin", false)
        .expect("the V2 player list screen");
    let text_list = texts(&screen);
    for expected in [
        "Leaderboard",
        "People",
        "Coins",
        "Wins",
        "Player1",
        "42",
        "7",
    ] {
        assert!(
            text_list.iter().any(|text| text == expected),
            "the V2 panel shows {expected}: {text_list:?}"
        );
    }

    press(session.client_mut(0).expect("client"), HostKey::Tab);
    for _ in 0..40 {
        session.advance();
    }
    assert!(
        panel(&session).is_none(),
        "the second Tab hides the leaderboard panel"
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

/// The chat joins with only the compact bar, `/` opens the log with the
/// translation notice and focus, Enter sends, and Escape closes the log
/// while the bar remains.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn chat_joins_closed_and_slash_opens_enter_sends_escape_closes() {
    use player::client::FrameDriver;
    use player::client::host::{PlayHost, SessionClientView};
    use player::engine::MonospaceFontMetrics;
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

    // At join the log is closed and only the compact input bar is on
    // screen, anchored at the bottom-left above the health bar.
    let bar = |view: &SessionClientView| {
        let core = core_gui(view.engine());
        let chat = find(&core, "ExperienceChat").expect("ExperienceChat ScreenGui");
        find(&chat, "chatInputBar").expect("chat input bar")
    };
    let bar_visible = |view: &SessionClientView| {
        matches!(bar(view).get_property("Visible"), Some(Variant::Bool(true)))
    };
    assert!(!chat_visible(&view), "the chat log is closed at join");
    assert!(bar_visible(&view), "the compact input bar shows at join");
    let position = position_of(&bar(&view)).expect("bar position");
    assert!(
        position.y > 360.0,
        "the compact input bar is in the lower half: {position:?}"
    );
    bar(&view)
        .descendants()
        .into_iter()
        .find(|node| {
            matches!(
                node.get_property("PlaceholderText"),
                Some(Variant::String(text)) if text.contains("To chat click here")
            )
        })
        .expect("the compact bar's placeholder");

    // Slash opens the log, focuses the input, and the translation notice is
    // the first system message in the log.
    step(&mut view, vec![key(HostKey::Slash, true)]);
    step(&mut view, vec![key(HostKey::Slash, false)]);
    for _ in 0..6 {
        step(&mut view, Vec::new());
    }
    assert!(chat_visible(&view), "/ opens the chat log");
    let focused = view
        .engine()
        .window_input_state()
        .expect("client input")
        .text_box
        .is_some();
    assert!(focused, "/ focuses the chat input");
    let core = core_gui(view.engine());
    let chat = find(&core, "ExperienceChat").expect("ExperienceChat ScreenGui");
    let window = find(&chat, "chatWindow").expect("chat window");
    let notice = window
        .descendants()
        .into_iter()
        .find(|node| {
            matches!(
                node.get_property("Text"),
                Some(Variant::String(text)) if text.contains("Chat translation is on")
            )
        })
        .expect("the translation notice is a system message in the log");
    assert_eq!(
        notice.get_property("Visible"),
        Some(Variant::Bool(true)),
        "the notice shows when the log opens"
    );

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

    // Escape closes the log, keeps the bar, and does not open the escape
    // menu (the open log owns the key).
    step(&mut view, vec![key(HostKey::Escape, true)]);
    step(&mut view, vec![key(HostKey::Escape, false)]);
    for _ in 0..40 {
        step(&mut view, Vec::new());
    }
    assert!(!chat_visible(&view), "Escape closes the chat log");
    assert!(
        bar_visible(&view),
        "the compact input bar remains after Escape"
    );
    let core = core_gui(view.engine());
    let menu = find(&core, "MenuContainer").expect("the escape menu container");
    let menu_y = position_of(&menu).map(|position| position.y).unwrap_or(0.0);
    assert!(
        menu_y >= 720.0,
        "Escape does not open the escape menu: menu y={menu_y}"
    );

    let engine = view.session_mut().client_mut(0).expect("client");
    for error in engine.take_errors() {
        assert!(
            !error.message.contains("ExperienceChat") && !error.message.contains("JSONEncode"),
            "chat error: {:?}",
            error.message
        );
    }
}

/// A click on the compact input bar's text box focuses the chat and opens
/// the log (the press goes through the GUI hit tester, including a click a
/// few pixels inside the box's corner). The topbar chat control then closes
/// and reopens the log, and a full log scrolls under the wheel.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn compact_bar_click_opens_the_log_topbar_toggles_it_and_the_log_scrolls() {
    use player::client::FrameDriver;
    use player::client::host::{PlayHost, SessionClientView};
    use player::engine::MonospaceFontMetrics;
    use rbx_input::HostMouseButton;
    use rbx_math::Vector2;

    let mut view = SessionClientView::new(desktop_session());
    let mut driver = FrameDriver::new(Vector2::new(1280.0, 720.0));
    let font = MonospaceFontMetrics::default();
    let mut step = |view: &mut SessionClientView, events: Vec<HostEvent>| {
        driver.advance(view, DT, events, &font).expect("frame");
    };
    for _ in 0..200 {
        step(&mut view, Vec::new());
    }
    let core = |view: &SessionClientView| {
        let dom = view.engine().context().dom();
        rbx_coregui::core_gui_root(&dom).expect("CoreGui is installed")
    };
    let chat = |view: &SessionClientView| {
        let core = core(view);
        core.find_first_child("ExperienceChat", false)
            .expect("ExperienceChat")
    };
    let bar = |view: &SessionClientView| find(&chat(view), "chatInputBar").expect("chat input bar");
    let text_box = |view: &SessionClientView| find(&bar(view), "TextBox").expect("chat text box");
    let window = |view: &SessionClientView| find(&chat(view), "chatWindow");
    let placeholder = |view: &SessionClientView| {
        text_box(view)
            .get_property("PlaceholderText")
            .and_then(|value| match value {
                Variant::String(text) => Some(text),
                _ => None,
            })
            .unwrap_or_default()
    };
    let click = |view: &mut SessionClientView,
                 step: &mut dyn FnMut(&mut SessionClientView, Vec<HostEvent>),
                 point: Vector2| {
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

    // The join state is the compact bar alone with its placeholder.
    assert!(
        bar(&view).get_property("Visible") == Some(Variant::Bool(true)),
        "the compact bar is visible at join"
    );
    assert!(window(&view).is_none(), "the log is closed at join");
    assert!(
        placeholder(&view).contains("Slash"),
        "the compact bar shows its placeholder: {:?}",
        placeholder(&view)
    );

    // A click three pixels inside the text box's top-left corner focuses the
    // input and opens the log. This catches a hit rectangle detached from the
    // painted content geometry.
    let position = position_of(&text_box(&view)).expect("text box position");
    click(&mut view, &mut step, position + Vector2::new(3.0, 3.0));
    for _ in 0..30 {
        step(&mut view, Vec::new());
    }
    let state = view.engine().window_input_state().expect("client input");
    assert!(state.text_box.is_some(), "the chat text box took focus");
    assert!(
        window(&view)
            .is_some_and(|window| window.get_property("Visible") == Some(Variant::Bool(true))),
        "the log is open after the bar click"
    );
    assert_eq!(
        placeholder(&view),
        String::new(),
        "the placeholder disappears while the input is focused"
    );

    // The topbar chat control is a real hit-tested button. Clicking it while
    // the input is focused releases the input and toggles the chat's
    // visibility; the next click shows the log again.
    let topbar = core(&view)
        .find_first_child("TopBarApp", false)
        .expect("TopBarApp folder")
        .find_first_child("TopBarApp", false)
        .expect("TopBarApp ScreenGui");
    let icon = find(&topbar, "IconHitArea_chat").expect("topbar chat control");
    let icon_position = position_of(&icon).expect("icon position");
    let icon_size = size_of(&icon).expect("icon size");
    let icon_center = icon_position + icon_size * 0.5;
    click(&mut view, &mut step, icon_center);
    for _ in 0..30 {
        step(&mut view, Vec::new());
    }
    assert!(
        !view
            .engine()
            .window_input_state()
            .is_some_and(|state| state.text_box.is_some()),
        "the topbar click releases the focused input"
    );
    assert!(
        window(&view).is_none(),
        "the first topbar click closes the log"
    );
    click(&mut view, &mut step, icon_center);
    for _ in 0..30 {
        step(&mut view, Vec::new());
    }
    assert!(
        window(&view)
            .is_some_and(|window| window.get_property("Visible") == Some(Variant::Bool(true))),
        "the second topbar click reopens the log"
    );

    // Fill the log past its height, then wheel it: the message rows move.
    for index in 0..30 {
        view.engine_mut()
            .context_mut()
            .display_system_message("RBXSystem", &format!("scroll message {index}"));
        step(&mut view, Vec::new());
    }
    for _ in 0..30 {
        step(&mut view, Vec::new());
    }
    let log = chat(&view)
        .descendants()
        .into_iter()
        .filter(|candidate| candidate.class_name() == "ScrollingFrame")
        .find(|candidate| size_of(candidate).is_some_and(|size| size.y > 100.0))
        .expect("chat log scroll view");
    let log_size = size_of(&log).expect("log size");
    let canvas = match log.get_property("AbsoluteCanvasSize") {
        Some(Variant::Vector2(value)) => value,
        _ => panic!("log canvas size"),
    };
    assert!(
        canvas.y > log_size.y,
        "the messages exceed the log height: canvas {} vs window {}",
        canvas.y,
        log_size.y
    );
    let row_y = |view: &SessionClientView| {
        chat(view)
            .descendants()
            .into_iter()
            .find(|candidate| {
                candidate
                    .get_property("Text")
                    .is_some_and(|value| match value {
                        Variant::String(text) => text.contains("scroll message 0"),
                        _ => false,
                    })
            })
            .and_then(|row| position_of(&row))
            .map(|position| position.y)
    };
    let before = row_y(&view).expect("first message row");
    let log_position = position_of(&log).expect("log position");
    let center = log_position + log_size * 0.5;
    step(
        &mut view,
        vec![HostEvent::CursorMove {
            x: center.x,
            y: center.y,
            dx: 0.0,
            dy: 0.0,
        }],
    );
    step(&mut view, vec![HostEvent::Wheel { notches: 1.0 }]);
    for _ in 0..10 {
        step(&mut view, Vec::new());
    }
    let after = row_y(&view).expect("first message row after the wheel");
    assert!(
        after > before + 5.0,
        "one wheel notch scrolls the log: row y {before} -> {after}"
    );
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

/// The People page mounts its rows a little after the Escape sheet opens: the
/// pinned desktop build defers the contents behind the side-sheet animation
/// (`FFlagDeferPeoplePageContentsBesideSideSheet`) and shows its placeholder
/// until the sheet settles. The page must actually settle and mount the row,
/// not leave the placeholder up forever.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn people_rows_mount_once_the_side_sheet_settles() {
    use player::engine::{GuiScene, MonospaceFontMetrics};
    use rbx_gui::{Insets as GuiInsets, Viewport as GuiViewport};
    use rbx_math::Vector2;

    let mut session = desktop_session_with_leaderstats();
    for _ in 0..200 {
        session.advance();
    }
    press(session.client_mut(0).expect("client"), HostKey::Escape);

    let rows = |session: &Session| -> Option<(Instance, Instance)> {
        let core = core_gui(session.client(0).expect("client"));
        let page = core
            .descendants()
            .into_iter()
            .find(|i| i.name() == "peoplepage")?;
        let mut display = None;
        let mut user = None;
        for instance in page.descendants() {
            match instance.get_property("Text") {
                Some(Variant::String(text)) if text == "Player1" => display = Some(instance),
                Some(Variant::String(text)) if text == "@Player1" => user = Some(instance),
                _ => {}
            }
        }
        Some((display?, user?))
    };

    // 200 ms after Escape the sheet is still moving and the page placeholder
    // is up. The rows are not mounted yet.
    for _ in 0..12 {
        session.advance();
    }
    assert!(
        rows(&session).is_none(),
        "the People placeholder is up while the side sheet animates"
    );

    // The settle animation is 0.4 s; allow a second of frames for it.
    let mut mounted_at = None;
    for frame in 0..60 {
        session.advance();
        if rows(&session).is_some() {
            mounted_at = Some(frame);
            break;
        }
    }
    let mounted_at = mounted_at.expect("the People rows mount once the side sheet settles");
    assert!(
        mounted_at < 50,
        "the side sheet settles promptly (mounted after {mounted_at} frames)"
    );

    // The mounted labels must reach the paint list with their laid-out size.
    let client = session.client(0).expect("client");
    let dom = client.context().dom();
    let (display, user) = rows(&session).expect("rows are mounted");
    for instance in [&display, &user] {
        let size = size_of(instance).expect("row label has an absolute size");
        assert!(
            size.x > 0.0 && size.y > 0.0,
            "{} is laid out ({size:?})",
            instance.get_full_name()
        );
    }
    let roots = player::engine::player_gui_roots(&dom);
    let scene = GuiScene::from_roots(&roots);
    let viewport = GuiViewport::new(Vector2::new(1280.0, 720.0), GuiInsets::default());
    let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
    let paints_display = layout.nodes.iter().any(|node| {
        node.text.as_ref().is_some_and(|text| {
            text.lines
                .iter()
                .flat_map(|line| line.runs.iter())
                .any(|run| run.text.contains("Player1"))
        }) && node.absolute_size.x > 0.0
            && node.absolute_size.y > 0.0
    });
    assert!(paints_display, "the row name reaches the paint list");
    assert!(
        layout
            .nodes
            .iter()
            .any(|node| node.text.as_ref().is_some_and(|text| {
                text.lines
                    .iter()
                    .flat_map(|line| line.runs.iter())
                    .any(|run| run.text == "@Player1")
            })),
        "the row username reaches the paint list"
    );
}

/// Tab through the window input path. The player list starts hidden; after
/// the Escape sheet answers and its close tween releases `MenuIsOpen`, the
/// first Tab paints the V2 leaderboard panel and the second clears it.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn tab_through_the_input_path_opens_and_closes_the_v2_leaderboard() {
    use player::client::FrameDriver;
    use player::client::host::{PlayHost, SessionClientView};
    use player::engine::{GuiScene, MonospaceFontMetrics};
    use rbx_gui::{Insets as GuiInsets, Viewport as GuiViewport};
    use rbx_math::Vector2;

    let mut view = SessionClientView::new(desktop_session_with_leaderstats());
    let mut driver = FrameDriver::new(Vector2::new(1280.0, 720.0));
    let font = MonospaceFontMetrics::default();
    let mut step = |view: &mut SessionClientView, events: Vec<HostEvent>| {
        driver.advance(view, DT, events, &font).expect("frame");
    };
    for _ in 0..200 {
        step(&mut view, Vec::new());
    }

    let painted_panel = |view: &SessionClientView| -> bool {
        let client = view.engine();
        let dom = client.context().dom();
        let core = core_gui(client);
        let Some(screen) = core.find_first_child("PlayerListReskin", false) else {
            return false;
        };
        let roots = player::engine::player_gui_roots(&dom);
        let scene = GuiScene::from_roots(&roots);
        let viewport = GuiViewport::new(Vector2::new(1280.0, 720.0), GuiInsets::default());
        let layout = scene.layout(&viewport, &MonospaceFontMetrics::default());
        let id = screen.referent().get();
        let Some(layer) = layout.layers.iter().find(|layer| layer.id.0 == id) else {
            return false;
        };
        layer.paint.iter().any(|&index| {
            let node = &layout.nodes[index];
            node.absolute_size.x > 0.0 && node.absolute_size.y > 0.0
        })
    };
    let menu_open = |view: &SessionClientView| {
        view.engine()
            .context()
            .core_gui_service()
            .is_some_and(|service| service.menu_is_open())
    };

    assert!(
        !painted_panel(&view),
        "the player list paints nothing at join"
    );

    step(&mut view, vec![key(HostKey::Escape, true)]);
    step(&mut view, vec![key(HostKey::Escape, false)]);
    for _ in 0..90 {
        step(&mut view, Vec::new());
    }
    assert!(menu_open(&view), "Escape opens the core menu");

    step(&mut view, vec![key(HostKey::Escape, true)]);
    step(&mut view, vec![key(HostKey::Escape, false)]);
    for _ in 0..120 {
        step(&mut view, Vec::new());
        if !menu_open(&view) {
            break;
        }
    }
    assert!(!menu_open(&view), "the close tween releases MenuIsOpen");
    // Give the close path's React visibility effects a few frames to settle
    // before driving the next input.
    for _ in 0..30 {
        step(&mut view, Vec::new());
    }

    step(&mut view, vec![key(HostKey::Tab, true)]);
    step(&mut view, vec![key(HostKey::Tab, false)]);
    for _ in 0..40 {
        step(&mut view, Vec::new());
    }
    assert!(
        painted_panel(&view),
        "the first Tab paints the V2 leaderboard panel"
    );

    step(&mut view, vec![key(HostKey::Tab, true)]);
    step(&mut view, vec![key(HostKey::Tab, false)]);
    for _ in 0..40 {
        step(&mut view, Vec::new());
    }
    assert!(
        !painted_panel(&view),
        "the second Tab clears the leaderboard panel"
    );

    let engine = view.session_mut().client_mut(0).expect("client");
    for error in engine.take_errors() {
        assert!(
            !error.message.contains("PlayerList"),
            "player list error: {:?}",
            error.message
        );
    }
}

/// The pinned desktop chrome is the side-sheet unibar, not the legacy
/// reference bar: the top-left pill carries the unibar launcher and chat, and
/// the drawer owns the Robux widget and the People/Settings/Leaderboard rows.
/// This pins the cluster set that the legacy Android capture groups into four
/// separate pills.
#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn desktop_chrome_is_the_side_sheet_unibar_with_the_drawer_widgets() {
    let mut session = desktop_session();
    for _ in 0..200 {
        session.advance();
    }
    let core = core_gui(session.client(0).expect("client"));
    let topbar = core
        .find_first_child("TopBarApp", false)
        .expect("TopBarApp folder")
        .find_first_child("TopBarApp", false)
        .expect("TopBarApp ScreenGui");
    let unibar = find(&topbar, "Unibar").expect("the unibar mounts");
    assert!(find(&unibar, "nine_dot").is_some(), "unibar launcher entry");
    assert!(find(&unibar, "chat").is_some(), "unibar chat entry");
    assert!(
        find(&topbar, "ChatIcon").is_none(),
        "the legacy topbar chat button is not the pinned desktop chrome"
    );
    press(session.client_mut(0).expect("client"), HostKey::Escape);
    for _ in 0..60 {
        session.advance();
    }
    let core = core_gui(session.client(0).expect("client"));
    let drawer = core
        .find_first_child("Drawer", false)
        .expect("the side sheet mounts");
    for name in ["RobuxWidget", "people", "settings", "leaderboard"] {
        assert!(
            find(&drawer, name).is_some(),
            "the side sheet owns the {name} entry"
        );
    }
}

/// A place `ScreenGui` with `DisplayOrder = i32::MAX` still paints below the
/// Escape sheet. The sheet is translucent by authored design, so the rendered
/// test compares the same frame with the place layer enabled and disabled: if
/// the place painted above any CoreGui surface the difference would be a full
///-strength colour (the test label is pure magenta); behind the sheet it is a
/// small attenuated difference.
#[test]
#[ignore = "needs Roblox CoreScripts and a GPU adapter; renders the real core UI"]
fn place_gui_paints_behind_the_people_panel() {
    use player::client::overlay::{GuiFrame, GuiOverlay, NullImageResolver};
    use player::engine::MonospaceFontMetrics;
    use rbx_gui::Viewport as GuiViewport;
    use rbx_math::{Color3, UDim2, Vector2};
    use rbx_render::gpu::{GpuOptions, GpuRenderer, open_default_device};
    use rbx_render::{QualityLevel, Viewport};

    const WIDTH: u32 = 1280;
    const HEIGHT: u32 = 720;
    let size = Vector2::new(WIDTH as f32, HEIGHT as f32);

    let mut session = session_with_dom(camera_dom(), true);
    for _ in 0..200 {
        session.advance();
    }
    let dom = session.client(0).expect("client").context().dom();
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
        .load_property("DisplayOrder", Variant::Int32(i32::MAX))
        .expect("DisplayOrder");
    screen
        .load_property("IgnoreGuiInset", Variant::Bool(true))
        .expect("IgnoreGuiInset");
    let label = dom
        .new_instance_with_parent("TextLabel", Some(&screen))
        .expect("TextLabel is loadable");
    label
        .load_property("Size", Variant::UDim2(UDim2::from_offset(880.0, 200.0)))
        .expect("Size");
    label
        .load_property("Position", Variant::UDim2(UDim2::from_offset(100.0, 140.0)))
        .expect("Position");
    label
        .load_property(
            "BackgroundColor3",
            Variant::Color3(Color3::new(1.0, 0.0, 1.0)),
        )
        .expect("BackgroundColor3");
    label
        .load_property("BackgroundTransparency", Variant::Float32(0.0))
        .expect("BackgroundTransparency");
    label
        .load_property("Text", Variant::String("PLACE LABEL".to_owned()))
        .expect("Text");
    label
        .load_property("TextColor3", Variant::Color3(Color3::new(1.0, 1.0, 1.0)))
        .expect("TextColor3");
    label
        .load_property("TextSize", Variant::Float32(64.0))
        .expect("TextSize");
    session.advance();

    press(session.client_mut(0).expect("client"), HostKey::Escape);
    for _ in 0..90 {
        session.advance();
    }

    let client = session.client_mut(0).expect("client");
    let inset = client.gui_inset();
    let settings = player::engine::SceneSettings {
        frame_index: 240,
        frame_delta: DT as f32,
        viewport: Viewport::new(size),
        quality: QualityLevel::AUTOMATIC,
        light_grid: false,
    };
    let snapshot = client.build_snapshot(&settings).expect("camera snapshot");
    let dom = client.context().dom();
    let core = core_gui(client);
    let menu = find(&core, "MenuContainer").expect("SettingsHub menu container");
    let menu_position = position_of(&menu).expect("menu position");
    let menu_size = size_of(&menu).expect("menu size");
    let label_position = position_of(&label).expect("label position");
    let label_size = size_of(&label).expect("label size");
    assert!(
        label_size.x > 0.0 && label_size.y > 0.0,
        "the place label is laid out ({label_size:?})"
    );

    let render = |dom: &Dom| -> Vec<u8> {
        let font = MonospaceFontMetrics::default();
        let viewport = GuiViewport::desktop(size, inset);
        let frame = GuiFrame::build(dom, &font, &viewport, inset).expect("GUI frame");
        let mut overlay = GuiOverlay::new(Box::new(NullImageResolver)).expect("overlay");
        overlay
            .prepare(&frame.draw_list, &frame.image_owners, 1.0, size)
            .expect("overlay prepares");
        let Ok((device, queue)) = open_default_device(&GpuOptions::default()) else {
            eprintln!("no GPU adapter available; skipping the paint-order pixel test");
            return Vec::new();
        };
        let mut renderer = GpuRenderer::new(device, queue);
        renderer
            .render_to_rgba_with_overlay(&snapshot, WIDTH, HEIGHT, Some(overlay.submission()))
            .expect("offscreen render succeeds")
    };

    let with_label = render(&dom);
    screen
        .load_property("Enabled", Variant::Bool(false))
        .expect("Enabled");
    let without_label = render(&dom);
    if with_label.is_empty() {
        return;
    }
    let pixel = |pixels: &[u8], x: usize, y: usize| {
        let index = (y * WIDTH as usize + x) * 4;
        [pixels[index], pixels[index + 1], pixels[index + 2]]
    };
    let difference = |x: usize, y: usize| {
        let a = pixel(&with_label, x, y);
        let b = pixel(&without_label, x, y);
        (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
    };

    // Inside the sheet the label is behind the sheet's translucent layers.
    let menu_left = menu_position.x.max(0.0) as usize;
    let menu_top = menu_position.y.max(0.0) as usize;
    let menu_right = ((menu_position.x + menu_size.x) as usize).min(WIDTH as usize);
    let menu_bottom = ((menu_position.y + menu_size.y) as usize).min(HEIGHT as usize);
    let label_left = label_position.x.max(0.0) as usize;
    let label_top = label_position.y.max(0.0) as usize;
    let label_right = ((label_position.x + label_size.x) as usize).min(WIDTH as usize);
    let label_bottom = ((label_position.y + label_size.y) as usize).min(HEIGHT as usize);
    let mut inside_max = 0;
    for y in label_top.max(menu_top)..label_bottom.min(menu_bottom) {
        for x in label_left.max(menu_left)..label_right.min(menu_right) {
            inside_max = inside_max.max(difference(x, y));
        }
    }
    let mut outside_max = 0;
    for y in label_top..label_bottom {
        for x in label_left..label_right.min(menu_left) {
            outside_max = outside_max.max(difference(x, y));
        }
    }
    assert!(
        outside_max >= 80,
        "the label is actually painted outside the sheet (difference {outside_max})"
    );
    assert!(
        inside_max <= 110,
        "the place label must stay behind the People panel: the difference inside the sheet is {inside_max} (outside {outside_max})"
    );
}
