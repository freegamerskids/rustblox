//! End-to-end runner tests: build a place, serialize it both ways, run it.
//!
//! The fixture place exercises the whole pipeline in one script: printing,
//! `Instance.new` with a `Vector3` property write, `task.wait` and `require`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use player::engine::{self, Engine, PlaceFormat};
use rbx_dom::{Dom, Instance};
use rbx_formats::{Item, Tree};
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{ProtectedString, Ref, Variant};

/// The exact `print` lines the fixture place produces.
const EXPECTED: [&str; 5] = [
    "script start",
    "module loaded",
    "module says hello",
    "part size 4 2 1",
    "after wait",
];

const MODULE_SOURCE: &str = "\
print(\"module loaded\")
return { greeting = \"hello\" }
";

const SCRIPT_SOURCE: &str = "\
print(\"script start\")
local module = require(script.Parent.Greeter)
print(\"module says\", module.greeting)
local part = Instance.new(\"Part\")
part.Size = Vector3.new(4, 2, 1)
part.Parent = workspace
print(\"part size\", part.Size.X, part.Size.Y, part.Size.Z)
task.wait(0.5)
print(\"after wait\")
";

/// Builds the fixture `DataModel`: `ServerScriptService` holding a
/// `ModuleScript` and a `Script` that requires it.
fn build_place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    make_script(&dom, &service, "Greeter", "ModuleScript", MODULE_SOURCE);
    make_script(&dom, &service, "Main", "Script", SCRIPT_SOURCE);
    dom
}

/// Builds a place whose only script raises an uncaught error.
fn error_place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    make_script(
        &dom,
        &service,
        "Boom",
        "Script",
        "print(\"before error\")\nwarn(\"careful\")\nerror(\"boom\")\n",
    );
    dom
}

fn make_script(dom: &Dom, parent: &Instance, name: &str, class: &str, source: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    set(&instance, "Name", Variant::String(name.to_owned()));
    set(
        &instance,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    instance
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {} on {}: {error}", property, instance.name()));
}

/// Serializes the place's `DataModel` children as a place file.
fn encode(dom: &Dom, format: PlaceFormat) -> Vec<u8> {
    let roots = dom.root().children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export place");
    let mut bytes = Vec::new();
    match format {
        PlaceFormat::Binary => {
            rbx_formats::binary::write(&tree, &mut bytes).expect("write binary place");
        }
        PlaceFormat::Xml => {
            rbx_formats::xml::write(&tree, &mut bytes).expect("write XML place");
        }
    }
    bytes
}

/// Loads and runs a place through the library entry point.
fn run_library(bytes: &[u8]) -> Vec<String> {
    let loaded = engine::load_place(bytes).expect("load place");
    assert_eq!(loaded.format, PlaceFormat::sniff(bytes).expect("format"));
    assert!(
        loaded.report.skipped.is_empty(),
        "unexpected import skips: {:?}",
        loaded.report.skipped
    );
    assert!(
        loaded.report.notes.is_empty(),
        "unexpected import notes: {:?}",
        loaded.report.notes
    );
    let mut engine = Engine::new(loaded.dom, ScriptContextKind::Server).expect("script host");
    engine.run(2, 0.5);
    let records = engine.output();
    assert!(
        records
            .iter()
            .all(|record| record.kind == OutputKind::Print),
        "unexpected non-print output: {records:?}"
    );
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
    records.into_iter().map(|record| record.text).collect()
}

/// Runs the `player` binary against a place file.
fn run_cli(path: &Path, extra: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_player"));
    command.arg("run").arg(path).args(extra);
    command.output().expect("spawn player")
}

fn stdout_lines(output: &Output) -> Vec<String> {
    String::from_utf8(output.stdout.clone())
        .expect("stdout is UTF-8")
        .lines()
        .map(str::to_owned)
        .collect()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A uniquely named temporary file, removed on drop.
struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new(extension: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustblox-player-{}-{id}.{extension}",
            std::process::id()
        ));
        Self { path }
    }

    fn write(&self, bytes: &[u8]) {
        std::fs::write(&self.path, bytes).expect("write temporary place");
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[test]
fn runs_the_same_place_from_binary_and_xml() {
    let dom = build_place();
    for (format, extension) in [(PlaceFormat::Binary, "rbxl"), (PlaceFormat::Xml, "rbxlx")] {
        let bytes = encode(&dom, format);

        assert_eq!(run_library(&bytes), EXPECTED, "library run for {extension}");

        let file = TempFile::new(extension);
        file.write(&bytes);
        let output = run_cli(&file.path, &["--frames", "2", "--dt", "0.5"]);
        assert!(
            output.status.success(),
            "player failed on {extension}: {}",
            stderr_text(&output)
        );
        assert_eq!(stdout_lines(&output), EXPECTED, "stdout for {extension}");
        assert_eq!(stderr_text(&output), "", "stderr for {extension}");
    }
}

#[test]
fn unreadable_input_exits_with_failure() {
    let file = TempFile::new("rbxl");
    file.write(b"this is not a place");
    let output = run_cli(&file.path, &["--frames", "0"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr_text(&output).contains("unrecognized place format"),
        "{}",
        stderr_text(&output)
    );
}

#[test]
fn strict_controls_the_exit_status_for_uncaught_errors() {
    let dom = error_place();
    let bytes = encode(&dom, PlaceFormat::Xml);
    let file = TempFile::new("rbxlx");
    file.write(&bytes);

    let lenient = run_cli(&file.path, &["--frames", "0"]);
    assert!(
        lenient.status.success(),
        "default run must not fail: {}",
        stderr_text(&lenient)
    );
    assert_eq!(stdout_lines(&lenient), ["before error"]);
    assert!(
        stderr_text(&lenient).contains("warning: careful"),
        "{}",
        stderr_text(&lenient)
    );
    assert!(
        stderr_text(&lenient).contains("boom"),
        "{}",
        stderr_text(&lenient)
    );

    let strict = run_cli(&file.path, &["--frames", "0", "--strict"]);
    assert_eq!(strict.status.code(), Some(3));
    assert_eq!(stdout_lines(&strict), ["before error"]);
    assert!(
        stderr_text(&strict).contains("warning: careful"),
        "{}",
        stderr_text(&strict)
    );
    assert!(
        stderr_text(&strict).contains("boom"),
        "{}",
        stderr_text(&strict)
    );
}

#[test]
fn verbose_reports_skipped_classes() {
    let referent = Ref::new(1).expect("non-zero referent");
    let item = Item {
        referent,
        class: "Unobtainium".to_owned(),
        properties: BTreeMap::from([("Name".to_owned(), Variant::String("X".to_owned()))]),
        children: Vec::new(),
        parent: None,
    };
    let tree = Tree {
        roots: vec![referent],
        items: HashMap::from([(referent, item)]),
        metadata: BTreeMap::new(),
    };
    let mut bytes = Vec::new();
    rbx_formats::binary::write(&tree, &mut bytes).expect("write tree");
    let file = TempFile::new("rbxl");
    file.write(&bytes);

    let quiet = run_cli(&file.path, &["--frames", "0"]);
    assert!(quiet.status.success());
    assert_eq!(stderr_text(&quiet), "");

    let verbose = run_cli(&file.path, &["--frames", "0", "--verbose"]);
    assert!(verbose.status.success());
    assert!(
        stderr_text(&verbose).contains("skipped class Unobtainium"),
        "{}",
        stderr_text(&verbose)
    );
}
