//! Reflection-driven coverage harness for the script API.
//!
//! The test walks the compiled-in reflection database, materialises one
//! instance of every class in a permissive tree, and runs one script that:
//!
//! - reads every declared property (or checks that an access-gated property
//!   refuses the read with the standard member error);
//! - resolves every declared function and callback to a Luau function;
//! - connects every declared event;
//! - looks up `GetPropertyChangedSignal` for every declared property.
//!
//! It then writes the per-class coverage table into `docs/spec/script-api.md`
//! and asserts minimum totals so the coverage cannot regress silently. Run
//! with `RBX_UPDATE_SCRIPT_API_DOC=1` to regenerate the committed table.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;

use player::engine::{Engine, ReflectionMetadata};
use rbx_dom::{ClassRegistry, Dom};
use rbx_reflection::{PropertyTag, ReflectionDatabase, Security};
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{EnumValue, ProtectedString, Variant};

const BEGIN_MARKER: &str = "<!-- BEGIN GENERATED COVERAGE -->";
const END_MARKER: &str = "<!-- END GENERATED COVERAGE -->";

/// Minimum counts the database must keep for the harness to be meaningful.
const MIN_CLASSES: usize = 975;
const MIN_PROPERTIES: usize = 29_937;
const MIN_READABLE_PROPERTIES: usize = 13_400;
const MIN_GATED_PROPERTIES: usize = 16_400;
const MIN_HOST_REFUSED_PROPERTIES: usize = 4;
const MIN_FUNCTIONS: usize = 44_552;
const MIN_CALLBACKS: usize = 21;
const MIN_EVENTS: usize = 11_133;
const MIN_IMPLEMENTED_METHODS: usize = 17_368;
const MIN_DISTINCT_IMPLEMENTED_NAMES: usize = 209;

/// Class facts that let the permissive tree materialise every class.
///
/// The harness constructs classes a script could not, including services and
/// abstract bases, so that the whole reflection database is exercised. The
/// tree installs no property metadata; every property read therefore goes
/// through the script host's reflection-driven fallback, which is the code
/// under test.
#[derive(Clone, Copy)]
struct CoverageClasses {
    database: &'static ReflectionDatabase,
}

impl ClassRegistry for CoverageClasses {
    fn is_known(&self, class: &str) -> bool {
        self.database.class(class).is_some()
    }

    fn inherits(&self, class: &str, base: &str) -> bool {
        self.database.is_a(class, base)
    }

    fn is_creatable(&self, class: &str) -> bool {
        class != "DataModel"
    }

    fn is_loadable(&self, class: &str) -> bool {
        class != "DataModel"
    }

    fn is_service(&self, class: &str) -> bool {
        self.database.is_service(class)
    }

    fn default_name(&self, class: &str) -> String {
        match self.database.default_value(class, "Name") {
            Some(Variant::String(name)) => name,
            _ => class.to_owned(),
        }
    }
}

/// How the harness must read one property.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PropertyMode {
    /// Access-gated by `NotScriptable` or `WriteOnly`: the read must refuse
    /// with the standard member error.
    Gated,
    /// Readable: the read must return a value.
    Readable,
    /// Declared and readable, but the host intentionally refuses it in play
    /// sessions (`Source` on source containers).
    HostRefused,
}

/// One property in a class's effective member set.
struct PropertyRow {
    name: String,
    mode: PropertyMode,
}

/// The effective members of one class: nearest declaration wins, once each.
struct ClassMembers {
    properties: Vec<PropertyRow>,
    functions: Vec<String>,
    callbacks: Vec<String>,
    events: Vec<String>,
}

fn class_members(database: &ReflectionDatabase, class: &str) -> ClassMembers {
    let mut members = ClassMembers {
        properties: Vec::new(),
        functions: Vec::new(),
        callbacks: Vec::new(),
        events: Vec::new(),
    };
    for descriptor in database.inheritance_chain(class) {
        for property in &descriptor.properties {
            if members
                .properties
                .iter()
                .any(|row| row.name == property.name)
            {
                continue;
            }
            let not_scriptable = property.has_tag(PropertyTag::NotScriptable);
            // A non-None read security label is access-gated for an ordinary
            // place script, exactly like `NotScriptable`.
            let readable = !not_scriptable
                && !property.has_tag(PropertyTag::WriteOnly)
                && property.read_security == Security::None;
            let mode = if readable
                && property.name == "Source"
                && database.is_a(class, "LuaSourceContainer")
            {
                PropertyMode::HostRefused
            } else if readable {
                PropertyMode::Readable
            } else {
                PropertyMode::Gated
            };
            members.properties.push(PropertyRow {
                name: property.name.clone(),
                mode,
            });
        }
        for function in &descriptor.functions {
            if !members.functions.contains(&function.name) {
                members.functions.push(function.name.clone());
            }
        }
        for callback in &descriptor.callbacks {
            if !members.callbacks.contains(&callback.name) {
                members.callbacks.push(callback.name.clone());
            }
        }
        for event in &descriptor.events {
            if !members.events.contains(&event.name) {
                members.events.push(event.name.clone());
            }
        }
    }
    members
}

/// Quotes one UTF-8 string as a Lua string literal.
fn lua_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            character if (character as u32) < 0x20 || character as u32 == 0x7f => {
                let _ = write!(quoted, "\\{:03}", character as u32);
            }
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// The script body that walks the materialised tree against the encoded
/// member specification.
const HARNESS_BODY: &str = r#"
local folder = workspace:FindFirstChild("ApiCoverage")
assert(folder, "the harness folder exists")

local checked = 0
local failures = 0
local failed = 0

local function fail(class, kind, name, detail)
    failures += 1
    if failed < 200 then
        failed += 1
        print("API_FAIL " .. class .. " " .. kind .. " " .. name .. " :: " .. tostring(detail))
    end
end

local function noop() end

-- A core-only member refuses a place-script read; that is the security
-- contract, not a missing member.
local function is_gated(value)
    return string.find(tostring(value), "lacking capability", 1, true) ~= nil
end

local targets = { { instance = game, class = "DataModel" } }
for _, child in ipairs(folder:GetChildren()) do
    targets[#targets + 1] = { instance = child, class = child.ClassName }
end

for _, target in ipairs(targets) do
    local instance = target.instance
    local class = target.class
    local spec = specs[class]
    if not spec then
        fail(class, "class", class, "missing member specification")
    else
        local properties, readable, gated, refused = 0, 0, 0, 0
        for _, row in ipairs(spec.props) do
            properties += 1
            local name = row[1]
            local mode = row[2]
            local ok, value = pcall(function() return instance[name] end)
            if mode == 1 then
                readable += 1
                if not ok then
                    fail(class, "prop", name, value)
                end
            elseif mode == 2 then
                refused += 1
                if ok then
                    fail(class, "prop", name, "expected the Source refusal, got a value")
                elseif not string.find(
                    tostring(value),
                    "Source is not accessible from a game script",
                    1,
                    true
                ) then
                    fail(class, "prop", name, "wrong refusal: " .. tostring(value))
                end
            else
                gated += 1
                if ok then
                    fail(class, "prop", name, "expected an access refusal, got a value")
                elseif not string.find(tostring(value), "is not a valid member", 1, true)
                    and not is_gated(value)
                then
                    fail(class, "prop", name, "wrong refusal: " .. tostring(value))
                end
            end
            local ok_signal, signal = pcall(function()
                return instance:GetPropertyChangedSignal(name)
            end)
            if not ok_signal then
                fail(class, "property-signal", name, signal)
            elseif typeof(signal) ~= "RBXScriptSignal" then
                fail(class, "property-signal", name, "got " .. typeof(signal))
            else
                local ok_connect, connection = pcall(function() return signal:Connect(noop) end)
                if not ok_connect then
                    fail(class, "property-signal", name, connection)
                else
                    connection:Disconnect()
                end
            end
        end

        local functions = 0
        for _, name in ipairs(spec.funcs) do
            functions += 1
            local ok, value = pcall(function() return instance[name] end)
            if not ok then
                if not is_gated(value) then
                    fail(class, "function", name, value)
                end
            elseif type(value) ~= "function" then
                fail(class, "function", name, type(value))
            end
        end

        local callbacks = 0
        for _, name in ipairs(spec.callbacks) do
            callbacks += 1
            local ok, value = pcall(function() return instance[name] end)
            if not ok then
                if not is_gated(value) then
                    fail(class, "callback", name, value)
                end
            elseif type(value) ~= "function" then
                fail(class, "callback", name, type(value))
            end
        end

        local events = 0
        for _, name in ipairs(spec.events) do
            events += 1
            local ok, signal = pcall(function() return instance[name] end)
            if not ok then
                if not is_gated(signal) then
                    fail(class, "event", name, signal)
                end
            elseif typeof(signal) ~= "RBXScriptSignal" then
                fail(class, "event", name, "got " .. typeof(signal))
            else
                local ok_connect, connection = pcall(function() return signal:Connect(noop) end)
                if not ok_connect then
                    fail(class, "event", name, connection)
                else
                    connection:Disconnect()
                end
            end
        end

        checked += 1
        print("API_CLASS " .. class .. " " .. properties .. " " .. readable .. " "
            .. gated .. " " .. refused .. " " .. functions .. " " .. callbacks .. " "
            .. events)
    end
end

print("API_DONE " .. checked .. " " .. failures)
"#;

/// Encodes every class's effective members as a Lua table plus the harness.
fn harness_source(database: &ReflectionDatabase) -> String {
    let mut source = String::from("local specs = {\n");
    for class in database.classes() {
        let members = class_members(database, &class.name);
        let _ = write!(source, "[{}] = {{props={{", lua_quote(&class.name));
        for property in &members.properties {
            let mode = match property.mode {
                PropertyMode::Gated => 0,
                PropertyMode::Readable => 1,
                PropertyMode::HostRefused => 2,
            };
            let _ = write!(source, "{{{},{mode}}},", lua_quote(&property.name));
        }
        source.push_str("},funcs={");
        for function in &members.functions {
            source.push_str(&lua_quote(function));
            source.push(',');
        }
        source.push_str("},callbacks={");
        for callback in &members.callbacks {
            source.push_str(&lua_quote(callback));
            source.push(',');
        }
        source.push_str("},events={");
        for event in &members.events {
            source.push_str(&lua_quote(event));
            source.push(',');
        }
        source.push_str("}},\n");
    }
    source.push_str("}\n");
    source.push_str(HARNESS_BODY);
    source
}

/// The materialised tree plus the one script that exercises it.
fn coverage_place(database: &'static ReflectionDatabase) -> Dom {
    let dom = Dom::new(CoverageClasses { database });
    let root = dom.root();
    let workspace = root
        .get_service("Workspace")
        .expect("workspace lookup")
        .expect("Workspace is a service");
    let folder = dom.create_for_load("Folder").expect("coverage folder");
    folder.set_name("ApiCoverage").expect("folder name");
    folder.set_parent(Some(&workspace)).expect("folder parent");
    for class in database.classes() {
        if class.name == "DataModel" {
            continue;
        }
        let instance = dom
            .create_for_load(&class.name)
            .unwrap_or_else(|error| panic!("materialise {}: {error}", class.name));
        instance
            .set_name(&class.name)
            .unwrap_or_else(|error| panic!("name {}: {error}", class.name));
        instance
            .set_parent(Some(&folder))
            .unwrap_or_else(|error| panic!("parent {}: {error}", class.name));
    }
    dom.drain_events();

    let script_service = root
        .get_service("ServerScriptService")
        .expect("ServerScriptService lookup")
        .expect("ServerScriptService is a service");
    let script = dom.create_for_load("Script").expect("harness script");
    let source = harness_source(database);
    script
        .load_property("Source", Variant::ProtectedString(ProtectedString(source)))
        .expect("harness source");
    script
        .load_property("RunContext", Variant::Enum(EnumValue(2)))
        .expect("client run context");
    script.set_name("ApiCoverageHarness").expect("script name");
    script
        .set_parent(Some(&script_service))
        .expect("script parent");
    dom.drain_events();
    dom
}

/// One class's observed and expected member counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Counts {
    properties: usize,
    readable: usize,
    gated: usize,
    host_refused: usize,
    functions: usize,
    callbacks: usize,
    events: usize,
}

/// The result of one harness run.
struct CoverageRun {
    classes: BTreeMap<String, Counts>,
    implemented_by_class: BTreeMap<String, usize>,
    checked: usize,
    failures: usize,
    implemented: usize,
    total_methods: usize,
    unique_implemented: usize,
}

fn run_harness(database: &'static ReflectionDatabase) -> CoverageRun {
    let dom = coverage_place(database);
    let mut engine = Engine::with_metadata(
        dom,
        ScriptContextKind::Client,
        Rc::new(ReflectionMetadata::default()),
    )
    .expect("coverage engine");
    engine.boot();

    let errors = engine.take_errors();
    assert!(
        errors.is_empty(),
        "the harness script raised: {:?}",
        errors
            .iter()
            .map(|error| &error.message)
            .collect::<Vec<_>>()
    );

    let mut observed: BTreeMap<String, Counts> = BTreeMap::new();
    let mut checked = 0;
    let mut failures = 0;
    let mut failure_lines = Vec::new();
    let mut done = None;
    for record in engine.take_output() {
        assert_eq!(
            record.kind,
            OutputKind::Print,
            "unexpected warn: {}",
            record.text
        );
        if let Some(rest) = record.text.strip_prefix("API_FAIL ") {
            if failure_lines.len() < 50 {
                failure_lines.push(rest.to_owned());
            }
            failures += 1;
            continue;
        }
        if let Some(rest) = record.text.strip_prefix("API_CLASS ") {
            let mut parts = rest.split(' ');
            let class = parts.next().expect("class name").to_owned();
            let mut number =
                || -> usize { parts.next().expect("count").parse().expect("numeric count") };
            observed.insert(
                class,
                Counts {
                    properties: number(),
                    readable: number(),
                    gated: number(),
                    host_refused: number(),
                    functions: number(),
                    callbacks: number(),
                    events: number(),
                },
            );
            continue;
        }
        if let Some(rest) = record.text.strip_prefix("API_DONE ") {
            let mut parts = rest.split(' ');
            checked = parts.next().expect("checked").parse().expect("count");
            let reported: usize = parts.next().expect("failures").parse().expect("count");
            done = Some(reported);
        }
    }
    assert!(failures == 0, "coverage failures: {failure_lines:#?}");
    assert_eq!(done, Some(0), "the harness did not report success");

    let mut implemented_by_class = BTreeMap::new();
    let mut implemented = 0;
    let mut total_methods = 0;
    let mut unique_implemented = std::collections::BTreeSet::new();
    // `RUSTBLOX_SCRIPT_API_WORKLIST=<path>` writes every member that still
    // answers with the generic placeholder, one `class<TAB>member<TAB>kind`
    // row per line. The worklist drives the API-completion batches; it is not
    // committed because it is derived from the reflection database.
    let mut worklist = Vec::new();
    for class in database.classes() {
        let members = class_members(database, &class.name);
        let mut class_implemented = 0;
        for name in members.functions.iter().chain(members.callbacks.iter()) {
            total_methods += 1;
            if !engine.context().member_unimplemented(&class.name, name) {
                class_implemented += 1;
                implemented += 1;
                unique_implemented.insert(name.clone());
            } else {
                let kind = if members.functions.iter().any(|entry| entry == name) {
                    "function"
                } else {
                    "callback"
                };
                worklist.push(format!("{}\t{name}\t{kind}", class.name));
            }
        }
        implemented_by_class.insert(class.name.clone(), class_implemented);
    }
    if let Some(path) = std::env::var_os("RUSTBLOX_SCRIPT_API_WORKLIST") {
        let mut text = String::from("class\tmember\tkind\n");
        for row in &worklist {
            text.push_str(row);
            text.push('\n');
        }
        std::fs::write(&path, text)
            .unwrap_or_else(|error| panic!("write {}: {error}", path.to_string_lossy()));
    }

    CoverageRun {
        classes: observed,
        implemented_by_class,
        checked,
        failures,
        implemented,
        total_methods,
        unique_implemented: unique_implemented.len(),
    }
}

/// Renders the generated section of `docs/spec/script-api.md`.
fn generated_block(database: &ReflectionDatabase, run: &CoverageRun) -> String {
    let mut classes = 0;
    let mut properties = 0;
    let mut readable = 0;
    let mut gated = 0;
    let mut host_refused = 0;
    let mut functions = 0;
    let mut callbacks = 0;
    let mut events = 0;
    for class in database.classes() {
        let expected = class_members(database, &class.name);
        let observed = run
            .classes
            .get(&class.name)
            .unwrap_or_else(|| panic!("{} was not checked", class.name));
        assert_eq!(
            observed.properties,
            expected.properties.len(),
            "{} property count",
            class.name
        );
        assert_eq!(
            observed.readable,
            expected
                .properties
                .iter()
                .filter(|row| row.mode == PropertyMode::Readable)
                .count(),
            "{} readable property count",
            class.name
        );
        assert_eq!(
            observed.gated,
            expected
                .properties
                .iter()
                .filter(|row| row.mode == PropertyMode::Gated)
                .count(),
            "{} gated property count",
            class.name
        );
        assert_eq!(
            observed.host_refused,
            expected
                .properties
                .iter()
                .filter(|row| row.mode == PropertyMode::HostRefused)
                .count(),
            "{} host-refused property count",
            class.name
        );
        assert_eq!(
            observed.functions,
            expected.functions.len(),
            "{} function count",
            class.name
        );
        assert_eq!(
            observed.callbacks,
            expected.callbacks.len(),
            "{} callback count",
            class.name
        );
        assert_eq!(
            observed.events,
            expected.events.len(),
            "{} event count",
            class.name
        );
        classes += 1;
        properties += observed.properties;
        readable += observed.readable;
        gated += observed.gated;
        host_refused += observed.host_refused;
        functions += observed.functions;
        callbacks += observed.callbacks;
        events += observed.events;
    }

    let mut block = String::new();
    block.push_str(BEGIN_MARKER);
    block.push('\n');
    let _ = writeln!(
        block,
        "\nGenerated from `crates/rbx-reflection/data/reflection.bin` ({}, client {}). \
         Regenerate with `RBX_UPDATE_SCRIPT_API_DOC=1 cargo test -p player --test script_api_coverage`.\n",
        database.provenance().tracker_commit,
        database.provenance().client_version
    );
    let _ = writeln!(
        block,
        "| Measure | Count |\n|---|---:|\n| Classes walked | {classes} |\n| Properties | {properties} |\n| Readable properties | {readable} |\n| Access-gated properties | {gated} |\n| Host-refused properties (`Source`) | {host_refused} |\n| Functions | {functions} |\n| Callbacks | {callbacks} |\n| Events | {events} |\n| Reflected function/callback members | {} |\n| Members with dedicated behaviour | {} |\n| Members with the not-implemented placeholder | {} |\n| Distinct implemented member names | {} |\n",
        run.total_methods,
        run.implemented,
        run.total_methods - run.implemented,
        run.unique_implemented
    );
    block.push_str("\n| Class | Properties | Readable | Gated | Refused | Functions | Callbacks | Events | Implemented |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for class in database.classes() {
        let counts = run
            .classes
            .get(&class.name)
            .unwrap_or_else(|| panic!("{} was not checked", class.name));
        let implemented = run
            .implemented_by_class
            .get(&class.name)
            .copied()
            .unwrap_or(0);
        let _ = writeln!(
            block,
            "| `{}` | {} | {} | {} | {} | {} | {} | {} | {} |",
            class.name,
            counts.properties,
            counts.readable,
            counts.gated,
            counts.host_refused,
            counts.functions,
            counts.callbacks,
            counts.events,
            implemented
        );
    }
    block.push('\n');
    block.push_str(END_MARKER);
    block
}

/// Writes the generated block into the committed spec, or verifies it.
fn update_documentation(block: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/script-api.md");
    let existing = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let begin = existing
        .find(BEGIN_MARKER)
        .unwrap_or_else(|| panic!("{} has the begin marker", path.display()));
    let end = existing
        .find(END_MARKER)
        .unwrap_or_else(|| panic!("{} has the end marker", path.display()))
        + END_MARKER.len();
    let updated = format!("{}{}{}", &existing[..begin], block, &existing[end..]);
    if std::env::var_os("RBX_UPDATE_SCRIPT_API_DOC").is_some() {
        std::fs::write(&path, updated)
            .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    } else {
        assert_eq!(
            existing,
            updated,
            "{} is stale; regenerate it with \
             `RBX_UPDATE_SCRIPT_API_DOC=1 cargo test -p player --test script_api_coverage`",
            path.display()
        );
    }
}

#[test]
fn reflected_members_are_fully_present() {
    let database = rbx_reflection::database();
    let run = run_harness(database);
    assert_eq!(
        run.checked,
        database.classes().len(),
        "every class was walked"
    );
    assert_eq!(run.failures, 0);

    let mut properties = 0;
    let mut readable = 0;
    let mut gated = 0;
    let mut host_refused = 0;
    let mut functions = 0;
    let mut callbacks = 0;
    let mut events = 0;
    for counts in run.classes.values() {
        properties += counts.properties;
        readable += counts.readable;
        gated += counts.gated;
        host_refused += counts.host_refused;
        functions += counts.functions;
        callbacks += counts.callbacks;
        events += counts.events;
    }
    assert!(run.checked >= MIN_CLASSES, "classes: {}", run.checked);
    assert!(properties >= MIN_PROPERTIES, "properties: {properties}");
    assert!(
        readable >= MIN_READABLE_PROPERTIES,
        "readable properties: {readable}"
    );
    assert!(
        gated >= MIN_GATED_PROPERTIES,
        "access-gated properties: {gated}"
    );
    assert!(
        host_refused >= MIN_HOST_REFUSED_PROPERTIES,
        "host-refused Source properties: {host_refused}"
    );
    assert!(functions >= MIN_FUNCTIONS, "functions: {functions}");
    assert!(callbacks >= MIN_CALLBACKS, "callbacks: {callbacks}");
    assert!(events >= MIN_EVENTS, "events: {events}");
    assert_eq!(
        run.total_methods,
        functions + callbacks,
        "the implemented-method scan covers every function and callback"
    );
    assert!(
        run.implemented >= MIN_IMPLEMENTED_METHODS,
        "implemented function/callback members: {}",
        run.implemented
    );
    assert!(
        run.unique_implemented >= MIN_DISTINCT_IMPLEMENTED_NAMES,
        "distinct implemented member names: {}",
        run.unique_implemented
    );

    let block = generated_block(database, &run);
    update_documentation(&block);
}

#[test]
fn restricted_method_raises_the_security_error() {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    let script_service = dom
        .root()
        .get_service("ServerScriptService")
        .expect("service lookup")
        .expect("ServerScriptService is a service");
    let script = dom.create_for_load("Script").expect("probe script");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(
                r#"
local part = Instance.new("Part")
local ok, err = pcall(function()
    return part:GetDebugId()
end)
print("typed", not ok, string.find(tostring(err), "lacking capability", 1, true) ~= nil)
local ok2, err2 = pcall(function()
    return part.GetDebugId()
end)
print("function", not ok2, string.find(tostring(err2), "lacking capability", 1, true) ~= nil)
"#
                .to_owned(),
            )),
        )
        .expect("probe source");
    script
        .set_parent(Some(&script_service))
        .expect("script parent");
    dom.drain_events();

    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("probe engine");
    engine.boot();
    assert!(
        engine.take_errors().is_empty(),
        "the probe script raised an uncaught error"
    );
    let lines: Vec<String> = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    for expected in ["typed true true", "function true true"] {
        assert!(
            lines.iter().any(|line| line == expected),
            "missing {expected:?} in {lines:?}"
        );
    }
}
