//! Real-data localization tests.
//!
//! The repository never carries Roblox code or translations. These tests read
//! the git-ignored `rbx-corescripts-cache/<version>` tree and are ignored by
//! default.

use std::path::PathBuf;

use player::engine::{Engine, PlaceClasses, Session};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostButtonState, HostEvent, HostKey};
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn source_root() -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../rbx-corescripts-cache/0.750.0.7502041/source");
    root.is_dir().then_some(root)
}

fn core_tables() -> Vec<rbx_services::localization::LocalizationTableData> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../rbx-corescripts-cache/0.750.0.7502041");
    if !root.is_dir() {
        return Vec::new();
    }
    let packages =
        rbx_assets::ClientPackages::offline_at(root, rbx_assets::ClientVersion::pinned());
    let Ok(Some(csvs)) = rbx_assets::load_core_translation_csvs(&packages) else {
        return Vec::new();
    };
    rbx_services::localization::core_tables_from_csv(&csvs.full, &csvs.trimmed)
        .expect("parse the core translation CSVs")
}

fn source_session() -> Option<Session> {
    let root = source_root()?;
    let tables = core_tables();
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

    // A place script that looks a core-table key up through the public API.
    let starter_player = dom
        .root()
        .get_service("StarterPlayer")
        .expect("StarterPlayer lookup")
        .expect("StarterPlayer service");
    let scripts = dom
        .new_instance_with_parent("StarterPlayerScripts", Some(&starter_player))
        .expect("StarterPlayerScripts");
    let probe = dom
        .new_instance_with_parent("LocalScript", Some(&scripts))
        .expect("probe script");
    probe.set_name("LocalizationProbe").expect("probe name");
    probe
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(
                "task.wait(1)\n\
                 local LocalizationService = game:GetService(\"LocalizationService\")\n\
                 local translator = LocalizationService:GetTranslatorForLocaleAsync(\"en-us\")\n\
                 print(\"LOCREAL\", translator:FormatByKey(\"CoreScripts.Ads.Label.Teleporting\"))\n\
                 print(\"LOCREAL\", LocalizationService.RobloxLocaleId)\n"
                    .to_owned(),
            )),
        )
        .expect("probe source");

    let mut session = Session::with_content_and_setups(
        dom,
        1,
        DT,
        None,
        |_| {},
        |client| {
            client.set_core_scripts_source(Some(root.clone()));
            client.set_locale("en-us");
            client.set_core_localizations(tables.clone());
        },
    )
    .expect("session");
    session
        .client_mut(0)
        .expect("client")
        .set_client_size(rbx_math::Vector2::new(1280.0, 720.0))
        .expect("client size");
    Some(session)
}

fn press(engine: &mut Engine, physical: HostKey) {
    engine.push_input(vec![HostEvent::Key {
        physical,
        state: HostButtonState::Down,
        repeat: false,
    }]);
    engine.advance(DT);
    engine.push_input(vec![HostEvent::Key {
        physical,
        state: HostButtonState::Up,
        repeat: false,
    }]);
    engine.advance(DT);
}

fn core_gui(engine: &Engine) -> Instance {
    rbx_coregui::core_gui_root(&engine.context().dom()).expect("CoreGui is installed")
}

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn core_translation_table_and_menu_texts_are_localized() {
    let Some(mut session) = source_session() else {
        return;
    };
    let mut outputs = Vec::new();
    for _ in 0..180 {
        session.advance();
        for record in session.take_outputs() {
            if let rbx_script::OutputKind::Print = record.kind {
                outputs.push(record.text.clone());
            }
        }
    }
    assert!(
        outputs.iter().any(|line| line == "LOCREAL Teleporting..."),
        "LocalizationService did not load the core translation table: {outputs:?}"
    );
    assert!(
        outputs.iter().any(|line| line == "LOCREAL en-us"),
        "RobloxLocaleId is not en-us: {outputs:?}"
    );

    press(session.client_mut(0).expect("client"), HostKey::Escape);
    for _ in 0..30 {
        session.advance();
    }
    let client = session.client(0).expect("client");
    let roblox_gui = core_gui(client)
        .find_first_child("RobloxGui", false)
        .expect("RobloxGui");
    let texts: Vec<String> = roblox_gui
        .descendants()
        .into_iter()
        .filter_map(|instance| match instance.get_property("Text") {
            Some(Variant::String(text)) => Some(text),
            _ => None,
        })
        .collect();
    // The in-experience UI resolves its keys through
    // CoreGui.RobloxGui.Modules.Common.Locales. At this client version the
    // button key is `CoreScripts.InGameMenu.Prompt.ResumeGame` (the
    // `Option.ResumeGame` spelling in early notes does not occur in either the
    // translation CSV or the generated locale modules).
    assert!(
        texts.iter().any(|text| text == "Resume"),
        "the menu did not resolve the Resume key: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .all(|text| !text.starts_with("CoreScripts.InGameMenu.")),
        "raw localization keys are still visible: {texts:?}"
    );
}
