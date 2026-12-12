//! Service-level behaviour: policy defaults, string storage, avatar chat,
//! text measurement, the player mouse and user thumbnails.
//!
//! These use the synthetic fixture metadata only; the real CoreScripts vectors
//! live in the ignored `crates/player/tests/corescripts_source.rs` tests.

mod support;

use std::rc::Rc;

use rbx_math::Vector2;
use rbx_script::{MeasuredText, ScriptContextKind, TextMeasure};
use rbx_variant::Variant;
use support::{context as new_context, make_script, service};

/// A text provider that reports a fixed extent, so a test can tell whether
/// `TextService` used the installed engine rather than its estimate.
#[derive(Debug)]
struct FixedMeasure;

impl TextMeasure for FixedMeasure {
    fn measure(
        &self,
        text: &str,
        size: f32,
        _family: &str,
        _weight: u16,
        _italic: bool,
        _frame_width: f32,
    ) -> MeasuredText {
        MeasuredText {
            bounds: Vector2::new(12.5, size * text.lines().count().max(1) as f32),
            line_height: Vector2::new(size, size),
        }
    }
}

#[test]
fn policy_service_reports_a_normal_desktop_user() {
    let mut context = new_context(ScriptContextKind::Server);
    let players = service(&mut context, "Players");
    let player = context
        .new_instance("Player", Some(&players))
        .expect("player");
    context
        .set_property(&player, "Name", Variant::String("PolicyPlayer".to_owned()))
        .expect("name");
    let server_scripts = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &server_scripts,
        "Policy",
        "Script",
        r#"
local PolicyService = game:GetService("PolicyService")
local player = game:GetService("Players"):FindFirstChild("PolicyPlayer")
local info = PolicyService:GetPolicyInfoForPlayerAsync(player)
print(info.AreAdsAllowed, info.ArePaidRandomItemsRestricted, info.IsContentSharingAllowed)
print(info.IsEligibleToPurchaseCommerceProduct, info.IsEligibleToPurchaseSubscription)
print(info.IsPaidItemTradingAllowed, info.IsPhotoToAvatarAllowed)
print(info.IsSubjectToChinaPolicies, #info.AllowedExternalLinkReferences)
print(info.IsEndlessContentLoadAllowed, info.IsEndlessContentAutoplayAllowed)
local server = PolicyService:GetPolicyInfoForServerRobloxOnlyAsync()
print(server.IsSubjectToChinaPolicies, server.IsContentSharingAllowed)
local ok, err = pcall(function()
	return PolicyService:GetPolicyInfoForPlayerAsync(workspace)
end)
print(ok, string.find(tostring(err), "Instance was not a player") ~= nil)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "true false true",
            "true true",
            "true false",
            "false 0",
            "true true",
            "false true",
            "false true",
        ]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn players_get_user_id_returns_the_nominated_local_user() {
    let mut context = new_context(ScriptContextKind::Client);
    context.set_local_user_id(Some(42));
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "LocalUserId",
        "LocalScript",
        r#"
print(game:GetService("Players"):GetUserId())
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert_eq!(context.printed_lines(), vec!["42"]);
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn the_level_one_session_carries_the_local_user_id() {
    let mut context = new_context(ScriptContextKind::Client);
    context.set_local_user_id(Some(42));
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "SessionUser",
        "LocalScript",
        r#"
local sessions = game:GetService("SessionService")
print(sessions:SessionExists("L1"), sessions:GetMetadata("L1", "UserId"))
print(sessions:GetMetadata("L1", "Metadata.User.UserId"))
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert_eq!(context.printed_lines(), vec!["true 42", "42"]);
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn protocol_method_requests_and_responses_share_stable_ids() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "ProtocolBus",
        "LocalScript",
        r#"
local bus = game:GetService("MessageBusService")
local request = bus:GetProtocolMethodRequestMessageId("Probe", "Ping")
local response = bus:GetProtocolMethodResponseMessageId("Probe", "Ping")
bus:SubscribeToProtocolMethodRequest("Probe", "Ping", function(payload)
    print("request", payload.value)
end, false, false)
bus:SubscribeToProtocolMethodResponse("Probe", "Ping", function(payload)
    print("response", payload.value, payload.responseCode)
end, false, false)
bus:PublishProtocolMethodRequest("Probe", "Ping", { value = "hello" })
bus:PublishProtocolMethodResponse("Probe", "Ping", { value = "done" }, 7)
bus:SubscribeToProtocolMethodRequest("Probe", "Once", function(payload)
    print("once", payload.value)
end, true, false)
bus:PublishProtocolMethodRequest("Probe", "Once", { value = "first" })
bus:PublishProtocolMethodRequest("Probe", "Once", { value = "second" })
print(request ~= response, bus:GetLast(request).value, bus:GetLast(response).responseCode)
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "request hello",
            "response done 7",
            "once first",
            "true hello 7",
        ]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn mem_storage_reads_a_missing_item_as_an_empty_string() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "Storage",
        "LocalScript",
        r#"
local storage = game:GetService("MemStorageService")
print(storage:GetItem("missing") == "")
print(storage:GetItem("missing", "fallback"))
storage:SetItem("key", "value")
print(storage:GetItem("key"), storage:HasItem("key"))
print(storage:RemoveItem("key"), storage:RemoveItem("key"))
print(storage:GetItem("key") == "", storage:HasItem("key"))
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["true", "fallback", "value true", "true false", "true false"]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn mem_storage_binds_fires_and_disconnects() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "StorageEvents",
        "LocalScript",
        r#"
local storage = game:GetService("MemStorageService")
storage:SetItem("seed", "stored")
storage:BindAndFire("seed", function(value) print("baf", value) end)
local connection = storage:Bind("event", function(value) print("event", value) end)
storage:Fire("event", "payload")
print(storage:GetItem("event"))
connection:Disconnect()
storage:Fire("event", "ignored")
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["baf stored", "event payload", "payload"]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn avatar_chat_reports_no_enabled_features() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "AvatarChat",
        "LocalScript",
        r#"
local chat = game:GetService("AvatarChatService")
print(chat.ClientFeatures, chat.ClientFeaturesInitialized, chat.ServerFeatures)
print(chat:GetClientFeaturesAsync(), chat:GetServerFeaturesAsync())
print(chat:PollClientFeatures(), chat:PollServerFeatures())
print(chat:IsPlaceEnabled(), chat:IsUniverseEnabled(), chat:EnableVoice())
print(chat:IsEnabled(0, Enum.AvatarChatServiceFeature.UserAudio))
print(chat:IsEnabled(32, Enum.AvatarChatServiceFeature.UserAudio))
print(chat:IsEnabled(32, Enum.AvatarChatServiceFeature.UserVideo))
print(chat:deviceMeetsRequirementsForFeature(Enum.AvatarChatServiceFeature.UserAudio))
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "0 true 0",
            "0 0",
            "0 0",
            "false false false",
            "false",
            "true",
            "false",
            "false",
        ]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn text_service_measures_with_the_installed_font_engine() {
    let mut context = new_context(ScriptContextKind::Client);
    context.set_text_measure(Rc::new(FixedMeasure));
    let core_gui = service(&mut context, "CoreGui");
    make_script(
        &mut context,
        &core_gui,
        "Text",
        "LocalScript",
        r#"
local TextService = game:GetService("TextService")
local bounds, line = TextService:GetTextSize("Hello", 20, Enum.Font.Gotham, Vector2.new(100, 100))
print(bounds.X, bounds.Y, line.X, line.Y)
local result = TextService:GetTextBoundsAsync({
	Text = "Hello",
	Size = 20,
	Font = Enum.Font.Gotham,
	Width = 100,
})
print(typeof(result), result.X, result.Y)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec!["12.5 20 20 20", "Vector2 12.5 20"]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn player_mouse_is_a_stable_object_with_writable_fields() {
    let mut context = new_context(ScriptContextKind::Client);
    let workspace = service(&mut context, "Workspace");
    let player = context
        .new_instance("Player", Some(&workspace))
        .expect("player");
    context
        .set_property(&player, "Name", Variant::String("MouseOwner".to_owned()))
        .expect("name");
    let core_gui = service(&mut context, "CoreGui");
    make_script(
        &mut context,
        &core_gui,
        "Mouse",
        "LocalScript",
        r#"
local player = workspace:FindFirstChild("MouseOwner")
local mouse = player:GetMouse()
print(typeof(mouse), mouse.X, mouse.Y, mouse.ViewSizeX, mouse.Target == nil)
print(player:GetMouse() == mouse)
print(typeof(mouse.Move), typeof(mouse.Button1Down), typeof(mouse.UnitRay), typeof(mouse.Hit))
mouse.Icon = "rbxassetid://123"
print(mouse.Icon)
mouse.TargetFilter = workspace
print(mouse.TargetFilter == workspace)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "Instance 0 0 1 true",
            "true",
            "RBXScriptSignal RBXScriptSignal Ray CFrame",
            "rbxassetid://123",
            "true",
        ]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn user_thumbnail_returns_a_canonical_reference() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    make_script(
        &mut context,
        &core_gui,
        "Thumb",
        "LocalScript",
        r#"
local content, ready = game:GetService("Players"):GetUserThumbnailAsync(
	1234,
	Enum.ThumbnailType.HeadShot,
	Enum.ThumbnailSize.Size150x150
)
print(content, ready)
local ok, err = pcall(function()
	return game:GetService("Players"):GetUserThumbnailAsync(1, Enum.ThumbnailType.HeadShot, "big")
end)
print(ok, string.find(tostring(err), "ThumbnailSize expected") ~= nil)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "rbxthumb://type=AvatarHeadShot&id=1234&w=150&h=150 false",
            "false true",
        ]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

/// A deterministic app-shell transport for the request-dispatch tests.
#[derive(Debug)]
struct FixedWeb;

impl rbx_script::WebApi for FixedWeb {
    fn request(&self, request: rbx_script::WebRequest) -> Result<rbx_script::WebResponse, String> {
        Ok(rbx_script::WebResponse {
            success: true,
            status: 200,
            status_message: "OK".to_owned(),
            headers: std::collections::BTreeMap::new(),
            body: format!("{{\"url\":\"{}\"}}", request.url).into_bytes(),
        })
    }

    fn user_agent(&self) -> String {
        "rustblox-test".to_owned()
    }
}

#[test]
fn request_internal_delivers_callbacks_asynchronously_with_core_access() {
    let mut context = new_context(ScriptContextKind::Client);
    context.set_web_api(Rc::new(FixedWeb));
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "Requester",
        "LocalScript",
        r#"
local HttpService = game:GetService("HttpService")
local request = HttpService:RequestInternal({Url = "https://apis.roblox.com/one", Method = "GET"})
request:Start(function(success, response)
    print("callback", success, response.StatusCode)
    local nested = HttpService:RequestInternal({Url = "https://apis.roblox.com/two", Method = "GET"})
    nested:Start(function(ok, nested_response)
        print("nested", ok, nested_response.StatusCode)
    end)
end)
print("after-start")
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert!(context.errors().is_empty(), "{:?}", context.errors());
    assert_eq!(context.printed_lines(), vec!["after-start"]);
    context.advance(1.0 / 60.0);
    assert_eq!(
        context.printed_lines(),
        vec!["after-start", "callback true 200"]
    );
    context.advance(1.0 / 60.0);
    assert_eq!(
        context.printed_lines(),
        vec!["after-start", "callback true 200", "nested true 200"]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

#[test]
fn app_storage_reports_loaded_immediately() {
    let mut context = new_context(ScriptContextKind::Client);
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "StorageLoaded",
        "LocalScript",
        r#"
game:GetService("AppStorageService"):WhenLoaded(function()
    print("loaded")
end)
print("after")
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert!(context.errors().is_empty(), "{:?}", context.errors());
    assert_eq!(context.printed_lines(), vec!["loaded", "after"]);
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

/// An app-shell transport that answers one HTTP error and one transport failure.
#[derive(Debug)]
struct ErrorWeb;

impl rbx_script::WebApi for ErrorWeb {
    fn request(&self, request: rbx_script::WebRequest) -> Result<rbx_script::WebResponse, String> {
        if request.url.ends_with("/unauthorized") {
            Ok(rbx_script::WebResponse {
                success: false,
                status: 401,
                status_message: "Unauthorized".to_owned(),
                headers: std::collections::BTreeMap::new(),
                body: br#"{"errors":[{"message":"Authentication token is missing"}]}"#.to_vec(),
            })
        } else {
            Ok(rbx_script::WebResponse::failure("offline"))
        }
    }

    fn user_agent(&self) -> String {
        "rustblox-test".to_owned()
    }
}

#[test]
fn request_internal_reports_response_arrival_separately_from_status() {
    let mut context = new_context(ScriptContextKind::Client);
    context.set_web_api(Rc::new(ErrorWeb));
    let core_gui = service(&mut context, "CoreGui");
    let script = make_script(
        &mut context,
        &core_gui,
        "Errors",
        "LocalScript",
        r#"
local HttpService = game:GetService("HttpService")
HttpService:RequestInternal({Url = "https://apis.roblox.com/unauthorized"}):Start(
    function(completed, response)
        print("http", completed, response.StatusCode, response.Success)
    end
)
HttpService:RequestInternal({Url = "https://apis.roblox.com/offline"}):Start(
    function(completed, response)
        print("transport", completed, response.StatusCode)
    end
)
"#,
    );
    context.mark_core_script(&script);
    context.boot();
    assert!(context.errors().is_empty(), "{:?}", context.errors());
    context.advance(1.0 / 60.0);
    assert_eq!(
        context.printed_lines(),
        vec!["http true 401 false", "transport false 0"]
    );
    assert!(context.errors().is_empty(), "{:?}", context.errors());
}

/// `TestService:isFeatureEnabled` reads the engine feature table, the
/// session-provider query raises the reference's play-testing requirement,
/// and the lowercase-only AuroraScriptService queries answer from the local
/// engine state instead of the not-implemented placeholder.
#[test]
fn test_service_reports_engine_features_and_aurora_queries_are_empty() {
    let mut context = new_context(ScriptContextKind::Server);
    context.set_engine_feature("ExampleFeature", true);
    let server_scripts = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &server_scripts,
        "TestServiceProbe",
        "Script",
        r#"
local test = Instance.new("TestService")
print("feature-on", test:isFeatureEnabled("ExampleFeature"))
print("feature-off", test:isFeatureEnabled("MissingFeature"))
local ok, err = pcall(function() return test:getTestSessionProviderStats("Provider") end)
print("stats", ok, string.find(tostring(err), "playtesting") ~= nil)
local aurora = Instance.new("AuroraScriptService")
local behaviors = aurora:getBehaviors()
print("behaviors", type(behaviors) == "table", #behaviors == 0)
print("for-instance", #aurora:getBehaviorsForInstance(workspace) == 0)
print("for-behavior", #aurora:getInstancesForBehavior(aurora) == 0)
"#,
    );
    context.boot();
    assert!(context.errors().is_empty(), "{:?}", context.errors());
    assert_eq!(
        context.printed_lines(),
        vec![
            "feature-on true",
            "feature-off false",
            "stats false true",
            "behaviors true true",
            "for-instance true",
            "for-behavior true",
        ]
    );
}
