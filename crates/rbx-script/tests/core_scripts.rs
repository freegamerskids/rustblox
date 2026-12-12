//! Core-script identity, flags and `AddCoreScriptLocal` vectors.

mod support;

use rbx_script::{CoreScriptSource, ScriptContextKind};
use support::{context as new_context, make_script, service};

#[test]
fn core_scripts_use_flags_and_add_locals() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    let roblox_gui = context
        .new_instance("Folder", Some(&core_gui))
        .expect("RobloxGui folder");
    context
        .set_property(
            &roblox_gui,
            "Name",
            rbx_variant::Variant::String("RobloxGui".to_owned()),
        )
        .expect("RobloxGui name");
    let module = make_script(
        &mut context,
        &core_gui,
        "Module",
        "ModuleScript",
        "return { value = 41 }",
    );
    let _ = module;
    context.set_core_script_registry([(
        "CoreScripts/Helper".to_owned(),
        CoreScriptSource::text("print(\"helper started\")"),
    )]);
    let script = make_script(
        &mut context,
        &core_gui,
        "Starter",
        "LocalScript",
        r#"
local ScriptContext = game:GetService("ScriptContext")
local CoreGui = game:GetService("CoreGui")
local added = ScriptContext:AddCoreScriptLocal("CoreScripts/Helper", CoreGui.RobloxGui)
print("added", added ~= nil, added and added.ClassName, added and added.Parent == CoreGui.RobloxGui)
print("flag", game:DefineFastFlag("CoreA", false), game:GetFastFlag("CoreA"))
print("int", game:DefineFastInt("CoreInt", 3), game:GetFastInt("CoreInt"))
print("string", game:DefineFastString("CoreStr", "x"), game:GetFastString("CoreStr"))
print("feature", game:GetEngineFeature("EngineX"))
print("sfflags", game.IsSFFlagsLoaded)
local m = require(script.Parent.Module)
print("require", m.value)
local m2 = require(script.Parent.Module)
print("cached", m == m2)
"#,
    );
    context.mark_core_script(&script);
    context.boot();

    assert_eq!(
        context.printed_lines(),
        vec![
            "helper started",
            "added true ModuleScript true",
            "flag false false",
            "int 3 3",
            "string x x",
            "feature false",
            "sfflags false",
            "require 41",
            "cached true",
        ]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn place_scripts_are_rejected_by_core_members() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "Place",
        "Script",
        r#"
local ok_flag = pcall(function() return game:GetFastFlag("X") end)
local ok_define = pcall(function() return game:DefineFastFlag("X", true) end)
local ok_local = pcall(function()
    return game:GetService("ScriptContext"):AddCoreScriptLocal("CoreScripts/X", game:GetService("ScriptContext"))
end)
print("blocked", ok_flag, ok_define, ok_local)
"#,
    );
    context.boot();
    assert_eq!(context.printed_lines(), vec!["blocked false false false"]);
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn linking_service_records_url_registrations() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "Linking",
        "LocalScript",
        r#"
local service = game:GetService("LinkingService")
print("plain", service:RegisterLuaUrl("roblox://plain/.*", function(url)
    print("opened", url)
end))
print(
    "policy",
    service:RegisterLuaUrlWithPolicy(
        "roblox://policy/**",
        "ExternalOriginOnly",
        function() end
    )
)
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert!(context.errors().is_empty(), "{:?}", context.errors());
    assert_eq!(context.printed_lines(), vec!["plain true", "policy true"]);
    assert_eq!(
        context
            .dispatch_lua_url("roblox://plain/games")
            .expect("dispatch"),
        Some("roblox://plain/.*".to_owned())
    );
    assert_eq!(
        context.printed_lines(),
        vec!["plain true", "policy true", "opened roblox://plain/games"]
    );
    assert_eq!(
        context
            .dispatch_lua_url("https://example.com/")
            .expect("dispatch"),
        None
    );
    let registrations = context.registered_lua_urls();
    assert_eq!(registrations.len(), 2);
    assert_eq!(registrations[0].url, "roblox://plain/.*");
    assert_eq!(registrations[0].policy, None);
    assert!(registrations[0].has_callback);
    assert_eq!(registrations[1].url, "roblox://policy/**");
    assert_eq!(
        registrations[1].policy.as_deref(),
        Some("ExternalOriginOnly")
    );
    assert!(registrations[1].has_callback);
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn clear_all_children_removes_every_child() {
    let mut context = new_context(ScriptContextKind::Server);
    let workspace = service(&mut context, "Workspace");
    make_script(
        &mut context,
        &workspace,
        "Clear",
        "Script",
        r#"
local folder = Instance.new("Folder")
folder.Name = "Parent"
folder.Parent = workspace
for index = 1, 3 do
    local child = Instance.new("Folder")
    child.Name = "Child" .. index
    child.Parent = folder
end
folder:ClearAllChildren()
local remaining = folder:GetChildren()
print("remaining", #remaining)
debug.profilebegin("no-op")
debug.profileend()
print("profiled", true)
"#,
    );
    context.boot();
    assert!(context.errors().is_empty(), "{:?}", context.errors());
    assert_eq!(
        context.printed_lines(),
        vec!["remaining 0", "profiled true"]
    );
}

#[test]
fn message_bus_delivers_host_messages_and_disconnect() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "Bus",
        "LocalScript",
        r#"
local bus = game:GetService("MessageBusService")
local id = bus:GetMessageId("Probe", "Ping")
local first
first = bus:Subscribe(id, function(payload)
    print("first", payload.value)
    if payload.value == "stop" then
        first:Disconnect()
    end
end, false, false)
bus:Subscribe(id, function(payload)
    print("second", payload.value)
end, false, false)
bus:Subscribe(bus:GetMessageId("Probe", "Other"), function()
    print("wrong")
end, false, false)
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert!(context.errors().is_empty(), "{:?}", context.errors());

    for (value, expected) in [("one", 2usize), ("stop", 2), ("two", 1)] {
        let payload = context.create_table().expect("payload table");
        payload.set("value", value).expect("payload value");
        let delivered = context
            .publish_message("Probe.Ping", &payload)
            .expect("host publish");
        assert_eq!(delivered, expected, "delivery count for {value}");
    }
    assert_eq!(
        context.printed_lines(),
        vec![
            "first one",
            "second one",
            "first stop",
            "second stop",
            "second two"
        ]
    );
}

#[test]
fn lua_url_delivery_parks_and_fires_linking_service_urls() {
    let mut context = new_context(ScriptContextKind::Client);
    let _linking = service(&mut context, "LinkingService");
    let core_gui = service(&mut context, "CoreGui");
    // A link that arrives before the shell starts listening is parked and
    // returned by StartLuaUrlDelivery.
    assert!(
        !context
            .deliver_lua_url("roblox://navigation/games", Some("attribution"))
            .expect("parked link")
    );
    let script = make_script(
        &mut context,
        &core_gui,
        "Linking",
        "LocalScript",
        r#"
local linking = game:GetService("LinkingService")
linking.OnLuaUrl:Connect(function(_, url, attribution)
    print("live", url, attribution)
end)
local first = linking:StartLuaUrlDelivery()
print("parked", first and first.url, first and first.attributionUrl)
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert!(context.errors().is_empty(), "{:?}", context.errors());
    assert_eq!(
        context.printed_lines(),
        vec!["parked roblox://navigation/games attribution"]
    );
    // Once listening, a new link fires OnLuaUrl immediately.
    assert!(
        context
            .deliver_lua_url("roblox://navigation/home", None)
            .expect("live link")
    );
    assert_eq!(
        context.printed_lines(),
        vec![
            "parked roblox://navigation/games attribution",
            "live roblox://navigation/home nil",
        ]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}
