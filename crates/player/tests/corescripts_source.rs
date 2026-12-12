//! Real Roblox CoreScripts boot tests.
//!
//! The repository never carries Roblox code. These tests read the generated
//! `rbx-corescripts-cache/<version>/source` tree and are ignored by default.

use std::path::PathBuf;

use player::engine::{Engine, PlaceClasses, Session};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostButtonState, HostEvent, HostKey};
use rbx_variant::Variant;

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
/// of the desktop hiding behaviour needs both halves of the desktop
/// environment.
fn desktop_session() -> Session {
    source_session_with_settings(true)
}

fn source_session() -> Session {
    source_session_with_settings(false)
}

fn source_session_with_settings(desktop: bool) -> Session {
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

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn player_list_starts_hidden_and_tab_shows_it() {
    let mut session = desktop_session();
    for _ in 0..200 {
        session.advance();
    }
    let width = 1280.0;
    let hidden_x = |session: &Session| {
        let core = core_gui(session.client(0).expect("client"));
        let screen = core
            .find_first_child("PlayerList", false)
            .expect("PlayerList ScreenGui");
        let list = find(&screen, "PlayerScrollList");
        list.and_then(|list| match list.get_property("AbsolutePosition") {
            Some(Variant::Vector2(position)) => Some(position.x),
            _ => None,
        })
    };
    // At join the desktop client keeps the leaderboard off-screen until Tab.
    if let Some(x) = hidden_x(&session) {
        assert!(x >= width, "leaderboard should start hidden, x={x}");
    }
    press(session.client_mut(0).expect("client"), HostKey::Tab);
    for _ in 0..40 {
        session.advance();
    }
    let shown = hidden_x(&session).expect("leaderboard exists after Tab");
    assert!(shown < width, "Tab must show the leaderboard, x={shown}");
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
