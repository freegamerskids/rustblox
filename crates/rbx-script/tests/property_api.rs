//! Generic property access: defaults, access tags, declared-type conversion,
//! reference rules and the not-implemented member placeholders.

use std::rc::Rc;

use rbx_dom::ClassRegistry;
use rbx_script::{PropertySpec, ScriptContext, ScriptContextKind, ScriptMetadata};
use rbx_variant::{Color3uint8, EnumValue, Variant, VariantType, Vector3};

/// Metadata for the synthetic `Widget` class.
#[derive(Debug, Clone, Copy, Default)]
struct ApiMetadata;

impl ClassRegistry for ApiMetadata {
    fn is_known(&self, _class: &str) -> bool {
        true
    }

    fn inherits(&self, class: &str, base: &str) -> bool {
        if base == "Instance" || base == "Object" {
            return true;
        }
        if class == "Widget" {
            return base == "Instance";
        }
        match class {
            "Script" => matches!(base, "BaseScript" | "LuaSourceContainer" | "Instance"),
            "BaseScript" | "ModuleScript" => matches!(base, "LuaSourceContainer" | "Instance"),
            "ValueBase" => base == "Instance",
            "IntValue" | "StringValue" => matches!(base, "ValueBase" | "Instance"),
            _ => false,
        }
    }

    fn is_creatable(&self, class: &str) -> bool {
        class != "DataModel"
    }

    fn is_service(&self, class: &str) -> bool {
        matches!(class, "Workspace" | "ServerScriptService")
    }
}

fn spec(readable: bool, writable: bool, not_scriptable: bool, ty: VariantType) -> PropertySpec {
    PropertySpec {
        readable,
        writable,
        not_scriptable,
        value_type: Some(ty),
    }
}

impl ScriptMetadata for ApiMetadata {
    fn default_property(&self, class: &str, property: &str) -> Option<Variant> {
        match (class, property) {
            ("Widget", "Number") => Some(Variant::Float32(1.5)),
            ("Widget", "Flag") => Some(Variant::Bool(true)),
            ("Widget", "Label") => Some(Variant::String("label".to_owned())),
            ("Widget", "Tint") => Some(Variant::Color3(rbx_variant::Color3::new(0.0, 0.5, 0.0))),
            ("Widget", "Target") => Some(Variant::Ref(None)),
            ("Widget", "Kind") => Some(Variant::Enum(EnumValue(0))),
            ("Widget", "Secret") => Some(Variant::String("secret".to_owned())),
            ("Widget", "HiddenThing") => Some(Variant::Vector3(Vector3::ZERO)),
            ("Widget", "Packed") => Some(Variant::Color3uint8(Color3uint8::default())),
            ("Widget", "Metadata") => {
                let mut attributes = rbx_variant::Attributes::new();
                attributes.insert("Score".to_owned(), Variant::Float64(7.0));
                attributes.insert("Owner".to_owned(), Variant::String("hero".to_owned()));
                Some(Variant::Attributes(attributes))
            }
            ("Widget", "TagList") => Some(Variant::Tags(rbx_variant::Tags(vec![
                "Alpha".to_owned(),
                "Beta".to_owned(),
            ]))),
            ("Script", "Source") => Some(Variant::ProtectedString(rbx_variant::ProtectedString(
                String::new(),
            ))),
            ("IntValue", "Value") => Some(Variant::Int32(0)),
            ("StringValue", "Value") => Some(Variant::String(String::new())),
            _ => None,
        }
    }

    fn property_spec(&self, class: &str, property: &str) -> Option<PropertySpec> {
        match (class, property) {
            ("Widget", "Number") => Some(spec(true, true, false, VariantType::Float32)),
            ("Widget", "Flag") => Some(spec(true, true, false, VariantType::Bool)),
            ("Widget", "Label") => Some(spec(true, false, false, VariantType::String)),
            ("Widget", "Tint") => Some(spec(true, true, false, VariantType::Color3)),
            ("Widget", "Target") => Some(spec(true, true, false, VariantType::Ref)),
            ("Widget", "Kind") => Some(spec(true, true, false, VariantType::Enum)),
            ("Widget", "Secret") => Some(spec(false, false, true, VariantType::String)),
            ("Widget", "HiddenThing") => Some(spec(false, true, false, VariantType::Vector3)),
            ("Widget", "Packed") => Some(spec(true, true, false, VariantType::Color3uint8)),
            ("Widget", "Metadata") => Some(spec(true, false, false, VariantType::Attributes)),
            ("IntValue", "Value") => Some(spec(true, true, false, VariantType::Int32)),
            ("StringValue", "Value") => Some(spec(true, true, false, VariantType::String)),
            ("Widget", "TagList") => Some(spec(true, false, false, VariantType::Tags)),
            ("Script", "Source") => Some(spec(true, false, false, VariantType::ProtectedString)),
            ("Widget", "archivable") => Some(spec(true, true, false, VariantType::Bool)),
            ("Widget", "className") => Some(spec(true, false, false, VariantType::String)),
            ("Widget", "Archivable") => Some(spec(true, true, false, VariantType::Bool)),
            ("Widget", "locked") => Some(spec(true, true, false, VariantType::Bool)),
            ("Widget", "Locked") => Some(spec(false, false, true, VariantType::Bool)),
            _ => None,
        }
    }

    fn property_class(&self, class: &str, property: &str) -> Option<String> {
        match (class, property) {
            ("Widget", "Target") => Some("Widget".to_owned()),
            _ => None,
        }
    }

    fn property_enum(&self, class: &str, property: &str) -> Option<String> {
        match (class, property) {
            ("Widget", "Kind") => Some("WidgetKind".to_owned()),
            _ => None,
        }
    }

    fn enum_items(&self, enumeration: &str) -> Option<Vec<(String, u32)>> {
        (enumeration == "WidgetKind")
            .then(|| vec![("First".to_owned(), 0), ("Second".to_owned(), 1)])
    }

    fn has_event(&self, class: &str, event: &str) -> bool {
        (class == "Widget" && event == "Pinged") || (class == "BindableEvent" && event == "Event")
    }

    fn has_function(&self, class: &str, function: &str) -> bool {
        class == "Widget"
            && matches!(
                function,
                "AbsentMethod"
                    | "FindFirstChild"
                    | "findFirstChild"
                    | "GetChildren"
                    | "getChildren"
                    | "children"
                    | "IsA"
                    | "isA"
                    | "Clone"
                    | "clone"
                    | "Destroy"
                    | "destroy"
            )
    }

    fn canonical_member(&self, class: &str, name: &str) -> Option<&'static str> {
        (class == "Widget").then_some(match name {
            "findFirstChild" => "FindFirstChild",
            "getChildren" | "children" => "GetChildren",
            "isA" => "IsA",
            "clone" => "Clone",
            "destroy" => "Destroy",
            "archivable" => "Archivable",
            "className" => "ClassName",
            "name" => "Name",
            "parent" => "Parent",
            "locked" => "Locked",
            _ => return None,
        })
    }

    fn has_callback(&self, class: &str, callback: &str) -> bool {
        class == "Widget" && callback == "Callback"
    }

    fn version(&self) -> Option<String> {
        Some("test-version".to_owned())
    }
}

fn context() -> ScriptContext {
    ScriptContext::with_metadata(ScriptContextKind::Server, Rc::new(ApiMetadata))
        .expect("context setup")
}

fn run(source: &str) -> Vec<String> {
    let mut context = context();
    let sss = context
        .get_service("ServerScriptService")
        .expect("service")
        .expect("ServerScriptService");
    let script = context.new_instance("Script", Some(&sss)).expect("script");
    context
        .set_property(
            &script,
            "Source",
            Variant::String(format!("local w = Instance.new(\"Widget\")\n{source}")),
        )
        .expect("source");
    context.boot();
    context.advance(0.0);
    let printed = context.printed_lines();
    assert!(
        context.errors().is_empty(),
        "uncaught error: {:?}; printed: {printed:?}",
        context.errors()
    );
    printed
}

fn expect(lines: &[String], expected: &[&str]) {
    for line in expected {
        assert!(
            lines.iter().any(|candidate| candidate == line),
            "missing {line:?} in {lines:?}"
        );
    }
}

#[test]
fn reads_defaults_and_declared_types() {
    let lines = run(r#"
print("number", w.Number == 1.5)
print("flag", w.Flag == true)
print("label", w.Label == "label")
print("tint", math.abs(w.Tint.G - 0.5) < 1e-6)
print("target", w.Target == nil)
print("kind", w.Kind == Enum.WidgetKind.First)
print("name", w.Name == "Widget", w.ClassName == "Widget")
local copy = w.Tint
w.Tint = Color3.new(1, 0, 0)
print("copy", math.abs(copy.R) < 1e-6, math.abs(w.Tint.R - 1) < 1e-6)
w.Packed = Color3.new(1, 0, 0)
local packed = w.Packed
print("packed", math.abs(packed.R - 1) < 1e-6, packed.G == 0)
"#);
    expect(
        &lines,
        &[
            "number true",
            "flag true",
            "label true",
            "tint true",
            "target true",
            "kind true",
            "name true true",
            "copy true true",
            "packed true true",
        ],
    );
}

#[test]
fn access_tags_and_unknown_members_follow_the_rules() {
    let lines = run(r#"
local ok, err = pcall(function() return w.NoSuchMember end)
print("unknown", not ok, string.find(tostring(err), "NoSuchMember is not a valid member of Widget", 1, true) ~= nil)
local ok_label = pcall(function() w.Label = "x" end)
print("readonly", not ok_label)
local ok_secret_read = pcall(function() return w.Secret end)
local ok_secret_write = pcall(function() w.Secret = "x" end)
print("notscriptable", not ok_secret_read, not ok_secret_write)
local ok_hidden_read = pcall(function() return w.HiddenThing end)
print("writeonly-read", not ok_hidden_read)
local ok_hidden_write = pcall(function() w.HiddenThing = Vector3.new(1, 2, 3) end)
print("writeonly-write", ok_hidden_write)
local ok_read_after = pcall(function() return w.HiddenThing end)
print("writeonly-still-hidden", not ok_read_after)
"#);
    expect(
        &lines,
        &[
            "unknown true true",
            "readonly true",
            "notscriptable true true",
            "writeonly-read true",
            "writeonly-write true",
            "writeonly-still-hidden true",
        ],
    );
}

#[test]
fn converts_values_and_validates_enums_and_references() {
    let lines = run(r#"
w.Number = 2
print("number", w.Number == 2)
w.Flag = false
print("flag", w.Flag == false)
w.Kind = Enum.WidgetKind.Second
print("enum", w.Kind == Enum.WidgetKind.Second)
local ok_enum, err_enum = pcall(function() w.Kind = 5 end)
print("enum-invalid", not ok_enum)
local other = Instance.new("Widget")
w.Target = other
print("ref", w.Target == other)
local ok_ref, err_ref = pcall(function() w.Target = Instance.new("Folder") end)
print("ref-class", not ok_ref)
w.Target = nil
print("ref-nil", w.Target == nil)
"#);
    expect(
        &lines,
        &[
            "number true",
            "flag true",
            "enum true",
            "enum-invalid true",
            "ref true",
            "ref-class true",
            "ref-nil true",
        ],
    );
}

#[test]
fn value_base_changed_carries_the_value_and_ignores_other_properties() {
    let lines = run(r#"
local value = Instance.new("IntValue")
local seen = {}
value.Changed:Connect(function(changed)
    table.insert(seen, typeof(changed) .. ":" .. tostring(changed))
end)
value.Value = 5
value.Name = "renamed"
value.Value = 9
print("int", table.concat(seen, ","))
local text = Instance.new("StringValue")
text.Changed:Connect(function(changed)
    print("string", typeof(changed), changed)
end)
text.Value = "hello"
"#);
    expect(&lines, &["int number:5,number:9", "string string hello"]);
}

#[test]
fn functions_and_callbacks_are_present() {
    let lines = run(r#"
print("function", type(w.AbsentMethod) == "function")
local ok, err = pcall(function() w:AbsentMethod() end)
print("not-implemented", not ok, string.find(tostring(err), "Widget.AbsentMethod is not implemented", 1, true) ~= nil)
print("callback", type(w.Callback) == "function")
w.Callback = function() return 7 end
print("callback-value", w.Callback() == 7)
w.Callback = nil
print("callback-reset", type(w.Callback) == "function")
local ok_reset, err_reset = pcall(function() w.Callback() end)
print("callback-placeholder", not ok_reset,
    string.find(tostring(err_reset), "Widget.Callback is not implemented", 1, true) ~= nil)
print("event", typeof(w.Pinged) == "RBXScriptSignal")
local connection = w.Pinged:Connect(function() end)
print("connect", connection.Connected)
connection:Disconnect()
print("property-signal", typeof(w:GetPropertyChangedSignal("Number")) == "RBXScriptSignal")
"#);
    expect(
        &lines,
        &[
            "function true",
            "not-implemented true true",
            "callback true",
            "callback-value true",
            "callback-reset true",
            "callback-placeholder true true",
            "event true",
            "connect true",
            "property-signal true",
        ],
    );
}

/// The pinned dump declares deprecated lowercase spellings beside their
/// PascalCase members. A declared spelling resolves to the canonical member,
/// which owns the behaviour and the access rules; an undeclared name keeps
/// raising, and a spelling with its own implementation is untouched.
#[test]
fn legacy_spellings_resolve_to_canonical_members() {
    let lines = run(r#"
local child = Instance.new("Widget")
child.Name = "Kid"
child.Parent = w
print("find", w:findFirstChild("Kid") == child)
print("find-canonical", w:FindFirstChild("Kid") == child)
print("children", #w:getChildren() == 1)
print("children-legacy", #w:children() == 1)
print("isa", w:isA("Widget"), not w:isA("Part"))
local copy = w:clone()
print("clone", copy.ClassName == "Widget", copy ~= w)
local doomed = Instance.new("Widget")
doomed.Parent = w
print("count", #w:GetChildren() == 2)
doomed:destroy()
print("destroy", doomed.Parent == nil, #w:GetChildren() == 1)
print("properties", w.archivable == true, w.className == "Widget",
    w.name == "Widget", child.parent == w)
w.archivable = false
print("property-write", w.Archivable == false, w.archivable == false)
print("property-signal", typeof(w:GetPropertyChangedSignal("archivable")) == "RBXScriptSignal")
local ok_unknown, err_unknown = pcall(function() return w.findFirstChilds end)
print("unknown", not ok_unknown,
    string.find(tostring(err_unknown), "findFirstChilds is not a valid member of Widget", 1, true) ~= nil)
local ok_casing, err_casing = pcall(function() return w.Findfirstchild end)
print("undeclared-casing", not ok_casing,
    string.find(tostring(err_casing), "Findfirstchild is not a valid member of Widget", 1, true) ~= nil)
local ok_gated, err_gated = pcall(function() return w.locked end)
print("canonical-rules", not ok_gated,
    string.find(tostring(err_gated), "Locked is not a valid member of Widget", 1, true) ~= nil)
"#);
    expect(
        &lines,
        &[
            "find true",
            "find-canonical true",
            "children true",
            "children-legacy true",
            "isa true true",
            "clone true true",
            "count true",
            "destroy true true",
            "properties true true true true",
            "property-write true true",
            "property-signal true",
            "unknown true true",
            "undeclared-casing true true",
            "canonical-rules true true",
        ],
    );
}

#[test]
fn bridges_attributes_and_tags_values() {
    let lines = run(r#"
print("attributes", type(w.Metadata) == "table",
    w.Metadata.Score == 7, w.Metadata.Owner == "hero")
w.Metadata.Score = 1
print("attributes-copy", w.Metadata.Score == 7)
print("tags", type(w.TagList) == "table", #w.TagList == 2,
    w.TagList[1] == "Alpha", w.TagList[2] == "Beta")
"#);
    expect(
        &lines,
        &[
            "attributes true true true",
            "attributes-copy true",
            "tags true true true true",
        ],
    );
}
