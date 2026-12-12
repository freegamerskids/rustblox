//! Script-facing tests for the settings/asset/telemetry service batch.
//!
//! Every engine here is local: the place settings document lives in a fresh
//! temporary directory and no test opens a socket.

use std::path::PathBuf;

use player::engine::{Engine, PlaceClasses};
use rbx_dom::{Dom, Instance};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustblox-service-api-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }

    fn settings_path(&self) -> PathBuf {
        self.path.join("PlaceSettings.json")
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

fn place(source: &str) -> Dom {
    let dom = Dom::new(PlaceClasses::default());
    let server = dom
        .root()
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    let script = dom
        .new_instance_with_parent("Script", Some(&server))
        .expect("create Script");
    set(&script, "Name", Variant::String("Test".to_owned()));
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    dom
}

fn engine(source: &str, settings: Option<&TempDir>) -> Engine {
    let mut engine = Engine::new(place(source), ScriptContextKind::Server).expect("engine");
    if let Some(directory) = settings {
        engine
            .set_place_settings_path(directory.settings_path())
            .expect("place settings");
    }
    engine.boot();
    engine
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
fn place_settings_round_trip_and_persistence() {
    let directory = TempDir::new("place-settings");
    let source = r#"
local function first(value)
    return tostring(value):match("^[^\n]*")
end
local settings = game:GetService("PlaceSettings")
local range = settings:GetCustomHeadScale()
print("default", settings:GetAvatarType().Name, settings:GetCustomHeadId(), range.Min, range.Max, settings:GetCustomHeadEnabled())
settings:SetAvatarType(Enum.GameAvatarType.R15)
settings:SetCustomHeadId(1234)
settings:SetCustomHeadScale(NumberRange.new(0.5, 1.5))
settings:SetCustomHeadEnabled(true)
local read = settings:GetCustomHeadScale()
print("stored", settings:GetAvatarType().Name, settings:GetCustomHeadId(), read.Min, read.Max, settings:GetCustomHeadEnabled())
print("rollouts", #settings:GetActiveRollouts())
local ok, message = pcall(function() settings:GetRolloutState("UnknownRollout") end)
print("rollout", ok, first(message))
local wrong = pcall(function() settings:SetAvatarType(Enum.Material.Plastic) end)
print("wrong-type", wrong)
local badRange = pcall(function() settings:SetCustomHeadScale(5) end)
print("wrong-range", badRange)
"#;
    let mut first = engine(source, Some(&directory));
    assert_eq!(
        lines(&mut first),
        [
            "default PlayerChoice 0 0 1 false",
            "stored R15 1234 0.5 1.5 true",
            "rollouts 0",
            "rollout false runtime error: PlaceSettings:GetRolloutState: 'UnknownRollout' is not an active rollout setting",
            "wrong-type false",
            "wrong-range false",
        ]
    );
    assert!(errors(&mut first).is_empty());
    let stored = first.place_settings().borrow().get("AvatarType").cloned();
    assert_eq!(
        stored,
        Some(rbx_services::place_settings::PlaceSettingValue::enumeration(
            "GameAvatarType",
            1
        ))
    );
    drop(first);
    assert!(
        rbx_services::place_settings::PlaceSettingsStore::load(directory.settings_path(), "local")
            .warnings
            .is_empty()
    );

    // A new session over the same document reads the persisted values.
    let source = r#"
local settings = game:GetService("PlaceSettings")
local range = settings:GetCustomHeadScale()
print("reloaded", settings:GetAvatarType().Name, settings:GetCustomHeadId(), range.Min, range.Max, settings:GetCustomHeadEnabled())
"#;
    let mut second = engine(source, Some(&directory));
    assert_eq!(lines(&mut second), ["reloaded R15 1234 0.5 1.5 true"]);
    assert!(errors(&mut second).is_empty());
}

#[test]
fn test_service_is_disabled_in_a_live_session() {
    let source = r#"
local function first(value)
    return tostring(value):match("^[^\n]*")
end
local test = game:GetService("TestService")
print("enabled", test.Enabled)
for _, call in ipairs({
    function() test:RegisterTest("a", function() end) end,
    function() test:RegisterSuite("s") end,
    function() test:ListTests() end,
    function() test:RunTestsAsync() end,
    function() test:ResetTestRegistry() end,
}) do
    local ok, message = pcall(call)
    print("disabled", ok, first(message))
end
local write = pcall(function() test.Enabled = true end)
print("write", write)
local check, checkMessage = pcall(function() test:Check(false, "door open") end)
print("check", check, first(checkMessage))
local require, requireMessage = pcall(function() test:Require(false, "part exists") end)
print("require", require, first(requireMessage))
local errorValue, errorMessage = pcall(function() test:Error("explode") end)
print("error", errorValue, first(errorMessage))
local failure, failureMessage = pcall(function() test:Fail("nope") end)
print("fail", failure, first(failureMessage))
test:Warn(false, "careful")
pcall(function() test:Message("hello") end)
test:Message("hello")
test:Checkpoint("step")
test:Done()
print("feature", test:isFeatureEnabled("SomeUnsetFlag"))
"#;
    let mut engine = engine(source, None);
    let lines = lines(&mut engine);
    assert_eq!(lines[0], "enabled false");
    for line in &lines[1..6] {
        assert!(line.starts_with("disabled false runtime error: TestService:"), "{line}");
        assert!(
            line.ends_with(
                "only works while playtesting (press Play/Run in Studio) or on a Team Test \
                 server -- not in Edit mode or the command bar. (TestService.Enabled is false \
                 here.)"
            ),
            "{line}"
        );
    }
    assert_eq!(lines[6], "write false");
    assert_eq!(lines[7], "check false runtime error: Check failed: door open");
    assert_eq!(lines[8], "require false runtime error: Require failed: part exists");
    assert_eq!(lines[9], "error false runtime error: explode");
    assert_eq!(lines[10], "fail false runtime error: nope");
    // Warn prints a warning record, which `take_output` reports with the
    // warning kind but the same text channel.
    assert!(lines.contains(&"Warn failed: careful".to_owned()), "{lines:?}");
    assert!(lines.contains(&"hello".to_owned()));
    assert!(lines.contains(&"step".to_owned()));
    assert_eq!(lines.last().expect("feature"), "feature false");
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn asset_service_builds_local_instances_and_types_remote_members() {
    let source = r#"
local function first(value)
    return tostring(value):match("^[^\n]*")
end
local function attempt(call)
    local ok, message = pcall(call)
    return ok, first(message)
end
local assets = game:GetService("AssetService")
local mesh = assets:CreateMeshPartAsync("rbxassetid://123", {
    CollisionFidelity = Enum.CollisionFidelity.Box,
    RenderFidelity = Enum.RenderFidelity.Precise,
})
print("mesh", mesh.ClassName, mesh.MeshId, mesh.CollisionFidelity.Name, mesh.RenderFidelity.Name, mesh.Parent == nil)
local appearance = assets:CreateSurfaceAppearanceAsync({
    ColorMap = "rbxassetid://7",
    RoughnessMap = "rbxassetid://8",
})
print("appearance", appearance.ClassName, appearance.ColorMapContent, appearance.RoughnessMapContent, appearance.NormalMapContent)
local textureOk, texture = attempt(function() assets:CreateTextureAsync({}) end)
print("texture", textureOk, texture)
local decalOk, decal = attempt(function() assets:CreateDecalAsync({}) end)
print("decal", decalOk, decal)
local uploadOk, upload = attempt(function() assets:CreateAssetAsync(mesh, Enum.AssetType.Model, {}) end)
print("upload", uploadOk, upload)
local loadOk, clientLoad = attempt(function() assets:LoadAssetAsync(1) end)
print("load", loadOk, clientLoad)
local searchOk, search = attempt(function() assets:SearchAudioAsync(nil) end)
print("search", searchOk, search)
"#;
    let mut engine = engine(source, None);
    let script_errors = errors(&mut engine);
    assert!(script_errors.is_empty(), "{script_errors:?}");
    let lines = lines(&mut engine);
    assert_eq!(
        lines[0],
        "mesh MeshPart rbxassetid://123 Box Precise true"
    );
    assert_eq!(
        lines[1],
        "appearance SurfaceAppearance rbxassetid://7 rbxassetid://8 nil"
    );
    assert_eq!(
        lines[2],
        "texture false runtime error: AssetService:CreateTextureAsync is not yet enabled"
    );
    assert_eq!(
        lines[3],
        "decal false runtime error: AssetService:CreateDecalAsync: at least one supported content map is required"
    );
    assert_eq!(
        lines[4],
        "upload false runtime error: CreateAssetAsync and CreateAssetVersionAsync can only be used in Studio or Open Cloud Luau execution tasks"
    );
    assert_eq!(
        lines[5],
        "load false runtime error: AssetService:LoadAssetAsync requires the Roblox asset delivery service, which this client does not have"
    );
    assert_eq!(
        lines[6],
        "search false runtime error: AssetService:SearchAudioAsync requires the Roblox audio search service, which this client does not have"
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn content_provider_encryption_registration_is_local() {
    let source = r#"
local provider = game:GetService("ContentProvider")
provider:RegisterEncryptedAsset(123, "first")
provider:RegisterEncryptedAsset("rbxassetid://456", "second")
print("list", table.concat(provider:ListEncryptedAssets(), ","))
provider:UnregisterEncryptedAsset(123)
print("after", #provider:ListEncryptedAssets())
provider:RegisterDefaultEncryptionKey("fallback")
provider:UnregisterDefaultEncryptionKey()
provider:UnregisterEncryptedAsset(999)
local invalid = pcall(function() provider:RegisterEncryptedAsset("not-an-id", "k") end)
print("invalid", invalid)
"#;
    let mut engine = engine(source, None);
    assert_eq!(
        lines(&mut engine),
        [
            "list 123,456",
            "after 1",
            "invalid false",
        ]
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn instance_descendant_queries_and_removal() {
    let source = r##"
local function first(value)
    return tostring(value):match("^[^\n]*")
end
local model = Instance.new("Model")
local folder = Instance.new("Folder")
folder.Name = "Fruit"
folder.Parent = model
local part = Instance.new("Part")
part.Name = "RedTree"
part.Parent = folder
part:AddTag("Apple")
print("query", #model:QueryDescendants("Part"), #model:QueryDescendants(".Apple"), #model:QueryDescendants("#RedTree"), #model:QueryDescendants("Folder > Part"), #model:QueryDescendants("Frame"))
print("actor", model:GetActor() == nil)
local ok, message = pcall(function() model:FindFirstDescendant("RedTree") end)
print("descendant", ok, first(message))
print("modified", part:IsPropertyModified("CanCollide"))
local okProperty, propertyMessage = pcall(function() part:IsPropertyModified("NotAProperty") end)
print("bad-property", okProperty, first(propertyMessage))
part:Remove()
print("removed", part.Parent == nil, folder:FindFirstChild("RedTree") ~= nil)
local actor = Instance.new("Actor")
local inner = Instance.new("Part")
inner.Parent = actor
print("actor2", inner:GetActor() == actor)
"##;
    let mut engine = engine(source, None);
    assert_eq!(
        lines(&mut engine),
        [
            "query 1 1 1 1 0",
            "actor true",
            "descendant false runtime error: FindFirstDescendant is not enabled",
            "modified false",
            "bad-property false runtime error: Invalid argument to IsPropertyModified(): Class Part has no property named `NotAProperty`",
            "removed true false",
            "actor2 true",
        ]
    );
    assert!(errors(&mut engine).is_empty());
}
