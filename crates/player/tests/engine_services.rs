//! Synthetic tests for the local engine-service families.
//!
//! The scripts run through `player::engine` with the same providers the client
//! installs: physics collision groups, the local data-store backend and the
//! capture state machine. Each family asserts its documented observable
//! behaviour, not an internal representation.

use std::path::PathBuf;

use player::engine::{Engine, ServicesConfig, ServicesHost};
use rbx_dom::Dom;
use rbx_script::{OutputKind, ScriptContextKind};
use rbx_variant::{ProtectedString, Variant};

const COLLISION_SOURCE: &str = r#"
local PhysicsService = game:GetService("PhysicsService")
print("max", PhysicsService:GetMaxCollisionGroups())
print("default", PhysicsService:IsCollisionGroupRegistered("Default"))
PhysicsService:RegisterCollisionGroup("A")
PhysicsService:RegisterCollisionGroup("B")
print("registered", PhysicsService:IsCollisionGroupRegistered("A"),
    PhysicsService:IsCollisionGroupRegistered("B"))
print("collidable", PhysicsService:CollisionGroupsAreCollidable("A", "B"))
PhysicsService:CollisionGroupSetCollidable("A", "B", false)
print("separated", PhysicsService:CollisionGroupsAreCollidable("A", "B"))
print("unknown-collides", PhysicsService:CollisionGroupsAreCollidable("A", "Nope"))

local part = Instance.new("Part")
print("set-part", pcall(function() PhysicsService:SetPartCollisionGroup(part, "A") end))
print("part-group", part.CollisionGroup, PhysicsService:CollisionGroupContainsPart("A", part))
print("wrong-group", PhysicsService:CollisionGroupContainsPart("B", part))

local names = {}
for _, info in ipairs(PhysicsService:GetRegisteredCollisionGroups()) do
    table.insert(names, info.name)
end
table.sort(names)
print("groups", table.concat(names, ","))

local legacy_id = PhysicsService:CreateCollisionGroup("C")
print("legacy-name", PhysicsService:GetCollisionGroupName(legacy_id))
print("legacy-id", PhysicsService:GetCollisionGroupId("C") == legacy_id)
local legacy = PhysicsService:GetCollisionGroups()
local has_c = false
for _, info in ipairs(legacy) do
    if info.name == "C" and info.id == legacy_id then
        has_c = true
    end
end
print("legacy-table", has_c)

local duplicate_ok = pcall(function() PhysicsService:RegisterCollisionGroup("A") end)
print("duplicate", duplicate_ok)
PhysicsService:UnregisterCollisionGroup("A")
print("unregistered", PhysicsService:IsCollisionGroupRegistered("A"))
PhysicsService:RenameCollisionGroup("B", "D")
print("rename", PhysicsService:IsCollisionGroupRegistered("D"))
"#;

const PATH_SOURCE: &str = r#"
local path = Instance.new("Path2D")
path.Thickness = 1
local changed = 0
path.ControlPointChanged:Connect(function() changed += 1 end)
local a = Path2DControlPoint.new(UDim2.fromOffset(0, 0), UDim2.fromOffset(0, 0), UDim2.fromOffset(33, 0))
local b = Path2DControlPoint.new(UDim2.fromOffset(100, 0), UDim2.fromOffset(-33, 0), UDim2.fromOffset(0, 0))
path:SetControlPoints({ a, b })
print("count", #path:GetControlPoints(), path:GetMaxControlPoints())
print("length", math.floor(path:GetLength() + 0.5))
local mid = path:GetPositionOnCurve(0.5)
local arc = path:GetPositionOnCurveArcLength(0.5)
print("mid", mid.X.Offset, mid.Y.Offset, arc.X.Offset, arc.Y.Offset)
local quarter = path:GetPositionOnCurveArcLength(0.25)
print("quarter", quarter.X.Offset)
local tangent = path:GetTangentOnCurve(0.5)
print("tangent", math.abs(tangent.Y) < 1e-6, tangent.X > 0)
local rect = path:GetBoundingRect()
print("rect", rect.Min.X, rect.Min.Y, rect.Max.X, rect.Max.Y)
local first = path:GetControlPoint(1)
print("first", first.Position.X.Offset, first.RightTangent.X.Offset)
path:UpdateControlPoint(2, Path2DControlPoint.new(UDim2.fromOffset(100, 100)))
print("updated", path:GetControlPoint(2).Position.Y.Offset)
path:InsertControlPoint(2, a)
print("inserted", #path:GetControlPoints())
path:RemoveControlPoint(2)
print("removed", #path:GetControlPoints())
local bad_index = pcall(function() path:GetControlPoint(0) end)
print("bad-index", bad_index)
print("changed", changed)
"#;

const DATASTORE_SOURCE: &str = r#"
local DataStoreService = game:GetService("DataStoreService")
local store = DataStoreService:GetDataStore("SweepEngine")
store:SetAsync("profile", { score = 10, name = "Ada" })
local value = store:GetAsync("profile")
print("roundtrip", value.score, value.name)
print("increment", store:IncrementAsync("visits", 5), store:IncrementAsync("visits", 3))
print("update", store:UpdateAsync("profile", function(old)
    old.score += 1
    return old
end).score)
local standard_batch = pcall(function() store:BatchGetAsync({ "profile" }) end)
print("batch-standard", standard_batch)
local ordered = DataStoreService:GetOrderedDataStore("SweepOrdered")
ordered:SetAsync("coins", 100)
ordered:SetAsync("gems", 50)
local batch = ordered:BatchGetAsync({ "coins", "gems", "missing" })
print("batch", batch.coins.value, batch.gems.value, batch.missing == nil)
store:RemoveAsync("visits")
print("removed", store:GetAsync("visits") == nil)

local global = DataStoreService:GetGlobalDataStore()
global:SetAsync("shared", "yes")
local shared = global:GetAsync("shared")
print("global", shared)
local global_batch = pcall(function() global:BatchGetAsync({ "shared" }) end)
print("global-batch", global_batch)

local connection = store:OnUpdate("profile", function() end)
print("onupdate", connection.Connected)
connection:Disconnect()
print("disconnected", connection.Disconnect ~= nil)
"#;

const CAPTURE_SOURCE: &str = r#"
local CaptureService = game:GetService("CaptureService")
local began, ended = 0, 0
CaptureService.CaptureBegan:Connect(function(kind) began += 1 end)
CaptureService.CaptureEnded:Connect(function(kind) ended += 1 end)
local ready = nil
local started = CaptureService:StartVideoCaptureAsync(function(result) ready = result end)
print("started", started == Enum.VideoCaptureStartedResult.Success)
print("again", CaptureService:StartVideoCaptureAsync(function() end)
    == Enum.VideoCaptureStartedResult.CapturingAlready)
CaptureService:StopVideoCapture()
print("ready", ready == Enum.VideoCaptureResult.NoDeviceSupport)
print("events", began, ended)
print("still", CaptureService:StartVideoCaptureAsync(function() end)
    == Enum.VideoCaptureStartedResult.Success)
CaptureService:StopVideoCapture()

local content = nil
CaptureService:CaptureScreenshot(function(id) content = id end)
print("screenshot", content ~= nil, string.sub(content, 1, 19))
print("permission", CaptureService:PromptCaptureGalleryPermissionAsync(
    Enum.CaptureGalleryPermission.ReadAndUpload))
local result, pages = CaptureService:ReadCapturesFromGalleryAsync({}, false)
print("gallery", result == Enum.ReadCapturesFromGalleryResult.NeedPermission, pages == nil)
local upload, token = CaptureService:StartUploadCaptureAsync(nil)
print("upload", upload == Enum.UploadCaptureResult.NeedPermission, token == "")
"#;

const INSERT_SOURCE: &str = r#"
local InsertService = game:GetService("InsertService")
local model = Instance.new("Model")
InsertService:Insert(model)
print("parent", model.Parent == workspace)
print("approve", pcall(function() InsertService:ApproveAssetId(123) end))
local insert_ok = pcall(function() InsertService:Insert(5) end)
print("not-instance", insert_ok)
local ok, message = pcall(function() InsertService:GetFreeModelsAsync("cat", 0) end)
print("catalog", ok, string.find(tostring(message), "catalog", 1, true) ~= nil)
"#;

const EXPECTED_COLLISION: [&str; 16] = [
    "max 32",
    "default true",
    "registered true true",
    "collidable true",
    "separated false",
    "unknown-collides true",
    "set-part true",
    "part-group A true",
    "wrong-group false",
    "groups A,B,Default",
    "legacy-name C",
    "legacy-id true",
    "legacy-table true",
    "duplicate false",
    "unregistered false",
    "rename true",
];

const EXPECTED_PATH: [&str; 12] = [
    "count 2 100",
    "length 100",
    "mid 50 0 50 0",
    "quarter 25",
    "tangent true true",
    "rect -0.5 -0.5 100.5 0.5",
    "first 0 33",
    "updated 100",
    "inserted 3",
    "removed 2",
    "bad-index false",
    "changed 4",
];

const EXPECTED_DATASTORE: [&str; 10] = [
    "roundtrip 10 Ada",
    "increment 5 8",
    "update 11",
    "batch-standard false",
    "batch 100 50 true",
    "removed true",
    "global yes",
    "global-batch false",
    "onupdate true",
    "disconnected true",
];

const EXPECTED_CAPTURE: [&str; 9] = [
    "started true",
    "again true",
    "ready true",
    "events 1 1",
    "still true",
    "screenshot true rbxasset://captures",
    "permission false",
    "gallery true true",
    "upload true true",
];

const EXPECTED_INSERT: [&str; 4] = [
    "parent true",
    "approve true",
    "not-instance false",
    "catalog false true",
];

fn build_place(source: &str) -> Dom {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    let root = dom.root();
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    let script = dom
        .new_instance_with_parent("Script", Some(&service))
        .expect("create Script");
    script.set_name("Probe").expect("name Script");
    script
        .set_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("set Source");
    dom
}

fn run(source: &str) -> Vec<String> {
    let mut engine =
        Engine::new(build_place(source), ScriptContextKind::Server).expect("script host");
    engine.run(1, 0.0);
    assert!(
        engine.errors().is_empty(),
        "unexpected errors: {:?}",
        engine.errors()
    );
    engine
        .output()
        .into_iter()
        .map(|record| {
            assert_eq!(record.kind, OutputKind::Print);
            record.text
        })
        .collect()
}

#[test]
fn physics_service_collision_groups() {
    assert_eq!(run(COLLISION_SOURCE), EXPECTED_COLLISION);
}

#[test]
fn path2d_geometry() {
    assert_eq!(run(PATH_SOURCE), EXPECTED_PATH);
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustblox-engine-services-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }

    fn data_dir(&self) -> PathBuf {
        self.path.join("data")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn datastore_round_trip() {
    let directory = TempDir::new("datastore");
    let services = ServicesHost::new(ServicesConfig {
        data_dir: directory.data_dir(),
        test_mode: true,
        ..ServicesConfig::default()
    })
    .expect("services");
    let mut engine =
        Engine::new(build_place(DATASTORE_SOURCE), ScriptContextKind::Server).expect("script host");
    engine.install_services(services);
    engine.boot();
    engine.run(1, 0.0);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let lines: Vec<String> = engine
        .output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(lines, EXPECTED_DATASTORE);
}

#[test]
fn capture_state_machine() {
    assert_eq!(run(CAPTURE_SOURCE), EXPECTED_CAPTURE);
}

#[test]
fn insert_service_local_insertion() {
    assert_eq!(run(INSERT_SOURCE), EXPECTED_INSERT);
}

#[test]
fn path2d_control_points_default_to_zero() {
    let source = r#"
local point = Path2DControlPoint.new()
print(point.Position.X.Offset, point.LeftTangent.Y.Offset, point.RightTangent.X.Scale)
local sized = Path2DControlPoint.new(UDim2.fromOffset(4, 5))
print(sized.Position.X.Offset, sized.Position.Y.Offset)
"#;
    let mut engine =
        Engine::new(build_place(source), ScriptContextKind::Server).expect("script host");
    engine.run(1, 0.0);
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let lines: Vec<String> = engine
        .output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert_eq!(lines, ["0 0 0", "4 5"]);
}
