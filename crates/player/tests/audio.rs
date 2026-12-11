//! End-to-end audio tests through the script host.
//!
//! Every fixture installs an in-memory [`SoundAssetResolver`] that returns
//! synthetic PCM. No test reads the network, a file or an audio device, and no
//! fixture contains a Roblox asset.

use std::rc::Rc;

use player::engine::{self, Engine};
use rbx_dom::{Dom, Instance};
use rbx_script::{ScriptContextKind, SoundAsset, SoundAssetResolver};
use rbx_variant::{ProtectedString, Variant};

/// The frame delta used by every test. It is exactly representable in binary,
/// so playback positions land on exact asset boundaries.
const DT: f64 = 1.0 / 64.0;

/// A deterministic in-memory content provider.
struct TestResolver;

impl SoundAssetResolver for TestResolver {
    fn resolve(&self, asset: &str) -> Option<SoundAsset> {
        match asset {
            // One second of a constant full-scale signal.
            "rbxassetid://constant" => SoundAsset::mono(48_000, vec![1.0; 48_000]),
            // Half a second, 24,000 frames, so playback ends after exactly 32
            // frames of DT.
            "rbxassetid://half" => SoundAsset::mono(48_000, sine(48_000, 440.0, 24_000)),
            // One eighth of a second, 6,000 frames: a loop every 8 frames.
            "rbxassetid://eighth" => SoundAsset::mono(48_000, sine(48_000, 440.0, 6_000)),
            _ => None,
        }
    }
}

fn sine(sample_rate: u32, frequency: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|frame| {
            let time = frame as f64 / f64::from(sample_rate);
            (std::f64::consts::TAU * frequency * time).sin() as f32
        })
        .collect()
}

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property} on {}: {error}", instance.name()));
}

/// Builds a `DataModel` with one `Script` under `ServerScriptService`.
fn place(source: &str) -> Dom {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    let script = dom
        .new_instance_with_parent("Script", Some(&service))
        .expect("create Script");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    );
    dom
}

fn booted(source: &str) -> Engine {
    let mut engine = Engine::new(place(source), ScriptContextKind::Server).expect("engine");
    engine.set_sound_resolver(Rc::new(TestResolver));
    engine.boot();
    engine
}

/// Boots one server script with core identity.
///
/// The roll-off gain and audio-wiring probes read core-only members, as the
/// engine's own core UI does.
fn booted_core(source: &str) -> Engine {
    let dom = place(source);
    let script = dom
        .root()
        .find_first_child_which_is_a("Script", true)
        .expect("script");
    let mut engine = Engine::new(dom, ScriptContextKind::Server).expect("engine");
    engine.context_mut().mark_core_script(&script);
    engine.set_sound_resolver(Rc::new(TestResolver));
    engine.boot();
    engine
}

fn take_lines(engine: &mut Engine) -> Vec<String> {
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

fn assert_no_errors(engine: &mut Engine) {
    let errors = engine.take_errors();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
}

/// Advances one frame at a time and returns the lines of each frame.
fn frame_lines(engine: &mut Engine, frames: usize) -> Vec<Vec<String>> {
    let mut lines = vec![take_lines(engine)];
    for _ in 0..frames {
        engine.advance(DT);
        lines.push(take_lines(engine));
    }
    lines
}

fn frame_with(lines: &[Vec<String>], needle: &str) -> Option<usize> {
    lines
        .iter()
        .position(|frame| frame.iter().any(|line| line.contains(needle)))
}

#[test]
fn ended_fires_on_the_frame_the_buffer_ends() {
    let mut engine = booted(
        r#"
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://half"
sound.Parent = workspace
sound.Ended:Connect(function(id)
    print("ended", id)
end)
sound:Play()
"#,
    );
    let lines = frame_lines(&mut engine, 40);
    let frame = frame_with(&lines, "ended rbxassetid://half")
        .expect("Ended must fire for a known-length synthetic buffer");
    // Half a second at 1/64 s per frame is exactly 32 mixer frames; boot does
    // not advance the mixer.
    assert_eq!(frame, 32, "Ended must fire on frame 32, got {frame}");
    assert_no_errors(&mut engine);
}

#[test]
fn looping_fires_did_loop_each_wrap() {
    let mut engine = booted(
        r#"
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://eighth"
sound.Looped = true
sound.Parent = workspace
sound.DidLoop:Connect(function(id, count)
    print("loop", count)
end)
sound:Play()
"#,
    );
    let lines = frame_lines(&mut engine, 20);
    assert_eq!(frame_with(&lines, "loop 1"), Some(8), "first wrap");
    assert_eq!(frame_with(&lines, "loop 2"), Some(16), "second wrap");
    assert!(
        frame_with(&lines, "ended").is_none(),
        "a looped sound never ends"
    );
    assert_no_errors(&mut engine);
}

#[test]
fn sound_group_volume_chain_composes_in_the_mix() {
    let mut engine = booted(
        r#"
local root = Instance.new("SoundGroup")
root.Volume = 2
root.Parent = workspace

local inner = Instance.new("SoundGroup")
inner.Volume = 0.5
inner.Parent = root

local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://constant"
sound.Volume = 0.5
sound.SoundGroup = inner
sound.Parent = workspace
sound:Play()
"#,
    );
    engine.advance(DT);
    engine.advance(DT);
    let mix = engine.render_audio(1);
    // 0.5 (sound) * 0.5 (inner) * 2 (root) = 0.5, times a full-scale source.
    assert!(
        (mix[0] - 0.5).abs() < 1e-5,
        "expected the composed group volume, got {}",
        mix[0]
    );
    assert_no_errors(&mut engine);
}

#[test]
fn legacy_rolloff_matches_the_spec_vector_in_the_mix() {
    let mut engine = booted_core(
        r#"
local camera = Instance.new("Camera")
camera.CFrame = CFrame.new(0, 0, 0)
camera.Parent = workspace
workspace.CurrentCamera = camera

local part = Instance.new("Part")
part.CFrame = CFrame.new(20, 0, 0)
part.Parent = workspace

local attachment = Instance.new("Attachment")
attachment.CFrame = CFrame.new(5, 0, 0)
attachment.Parent = part

local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://constant"
sound.Volume = 1
sound.RollOffMinDistance = 10
sound.RollOffMaxDistance = 100
sound.Parent = attachment

local gain = sound.RollOffGain
if math.abs(gain - 0.4) < 1e-6 then
    print("gain ok")
else
    print("gain wrong", gain)
end
sound:Play()
"#,
    );
    let lines = take_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line == "gain ok"),
        "expected RollOffGain 0.4 at 25 studs through an Attachment: {lines:?}"
    );
    engine.advance(DT);
    engine.advance(DT);
    let mix = engine.render_audio(1);
    // The sound is at 25 studs, min 10, max 100, Inverse: 10 / 25 = 0.4.
    assert!(
        (mix[0] - 0.4).abs() < 1e-5,
        "expected the rolloff gain in the rendered mix, got {}",
        mix[0]
    );
    assert_no_errors(&mut engine);
}

#[test]
fn play_local_sound_is_a_copy_and_leaves_the_source_alone() {
    let mut engine = booted(
        r#"
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://constant"
sound.Volume = 1
sound.Parent = workspace

game:GetService("SoundService"):PlayLocalSound(sound)
print("source playing", sound.IsPlaying)
"#,
    );
    let lines = take_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line == "source playing false"),
        "the source playback state must not change: {lines:?}"
    );
    engine.advance(DT);
    engine.advance(DT);
    let mix = engine.render_audio(1);
    assert!(
        (mix[0] - 1.0).abs() < 1e-5,
        "the local copy must be audible, got {}",
        mix[0]
    );
    assert_no_errors(&mut engine);
}

#[test]
fn property_clamps_are_observable() {
    let mut engine = booted(
        r#"
local sound = Instance.new("Sound")
print("volume", sound.Volume)
sound.Volume = 12
print("clamped volume", sound.Volume)
sound.TimePosition = -4
print("clamped position", sound.TimePosition)
"#,
    );
    let lines = take_lines(&mut engine);
    assert!(lines.contains(&"volume 0.5".to_owned()), "{lines:?}");
    assert!(lines.contains(&"clamped volume 10".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"clamped position 0".to_owned()),
        "{lines:?}"
    );
    assert_no_errors(&mut engine);
}

#[test]
fn advanced_player_wire_mix_and_ended() {
    let mut engine = booted(
        r#"
local player = Instance.new("AudioPlayer")
player.Asset = "rbxassetid://constant"
player.Parent = workspace

local output = Instance.new("AudioDeviceOutput")
output.Parent = workspace

local wire = Instance.new("Wire")
wire.SourceInstance = player
wire.TargetInstance = output
wire.Parent = workspace
print("connected", wire.Connected)

local sidechain = Instance.new("Wire")
sidechain.SourceInstance = player
sidechain.TargetInstance = output
sidechain.TargetName = "Sidechain"
sidechain.Parent = workspace
print("sidechain", sidechain.Connected)

local fader_a = Instance.new("AudioFader")
fader_a.Parent = workspace
local fader_b = Instance.new("AudioFader")
fader_b.Parent = workspace
local forward = Instance.new("Wire")
forward.SourceInstance = fader_a
forward.TargetInstance = fader_b
forward.Parent = workspace
local reverse = Instance.new("Wire")
reverse.SourceInstance = fader_b
reverse.TargetInstance = fader_a
reverse.Parent = workspace
print("faders", forward.Connected, reverse.Connected)

player.Ended:Connect(function()
    print("player ended")
end)
player:Play()
print("playing", player.IsPlaying)
"#,
    );
    let lines = take_lines(&mut engine);
    assert!(lines.contains(&"connected true".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"sidechain false".to_owned()),
        "Sidechain is not an AudioDeviceOutput input: {lines:?}"
    );
    assert!(
        lines.contains(&"faders true false".to_owned()),
        "the cycle-closing wire must not connect: {lines:?}"
    );
    assert!(lines.contains(&"playing true".to_owned()), "{lines:?}");

    engine.advance(DT);
    engine.advance(DT);
    let mix = engine.render_audio(1);
    assert!(
        (mix[0] - 1.0).abs() < 1e-5,
        "the wired player must reach the device output, got {}",
        mix[0]
    );

    let frames = frame_lines(&mut engine, 70);
    assert!(
        frame_with(&frames, "player ended").is_some(),
        "AudioPlayer Ended must fire"
    );
    assert_no_errors(&mut engine);
}

#[test]
fn advanced_emitter_and_listener_frames_come_from_their_parents() {
    let mut engine = booted(
        r#"
local emitter_part = Instance.new("Part")
emitter_part.CFrame = CFrame.new(25, 0, 0)
emitter_part.Parent = workspace

local emitter = Instance.new("AudioEmitter")
emitter.Parent = emitter_part

local camera = Instance.new("Camera")
camera.CFrame = CFrame.new(0, 0, 0)
camera.Parent = workspace

local listener = Instance.new("AudioListener")
listener.Parent = camera

local audibility = emitter:GetAudibilityFor(listener)
if math.abs(audibility - 0.16) < 1e-6 then
    print("audibility ok")
else
    print("audibility wrong", audibility)
end
"#,
    );
    let lines = take_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line == "audibility ok"),
        "the default 4/d emitter curve at 25 studs is 0.16: {lines:?}"
    );
    assert_no_errors(&mut engine);
}

#[test]
fn wiring_changed_reports_disconnection_when_an_endpoint_leaves() {
    let mut engine = booted(
        r#"
local player = Instance.new("AudioPlayer")
player.Parent = workspace
local output = Instance.new("AudioDeviceOutput")
output.Parent = workspace

local wire = Instance.new("Wire")
wire.SourceInstance = player
wire.TargetInstance = output
wire.Parent = workspace

player.WiringChanged:Connect(function(connected, pin, changed_wire, other)
    print("wiring", connected, pin, changed_wire == wire, other == output)
end)

player.Parent = nil
"#,
    );
    engine.advance(DT);
    let lines = take_lines(&mut engine);
    assert!(
        lines
            .iter()
            .any(|line| line == "wiring false Output true true"),
        "the surviving source endpoint must see the disconnection: {lines:?}"
    );
    assert_no_errors(&mut engine);
}
