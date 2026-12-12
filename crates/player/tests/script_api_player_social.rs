//! Synthetic tests for the `Player`, `Players`, `MarketplaceService`,
//! `SocialService`, `GenerationService`, `AvatarCreationService`,
//! `StarterPlayer`, seat and mesh surface.
//!
//! Every engine is local: the service data root is a fresh temporary
//! directory and no test opens a socket.

use std::path::PathBuf;

use player::engine::{Engine, PlaceClasses, ServicesConfig, ServicesHost, Session};
use rbx_dom::{Dom, Instance};
use rbx_math::CFrame;
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustblox-player-social-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn service(dom: &Dom, name: &str) -> Instance {
    dom.root()
        .get_service(name)
        .unwrap_or_else(|error| panic!("create {name}: {error}"))
        .unwrap_or_else(|| panic!("{name} is a service"))
}

fn make_script(dom: &Dom, source: &str) {
    let server = service(dom, "ServerScriptService");
    let script = dom
        .new_instance_with_parent("Script", Some(&server))
        .expect("create Script");
    set(&script, "Name", Variant::String("Test".to_owned()));
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
}

fn add_player(dom: &Dom, name: &str, user_id: i64) -> Instance {
    let players = service(dom, "Players");
    let player = dom.create_for_load("Player").expect("create Player");
    set(&player, "Name", Variant::String(name.to_owned()));
    set(&player, "UserId", Variant::Int64(user_id));
    player.set_parent(Some(&players)).expect("parent Player");
    player
}

fn lines(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

fn errors(engine: &mut Engine) -> Vec<String> {
    engine
        .take_errors()
        .into_iter()
        .map(|record| record.message)
        .collect()
}

#[test]
fn player_helpers_reflect_local_state() {
    let dom = Dom::new(PlaceClasses::default());
    service(&dom, "Workspace");
    let root = dom.root();
    set(&root, "PlaceId", Variant::Int64(42));

    let workspace = service(&dom, "Workspace");
    let character = dom
        .new_instance_with_parent("Model", Some(&workspace))
        .expect("create character");
    set(&character, "Name", Variant::String("Character".to_owned()));
    let head = dom
        .new_instance_with_parent("Part", Some(&character))
        .expect("create head");
    set(&head, "Name", Variant::String("Head".to_owned()));
    set(&head, "CFrame", Variant::CFrame(CFrame::new(0.0, 0.0, 0.0)));
    let shirt = dom
        .new_instance_with_parent("Shirt", Some(&character))
        .expect("create Shirt");
    set(&shirt, "Name", Variant::String("Shirt".to_owned()));
    let colors = dom
        .new_instance_with_parent("BodyColors", Some(&character))
        .expect("create BodyColors");
    set(&colors, "Name", Variant::String("BodyColors".to_owned()));

    let storage = service(&dom, "ReplicatedStorage");
    let asset_part = dom
        .new_instance_with_parent("Part", Some(&storage))
        .expect("create saved Part");
    set(&asset_part, "Name", Variant::String("SavedPart".to_owned()));
    let accessory = dom
        .new_instance_with_parent("Accessory", Some(&storage))
        .expect("create Accessory");
    set(&accessory, "Name", Variant::String("Thing".to_owned()));
    let focus = dom
        .new_instance_with_parent("Part", Some(&workspace))
        .expect("create focus Part");
    set(&focus, "Name", Variant::String("Focus".to_owned()));

    let player = add_player(&dom, "TestPlayer", 1234);
    set(
        &player,
        "Character",
        Variant::Ref(Some(character.referent())),
    );
    set(&player, "AppearanceDidLoad", Variant::Bool(true));

    make_script(
        &dom,
        r#"
local Players = game:GetService("Players")
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local player = Players.TestPlayer
local join = player:GetJoinData()
print("join", join.UserId, join.PlaceId)
print("ping", player:GetNetworkPing())
print("verified", player:IsVerified())
player:SaveString("s", "text")
print("string", player:LoadString("s"), player:LoadString("missing") == "")
player:SaveNumber("n", 2.5)
print("number", player:LoadNumber("n"), player:LoadNumber("missing"))
player:SaveBoolean("b", true)
print("boolean", player:LoadBoolean("b"), player:LoadBoolean("missing"))
player:SaveInstance("i", ReplicatedStorage.SavedPart)
print("instance", player:LoadInstance("i") == ReplicatedStorage.SavedPart, player:LoadInstance("missing") == nil)
print("ready", player:WaitForDataReady())
print("distance", player:DistanceFromCharacter(Vector3.new(3, 0, 0)))
print("appearance", player:HasAppearanceLoaded())
player:PromptAgeCheck()
player:PromptAgeCheck()
print("age", true)
print("best", player:IsBestFriendsWith(5))
local ok, err = pcall(function() return player:GetFriendsOnlineAsync() end)
print("friends", ok, string.find(err, "friends service", 1, true) ~= nil)
local ok2, err2 = pcall(function() return player:IsInGroup(5) end)
print("group", ok2, string.find(err2, "groups service", 1, true) ~= nil)
local ok3, err3 = pcall(function() return player:IsVerified(Enum.VerifiedLevel.High) end)
print("verified-server", ok3, err3)
player:AddReplicationFocus(workspace.Focus)
player:RemoveReplicationFocus(workspace.Focus)
print("focus", true)
player:ClearCharacterAppearance()
print("cleared", player.Character:FindFirstChild("Shirt") == nil, player.Character:FindFirstChild("BodyColors") == nil)
local hat = ReplicatedStorage.Thing
player:LoadCharacterAppearance(hat)
print("appearance-load", hat.Parent == player.Character)
"#,
    );

    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("engine");
    engine.boot();
    let output = lines(&mut engine);
    let errs = errors(&mut engine);
    assert!(
        errs.is_empty(),
        "engine errors: {errs:?}; output: {output:?}"
    );
    assert_eq!(
        output,
        [
            "join 1234 42",
            "ping 0",
            "verified false",
            "string text true",
            "number 2.5 0",
            "boolean true false",
            "instance true true",
            "ready true",
            "distance 3",
            "appearance true",
            "age true",
            "best false",
            "friends false true",
            "group false true",
            "verified-server true false",
            "focus true",
            "cleared true true",
            "appearance-load true",
        ]
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn marketplace_prompts_fire_events_and_never_purchase() {
    let directory = TempDir::new("prompts");
    let mut config = ServicesConfig {
        data_dir: directory.path.join("data"),
        test_mode: true,
        ..ServicesConfig::default()
    };
    config.marketplace_policy = rbx_services::marketplace::MarketplacePolicy::Local;
    let services = ServicesHost::new(config).expect("services");

    let dom = Dom::new(PlaceClasses::default());
    let first = add_player(&dom, "First", 1);
    let second = add_player(&dom, "Second", 2);
    let third = add_player(&dom, "Third", 3);
    let fourth = add_player(&dom, "Fourth", 4);
    let fifth = add_player(&dom, "Fifth", 5);
    make_script(
        &dom,
        r#"
local Players = game:GetService("Players")
local marketplace = game:GetService("MarketplaceService")
local first, second, third = Players.First, Players.Second, Players.Third
local fourth, fifth = Players.Fourth, Players.Fifth
local premium = 0
marketplace.PromptPremiumPurchaseFinished:Connect(function(...)
    premium = premium + 1
    print("premium-fired")
end)
marketplace:PromptPremiumPurchase(first)
print("premium-recorded", premium)
local roblox = nil
marketplace.PromptRobloxSubscriptionPurchaseFinished:Connect(function(who, didTry)
    roblox = who.UserId .. " " .. tostring(didTry)
    print("roblox", roblox)
end)
marketplace:PromptRobloxSubscriptionPurchase(second)
local sub = nil
marketplace.PromptSubscriptionPurchaseFinished:Connect(function(who, id, didTry)
    sub = who.UserId .. " " .. id .. " " .. tostring(didTry)
    print("sub", sub)
end)
marketplace:PromptSubscriptionPurchase(third, "sub-1")
local bulk = nil
marketplace.PromptBulkPurchaseFinished:Connect(function(who, status, results)
    bulk = who.UserId .. " " .. status.Name .. " " .. results.RobuxSpent .. " "
        .. #results.Items .. " " .. results.Items[1].id .. " " .. results.Items[1].status.Name
    print("bulk", bulk)
end)
marketplace:PromptBulkPurchase(fourth, {
    {Type = Enum.MarketplaceProductType.AvatarAsset, Id = "123"}
}, {})
marketplace:PromptCancelSubscription(fifth, "sub-1")
marketplace:PromptVIPServerPurchase(fifth)
print("receipt-type", type(marketplace.ProcessReceipt))
local handler = function() return Enum.ProductPurchaseDecision.PurchaseGranted end
marketplace.ProcessReceipt = handler
print("receipt-read", marketplace.ProcessReceipt == handler)
local ok, err = pcall(function() return marketplace:PromptBulkPurchase(first, "x", {}) end)
print("bulk-error", ok, err)
local ok2, err2 = pcall(function() return marketplace:PromptRobuxTransferAsync(first, 0, 5) end)
print("transfer", ok2, err2)
task.wait(0.2)
print("settled", premium, roblox ~= nil, sub ~= nil, bulk ~= nil)
"#,
    );
    let _ = first;
    let _ = second;
    let _ = third;
    let _ = fourth;
    let _ = fifth;

    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("engine");
    engine.install_services(services);
    engine.boot();
    engine.advance(0.1);
    engine.advance(0.1);
    let output = lines(&mut engine);
    let errs = errors(&mut engine);
    assert!(
        errs.is_empty(),
        "engine errors: {errs:?}; output: {output:?}"
    );
    assert_eq!(
        output,
        [
            "premium-recorded 0",
            "receipt-type function",
            "receipt-read true",
            "bulk-error false invalid argument #2 to 'PromptBulkPurchase' (Array expected, got string)",
            "transfer false invalid argument #2 to 'PromptRobuxTransferAsync' (receiverUserId must be a positive integer)",
            "premium-fired",
            "roblox 2 false",
            "sub 3 sub-1 false",
            "bulk 4 Aborted 0 1 123 SystemError",
            "settled 1 true true true",
        ]
    );
    assert!(errors(&mut engine).is_empty());
    let receipts = directory.path.join("data/marketplace/receipts.json");
    assert!(
        !receipts.exists(),
        "no prompt may create a receipt: {}",
        receipts.display()
    );
}

#[test]
fn social_service_local_behaviour_and_typed_failures() {
    let dom = Dom::new(PlaceClasses::default());
    let player = add_player(&dom, "TestPlayer", 1234);
    set(&player, "PartyId", Variant::String("party-1".to_owned()));
    make_script(
        &dom,
        r#"
local Players = game:GetService("Players")
local social = game:GetService("SocialService")
local player = Players.TestPlayer
local party = social:GetPlayersByPartyId("party-1")
print("party", #party, party[1] == player)
print("can-invite", social:CanSendGameInviteAsync(player))
local closed = nil
social.GameInvitePromptClosed:Connect(function(who, recipients)
    closed = who.UserId .. " " .. #recipients
end)
social:PromptGameInvite(player)
print("invite", closed)
local phone = nil
social.PhoneBookPromptClosed:Connect(function(who) phone = who.UserId end)
social:PromptPhoneBook(player, "lobby")
print("phone", phone)
local shown, hidden = nil, nil
social:ShowSelfView(Enum.SelfViewPosition.TopRight)
social:ShowSelfView()
social:HideSelfView()
social:HideSelfView()
print("selfview", true)
local callback = function() return nil end
social.OnCallInviteInvoked = callback
print("callback", social.OnCallInviteInvoked == callback)
local ok, err = pcall(function() return social:GetUpcomingExperienceEventsAsync() end)
print("events", ok, string.find(err, "experience events service", 1, true) ~= nil)
local ok2, err2 = pcall(function() return social:GetPartyAsync("party-1") end)
print("party-error", ok2, string.find(err2, "party service", 1, true) ~= nil)
local ok3, err3 = pcall(function() return social:PromptLinkSharingAsync(player, {}) end)
print("share", ok3, string.find(err3, "share link service", 1, true) ~= nil)
"#,
    );
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("engine");
    engine.boot();
    let output = lines(&mut engine);
    let errs = errors(&mut engine);
    assert!(
        errs.is_empty(),
        "engine errors: {errs:?}; output: {output:?}"
    );
    assert_eq!(
        output,
        [
            "party 1 true",
            "can-invite false",
            "invite 1234 0",
            "phone 1234",
            "selfview true",
            "callback true",
            "events false true",
            "party-error false true",
            "share false true",
        ]
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn generation_avatar_and_starter_surface() {
    let dom = Dom::new(PlaceClasses::default());
    add_player(&dom, "TestPlayer", 1234);
    make_script(
        &dom,
        r#"
local player = game:GetService("Players").TestPlayer
local starter = game:GetService("StarterPlayer")
starter:SetLoadCharacterLayeredClothing(Enum.LoadCharacterLayeredClothing.Disabled)
print("layered", starter:GetLoadCharacterLayeredClothing().Name)
local gen = game:GetService("GenerationService")
local gok, gerr = pcall(function() return gen:GenerateMeshAsync({}, player, {}) end)
print("gen", gok, string.find(gerr, "inputs.Prompt is required", 1, true) ~= nil)
local gok2, gerr2 = pcall(function() return gen:LoadGeneratedMeshAsync("id") end)
print("gen-load", gok2, string.find(gerr2, "generation service", 1, true) ~= nil)
local av = game:GetService("AvatarCreationService")
local aok, aerr = pcall(function() return av:GetValidationRules() end)
print("avatar", aok, string.find(aerr, "avatar validation service", 1, true) ~= nil)
local aok2, aerr2 = pcall(function() return av:PromptCreateAvatarAsync("token", player, Instance.new("Part")) end)
print("avatar-prompt", aok2, string.find(aerr2, "HumanoidDescription expected", 1, true) ~= nil)
av:ClearMockSelfieInput()
print("mock", true)
"#,
    );

    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("engine");
    engine.boot();
    let output = lines(&mut engine);
    let errs = errors(&mut engine);
    assert!(
        errs.is_empty(),
        "engine errors: {errs:?}; output: {output:?}"
    );
    assert_eq!(
        output,
        [
            "layered Disabled",
            "gen false true",
            "gen-load false true",
            "avatar false true",
            "avatar-prompt false true",
            "mock true",
        ]
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn player_kick_disconnects_with_creator_kick_reason() {
    let dom = Dom::new(PlaceClasses::default());
    let storage = service(&dom, "ReplicatedStorage");
    dom.new_instance_with_parent("RemoteEvent", Some(&storage))
        .expect("create RemoteEvent");
    let starter = service(&dom, "StarterPlayer");
    let starter_scripts = dom
        .new_instance_with_parent("StarterPlayerScripts", Some(&starter))
        .expect("create StarterPlayerScripts");
    let client = dom
        .new_instance_with_parent("LocalScript", Some(&starter_scripts))
        .expect("create LocalScript");
    set(&client, "Name", Variant::String("Client".to_owned()));
    set(
        &client,
        "Source",
        Variant::ProtectedString(ProtectedString("print(\"client ready\")".to_owned())),
    );
    make_script(
        &dom,
        r#"
local Players = game:GetService("Players")
Players.PlayerAdded:Connect(function(player)
    print("added", player.Name)
    task.wait(0.05)
    player:Kick("go away")
end)
Players.PlayerRemoving:Connect(function(player, reason)
    print("removing", player.Name, reason.Name)
end)
print("server ready")
"#,
    );
    let mut session = Session::new(dom, 1, 1.0 / 60.0).expect("session");
    let mut output: Vec<String> = session
        .take_outputs()
        .into_iter()
        .map(|record| format!("[{}] {}", record.context, record.text))
        .collect();
    for _ in 0..8 {
        session.advance();
        output.extend(
            session
                .take_outputs()
                .into_iter()
                .map(|record| format!("[{}] {}", record.context, record.text)),
        );
    }
    assert!(
        output.contains(&"[server] added Player1".to_owned()),
        "player was not added: {output:?}"
    );
    assert!(
        output.contains(&"[server] removing Player1 CreatorKick".to_owned()),
        "kick did not remove the player with CreatorKick: {output:?}"
    );
    let errors = session.take_errors();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
}
