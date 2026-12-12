//! Deterministic loader and registry tests for the core UI host support.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use rbx_coregui::{CORE_SCRIPTS_FOLDER, CoreScriptConfig, install, is_installed};
use rbx_dom::{ClassRegistry, Dom, ReflectionClasses};
use rbx_reflection::database;
use rbx_script::{CoreGuiType, ScriptContext, ScriptContextKind, ScriptMetadata};
use rbx_variant::{Variant, VariantType};

#[derive(Debug, Clone, Default)]
struct TestMetadata {
    classes: ReflectionClasses,
}

impl ClassRegistry for TestMetadata {
    fn is_known(&self, class: &str) -> bool {
        self.classes.is_known(class)
    }
    fn inherits(&self, class: &str, base: &str) -> bool {
        self.classes.inherits(class, base)
    }
    fn is_creatable(&self, class: &str) -> bool {
        self.classes.is_creatable(class)
    }
    fn is_service(&self, class: &str) -> bool {
        self.classes.is_service(class)
    }
    fn default_name(&self, class: &str) -> String {
        self.classes.default_name(class)
    }
    fn property_registry(&self) -> Option<&dyn rbx_dom::PropertyRegistry> {
        self.classes.property_registry()
    }
}

impl ScriptMetadata for TestMetadata {
    fn default_property(&self, class: &str, property: &str) -> Option<Variant> {
        database().default_value(class, property)
    }
    fn enum_names(&self) -> Vec<String> {
        database()
            .enums()
            .iter()
            .map(|enumeration| enumeration.name.clone())
            .collect()
    }
    fn enum_items(&self, enumeration: &str) -> Option<Vec<(String, u32)>> {
        database().enum_by_name(enumeration).map(|enumeration| {
            enumeration
                .items
                .iter()
                .map(|item| (item.name.clone(), item.value))
                .collect()
        })
    }
    fn property_type(&self, class: &str, property: &str) -> Option<VariantType> {
        match database().property(class, property)?.value_type {
            rbx_reflection::PropertyValueType::Variant(value_type) => Some(value_type),
            rbx_reflection::PropertyValueType::Unsupported(_) => None,
        }
    }
    fn property_enum(&self, class: &str, property: &str) -> Option<String> {
        database().property(class, property)?.enum_name.clone()
    }
    fn has_event(&self, class: &str, event: &str) -> bool {
        database().event(class, event).is_some()
    }
    fn has_function(&self, class: &str, function: &str) -> bool {
        database().function(class, function).is_some()
    }
}

fn context() -> ScriptContext {
    let dom = Dom::with_reflection();
    ScriptContext::new(
        ScriptContextKind::Client,
        dom,
        Rc::new(TestMetadata::default()),
    )
    .expect("client context")
}

fn script_names(context: &ScriptContext) -> Vec<String> {
    let core = rbx_coregui::core_gui_root(&context.dom()).expect("CoreGui");
    let folder = core
        .find_first_child(CORE_SCRIPTS_FOLDER, false)
        .expect("core script folder");
    folder.children().iter().map(|child| child.name()).collect()
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rbx-coregui-loader-{}-{}-{label}",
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

fn notification(title: &str) -> rbx_script::CoreNotification {
    rbx_script::CoreNotification {
        title: title.to_owned(),
        text: String::new(),
        icon: None,
        duration: 5.0,
    }
}

#[test]
fn the_embedded_set_installs_and_exposes_the_registry() {
    let mut context = context();
    let core = install(&mut context, &CoreScriptConfig::embedded()).expect("install");
    assert!(is_installed(&context.dom()));
    assert!(core.warnings().is_empty());
    assert_eq!(script_names(&context), rbx_corescripts::BOOT_ORDER.to_vec());

    let provider = context.core_gui_service().expect("registry");
    for kind in [
        CoreGuiType::PlayerList,
        CoreGuiType::Health,
        CoreGuiType::Backpack,
        CoreGuiType::Chat,
    ] {
        assert!(provider.enabled(kind));
        provider.set_enabled(kind, false);
        assert!(!provider.enabled(kind));
    }
    provider.set_enabled(CoreGuiType::All, true);
    for kind in [
        CoreGuiType::PlayerList,
        CoreGuiType::Health,
        CoreGuiType::Backpack,
        CoreGuiType::Chat,
    ] {
        assert!(provider.enabled(kind));
    }

    // The default inset clears the modern top bar pill (8 px margin + 50 px).
    assert_eq!(provider.topbar_inset().height(), 58.0);
    assert_eq!(core.gui_inset(), rbx_math::Vector2::new(0.0, 58.0));
    provider.set_topbar_inset(rbx_math::Rect::from_corners(0.0, 0.0, 800.0, 55.0));
    assert_eq!(core.gui_inset(), rbx_math::Vector2::new(0.0, 55.0));

    assert!(!provider.menu_is_open());
    provider.set_menu_is_open(true, Some("EscapeMenu".to_owned()));
    assert!(provider.menu_is_open());
    provider.set_menu_is_open(false, None);
    assert!(!provider.menu_is_open());

    assert!(!provider.core_version().is_empty());
}

#[test]
fn the_notification_queue_is_fifo_and_bounded() {
    let mut context = context();
    install(&mut context, &CoreScriptConfig::embedded()).expect("install");
    let provider = context.core_gui_service().expect("registry");
    assert!(provider.take_notification().is_none());

    provider.send_notification(notification("first"));
    provider.send_notification(notification("second"));
    assert_eq!(
        provider.take_notification().map(|note| note.title),
        Some("first".to_owned())
    );
    assert_eq!(
        provider.take_notification().map(|note| note.title),
        Some("second".to_owned())
    );

    for index in 0..40 {
        provider.send_notification(notification(&format!("queued-{index}")));
    }
    let taken: Vec<String> = std::iter::from_fn(|| provider.take_notification())
        .map(|note| note.title)
        .collect();
    assert_eq!(taken.len(), 32);
    assert_eq!(taken.first().map(String::as_str), Some("queued-8"));
    assert_eq!(taken.last().map(String::as_str), Some("queued-39"));
}

#[test]
fn a_directory_without_a_manifest_loads_in_file_name_order() {
    let dir = TempDir::new("sorted");
    dir.write("b.luau", "print(\"b\")");
    dir.write("a.luau", "print(\"a\")");

    let mut context = context();
    let core = install(
        &mut context,
        &CoreScriptConfig::from_directory(dir.path().to_path_buf()),
    )
    .expect("install");
    assert!(core.warnings().is_empty());
    assert_eq!(script_names(&context), ["a", "b"]);
}

#[test]
fn a_manifest_sets_the_boot_order_and_missing_files_warn() {
    let dir = TempDir::new("manifest");
    dir.write("first.luau", "print(\"first\")");
    dir.write("second.luau", "print(\"second\")");
    dir.write(
        "corescripts.manifest",
        "# comment\nsecond.luau\nmissing.luau\nfirst.luau\n",
    );

    let mut context = context();
    let core = install(
        &mut context,
        &CoreScriptConfig::from_directory(dir.path().to_path_buf()),
    )
    .expect("install");
    assert_eq!(script_names(&context), ["second", "first"]);
    assert!(
        core.warnings()
            .iter()
            .any(|warning| warning.contains("missing.luau"))
    );
}

#[test]
fn a_wholly_broken_directory_falls_back_to_the_embedded_set() {
    let dir = TempDir::new("broken");
    dir.write("broken.luau", "local = =");

    let mut context = context();
    let core = install(
        &mut context,
        &CoreScriptConfig::from_directory(dir.path().to_path_buf()),
    )
    .expect("install");
    assert_eq!(script_names(&context), rbx_corescripts::BOOT_ORDER.to_vec());
    assert!(
        core.warnings()
            .iter()
            .any(|warning| warning.contains("embedded set"))
    );
    assert!(
        core.warnings()
            .iter()
            .any(|warning| warning.contains("broken.luau"))
    );
}

#[test]
fn installing_twice_is_refused() {
    let mut context = context();
    install(&mut context, &CoreScriptConfig::embedded()).expect("install");
    let error = install(&mut context, &CoreScriptConfig::embedded()).expect_err("second install");
    assert!(matches!(error, rbx_coregui::CoreGuiError::AlreadyInstalled));
}

#[test]
fn a_server_context_is_refused() {
    let dom = Dom::with_reflection();
    let mut context = ScriptContext::new(
        ScriptContextKind::Server,
        dom,
        Rc::new(TestMetadata::default()),
    )
    .expect("server context");
    let error = install(&mut context, &CoreScriptConfig::embedded()).expect_err("server install");
    assert!(matches!(error, rbx_coregui::CoreGuiError::NotClient));
}
