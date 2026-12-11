//! `UserInputService` device capabilities on the desktop host and the touch
//! profile, including a touch contact that arrives after boot.

use player::engine::{Engine, PlaceClasses};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostEvent, HostTouchPhase};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    instance.set_name(name).expect("name");
    instance
}

fn client_with_script(source: &str) -> Engine {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts parentable");
    let script = make(&dom, "LocalScript", &player_scripts, "Client");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("script source");
    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine
        .set_client_size(rbx_math::Vector2::new(1280.0, 720.0))
        .expect("client size");
    engine
}

fn output(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

#[test]
fn desktop_profile_has_no_touch_or_vr() {
    let mut engine = client_with_script(
        r#"
task.wait()
local user_input = game:GetService("UserInputService")
print("caps", user_input.MouseEnabled, user_input.KeyboardEnabled,
    user_input.TouchEnabled, user_input.GamepadEnabled, user_input.VREnabled)
print("tenfoot", game:GetService("GuiService"):IsTenFootInterface())
"#,
    );
    engine.boot();
    for _ in 0..3 {
        engine.advance(DT);
    }
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let output = output(&mut engine);
    assert!(
        output
            .iter()
            .any(|line| line == "caps true true false false false"),
        "{output:?}"
    );
    assert!(!engine.touchscreen_capability());
    assert!(
        output.iter().any(|line| line == "tenfoot false"),
        "{output:?}"
    );
}

#[test]
fn touch_profile_reports_touch_from_boot() {
    let mut engine = client_with_script(
        r#"
task.wait()
local user_input = game:GetService("UserInputService")
print("caps", user_input.MouseEnabled, user_input.KeyboardEnabled,
    user_input.TouchEnabled, user_input.GamepadEnabled, user_input.VREnabled)
"#,
    );
    engine.set_touchscreen_capability(true);
    assert!(engine.touchscreen_capability());
    engine.boot();
    for _ in 0..3 {
        engine.advance(DT);
    }
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let output = output(&mut engine);
    assert!(
        output
            .iter()
            .any(|line| line == "caps true true true false false"),
        "{output:?}"
    );
}

#[test]
fn a_late_touch_upgrades_the_profile_and_fires_changes() {
    let mut engine = client_with_script(
        r#"
task.wait()
local user_input = game:GetService("UserInputService")
user_input:GetPropertyChangedSignal("TouchEnabled"):Connect(function()
    print("touch-enabled")
end)
user_input.LastInputTypeChanged:Connect(function(input_type)
    print("last-type", input_type == Enum.UserInputType.Touch)
end)
task.wait(0.5)
print("late", user_input.TouchEnabled)
"#,
    );
    engine.boot();
    for _ in 0..4 {
        engine.advance(DT);
    }
    engine.push_input_event(HostEvent::Touch {
        id: 1,
        phase: HostTouchPhase::Start,
        x: 100.0,
        y: 100.0,
    });
    for _ in 0..40 {
        engine.advance(DT);
    }
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let output = output(&mut engine);
    assert!(
        output.iter().any(|line| line == "touch-enabled"),
        "{output:?}"
    );
    assert!(engine.touchscreen_capability());
    assert!(
        output.iter().any(|line| line == "last-type true"),
        "{output:?}"
    );
    assert!(output.iter().any(|line| line == "late true"), "{output:?}");
}
