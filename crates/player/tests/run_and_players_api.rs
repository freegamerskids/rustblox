//! `RunService` context queries and render-step binding order, plus the
//! `Players` query methods over a live in-process session.

use player::engine::{Engine, PlaceClasses, Session};
use rbx_dom::Dom;
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn set(instance: &rbx_dom::Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn make_script(
    dom: &Dom,
    parent: &rbx_dom::Instance,
    name: &str,
    class: &str,
    source: &str,
) -> rbx_dom::Instance {
    let script = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    script.set_name(name).expect("script name");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    script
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
    make_script(&dom, &player_scripts, "Client", "LocalScript", source);
    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    engine
}

fn server(source: &str) -> Engine {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    make_script(&dom, &service, "Server", "Script", source);
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("server engine");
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
fn client_render_step_bindings_run_in_priority_order_before_render_stepped() {
    let mut engine = client(
        r#"
local RunService = game:GetService("RunService")
print("client-context", RunService:IsClient(), RunService:IsServer(), RunService:IsStudio())
local order = {}
RunService:BindToRenderStep("late", Enum.RenderPriority.Last.Value, function()
    table.insert(order, "last")
end)
RunService:BindToRenderStep("early", 10, function()
    table.insert(order, "early")
end)
RunService.RenderStepped:Connect(function(delta)
    table.insert(order, "render")
    print("render-order", table.concat(order, ","), delta > 0)
    RunService:UnbindFromRenderStep("early")
    order = {}
end)
"#,
    );
    engine.advance(DT);
    engine.advance(DT);

    let output = lines(&mut engine);
    expect(
        &output,
        &[
            "client-context true false false",
            "render-order early,last,render true",
            "render-order last,render true",
        ],
    );
    let first = output
        .iter()
        .position(|line| line == "render-order early,last,render true")
        .expect("first rendered frame");
    let second = output
        .iter()
        .position(|line| line == "render-order last,render true")
        .expect("frame after unbinding");
    assert!(first < second, "the first frame precedes the second");
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn server_reports_is_server_and_refuses_render_step_bindings() {
    let mut engine = server(
        r#"
local RunService = game:GetService("RunService")
print("server-context", RunService:IsServer(), RunService:IsClient(), RunService:IsStudio())
local ok = pcall(function()
    RunService:BindToRenderStep("server", 0, function() end)
end)
print("server-bind", not ok)
"#,
    );
    engine.advance(DT);

    let output = lines(&mut engine);
    expect(
        &output,
        &["server-context true false false", "server-bind true"],
    );
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
}

#[test]
fn players_get_players_is_live_and_ordered_by_join() {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    make_script(
        &dom,
        &service,
        "Server",
        "Script",
        r#"
local Players = game:GetService("Players")
local function list()
    local names = {}
    for _, player in Players:GetPlayers() do
        table.insert(names, player.Name)
    end
    return #names .. ":" .. table.concat(names, ",")
end
print("players-boot", list())
Players.PlayerAdded:Connect(function(player)
    print("players-added", player.Name, list())
    print("players-by-id", Players:GetPlayerByUserId(player.UserId) == player)
    print("players-by-char-nil", Players:GetPlayerFromCharacter(nil) == nil)
    local model = Instance.new("Model")
    player.Character = model
    print("players-by-char", Players:GetPlayerFromCharacter(model) == player)
end)
Players.PlayerRemoving:Connect(function(player)
    print("players-removing", player.Name)
end)
while true do
    task.wait(0.1)
    print("players-final", list())
end
"#,
    );

    let mut session = Session::new(dom, 2, DT).expect("session");
    for _ in 0..10 {
        session.advance();
    }
    let output: Vec<String> = session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect();
    expect(
        &output,
        &[
            "players-boot 2:Player1,Player2",
            "players-added Player1 2:Player1,Player2",
            "players-added Player2 2:Player1,Player2",
            "players-by-id true",
            "players-by-char-nil true",
            "players-by-char true",
        ],
    );
    assert!(
        !output.iter().any(|line| line == "players-final 0:"),
        "the players are still connected: {output:?}"
    );
    let added_one = output
        .iter()
        .position(|line| line == "players-added Player1 2:Player1,Player2")
        .expect("first join");
    let added_two = output
        .iter()
        .position(|line| line == "players-added Player2 2:Player1,Player2")
        .expect("second join");
    assert!(added_one < added_two, "PlayerAdded follows join order");

    session.disconnect_clients().expect("disconnect");
    for _ in 0..10 {
        session.advance();
    }
    let removed: Vec<String> = session
        .take_outputs()
        .into_iter()
        .map(|record| record.text)
        .collect();
    expect(
        &removed,
        &[
            "players-removing Player1",
            "players-removing Player2",
            "players-final 0:",
        ],
    );
    let errors = session.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    let network_errors = session.take_network_errors();
    assert!(network_errors.is_empty(), "{network_errors:?}");
}
