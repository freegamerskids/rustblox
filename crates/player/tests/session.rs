//! In-process server/client session tests.
//!
//! Each fixture builds one server tree with a `RemoteEvent` or
//! `RemoteFunction`, a server `Script` and a client `LocalScript` copied from
//! `StarterPlayerScripts`. A [`Session`] runs both script hosts over loopback
//! transports and the tests assert the observable output order.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use player::engine::{self, ServicesConfig, ServicesHost, Session};
use rbx_dom::{Dom, Instance};
use rbx_math::Color3;
use rbx_variant::{EnumValue, ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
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

/// A place with a remote in `ReplicatedStorage`, a server script and a client
/// script in `StarterPlayerScripts`.
fn place(class: &str, server_source: &str, client_source: &str) -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let storage = root
        .get_service("ReplicatedStorage")
        .expect("create ReplicatedStorage")
        .expect("ReplicatedStorage is a service");
    let remote = dom
        .new_instance_with_parent(class, Some(&storage))
        .expect("create remote");
    set(&remote, "Name", Variant::String("Remote".to_owned()));

    let server = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    make_script(&dom, &server, "Server", "Script", server_source);

    let starter_player = root
        .get_service("StarterPlayer")
        .expect("create StarterPlayer")
        .expect("StarterPlayer is a service");
    let starter_scripts = dom
        .new_instance_with_parent("StarterPlayerScripts", Some(&starter_player))
        .expect("create StarterPlayerScripts");
    make_script(
        &dom,
        &starter_scripts,
        "Client",
        "LocalScript",
        client_source,
    );
    dom
}

fn lines(session: &mut Session) -> Vec<String> {
    session
        .take_outputs()
        .into_iter()
        .map(|record| format!("[{}] {}", record.context, record.text))
        .collect()
}

/// Drains boot output and then one frame at a time, so the returned order is
/// the real execution order rather than server-then-clients grouping.
fn run_collect(session: &mut Session, frames: u64) -> Vec<String> {
    let mut lines = lines(session);
    for _ in 0..frames {
        session.advance();
        lines.extend(lines_for(session));
    }
    lines
}

fn lines_for(session: &mut Session) -> Vec<String> {
    session
        .take_outputs()
        .into_iter()
        .map(|record| format!("[{}] {}", record.context, record.text))
        .collect()
}

fn assert_no_errors(session: &mut Session) {
    let errors = session.take_errors();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    let network = session.take_network_errors();
    assert!(network.is_empty(), "unexpected network errors: {network:?}");
}

#[test]
fn remote_event_round_trip_and_player_added() {
    let dom = place(
        "RemoteEvent",
        r#"
local Players = game:GetService("Players")
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
Players.PlayerAdded:Connect(function(player)
    print("server player added", player.Name)
end)
remote.OnServerEvent:Connect(function(player, message)
    print("server got", message, player.Name)
    remote:FireClient(player, "pong:" .. message)
end)
print("server ready")
"#,
        r#"
local Players = game:GetService("Players")
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
print("client local", Players.LocalPlayer.Name)
remote.OnClientEvent:Connect(function(message)
    print("client got", message)
end)
remote:FireServer("hello")
print("client fired")
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    let output = run_collect(&mut session, 3);
    assert_eq!(
        output,
        [
            "[server] server ready",
            "[server] server player added Player1",
            "[client1] client local Player1",
            "[client1] client fired",
            "[server] server got hello Player1",
            "[client1] client got pong:hello",
        ]
    );
    assert_no_errors(&mut session);
}

#[test]
fn remote_function_round_trip() {
    let dom = place(
        "RemoteFunction",
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnServerInvoke = function(player, a, b)
    print("server invoked", a, b, player.Name)
    return a + b
end
print("server ready")
"#,
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
local result = remote:InvokeServer(2, 3)
print("client result", result)
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    let output = run_collect(&mut session, 3);
    assert_eq!(
        output,
        [
            "[server] server ready",
            "[server] server invoked 2 3 Player1",
            "[client1] client result 5",
        ]
    );
    assert_no_errors(&mut session);
}

#[test]
fn server_property_change_replicates_to_the_client() {
    let dom = place(
        "RemoteEvent",
        r#"
local part = workspace.Part
task.wait(0.5)
part.Name = "Renamed"
print("server renamed")
"#,
        r#"
local part = workspace.Part
print("before", part.Name)
task.wait(1)
print("after", part.Name)
"#,
    );
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("create Workspace")
        .expect("Workspace is a service");
    let part = dom
        .new_instance_with_parent("Part", Some(&workspace))
        .expect("create Part");
    set(&part, "Name", Variant::String("Part".to_owned()));

    let mut session = Session::new(dom, 2, DT).expect("session");
    let output = run_collect(&mut session, 70);
    assert_eq!(
        output,
        [
            "[client1] before Part",
            "[client2] before Part",
            "[server] server renamed",
            "[client1] after Renamed",
            "[client2] after Renamed",
        ]
    );
    assert_no_errors(&mut session);
}

#[test]
fn unreliable_remote_event_round_trip() {
    let dom = place(
        "UnreliableRemoteEvent",
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnServerEvent:Connect(function(player, message)
    print("server unreliable", message)
    remote:FireAllClients("back:" .. message)
end)
print("server ready")
"#,
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnClientEvent:Connect(function(message)
    print("client unreliable", message)
end)
remote:FireServer("u")
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    let output = run_collect(&mut session, 3);
    assert_eq!(
        output,
        [
            "[server] server ready",
            "[server] server unreliable u",
            "[client1] client unreliable back:u",
        ]
    );
    assert_no_errors(&mut session);
}

#[test]
fn tables_enum_items_and_datatypes_cross() {
    let dom = place(
        "RemoteEvent",
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnServerEvent:Connect(function(player, data, vector, kind)
    print("server types", typeof(data), data.name, data[1], typeof(vector), vector.X,
        typeof(kind), kind.Name, data["function"])
    remote:FireClient(player, { sum = data[1] + data[2], label = "ok" },
        Vector3.new(4, 5, 6))
end)
print("server ready")
"#,
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnClientEvent:Connect(function(data, vector)
    print("client reply", data.sum, data.label, vector.Y)
end)
remote:FireServer({ 1, 2, name = "t", [print] = "fn" }, Vector3.new(1.5, 2.5, 3.5),
    Enum.Material.Plastic)
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    let output = run_collect(&mut session, 3);
    assert_eq!(
        output,
        [
            "[server] server ready",
            "[server] server types table t 1 Vector3 1.5 EnumItem Plastic fn",
            "[client1] client reply 3 ok 5",
        ]
    );
    assert_no_errors(&mut session);
}

#[test]
fn remote_function_callback_may_yield() {
    let dom = place(
        "RemoteFunction",
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnServerInvoke = function(player, value)
    task.wait(0.1)
    return value * 2
end
print("server ready")
"#,
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
print("client result", remote:InvokeServer(21))
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    let output = run_collect(&mut session, 12);
    assert_eq!(
        output,
        ["[server] server ready", "[client1] client result 42"]
    );
    assert_no_errors(&mut session);
}

#[test]
fn server_can_invoke_a_client_function() {
    let dom = place(
        "RemoteFunction",
        r#"
local Players = game:GetService("Players")
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
local player
Players.PlayerAdded:Connect(function(joined)
    player = joined
end)
task.wait(0.1)
print("server result", remote:InvokeClient(player, 7))
"#,
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnClientInvoke = function(value)
    print("client invoked", value)
    return value * 2
end
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    let output = run_collect(&mut session, 12);
    assert_eq!(
        output,
        ["[client1] client invoked 7", "[server] server result 14",]
    );
    assert_no_errors(&mut session);
}

#[test]
fn replicated_first_local_script_starts() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let first = root
        .get_service("ReplicatedFirst")
        .expect("create ReplicatedFirst")
        .expect("ReplicatedFirst is a service");
    make_script(
        &dom,
        &first,
        "Boot",
        "LocalScript",
        "print(\"replicated first\")\n",
    );
    let server = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    make_script(
        &dom,
        &server,
        "Server",
        "Script",
        "print(\"server ready\")\n",
    );

    let mut session = Session::new(dom, 1, DT).expect("session");
    let output = run_collect(&mut session, 1);
    assert_eq!(
        output,
        ["[server] server ready", "[client1] replicated first"]
    );
    assert_no_errors(&mut session);
}

#[test]
fn player_removing_fires_on_disconnect() {
    let dom = place(
        "RemoteEvent",
        r#"
local Players = game:GetService("Players")
Players.PlayerRemoving:Connect(function(player, reason)
    print("removing", player.Name, reason.Name)
end)
Players.ChildRemoved:Connect(function(child)
    print("child removed", child.Name)
end)
print("server ready")
"#,
        "print(\"client ready\")\n",
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    let mut output = run_collect(&mut session, 1);
    session.disconnect_clients().expect("disconnect");
    session.advance();
    output.extend(lines_for(&mut session));
    assert_eq!(
        output,
        [
            "[server] server ready",
            "[client1] client ready",
            "[server] removing Player1 Unknown",
            "[server] child removed Player1",
        ]
    );
    assert_no_errors(&mut session);
}

/// A uniquely named temporary place file, removed on drop.
struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustblox-session-{}-{id}.rbxlx",
            std::process::id()
        ));
        Self { path }
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[test]
fn cli_session_prefixes_each_context() {
    let dom = place(
        "RemoteEvent",
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnServerEvent:Connect(function(player, message)
    print("server got", message)
    remote:FireClient(player, "pong")
end)
print("server ready")
"#,
        r#"
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = ReplicatedStorage.Remote
remote.OnClientEvent:Connect(function(message)
    print("client got", message)
end)
remote:FireServer("hello")
"#,
    );
    let roots = dom.root().children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export place");
    let mut bytes = Vec::new();
    rbx_formats::xml::write(&tree, &mut bytes).expect("write place");
    let file = TempFile::new();
    std::fs::write(&file.path, &bytes).expect("write temporary place");

    let output = Command::new(env!("CARGO_BIN_EXE_player"))
        .args([
            "session",
            file.path.to_str().expect("path"),
            "--clients",
            "1",
            "--frames",
            "3",
        ])
        .output()
        .expect("spawn player");
    assert!(
        output.status.success(),
        "player session failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<String> = String::from_utf8(output.stdout)
        .expect("stdout is UTF-8")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines,
        [
            "[server] server ready",
            "[server] server got hello",
            "[client1] client got pong",
        ]
    );
}

#[test]
fn cli_session_runs_two_clients_over_loopback_udp() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let server = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    make_script(
        &dom,
        &server,
        "Server",
        "Script",
        "print(\"players\", #game:GetService(\"Players\"):GetChildren())\n",
    );
    let roots = root.children();
    let tree = rbx_formats::dom::dom_to_tree(&roots).expect("export place");
    let mut bytes = Vec::new();
    rbx_formats::xml::write(&tree, &mut bytes).expect("write place");
    let file = TempFile::new();
    std::fs::write(&file.path, &bytes).expect("write temporary place");

    let output = Command::new(env!("CARGO_BIN_EXE_player"))
        .args([
            "session",
            file.path.to_str().expect("path"),
            "--clients",
            "2",
            "--frames",
            "1",
        ])
        .output()
        .expect("spawn player");
    assert!(
        output.status.success(),
        "player session failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<String> = String::from_utf8(output.stdout)
        .expect("stdout is UTF-8")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(lines, ["[server] players 2"]);
}

/// A uniquely named temporary data root, removed on drop.
struct TempRoot {
    path: PathBuf,
}

impl TempRoot {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustblox-session-services-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("temp root");
        Self { path }
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn visual_color_and_shape_reach_the_client_after_join() {
    let dom = place(
        "RemoteEvent",
        r#"
local part = workspace.VisualPart
print("server initial", string.format("%.3f", part.Color.R), part.Shape.Name)
task.wait(0.2)
part.Color = Color3.new(0.9, 0.1, 0.2)
part.Shape = Enum.PartType.Wedge
print("server changed")
"#,
        r#"
local part = workspace.VisualPart
print("client initial", string.format("%.3f", part.Color.R), part.Shape.Name)
task.wait(0.4)
print("client changed", string.format("%.3f", part.Color.R), part.Shape.Name)
"#,
    );
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("create Workspace")
        .expect("Workspace is a service");
    let part = dom
        .new_instance_with_parent("Part", Some(&workspace))
        .expect("create Part");
    set(&part, "Name", Variant::String("VisualPart".to_owned()));
    set(&part, "Color", Variant::Color3(Color3::new(0.2, 0.4, 0.6)));
    // 1 is `Enum.PartType.Block`.
    set(&part, "Shape", Variant::Enum(EnumValue(1)));

    let mut session = Session::new(dom, 1, DT).expect("session");
    let output = run_collect(&mut session, 60);
    assert_no_errors(&mut session);

    // `Color` and `Shape` are `NotReplicated`, so they cannot travel in the
    // join or state records; seeing both values proves the specialised
    // `0x03` channel carried the initial state and the post-join change.
    assert!(
        output
            .iter()
            .any(|line| line == "[client1] client initial 0.200 Block"),
        "initial colour and shape missing: {output:?}"
    );
    assert!(
        output
            .iter()
            .any(|line| line == "[client1] client changed 0.900 Wedge"),
        "changed colour and shape missing: {output:?}"
    );
    assert!(
        output.iter().any(|line| line == "[server] server changed"),
        "server script did not run: {output:?}"
    );
}

#[test]
fn session_installs_services_before_server_boot() {
    let root = TempRoot::new();
    let dom = place(
        "RemoteEvent",
        r#"
local ds = game:GetService("DataStoreService"):GetDataStore("Boot")
local version = ds:SetAsync("k", "v")
local value = ds:GetAsync("k")
print("boot", version, value)
"#,
        "",
    );
    let config = ServicesConfig {
        data_dir: root.path.join("data"),
        test_mode: true,
        ..ServicesConfig::default()
    };
    let services = ServicesHost::new(config).expect("services");
    let mut session = Session::with_content_and_setup(dom, 1, DT, None, |server| {
        server.install_services(services);
    })
    .expect("session");
    let output = run_collect(&mut session, 0);
    assert!(
        output
            .iter()
            .any(|line| { line == "[server] boot v0000000000000001-1735689600000 v" }),
        "boot output missing: {output:?}"
    );
    assert_no_errors(&mut session);
}

#[test]
fn text_chat_defaults_and_client_send_reach_the_server() {
    let dom = place(
        "RemoteEvent",
        r#"
local service = game:GetService("TextChatService")
local general = service:FindFirstChild("RBXGeneral")
local system = service:FindFirstChild("RBXSystem")
print("server channels", general ~= nil, system ~= nil)
general.MessageReceived:Connect(function(message)
    print("server received", message.Text, message.Status.Name)
end)
"#,
        r#"
local service = game:GetService("TextChatService")
local general = service:WaitForChild("RBXGeneral", 5)
print("client channel", general ~= nil)
task.wait(1)
local message = general:SendAsync("hello from the client")
print("client sent", message.Text, message.Status.Name)
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    for _ in 0..120 {
        session.advance();
    }
    let lines = lines(&mut session);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("server channels true true")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("server received hello from the client Success")),
        "{lines:?}"
    );
}

/// The server owns the default text-chat channels and creates them at boot,
/// before any script fetches `TextChatService`, so the client replica receives
/// them with the join snapshot. `ExperienceChatMain` waits for `RBXGeneral`
/// before it mounts its UI.
#[test]
fn text_chat_default_channels_replicate_at_boot() {
    let dom = place(
        "RemoteEvent",
        "",
        r#"
local service = game:GetService("TextChatService")
local general = service:WaitForChild("RBXGeneral", 5)
print(
    "client channel at boot",
    general ~= nil,
    service.ChatVersion == Enum.ChatVersion.TextChatService
)
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    for _ in 0..360 {
        session.advance();
    }
    let lines = lines(&mut session);
    assert!(
        lines
            .iter()
            .any(|line| line == "[client1] client channel at boot true true"),
        "{lines:?}"
    );
}

#[test]
fn humanoid_equip_tool_moves_the_tool_and_raises_events() {
    let dom = place(
        "RemoteEvent",
        r#"
local character = Instance.new("Model")
character.Name = "Rig"
character.Parent = workspace
local humanoid = Instance.new("Humanoid")
humanoid.Parent = character
local tool = Instance.new("Tool")
tool.Name = "Sword"
tool.Parent = workspace
tool.Equipped:Connect(function() print("tool equipped") end)
humanoid:EquipTool(tool)
print("tool parent is character", tool.Parent == character)
humanoid:UnequipTools()
print("tool unequipped", tool.Parent ~= character)
"#,
        "",
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    for _ in 0..5 {
        session.advance();
    }
    let lines = lines(&mut session);
    assert!(
        lines.iter().any(|line| line == "[server] tool equipped"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line == "[server] tool parent is character true"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line == "[server] tool unequipped true"),
        "{lines:?}"
    );
}

#[test]
fn later_server_leaderstats_replicate_incrementally_to_the_client() {
    let dom = place(
        "RemoteEvent",
        r#"
game:GetService("Players").PlayerAdded:Connect(function(player)
    task.wait(0.5)
    local stats = Instance.new("Folder")
    stats.Name = "leaderstats"
    stats.Parent = player
    local coins = Instance.new("IntValue")
    coins.Name = "Coins"
    coins.Value = 42
    coins.Parent = stats
end)
"#,
        r#"
local players = game:GetService("Players")
local player = players.LocalPlayer
for _ = 1, 20 do
    local stats = player:FindFirstChild("leaderstats")
    if stats and stats:FindFirstChild("Coins") then
        print("client stats", stats.Coins.Value)
        return
    end
    task.wait(0.5)
end
print("client stats missing")
"#,
    );
    let mut session = Session::new(dom, 1, DT).expect("session");
    for _ in 0..300 {
        session.advance();
    }
    let lines = lines(&mut session);
    assert!(
        lines.iter().any(|line| line == "[client1] client stats 42"),
        "{lines:?}"
    );
}

#[test]
fn the_join_snapshot_carries_the_terrain_voxel_blobs() {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("workspace")
        .expect("Workspace service");
    let mut terrain = rbx_terrain::Terrain::new();
    terrain
        .fill_block(
            rbx_math::CFrame::new(0.0, -2.0, 0.0),
            rbx_math::Vector3::new(32.0, 4.0, 32.0),
            rbx_terrain::Material::Grass,
        )
        .expect("terrain fill");
    let serialized = terrain.to_serialized();
    assert!(!serialized.smooth_grid.is_empty());
    let instance = dom
        .new_instance_with_parent("Terrain", Some(&workspace))
        .expect("Terrain instance");
    set(
        &instance,
        "SmoothGrid",
        Variant::BinaryString(serialized.smooth_grid),
    );
    set(
        &instance,
        "PhysicsGrid",
        Variant::BinaryString(serialized.physics_grid),
    );
    set(
        &instance,
        "MaterialColors",
        Variant::BinaryString(serialized.material_colors),
    );

    let mut session = Session::new(dom, 1, DT).expect("session");
    session.run(2);
    let client = session.client(0).expect("client engine");
    let terrain = client.terrain();
    let draws = terrain.borrow_mut().render_draws().len();
    assert!(
        draws > 0,
        "the client received no terrain chunks in the join snapshot"
    );
}
