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
            // Two seconds of a 440 Hz tone for pitch measurements.
            "rbxassetid://tone" => SoundAsset::mono(48_000, sine(48_000, 440.0, 96_000)),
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

/// Per-channel RMS of the last `tail` frames of a stereo render.
fn stereo_rms(engine: &mut Engine, frames: usize, tail: usize) -> (f32, f32) {
    let mix = engine.render_audio_stereo(frames);
    let start = frames.saturating_sub(tail) * 2;
    let mut left = 0.0;
    let mut right = 0.0;
    for frame in mix[start..].as_chunks::<2>().0 {
        left += frame[0] * frame[0];
        right += frame[1] * frame[1];
    }
    let count = tail.max(1) as f32;
    ((left / count).sqrt(), (right / count).sqrt())
}

#[test]
fn looping_music_and_a_positional_sound_mix_by_rms() {
    let mut engine = booted_core(
        r#"
local camera = Instance.new("Camera")
camera.CFrame = CFrame.new(0, 0, 0)
camera.Parent = workspace
workspace.CurrentCamera = camera

local music = Instance.new("Sound")
music.Name = "Music"
music.SoundId = "rbxassetid://constant"
music.Volume = 0.5
music.Looped = true
music.Parent = workspace
music:Play()

local part = Instance.new("Part")
part.Name = "Speaker"
part.CFrame = CFrame.new(30, 0, 0)
part.Parent = workspace

local sound = Instance.new("Sound")
sound.Name = "Positional"
sound.SoundId = "rbxassetid://constant"
sound.Volume = 1
sound.RollOffMinDistance = 10
sound.RollOffMaxDistance = 100
sound.Parent = part
print("gain", sound.RollOffGain)
sound:Play()
"#,
    );
    let lines = take_lines(&mut engine);
    assert!(
        lines.iter().any(|line| line.starts_with("gain 0.333")),
        "the 3D sound is 30 studs from the listener: {lines:?}"
    );
    engine.advance(DT);
    engine.advance(DT);
    // Right of the listener at 30 studs: the music is 0.5 in both channels and
    // the positional sound is 10/30 fully in the right channel.
    let (left, right) = stereo_rms(&mut engine, 512, 512);
    assert!(
        (left - 0.5).abs() < 2e-3,
        "left channel is the music alone, got {left}"
    );
    assert!(
        (right - (0.5 + 10.0 / 30.0)).abs() < 2e-3,
        "right channel sums the music and the panned sound, got {right}"
    );

    // Straight ahead the same sound is centred at the same rolloff gain.
    let dom = engine.context().dom();
    let workspace = dom.root().find_service("Workspace").unwrap().unwrap();
    let part = workspace
        .find_first_child("Speaker", false)
        .expect("speaker");
    set(
        &part,
        "CFrame",
        Variant::CFrame(rbx_math::CFrame::new(0.0, 0.0, -30.0)),
    );
    engine.advance(DT);
    let (left, right) = stereo_rms(&mut engine, 512, 512);
    let expected = 0.5 + (10.0 / 30.0) * std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        (left - expected).abs() < 3e-3 && (right - expected).abs() < 3e-3,
        "centred sound: {left} {right}, expected {expected}"
    );
    assert_no_errors(&mut engine);
}

/// Counts sign changes, the cheap frequency proxy for a pure tone.
fn zero_crossings(samples: &[f32]) -> usize {
    samples
        .windows(2)
        .filter(|pair| (pair[0] <= 0.0) != (pair[1] <= 0.0))
        .count()
}

#[test]
fn a_moving_emitter_shifts_the_pitch_by_doppler() {
    let stationary = booted_core(
        r#"
local camera = Instance.new("Camera")
camera.CFrame = CFrame.new(0, 0, 0)
camera.Parent = workspace
workspace.CurrentCamera = camera

local part = Instance.new("Part")
part.Anchored = true
part.CFrame = CFrame.new(0, 0, -200)
part.Parent = workspace

local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://tone"
sound.Volume = 1
sound.RollOffMinDistance = 10
sound.RollOffMaxDistance = 1000
sound.Parent = part
sound:Play()
"#,
    );
    let moving = booted_core(
        r#"
local camera = Instance.new("Camera")
camera.CFrame = CFrame.new(0, 0, 0)
camera.Parent = workspace
workspace.CurrentCamera = camera

local part = Instance.new("Part")
part.Anchored = true
part.CFrame = CFrame.new(0, 0, -200)
part.Parent = workspace

local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://tone"
sound.Volume = 1
sound.RollOffMinDistance = 10
sound.RollOffMaxDistance = 1000
sound.Parent = part
sound:Play()

game:GetService("RunService").Heartbeat:Connect(function()
    part.CFrame = part.CFrame + Vector3.new(0, 0, 5)
end)
"#,
    );
    let mut stationary = stationary;
    let mut moving = moving;
    for _ in 0..4 {
        stationary.advance(DT);
        moving.advance(DT);
    }
    let base = zero_crossings(&stationary.render_audio(4096));
    let shifted = zero_crossings(&moving.render_audio(4096));
    assert!(
        shifted > base + 6,
        "a source moving toward the listener raises the pitch: {base} -> {shifted} crossings"
    );
    assert_no_errors(&mut stationary);
    assert_no_errors(&mut moving);
}

#[test]
fn a_sound_effect_chain_changes_the_buffer() {
    let mut plain = booted(
        r#"
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://constant"
sound.Volume = 1
sound.Parent = workspace
sound:Play()
"#,
    );
    plain.advance(DT);
    let (base_left, base_right) = stereo_rms(&mut plain, 4096, 1024);
    assert!(
        (base_left - 1.0).abs() < 1e-3 && (base_right - 1.0).abs() < 1e-3,
        "the unprocessed constant sound is full scale: {base_left} {base_right}"
    );

    let mut filtered = booted(
        r#"
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://constant"
sound.Volume = 1
sound.Parent = workspace

local effect = Instance.new("EqualizerSoundEffect")
effect.LowGain = -20
effect.MidGain = 0
effect.HighGain = 0
effect.Parent = sound

local compressor = Instance.new("CompressorSoundEffect")
compressor.Threshold = -40
compressor.Ratio = 40
compressor.Attack = 0.01
compressor.Release = 0.1
compressor.Parent = sound
sound:Play()
"#,
    );
    filtered.advance(DT);
    let (left, right) = stereo_rms(&mut filtered, 4096, 1024);
    // The -20 dB low band leaves about a tenth of the constant signal; the
    // exact settle depends on the one-pole split, so assert the strong change.
    assert!(
        left < base_left * 0.25 && right < base_right * 0.25,
        "the effect chain attenuates the buffer: {left} {right} from {base_left}"
    );
    assert!(left > 0.0 && right > 0.0);
    assert_no_errors(&mut plain);
    assert_no_errors(&mut filtered);
}

#[test]
fn a_disabled_effect_passes_the_buffer_through() {
    let mut engine = booted(
        r#"
local sound = Instance.new("Sound")
sound.SoundId = "rbxassetid://constant"
sound.Volume = 1
sound.Parent = workspace

local effect = Instance.new("EqualizerSoundEffect")
effect.LowGain = -20
effect.MidGain = -20
effect.HighGain = -20
effect.Enabled = false
effect.Parent = sound
sound:Play()
"#,
    );
    engine.advance(DT);
    let (left, right) = stereo_rms(&mut engine, 2048, 512);
    assert!(
        (left - 1.0).abs() < 1e-3 && (right - 1.0).abs() < 1e-3,
        "a disabled effect is bypassed: {left} {right}"
    );
    assert_no_errors(&mut engine);
}

#[test]
fn deprecated_sound_aliases_read_and_write_the_canonical_values() {
    let mut engine = booted(
        r#"
local sound = Instance.new("Sound")
sound.RollOffMinDistance = 10
print("emitter", sound.EmitterSize, sound.MinDistance)
sound.EmitterSize = 20
print("min", sound.RollOffMinDistance, sound.MinDistance)
sound.MaxDistance = 200
print("max", sound.MaxDistance)
sound.PlaybackSpeed = 1.5
print("pitch", sound.Pitch)
sound.Pitch = 2
print("speed", sound.PlaybackSpeed)
print("playing", sound.isPlaying, sound.IsPlaying)
sound:Play()
print("started", sound.isPlaying, sound.IsPlaying)
"#,
    );
    let lines = take_lines(&mut engine);
    assert!(lines.contains(&"emitter 10 10".to_owned()), "{lines:?}");
    assert!(lines.contains(&"min 20 20".to_owned()), "{lines:?}");
    assert!(lines.contains(&"max 200".to_owned()), "{lines:?}");
    assert!(lines.contains(&"pitch 1.5".to_owned()), "{lines:?}");
    assert!(lines.contains(&"speed 2".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"playing false false".to_owned()),
        "{lines:?}"
    );
    assert!(lines.contains(&"started true true".to_owned()), "{lines:?}");
    assert_no_errors(&mut engine);
}
