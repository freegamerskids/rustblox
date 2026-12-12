//! The default `RbxCharacterSounds` script plays Roblox's own character sounds
//! headlessly.
//!
//! The default audio tests use synthetic PCM and a synthetic PlayerScripts
//! tree. This one is ignored because it needs the git-ignored Roblox
//! `PlayerScripts` source and an unpacked `content-sounds.zip`. It installs the
//! real script, walks and jumps a character, and checks the sound instances
//! through the script surface plus the rendered stereo mix. No file or sound
//! device is written or opened.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use player::engine::{self, Session};
use rbx_dom::{Dom, Instance};
use rbx_input::{HostButtonState, HostEvent, HostKey};
use rbx_math::{CFrame, Vector3};
use rbx_variant::{ProtectedString, Variant};

const DT: f64 = 1.0 / 240.0;
const CACHE_VERSION: &str = "0.750.0.7502041";

/// Reports the character sounds' script-visible state once per second.
const PROBE: &str = r#"
local Players = game:GetService("Players")
local RunService = game:GetService("RunService")

local player = Players.LocalPlayer
local character = player.Character
if not character then
    character = player.CharacterAdded:Wait()
end
local root = character:WaitForChild("HumanoidRootPart")
local running = root:WaitForChild("Running")
local jumping = root:WaitForChild("Jumping")
local frames = 0
RunService.Heartbeat:Connect(function()
    frames += 1
    if frames % 60 == 0 then
        print("char-sound", running.IsLoaded, running.IsPlaying, running.TimePosition, jumping.IsPlaying)
    end
end)
"#;

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

fn service(dom: &Dom, class: &str) -> Instance {
    dom.root()
        .get_service(class)
        .unwrap_or_else(|error| panic!("create {class}: {error}"))
        .unwrap_or_else(|| panic!("{class} is a service"))
}

fn cache_root() -> PathBuf {
    std::env::var_os("RBX_CORESCRIPTS_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../rbx-corescripts-cache")
                .join(CACHE_VERSION)
        })
}

fn player_scripts_root() -> PathBuf {
    std::env::var_os("RBX_PLAYER_SCRIPTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| cache_root().join("source/PlayerScripts"))
}

/// A place with a floor, spawn point and `StarterPlayer`.
fn base_place() -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let workspace = service(&dom, "Workspace");
    let floor = dom.create_for_load("Part").expect("floor");
    set(&floor, "Name", Variant::String("Floor".to_owned()));
    set(&floor, "Anchored", Variant::Bool(true));
    set(
        &floor,
        "Size",
        Variant::Vector3(Vector3::new(500.0, 1.0, 500.0)),
    );
    set(
        &floor,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, -0.5, 0.0)),
    );
    floor.set_parent(Some(&workspace)).expect("parent floor");
    let spawn = dom.create_for_load("SpawnLocation").expect("spawn");
    set(&spawn, "Name", Variant::String("Spawn".to_owned()));
    set(&spawn, "Neutral", Variant::Bool(true));
    set(
        &spawn,
        "Size",
        Variant::Vector3(Vector3::new(1.0, 1.0, 1.0)),
    );
    set(
        &spawn,
        "CFrame",
        Variant::CFrame(CFrame::new(0.0, 0.5, 0.0)),
    );
    spawn.set_parent(Some(&workspace)).expect("parent spawn");
    let _ = service(&dom, "StarterPlayer");
    dom
}

fn character_of(dom: &Dom, name: &str) -> Instance {
    let players = service(dom, "Players");
    let player = players
        .find_first_child(name, false)
        .unwrap_or_else(|| panic!("{name} is not in Players"));
    match player.get_property("Character") {
        Some(Variant::Ref(Some(referent))) => dom.instance(referent).expect("live character"),
        other => panic!("{name}.Character = {other:?}"),
    }
}

fn add_probe(dom: &Dom) {
    let starter = service(dom, "StarterPlayer");
    let scripts = starter
        .find_first_child_of_class("StarterPlayerScripts")
        .expect("the PlayerScripts template created StarterPlayerScripts");
    let probe = dom.create_for_load("LocalScript").expect("probe");
    set(&probe, "Name", Variant::String("SoundProbe".to_owned()));
    set(
        &probe,
        "Source",
        Variant::ProtectedString(ProtectedString(PROBE.to_owned())),
    );
    set(&probe, "Disabled", Variant::Bool(false));
    probe.set_parent(Some(&scripts)).expect("parent probe");
}

fn key(state: HostButtonState, physical: HostKey) -> HostEvent {
    HostEvent::Key {
        physical,
        state,
        repeat: false,
    }
}

/// Drains the probe's output as whitespace-separated fields.
fn probe_lines(session: &mut Session) -> Vec<Vec<String>> {
    session
        .take_outputs()
        .into_iter()
        .map(|output| output.text.split_whitespace().map(str::to_owned).collect())
        .collect()
}

fn of_kind(lines: &[Vec<String>], kind: &str) -> Vec<Vec<String>> {
    lines
        .iter()
        .filter(|fields| fields.first().is_some_and(|first| first == kind))
        .cloned()
        .collect()
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
}

#[test]
#[ignore = "needs Roblox PlayerScripts source and content-sounds.zip"]
fn the_sound_content_package_resolves() {
    let content_root = cache_root().join("content");
    let config =
        engine::ContentConfig::resolve(Path::new("x.rbxlx"), Some(content_root)).expect("config");
    let mut host = engine::ContentHost::new(&config).expect("content host");
    let asset = "rbxasset://sounds/action_footsteps_plastic.mp3";
    assert!(host.ensure_sound(asset).is_none(), "not decoded yet");
    host.provider().step();
    let decoded = host.ensure_sound(asset).expect("decoded");
    assert!(
        decoded.duration() > 1.0,
        "the decoded footstep asset has its real length"
    );
}

#[test]
#[ignore = "needs Roblox PlayerScripts source and content-sounds.zip"]
fn the_real_character_sounds_play_for_running_and_jumping() {
    let source_root = player_scripts_root();
    let source = rbx_coregui::player_scripts::load(&source_root)
        .unwrap_or_else(|error| panic!("load {}: {error}", source_root.display()));
    let content_root = cache_root().join("content");
    assert!(
        content_root
            .join("sounds/action_footsteps_plastic.mp3")
            .is_file(),
        "the content-sounds cache is unpacked at {}",
        content_root.display()
    );

    let dom = base_place();
    engine::install_player_scripts_template(&dom, Some(&source)).expect("install PlayerScripts");
    add_probe(&dom);
    let config =
        engine::ContentConfig::resolve(Path::new("character-sounds.rbxlx"), Some(content_root))
            .expect("content config");
    let content = Rc::new(RefCell::new(
        engine::ContentHost::new(&config).expect("content host"),
    ));
    let mut session = Session::with_content(dom, 1, DT, Some(content)).expect("session");
    session
        .client_mut(0)
        .expect("client")
        .set_client_size(rbx_math::Vector2::new(1280.0, 720.0))
        .expect("client size");
    session.run(240);

    let idle = of_kind(&probe_lines(&mut session), "char-sound");
    assert!(
        idle.iter()
            .any(|line| line.get(1).is_some_and(|loaded| loaded == "true")),
        "the Running sound asset resolves and loads; lines {idle:?}"
    );
    let client_dom = session.client(0).expect("client").context().dom().clone();
    let character = character_of(&client_dom, "Player1");
    let root_part = character
        .find_first_child("HumanoidRootPart", false)
        .expect("HumanoidRootPart");
    let running = root_part
        .find_first_child("Running", false)
        .expect("the Running sound");
    match running.get_property("SoundId") {
        Some(Variant::ContentId(id)) => assert!(
            id.0.ends_with("/sounds/action_footsteps_plastic.mp3"),
            "the default script requested its documented footstep asset, got {}",
            id.0
        ),
        other => panic!("Running.SoundId = {other:?}"),
    }

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::KeyW)]);
    session.run(240);
    let errors = session.take_errors();
    assert!(errors.is_empty(), "character sounds raised: {errors:#?}");
    let lines = probe_lines(&mut session);
    let walking = of_kind(&lines, "char-sound");
    let played = walking.iter().any(|line| {
        line.get(1).is_some_and(|loaded| loaded == "true")
            && line.get(2).is_some_and(|playing| playing == "true")
            && line
                .get(3)
                .and_then(|position| position.parse::<f64>().ok())
                .is_some_and(|position| position > 0.0)
    });
    assert!(
        played,
        "walking loads, plays and advances the Running sound; lines {lines:?}"
    );
    let mix = session
        .client_mut(0)
        .expect("client")
        .render_audio_stereo(48_000);
    let peak = mix
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(
        peak > 5.0e-4,
        "the character sound reaches the stereo mix, peak {peak} rms {} lines {lines:?}",
        rms(&mix)
    );

    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Up, HostKey::KeyW)]);
    session
        .client_mut(0)
        .expect("client")
        .push_input(vec![key(HostButtonState::Down, HostKey::Space)]);
    // The jump is pressed and released one frame later by the controls.
    session.run(240);
    let jumping = of_kind(&probe_lines(&mut session), "char-sound");
    assert!(
        jumping
            .iter()
            .any(|line| line.get(4).is_some_and(|playing| playing == "true")),
        "jumping plays the Jumping sound; lines {jumping:?}"
    );

    let errors = session.take_errors();
    assert!(errors.is_empty(), "character sounds raised: {errors:#?}");
}
