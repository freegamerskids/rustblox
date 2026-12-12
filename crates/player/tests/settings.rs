//! `UserGameSettings` engine wiring and the real CoreScripts settings page.
//!
//! The synthetic test drives the settings store directly; the ignored test
//! clicks the official settings UI through the same frame driver the window
//! and headless hosts use, then checks the persisted document and the engine
//! values the pages change.

use std::path::PathBuf;

use player::client::FrameDriver;
use player::client::host::{PlayHost, SessionClientView};
use player::engine::{Engine, MonospaceFontMetrics, PlaceClasses, ReflectionMetadata, Session};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostButtonState, HostEvent, HostKey, HostMouseButton};
use rbx_math::Vector2;
use rbx_variant::Variant;

const DT: f64 = 1.0 / 60.0;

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

fn position(instance: &Instance) -> Vector2 {
    match instance.get_property("AbsolutePosition") {
        Some(Variant::Vector2(value)) => value,
        _ => Vector2::ZERO,
    }
}

fn size(instance: &Instance) -> Vector2 {
    match instance.get_property("AbsoluteSize") {
        Some(Variant::Vector2(value)) => value,
        _ => Vector2::ZERO,
    }
}

fn text(instance: &Instance) -> String {
    match instance.get_property("Text") {
        Some(Variant::String(value)) => value,
        _ => String::new(),
    }
}

fn core_gui(engine: &Engine) -> Instance {
    rbx_coregui::core_gui_root(&engine.context().dom()).expect("CoreGui is installed")
}

fn find_named(engine: &Engine, name: &str) -> Option<Instance> {
    core_gui(engine)
        .descendants()
        .into_iter()
        .find(|candidate| candidate.name() == name)
}

fn find_step(engine: &Engine, row: &str, step: &str) -> Option<Instance> {
    let row = find_named(engine, row)?;
    row.descendants()
        .into_iter()
        .find(|candidate| candidate.name() == step)
}

fn click_xy(x: f32, y: f32) -> Vec<HostEvent> {
    let mut events = vec![HostEvent::CursorMove {
        x,
        y,
        dx: 0.0,
        dy: 0.0,
    }];
    for state in [HostButtonState::Down, HostButtonState::Up] {
        events.push(HostEvent::MouseButton {
            button: HostMouseButton::Left,
            state,
        });
    }
    events
}

fn click_node(node: &Instance) -> Vec<HostEvent> {
    let at = position(node) + size(node) * 0.5;
    click_xy(at.x, at.y)
}

fn core_scripts_root() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RUSTBLOX_CORESCRIPTS_SOURCE") {
        return Some(PathBuf::from(path));
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../rbx-corescripts-cache/0.750.0.7502041/source");
    path.is_dir().then_some(path)
}

fn settings_directory(name: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("rustblox-settings-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("settings directory");
    path
}

fn camera_place() -> Dom {
    let dom = Dom::new(PlaceClasses::default());
    let workspace = dom.root().get_service("Workspace").unwrap().unwrap();
    let camera = dom.new_instance("Camera").unwrap();
    camera.set_parent(Some(&workspace)).unwrap();
    workspace
        .load_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
        .unwrap();
    dom
}

#[test]
fn the_store_path_reaches_the_engine_and_frame_input() {
    let directory = settings_directory("engine");
    let path = directory.join(rbx_services::settings::SETTINGS_FILE_NAME);
    {
        let mut store = rbx_services::settings::SettingsStore::new().with_path(path.clone());
        store.set_float("MasterVolume", 0.25);
        store
            .set(
                "SavedQualityLevel",
                rbx_services::settings::SettingsValue::Token(5),
            )
            .unwrap();
        store.write_file().unwrap();
    }

    let mut engine =
        Engine::new(camera_place(), rbx_script::ScriptContextKind::Client).expect("engine");
    engine.set_user_settings_path(path.clone()).unwrap();
    assert_eq!(engine.master_volume(), 0.25);
    // `QualityLevel5` maps to the mid render level used by the settings page.
    assert_eq!(engine.render_quality(), 10);
    let input = engine.build_frame_input(&Default::default());
    assert_eq!(input.quality, rbx_render::QualityLevel(10));

    // A restart reads the same document.
    let loading = rbx_services::settings::SettingsStore::load(&path);
    assert!(loading.warnings.is_empty(), "{:?}", loading.warnings);
    assert_eq!(loading.store.get_float("MasterVolume"), Some(0.25));
    assert_eq!(loading.store.get_int("SavedQualityLevel"), Some(5));
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn the_audio_mixer_applies_the_master_volume() {
    use player::engine::AudioHost;

    let dom = Dom::new(PlaceClasses::default());
    let metadata: std::rc::Rc<dyn rbx_script::ScriptMetadata> =
        std::rc::Rc::new(ReflectionMetadata::default());
    let mut audio = AudioHost::new(std::rc::Rc::new(dom), metadata);
    audio.set_master_volume(0.5);
    assert_eq!(audio.master_volume(), 0.5);
    audio.set_master_volume(2.0);
    assert_eq!(audio.master_volume(), 1.0);
    audio.set_master_volume(-1.0);
    assert_eq!(audio.master_volume(), 0.0);
}

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn settings_page_changes_values_and_the_engine() {
    let Some(root) = core_scripts_root() else {
        panic!("no CoreScripts source tree; run `player corescripts fetch-source`");
    };
    let directory = settings_directory("ui");
    let path = directory.join(rbx_services::settings::SETTINGS_FILE_NAME);
    let session = Session::with_content_and_setups(
        camera_place(),
        1,
        DT,
        None,
        |_| {},
        |client| {
            client.set_core_scripts_source(Some(root.clone()));
            client.set_user_settings_path(path.clone()).unwrap();
        },
    )
    .expect("session");
    let mut view = SessionClientView::new(session);
    let mut driver = FrameDriver::new(Vector2::new(1280.0, 720.0));
    let font = MonospaceFontMetrics::default();
    let mut step = |view: &mut SessionClientView, events: Vec<HostEvent>| {
        driver.advance(view, DT, events, &font).unwrap();
    };
    for _ in 0..120 {
        step(&mut view, Vec::new());
    }

    // Escape opens the settings hub; click its Settings tab.
    step(&mut view, vec![key(HostKey::Escape, true)]);
    step(&mut view, vec![key(HostKey::Escape, false)]);
    for _ in 0..30 {
        step(&mut view, Vec::new());
    }
    let settings_tab = core_gui(view.engine())
        .descendants()
        .into_iter()
        .find(|candidate| {
            text(candidate) == "Settings" && candidate.get_full_name().contains("GameSettingsTab")
        })
        .expect("Settings tab");
    for event in click_node(&settings_tab) {
        step(&mut view, vec![event]);
    }
    for _ in 0..30 {
        step(&mut view, Vec::new());
    }

    // Volume: the second step is 0.2.
    let volume = find_step(view.engine(), "VolumeFrame", "Step2").expect("volume step");
    for event in click_node(&volume) {
        step(&mut view, vec![event]);
    }
    for _ in 0..10 {
        step(&mut view, Vec::new());
    }

    // Scroll to the graphics and controls rows.
    step(
        &mut view,
        vec![
            HostEvent::CursorMove {
                x: 640.0,
                y: 400.0,
                dx: 0.0,
                dy: 0.0,
            },
            HostEvent::Wheel { notches: -10.0 },
        ],
    );
    for _ in 0..30 {
        step(&mut view, Vec::new());
    }

    // Graphics Mode -> Manual, then Graphics Quality step 3.
    let manual =
        find_step(view.engine(), "Graphics ModeFrame", "AutoSelectButton").expect("manual button");
    for event in click_node(&manual) {
        step(&mut view, vec![event]);
    }
    for _ in 0..10 {
        step(&mut view, Vec::new());
    }
    let quality = find_step(view.engine(), "Graphics QualityFrame", "Step3").expect("quality step");
    for event in click_node(&quality) {
        step(&mut view, vec![event]);
    }
    for _ in 0..10 {
        step(&mut view, Vec::new());
    }

    // Camera Sensitivity step 8.
    let sensitivity =
        find_step(view.engine(), "Camera SensitivityFrame", "Step8").expect("sensitivity step");
    for event in click_node(&sensitivity) {
        step(&mut view, vec![event]);
    }
    for _ in 0..15 {
        step(&mut view, Vec::new());
    }

    let engine = view.engine();
    {
        let settings = engine.user_settings();
        let store = settings.borrow();
        assert_eq!(store.get_float("MasterVolume"), Some(0.2));
        assert_eq!(store.get_int("SavedQualityLevel"), Some(3));
        assert_eq!(
            store.get_vector2("MouseSensitivityFirstPerson"),
            Some([2.8, 2.8])
        );
    }
    assert_eq!(engine.master_volume(), 0.2);
    assert_eq!(engine.render_quality(), 6);
    assert_eq!(
        engine
            .player_controller()
            .expect("native controller")
            .user_settings()
            .mouse_sensitivity,
        2.8
    );
    let unrelated: Vec<_> = engine
        .errors()
        .into_iter()
        .filter(|error| {
            !error.message.contains("JSONEncode") && !error.message.contains("FindPartOnRay")
        })
        .collect();
    assert!(unrelated.is_empty(), "{unrelated:?}");

    // The document on disk is a restart's source.
    let loaded = rbx_services::settings::SettingsStore::load(&path);
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    assert_eq!(loaded.store.get_float("MasterVolume"), Some(0.2));
    assert_eq!(loaded.store.get_int("SavedQualityLevel"), Some(3));
    assert_eq!(
        loaded.store.get_vector2("MouseSensitivityFirstPerson"),
        Some([2.8, 2.8])
    );
    let _ = std::fs::remove_dir_all(&directory);
}
