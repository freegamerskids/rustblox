//! End-to-end server data-service tests through `player::engine`.
//!
//! Every backend is local: the data root is a fresh temporary directory, the
//! clock is the deterministic test clock and the HTTP transport is a fake.
//! No test opens a socket.

use std::path::PathBuf;

use player::engine::{Engine, ServicesConfig, ServicesHost};
use rbx_dom::{Dom, Instance};
use rbx_script::ScriptContextKind;
use rbx_services::http::{HttpRequest, HttpTransport, TransportResponse};
use rbx_variant::{ProtectedString, Variant};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustblox-services-{name}-{}-{}",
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

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn make_script(dom: &Dom, source: &str) -> Instance {
    let root = dom.root();
    let server = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    let instance = dom
        .new_instance_with_parent("Script", Some(&server))
        .expect("create Script");
    set(&instance, "Name", Variant::String("Server".to_owned()));
    set(
        &instance,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    instance
}

fn place(source: &str) -> Dom {
    let dom = Dom::new(player::engine::PlaceClasses::default());
    make_script(&dom, source);
    dom
}

fn config(directory: &TempDir) -> ServicesConfig {
    ServicesConfig {
        data_dir: directory.data_dir(),
        test_mode: true,
        ..ServicesConfig::default()
    }
}

fn engine_with_services(dom: Dom, services: ServicesHost) -> Engine {
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("engine");
    engine.install_services(services);
    engine.boot();
    engine
}

fn engine(directory: &TempDir, source: &str) -> Engine {
    let services = ServicesHost::new(config(directory)).expect("services");
    engine_with_services(place(source), services)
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
fn datastore_set_get_update_conflict_and_increment() {
    let directory = TempDir::new("datastore");
    let services = ServicesHost::new(config(&directory)).expect("services");
    services.force_datastore_conflicts("k", 2);
    let source = r#"
local ds = game:GetService("DataStoreService"):GetDataStore("PlayerData")
local version = ds:SetAsync("k", "a")
local got, info = ds:GetAsync("k")
print("set", version, got)
print("info", info.Version, info.CreatedTime, info.UpdatedTime)
local ids = info:GetUserIds()
local meta = info:GetMetadata()
print("meta", #ids, meta.src)
local first = ds:IncrementAsync("n", 5)
local second = ds:IncrementAsync("n", -2)
print("inc", first, second)
ds:SetAsync("k", "v1")
local calls, seen = 0, {}
local value, keyInfo = ds:UpdateAsync("k", function(current, currentInfo)
    calls += 1
    seen[calls] = current
    return current .. "+local"
end)
print("update", value, calls, seen[1], seen[2], seen[3])
print("final", ds:GetAsync("k"))
local _ = keyInfo
"#;
    let mut engine = engine_with_services(place(source), services);
    let lines = lines(&mut engine);
    assert_eq!(lines[0], "set v0000000000000001-1735689600000 a");
    assert_eq!(
        lines[1],
        "info v0000000000000001-1735689600000 1735689600000 1735689600000"
    );
    assert_eq!(lines[2], "meta 0 nil");
    assert_eq!(lines[3], "inc 5 3");
    assert_eq!(
        lines[4],
        "update v3-external+local 3 v1 v2-external v3-external"
    );
    assert_eq!(lines[5], "final v3-external+local DataStoreKeyInfo");
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn datastore_budget_exhaustion_yields_until_refilled() {
    let directory = TempDir::new("budget");
    let source = r#"
local ds = game:GetService("DataStoreService"):GetDataStore("Budget")
for index = 1, 60 do
    ds:GetAsync("missing-" .. index)
end
print("before")
local value = ds:GetAsync("queued")
print("after", value)
"#;
    let mut engine = engine(&directory, source);
    assert_eq!(lines(&mut engine), ["before"]);
    engine.advance(0.5);
    assert_eq!(lines(&mut engine), Vec::<String>::new());
    engine.advance(0.5);
    assert_eq!(lines(&mut engine), ["after nil"]);
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn memorystore_queue_timeline() {
    let directory = TempDir::new("queue");
    let source = r#"
local ms = game:GetService("MemoryStoreService")
local q = ms:GetQueue("Q", 30)
q:AddAsync("A", 60, 0)
q:AddAsync("B", 60, 0)
q:AddAsync("C", 300, 5)
local first, firstId = q:ReadAsync(1, false, 0)
print("read1", first[1], firstId)
local second, secondId = q:ReadAsync(10, false, 0)
print("read2", second[1], second[2], secondId)
print("size", q:GetSizeAsync(), q:GetSizeAsync(true))
q:RemoveAsync(firstId)
print("removed", q:GetSizeAsync())
local empty = q:ReadAsync(10, false, 0)
print("empty", #empty)
q:RemoveAsync(secondId)
print("zero", q:GetSizeAsync())
local waited, waitedId = q:ReadAsync(1, false, 2)
print("waited", #waited, waitedId)
"#;
    let mut engine = engine(&directory, source);
    let first = lines(&mut engine);
    assert_eq!(first[0], "read1 C q1-3-3");
    assert_eq!(first[1], "read2 A B q2-1-2");
    assert_eq!(first[2], "size 3 0");
    assert_eq!(first[3], "removed 2");
    assert_eq!(first[4], "empty 0");
    assert_eq!(first[5], "zero 0");
    assert!(!first.contains(&"waited 0".to_owned()));
    engine.advance(1.0);
    assert!(
        !lines(&mut engine)
            .iter()
            .any(|line| line.starts_with("waited"))
    );
    engine.advance(1.0);
    assert_eq!(lines(&mut engine), ["waited 0 "]);
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn json_edge_rows_and_url_encoding() {
    let directory = TempDir::new("json");
    let source = r#"
local h = game:GetService("HttpService")
print(h:JSONEncode({}))
print(h:JSONEncode({1, 2, a = 3}))
print(h:JSONEncode({[2] = "x"}))
print(h:JSONEncode({[1] = 1, [3] = 3}))
print(h:JSONEncode({["10"] = 1, ["2"] = 2}))
print(h:JSONEncode(1 / 3))
print(h:JSONEncode(1e21))
print(h:JSONEncode(1e-7))
print(h:JSONEncode(0 / 0))
print(h:JSONEncode(math.huge))
local decoded = h:JSONDecode('[1,null,3]')
print("holes", decoded[1], decoded[2], decoded[3])
local nulls = h:JSONDecode('{"a":null}')
print("nulls", next(nulls) == nil)
print("inf", h:JSONDecode('{"m":null,"t":"numeric","v":"inf"}') == math.huge)
print("infinity", h:JSONDecode('{"m":null,"t":"numeric","v":"Infinity"}').v)
print(h:UrlEncode("a b"), h:UrlEncode("-_.~"), h:UrlEncode("é"))
local ok, err = pcall(function() return h:JSONEncode(function() end) end)
print("error", ok, err)
local bufferValue = h:JSONEncode(buffer.fromstring("rustblox"))
local roundTrip = h:JSONDecode(bufferValue)
print("buffer", type(roundTrip), buffer.len(roundTrip))
local deep = {}
for _ = 1, 399 do deep = {deep} end
local deepOk, deepError = pcall(function() return h:JSONEncode(deep) end)
print("deep400", deepOk)
deep = {deep}
local tooDeepOk, tooDeepError = pcall(function() return h:JSONEncode(deep) end)
print("deep401", tooDeepOk, tooDeepError)
"#;
    let mut engine = engine(&directory, source);
    let lines = lines(&mut engine);
    assert_eq!(lines[0], "[]");
    assert_eq!(lines[1], "[1,2]");
    assert_eq!(lines[2], r#"{"2":"x"}"#);
    assert_eq!(lines[3], r#"{"1":1,"3":3}"#);
    assert_eq!(lines[4], r#"{"10":1,"2":2}"#);
    assert_eq!(lines[5], "0.3333333333333333");
    assert_eq!(lines[6], "1e21");
    assert_eq!(lines[7], "1e-7");
    assert_eq!(lines[8], r#"{"m":null,"t":"numeric","v":"NaN"}"#);
    assert_eq!(lines[9], r#"{"m":null,"t":"numeric","v":"inf"}"#);
    assert_eq!(lines[10], "holes 1 nil 3");
    assert_eq!(lines[11], "nulls true");
    assert_eq!(lines[12], "inf true");
    assert_eq!(lines[13], "infinity Infinity");
    assert_eq!(lines[14], "a%20b -_.~ %C3%A9");
    assert_eq!(
        lines[15],
        "error false JSONEncode: unsupported value type function"
    );
    assert_eq!(lines[16], "buffer buffer 8");
    assert_eq!(lines[17], "deep400 true");
    assert_eq!(
        lines[18],
        "deep401 false JSONEncode: table nesting exceeds 400"
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn http_is_blocked_by_default_and_encoded_helpers_work() {
    let directory = TempDir::new("http-blocked");
    let source = r#"
local h = game:GetService("HttpService")
print("enabled", h.HttpEnabled)
local ok, err = pcall(function() return h:GetAsync("https://example.com") end)
print("blocked", ok, err)
local json = h:JSONEncode({ok = true})
print("json", json)
local guid = h:GenerateGUID()
print("guid", #guid, string.sub(guid, 1, 1), string.sub(guid, -1))
"#;
    let mut engine = engine(&directory, source);
    let lines = lines(&mut engine);
    assert_eq!(lines[0], "enabled false");
    assert_eq!(
        lines[1],
        "blocked false HttpService: HTTP requests are not enabled."
    );
    assert_eq!(lines[2], r#"json {"ok":true}"#);
    assert_eq!(lines[3], "guid 38 { }");
    assert!(errors(&mut engine).is_empty());
}

#[derive(Debug)]
struct FakeTransport;

impl HttpTransport for FakeTransport {
    fn request(&mut self, request: &HttpRequest) -> Result<TransportResponse, String> {
        if request.url.contains("missing") {
            return Ok(TransportResponse {
                status: 404,
                status_message: String::new(),
                headers: Vec::new(),
                body: b"missing".to_vec(),
            });
        }
        Ok(TransportResponse {
            status: 200,
            status_message: String::from("OK"),
            headers: vec![(String::from("X-Test"), String::from("yes"))],
            body: b"ok".to_vec(),
        })
    }
}

#[test]
fn http_fake_transport_behind_both_gates() {
    let directory = TempDir::new("http-fake");
    let mut config = config(&directory);
    config.http_allow = true;
    config.http_enabled = true;
    let services = ServicesHost::new(config).expect("services");
    services.set_http_transport(Some(Box::new(FakeTransport)));
    let source = r#"
local h = game:GetService("HttpService")
local response = h:RequestAsync({Url = "https://example.com"})
print("ok", response.Success, response.StatusCode, response.Body, response.Headers["x-test"])
local missing = h:RequestAsync({Url = "https://example.com/missing"})
print("missing", missing.Success, missing.StatusCode, missing.Body)
local body = h:GetAsync("https://example.com/missing")
print("body", body)
local ok, err = pcall(function()
    return h:RequestAsync({Url = "https://example.com", Method = "GET", Body = "x"})
end)
print("body-error", ok, err)
local schemeOk, schemeErr = pcall(function()
    return h:RequestAsync({Url = "ftp://example.com"})
end)
print("scheme", schemeOk, schemeErr)
"#;
    let mut engine = engine_with_services(place(source), services);
    let lines = lines(&mut engine);
    assert_eq!(lines[0], "ok true 200 ok yes");
    assert_eq!(lines[1], "missing false 404 missing");
    assert_eq!(lines[2], "body missing");
    assert_eq!(
        lines[3],
        "body-error false HttpService: Body is not allowed for GET or HEAD"
    );
    assert_eq!(
        lines[4],
        "scheme false HttpService: URL scheme must be http or https"
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn messaging_round_trip_between_two_engines() {
    let directory = TempDir::new("messaging");
    let config = config(&directory);
    let services_a = ServicesHost::new(config.clone()).expect("services a");
    let services_b = ServicesHost::new(config).expect("services b");
    let source_a = r#"
local messaging = game:GetService("MessagingService")
messaging:SubscribeAsync("T", function(message)
    print("A", message.Data, message.Sent)
end)
print("A-sub")
task.delay(0.1, function()
    messaging:PublishAsync("T", "m1")
end)
"#;
    let source_b = r#"
local messaging = game:GetService("MessagingService")
messaging:SubscribeAsync("T", function(message)
    print("B", message.Data, message.Sent)
end)
print("B-sub")
"#;
    let mut engine_a = engine_with_services(place(source_a), services_a);
    let mut engine_b = engine_with_services(place(source_b), services_b);
    assert_eq!(lines(&mut engine_a), ["A-sub"]);
    assert_eq!(lines(&mut engine_b), ["B-sub"]);
    engine_a.advance(0.1);
    engine_b.advance(0.1);
    assert_eq!(lines(&mut engine_a), ["A m1 1735689600"]);
    assert_eq!(lines(&mut engine_b), ["B m1 1735689600"]);
    assert!(errors(&mut engine_a).is_empty());
    assert!(errors(&mut engine_b).is_empty());
}

#[test]
fn bind_to_close_runs_in_registration_order_and_waits() {
    let directory = TempDir::new("bind");
    let source = r#"
game:BindToClose(function(reason)
    print("A-start", reason.Value)
    task.wait(1)
    print("A-end")
end)
game:BindToClose(function()
    print("B")
end)
"#;
    let mut engine = engine(&directory, source);
    let _ = lines(&mut engine);
    engine.shutdown(2);
    assert_eq!(lines(&mut engine), ["A-start 2", "B", "A-end"]);
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn bind_to_close_timeout_cancels_unfinished_callbacks() {
    let directory = TempDir::new("bind-timeout");
    let mut config = config(&directory);
    config.shutdown_timeout_secs = 30.0;
    let services = ServicesHost::new(config).expect("services");
    let source = r#"
game:BindToClose(function()
    print("C-start")
    task.wait(31)
    print("C-end")
end)
"#;
    let mut engine = engine_with_services(place(source), services);
    let _ = lines(&mut engine);
    engine.shutdown(2);
    assert_eq!(lines(&mut engine), ["C-start"]);
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn datastore_update_callback_cannot_yield_or_swallow_errors() {
    let directory = TempDir::new("update-callback");
    let source = r#"
local ds = game:GetService("DataStoreService"):GetDataStore("Callbacks")
ds:SetAsync("k", "v1")
local yielded, yieldError = pcall(function()
    return ds:UpdateAsync("k", function()
        task.wait(1)
        return "never"
    end)
end)
print("yield", yielded, yieldError)
local ok, callbackError = pcall(function()
    return ds:UpdateAsync("k", function()
        error("boom")
    end)
end)
print("error", ok, callbackError)
print("value", ds:GetAsync("k"))
"#;
    let mut engine = engine(&directory, source);
    assert_eq!(
        lines(&mut engine),
        [
            "yield false 104: UpdateAsync callback cannot yield.",
            "error false boom",
            "value v1 DataStoreKeyInfo",
        ]
    );
    engine.advance(1.0);
    assert_eq!(lines(&mut engine), Vec::<String>::new());
    assert!(errors(&mut engine).is_empty());
}

fn place_with_player(source: &str, user_id: i64) -> Dom {
    let dom = place(source);
    let root = dom.root();
    let players = root
        .get_service("Players")
        .expect("create Players")
        .expect("Players is a service");
    let player = dom.create_for_load("Player").expect("create Player");
    set(&player, "Name", Variant::String("TestPlayer".to_owned()));
    set(&player, "UserId", Variant::Int64(user_id));
    player.set_parent(Some(&players)).expect("parent Player");
    dom
}

#[test]
fn marketplace_local_product_info_and_receipt() {
    let directory = TempDir::new("marketplace");
    let catalog = directory.path.join("catalog.json");
    std::fs::write(
        &catalog,
        r#"{
            "format": 1,
            "universe_id": 1,
            "purchase_mode": "auto",
            "robux": {"1234": 500},
            "products": {
                "100": {"name": "100 Coins", "description": "Adds coins.", "price": 10, "is_for_sale": true}
            }
        }"#,
    )
    .expect("catalog");
    let mut config = config(&directory);
    config.marketplace_policy = rbx_services::marketplace::MarketplacePolicy::Local;
    config.marketplace_catalog = Some(catalog);
    let services = ServicesHost::new(config).expect("services");
    let source = r#"
local marketplace = game:GetService("MarketplaceService")
local player = game:GetService("Players").TestPlayer
local info = marketplace:GetProductInfoAsync(100, Enum.InfoType.Product)
print("info", info.Name, info.PriceInRobux, info.IsForSale, info.ProductId)
local balance = 500
marketplace.ProcessReceipt = function(receipt)
    print("receipt", receipt.PurchaseId, receipt.ProductId, receipt.CurrencyType == Enum.CurrencyType.Robux)
    return Enum.ProductPurchaseDecision.PurchaseGranted
end
local finished = false
marketplace.PromptProductPurchaseFinished:Connect(function(userId, productId, purchased)
    print("prompt-event", userId, productId, purchased)
    finished = purchased
end)
marketplace:PromptProductPurchase(player, 100)
task.wait(0.2)
print("finished", finished)
"#;
    let mut engine = engine_with_services(place_with_player(source, 1234), services);
    engine.advance(0.1);
    engine.advance(0.1);
    let lines = lines(&mut engine);
    assert_eq!(lines[0], "info 100 Coins 10 true 100");
    assert_eq!(lines[1], "prompt-event 1234 100 true");
    assert_eq!(lines[2], "receipt purchase-00000001 100 true");
    assert_eq!(lines[3], "finished true");
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn teleport_deny_policy_and_local_init_failure() {
    let directory = TempDir::new("teleport");
    let source = r#"
local teleport = game:GetService("TeleportService")
local player = game:GetService("Players").TestPlayer
local ok, err = pcall(function() return teleport:TeleportAsync(2, {player}) end)
print("deny", ok, err)
local reserved, err2 = pcall(function() return teleport:ReserveServerAsync(2) end)
print("reserve", reserved, err2)
"#;
    let services = ServicesHost::new(config(&directory)).expect("services");
    let mut engine = engine_with_services(place_with_player(source, 1234), services);
    assert_eq!(
        lines(&mut engine),
        [
            "deny false TeleportService: teleports are disabled in the local engine",
            "reserve false TeleportService: teleports are disabled in the local engine",
        ]
    );
    assert!(errors(&mut engine).is_empty());

    let manifest = directory.path.join("places.json");
    std::fs::write(
        &manifest,
        r#"{"format":1,"universe_id":1,"start_place_id":1,"places":{"2":{"file":"two.rbxl","spawns":["SpawnLocation"]}}}"#,
    )
    .expect("manifest");
    let mut config = config(&directory);
    config.teleport_policy = rbx_services::teleport::TeleportPolicy::Local;
    config.places_manifest = Some(manifest);
    let services = ServicesHost::new(config).expect("services");
    let source = r#"
local teleport = game:GetService("TeleportService")
local player = game:GetService("Players").TestPlayer
local failed = nil
teleport.TeleportInitFailed:Connect(function(failedPlayer, result, message, placeId)
    failed = tostring(result.Value) .. " " .. message .. " " .. placeId
end)
teleport:TeleportAsync(999, {player})
task.wait(0.2)
print("failed", failed)
print("present", player.Parent ~= nil)
"#;
    let mut engine = engine_with_services(place_with_player(source, 1234), services);
    engine.advance(0.1);
    engine.advance(0.1);
    let lines = lines(&mut engine);
    assert_eq!(
        lines[0],
        "failed 2 destination place is not available locally 999"
    );
    assert_eq!(lines[1], "present true");
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn global_store_is_a_distinct_object() {
    let directory = TempDir::new("global-store");
    let source = r#"
local service = game:GetService("DataStoreService")
local global = service:GetGlobalDataStore()
local explicit = service:GetDataStore("Global", "u")
print("identity", global == explicit)
global:SetAsync("k", "global")
print("explicit", explicit:GetAsync("k"))
"#;
    let mut engine = engine(&directory, source);
    assert_eq!(
        lines(&mut engine),
        ["identity false", "explicit global DataStoreKeyInfo"]
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn teleport_options_teleport_data_round_trips() {
    let directory = TempDir::new("teleport-options");
    let source = r#"
local options = Instance.new("TeleportOptions")
options:SetTeleportData({x = 1, name = "arrival"})
local data = options:GetTeleportData()
print("data", data.x, data.name)
"#;
    let mut engine = engine(&directory, source);
    assert_eq!(lines(&mut engine), ["data 1 arrival"]);
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn datastore_options_metadata_and_error_strings() {
    let directory = TempDir::new("metadata");
    let source = r#"
local ds = game:GetService("DataStoreService"):GetDataStore("Meta")
local options = Instance.new("DataStoreSetOptions")
options:SetMetadata({src = "join"})
local version = ds:SetAsync("m", "v", {456, 123, 123}, options)
local value, info = ds:GetAsync("m")
local ids = info:GetUserIds()
local metadata = info:GetMetadata()
print("meta", value, #ids, ids[1], ids[2], ids[3], metadata.src)
local readOptions = Instance.new("DataStoreGetOptions")
readOptions.UseCache = false
local fresh = ds:GetAsync("m", readOptions)
print("fresh", fresh)
local emptyOk, emptyError = pcall(function() return ds:GetAsync("") end)
print("empty", emptyOk, emptyError)
local functionOk, functionError = pcall(function() return ds:SetAsync("k", function() end) end)
print("function", functionOk, functionError)
local values = {}
values[1] = values
local cycleOk, cycleError = pcall(function() return ds:SetAsync("k", values) end)
print("cycle", cycleOk, cycleError)
"#;
    let mut engine = engine(&directory, source);
    assert_eq!(
        lines(&mut engine),
        [
            "meta v 3 456 123 123 join",
            "fresh v",
            "empty false 101: Key name can't be empty.",
            "function false 103: Can't allow function in DataStore.",
            "cycle false 104: Can't store table in DataStore.",
        ]
    );
    assert!(errors(&mut engine).is_empty());
}

#[test]
fn http_host_flag_is_a_second_gate() {
    let directory = TempDir::new("http-host");
    let mut config = config(&directory);
    config.http_enabled = true;
    let services = ServicesHost::new(config).expect("services");
    let source = r#"
local h = game:GetService("HttpService")
print("enabled", h.HttpEnabled)
local ok, err = pcall(function() return h:RequestAsync({Url = "https://example.com"}) end)
print("blocked", ok, err)
local json = h:JSONEncode({ok = true})
print("json", json)
"#;
    let mut engine = engine_with_services(place(source), services);
    assert_eq!(
        lines(&mut engine),
        [
            "enabled true",
            "blocked false HttpService: HTTP requests are disabled by the host.",
            r#"json {"ok":true}"#,
        ]
    );
    assert!(errors(&mut engine).is_empty());
}
