//! Instance attributes and CollectionService tags through the player engine.
//!
//! One client `LocalScript` exercises the attribute round trip, the
//! `AttributeChanged` order, tag queries, the detached/tagged transitions and
//! both per-tag instance signals, and prints the observed values.

use player::engine::{Engine, PlaceClasses};
use rbx_dom::Dom;
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

fn set(instance: &rbx_dom::Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn client(source: &str) -> Engine {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts is loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts is parentable");
    let script = dom
        .new_instance_with_parent("LocalScript", Some(&player_scripts))
        .expect("create LocalScript");
    script.set_name("Client").expect("name LocalScript");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine
}

fn lines(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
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
fn attributes_round_trip_and_signal_order() {
    let mut engine = client(
        r#"
local folder = Instance.new("Folder")
folder.Name = "Subject"
folder:SetAttribute("Health", 100)
folder:SetAttribute("Label", "hero")
print("attr-initial", folder:GetAttribute("Health") == 100,
    folder:GetAttribute("Label") == "hero")
local all = folder:GetAttributes()
print("attr-all", all.Health == 100, all.Label == "hero")
all.Health = 1
print("attr-copy", folder:GetAttribute("Health") == 100)

local changes = {}
folder.AttributeChanged:Connect(function(name)
    table.insert(changes, name .. "=" .. tostring(folder:GetAttribute(name)))
end)
folder:GetAttributeChangedSignal("Health"):Connect(function()
    print("attr-signal", tostring(folder:GetAttribute("Health")))
end)
folder:SetAttribute("Health", 75)
folder:SetAttribute("Health", 75)
print("attr-changed", table.concat(changes, ","))
folder:SetAttribute("Health", nil)
print("attr-removed", folder:GetAttribute("Health") == nil, #changes)

local ok_name = pcall(function() folder:SetAttribute("bad name", 1) end)
local ok_value = pcall(function() folder:SetAttribute("Bad", Instance.new("Folder")) end)
print("attr-validation", not ok_name, not ok_value)

local copy = folder:GetAttributes()
copy.Injected = true
print("attr-fresh", folder:GetAttribute("Injected") == nil)
"#,
    );

    let output = lines(&mut engine);
    expect(
        &output,
        &[
            "attr-initial true true",
            "attr-all true true",
            "attr-copy true",
            "attr-signal 75",
            "attr-changed Health=75",
            "attr-signal nil",
            "attr-removed true 2",
            "attr-validation true true",
            "attr-fresh true",
        ],
    );
    let changed = output
        .iter()
        .position(|line| line == "attr-signal 75")
        .expect("per-attribute signal");
    let general = output
        .iter()
        .position(|line| line == "attr-changed Health=75")
        .expect("general signal");
    assert!(
        changed < general,
        "AttributeChanged runs before the named signal"
    );
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn collection_service_tag_queries_and_signals() {
    let mut engine = client(
        r#"
local CollectionService = game:GetService("CollectionService")
local folder = Instance.new("Folder")
folder.Name = "Subject"

CollectionService:GetInstanceAddedSignal("Enemy"):Connect(function(instance)
    print("tag-added-signal", instance.Name)
end)
CollectionService:GetInstanceRemovedSignal("Enemy"):Connect(function(instance)
    print("tag-removed-signal", instance.Name)
end)

folder.Parent = workspace
CollectionService:AddTag(folder, "Enemy")
print("tag-has", folder:HasTag("Enemy"), CollectionService:HasTag(folder, "Enemy"))
local tagged = CollectionService:GetTagged("Enemy")
print("tag-query", #tagged == 1 and tagged[1] == folder, #CollectionService:GetAllTags() == 1)
folder:AddTag("Boss")
local tags = folder:GetTags()
print("tag-list", #tags == 2 and tags[1] == "Enemy" and tags[2] == "Boss",
    #CollectionService:GetTags(folder) == 2)
CollectionService:RemoveTag(folder, "Enemy")
print("tag-remove", not folder:HasTag("Enemy"),
    #CollectionService:GetTagged("Enemy") == 0,
    #CollectionService:GetAllTags() == 1)

local detached = Instance.new("Folder")
detached.Name = "Detached"
detached:AddTag("Enemy")
print("tag-detached", detached:HasTag("Enemy"),
    #CollectionService:GetTagged("Enemy") == 0)
detached.Parent = workspace
print("tag-entered", #CollectionService:GetTagged("Enemy") == 1)
detached.Parent = nil
print("tag-left", #CollectionService:GetTagged("Enemy") == 0,
    detached:HasTag("Enemy"))
detached:RemoveTag("Enemy")
print("tag-detached-remove", not detached:HasTag("Enemy"), #CollectionService:GetAllTags() == 1)

local invalid = pcall(function() folder:AddTag("bad\0tag") end)
print("tag-invalid", not invalid)
"#,
    );

    let output = lines(&mut engine);
    expect(
        &output,
        &[
            "tag-added-signal Subject",
            "tag-has true true",
            "tag-query true true",
            "tag-list true true",
            "tag-remove true true true",
            "tag-detached true true",
            "tag-added-signal Detached",
            "tag-entered true",
            "tag-removed-signal Detached",
            "tag-left true true",
            "tag-detached-remove true true",
            "tag-invalid true",
        ],
    );
    let general_added = output
        .iter()
        .position(|line| line == "tag-added-signal Subject")
        .expect("added signal for a new tag");
    let has = output
        .iter()
        .position(|line| line == "tag-has true true")
        .expect("query after the add");
    assert!(general_added < has, "the add signal fires inside AddTag");
    let removed = output
        .iter()
        .position(|line| line == "tag-removed-signal Detached")
        .expect("removed signal on leaving the DataModel");
    let left = output
        .iter()
        .position(|line| line == "tag-left true true")
        .expect("query after the leave");
    assert!(removed < left, "the remove signal fires inside the detach");
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}
