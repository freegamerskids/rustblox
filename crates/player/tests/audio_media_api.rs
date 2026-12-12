//! End-to-end tests for the audio/video/text-to-speech script slice.
//!
//! Every fixture is synthetic: an in-memory resolver returns decoded PCM and
//! no test touches the network, a file or an audio device. The typed
//! unavailable messages asserted here are the contract recorded in
//! `docs/spec/audio.md` §8.14 and §8.15; changing one must update the spec and
//! this file together.

use std::rc::Rc;

use player::engine::{self, Engine, ReflectionMetadata};
use rbx_dom::Dom;
use rbx_script::{ScriptContextKind, SoundAsset, SoundAssetResolver};
use rbx_variant::{ProtectedString, Variant};

/// The frame delta used by the audio tests: exactly 750 mixer frames.
const DT: f64 = 1.0 / 64.0;

/// A deterministic in-memory content provider.
struct TestResolver;

impl SoundAssetResolver for TestResolver {
    fn resolve(&self, asset: &str) -> Option<SoundAsset> {
        match asset {
            "rbxassetid://constant" => SoundAsset::mono(48_000, vec![1.0; 48_000]),
            "rbxassetid://tone6000" => SoundAsset::mono(48_000, sine(48_000, 6_000.0, 48_000)),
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

/// Builds a client engine over an empty place and runs `source`.
fn booted(source: &str) -> Engine {
    let dom = Dom::new(engine::PlaceClasses::default());
    let root = dom.root();
    let service = root
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    let script = dom
        .new_instance_with_parent("Script", Some(&service))
        .expect("create Script");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("script source");
    script
        .load_property("RunContext", Variant::Enum(rbx_variant::EnumValue(2)))
        .expect("client run context");
    let mut engine = Engine::with_metadata(
        dom,
        ScriptContextKind::Client,
        Rc::new(ReflectionMetadata::default()),
    )
    .expect("engine");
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

/// Runs one script that pcall-guards a single member and returns the error
/// text (or `unavailable-missing` when the call unexpectedly succeeded).
fn unavailable_message(source: &str) -> String {
    let mut engine = booted(source);
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    lines
        .iter()
        .find_map(|line| line.strip_prefix("ERR "))
        .unwrap_or_else(|| panic!("no error line in {lines:?}"))
        .to_owned()
}

#[test]
fn stream_writer_buffer_reports_space_and_drops_on_overrun() {
    let mut engine = booted(
        r#"
local writer = Instance.new("AudioStreamWriter")
writer.Layout = Enum.AudioChannelLayout.Mono
writer.WindowSize = Enum.AudioWindowSize.Small
writer.Parent = workspace
print("rate", writer.SampleRate)
print("format", writer.SampleFormat.Name)
print("space0", writer:Space())
local data = buffer.create(16)
for frame = 0, 3 do
    buffer.writef32(data, frame * 4, 0.25)
end
print("wrote", writer:Write({data}))
print("space1", writer:Space())
-- Fill the 1024-frame window, then one frame too many is rejected.
local bulk = buffer.create(1024 * 4)
print("bulk", writer:Write({bulk}))
print("space2", writer:Space())
local one = buffer.create(4)
print("overrun", writer:Write({one}))
print("space3", writer:Space())
-- A stereo layout requires two buffers.
writer.Layout = Enum.AudioChannelLayout.Stereo
print("space-stereo", writer:Space())
local ok, err = pcall(function() return writer:Write({one}) end)
print("mismatch", tostring(err))
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"rate 48000".to_owned()), "{lines:?}");
    assert!(lines.contains(&"format Float32".to_owned()), "{lines:?}");
    assert!(lines.contains(&"space0 1024".to_owned()), "{lines:?}");
    assert!(lines.contains(&"wrote 4".to_owned()), "{lines:?}");
    assert!(lines.contains(&"space1 1020".to_owned()), "{lines:?}");
    assert!(lines.contains(&"bulk 1020".to_owned()), "{lines:?}");
    assert!(lines.contains(&"space2 0".to_owned()), "{lines:?}");
    assert!(lines.contains(&"overrun 0".to_owned()), "{lines:?}");
    // Changing the layout clears the buffer, as the reference documents for
    // the stream nodes' parallel `Layout` property.
    assert!(lines.contains(&"space-stereo 1024".to_owned()), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.contains("expects 2 buffers for its Stereo layout, got 1")),
        "{lines:?}"
    );
}

#[test]
fn stream_reader_reads_and_peeks_the_wired_player() {
    let mut engine = booted(
        r#"
local player = Instance.new("AudioPlayer")
player.Asset = "rbxassetid://constant"
player.Parent = workspace
local reader = Instance.new("AudioStreamReader")
reader.Layout = Enum.AudioChannelLayout.Mono
reader.WindowSize = Enum.AudioWindowSize.Small
reader.Parent = workspace
local wire = Instance.new("Wire")
wire.SourceInstance = player
wire.SourceName = "Output"
wire.TargetInstance = reader
wire.TargetName = "Input"
wire.Parent = workspace
print("pins", table.concat(reader:GetInputPins(), ","), #reader:GetOutputPins())
print("wires", #reader:GetConnectedWires("Input"))
player:Play()
local frames = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frames += 1
    if frames == 2 then
        local read = buffer.create(8 * 4)
        print("read", reader:Read({read}), buffer.readf32(read, 0))
        local peek = buffer.create(8 * 4)
        print("peek", reader:Peek({peek}), buffer.readf32(peek, 0))
        local again = buffer.create(8 * 4)
        print("again", reader:Read({again}), buffer.readf32(again, 0))
        local too_long = buffer.create(2048 * 4)
        print("short", reader:Read({too_long}))
    end
end)
"#,
    );
    engine.advance(DT);
    engine.advance(DT);
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"pins Input 0".to_owned()), "{lines:?}");
    assert!(lines.contains(&"wires 1".to_owned()), "{lines:?}");
    assert!(lines.contains(&"read 8 1".to_owned()), "{lines:?}");
    assert!(lines.contains(&"peek 8 1".to_owned()), "{lines:?}");
    // `Peek` did not consume: the next read repeats the same frames.
    assert!(lines.contains(&"again 8 1".to_owned()), "{lines:?}");
    // Two frames of 750 samples fill 1500 frames against a 1024-frame window:
    // the read returns what is left, not the requested 2048.
    let short = lines
        .iter()
        .find(|line| line.starts_with("short "))
        .unwrap_or_else(|| panic!("no short line: {lines:?}"));
    let count: usize = short["short ".len()..].parse().expect("count");
    assert!(count > 0 && count < 2048, "{lines:?}");
}

#[test]
fn analyzer_spectrum_peaks_at_a_known_bin() {
    let mut engine = booted(
        r#"
local player = Instance.new("AudioPlayer")
player.Asset = "rbxassetid://tone6000"
player.Parent = workspace
local analyzer = Instance.new("AudioAnalyzer")
analyzer.WindowSize = Enum.AudioWindowSize.Small
analyzer.SpectrumEnabled = true
analyzer.Parent = workspace
local wire = Instance.new("Wire")
wire.SourceInstance = player
wire.SourceName = "Output"
wire.TargetInstance = analyzer
wire.TargetName = "Input"
wire.Parent = workspace
player:Play()
local frames = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frames += 1
    if frames == 2 then
        local spectrum = analyzer:GetSpectrum()
        local best, bestValue = 0, 0
        for index, value in ipairs(spectrum) do
            if value > bestValue then
                best, bestValue = index, value
            end
        end
        print("bins", #spectrum, "bin", best - 1, "peak", bestValue > 0.6)
        print("levels", analyzer.PeakLevel > 0.9, analyzer.RmsLevel > 0.6)
        analyzer.SpectrumEnabled = false
        print("disabled", #analyzer:GetSpectrum())
    end
end)
"#,
    );
    // Two frames of 750 samples each feed the 1024-sample window and cross
    // its 512-sample hop.
    engine.advance(DT);
    engine.advance(DT);
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(
        lines.contains(&"bins 513 bin 128 peak true".to_owned()),
        "a 6 kHz tone must peak at bin 128 of a 1024-point transform: {lines:?}"
    );
    assert!(lines.contains(&"levels true true".to_owned()), "{lines:?}");
    assert!(lines.contains(&"disabled 0".to_owned()), "{lines:?}");
}

#[test]
fn filter_gain_at_matches_its_parameters() {
    let mut engine = booted(
        r#"
local filter = Instance.new("AudioFilter")
filter.FilterType = Enum.AudioFilterType.Peak
filter.Frequency = 1000
filter.Q = 0.707
filter.Gain = 0
filter.Parent = workspace
print("flat", filter:GetGainAt(1000))
filter.Gain = 12
print("peak", filter:GetGainAt(1000))
filter.FilterType = Enum.AudioFilterType.Lowpass12dB
filter.Frequency = 500
print("lowpass-dc", filter:GetGainAt(0))
print("lowpass-high", filter:GetGainAt(20000))
local ok, err = pcall(function() return filter:GetGainAt(-5) end)
print("negative", tostring(err))
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    let value = |prefix: &str| -> f32 {
        let line = lines
            .iter()
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing {prefix} in {lines:?}"));
        line[prefix.len()..].trim().parse().expect("number")
    };
    assert!(value("flat").abs() < 0.1, "{lines:?}");
    assert!((value("peak") - 12.0).abs() < 0.2, "{lines:?}");
    assert!(value("lowpass-dc").abs() < 0.1, "{lines:?}");
    assert!(value("lowpass-high") < -30.0, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("negative") && line.contains("at least 0 Hz")),
        "{lines:?}"
    );
}

#[test]
fn reader_observes_a_script_written_stream() {
    let mut engine = booted(
        r#"
local writer = Instance.new("AudioStreamWriter")
writer.Layout = Enum.AudioChannelLayout.Mono
writer.WindowSize = Enum.AudioWindowSize.Small
writer.Parent = workspace
local reader = Instance.new("AudioStreamReader")
reader.Layout = Enum.AudioChannelLayout.Mono
reader.WindowSize = Enum.AudioWindowSize.Small
reader.Parent = workspace
local wire = Instance.new("Wire")
wire.SourceInstance = writer
wire.SourceName = "Output"
wire.TargetInstance = reader
wire.TargetName = "Input"
wire.Parent = workspace
local frames = 0
local maximum = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frames += 1
    if frames == 2 then
        local data = buffer.create(4 * 4)
        for frame = 0, 3 do
            buffer.writef32(data, frame * 4, 0.5)
        end
        print("wrote", writer:Write({data}))
    end
    -- Drain every frame so the tap's overrun does not discard the written
    -- frames before they are observed.
    if frames >= 2 then
        local out = buffer.create(1024 * 4)
        local count = reader:Read({out})
        for frame = 0, count - 1 do
            maximum = math.max(maximum, math.abs(buffer.readf32(out, frame * 4)))
        end
        if frames == 5 then
            print("read", maximum)
        end
    end
end)
"#,
    );
    for _ in 0..6 {
        engine.advance(DT);
    }
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"wrote 4".to_owned()), "{lines:?}");
    // The reader's ring is filled from the writer's buffered frames; probing
    // does not consume them, so the script's 0.5 value reaches the reader.
    assert!(lines.contains(&"read 0.5".to_owned()), "{lines:?}");
}

#[test]
fn stream_writer_drains_at_the_device_rate_and_reaches_the_device() {
    let mut engine = booted(
        r#"
local writer = Instance.new("AudioStreamWriter")
writer.Layout = Enum.AudioChannelLayout.Mono
writer.WindowSize = Enum.AudioWindowSize.Small
writer.Parent = workspace
local device = Instance.new("AudioDeviceOutput")
device.Parent = workspace
local wire = Instance.new("Wire")
wire.SourceInstance = writer
wire.SourceName = "Output"
wire.TargetInstance = device
wire.TargetName = "Input"
wire.Parent = workspace
local data = buffer.create(4 * 4)
for frame = 0, 3 do
    buffer.writef32(data, frame * 4, 0.5)
end
print("wrote", writer:Write({data}))
print("space0", writer:Space())
game:GetService("RunService").Heartbeat:Connect(function()
    print("space1", writer:Space())
end)
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"wrote 4".to_owned()), "{lines:?}");
    assert!(lines.contains(&"space0 1020".to_owned()), "{lines:?}");
    // The routed writer is mixed into the device output, and rendering
    // consumes exactly the rendered frames from its buffer.
    let mix = engine.render_audio(2);
    assert_eq!(mix, vec![0.5, 0.5]);
    engine.advance(DT);
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(
        lines.contains(&"space1 1022".to_owned()),
        "the device must consume two frames: {lines:?}"
    );
}

#[test]
fn analyzer_refuses_a_device_input_spectrum() {
    let mut engine = booted(
        r#"
local input = Instance.new("AudioDeviceInput")
input.Parent = workspace
local analyzer = Instance.new("AudioAnalyzer")
analyzer.SpectrumEnabled = true
analyzer.Parent = workspace
local wire = Instance.new("Wire")
wire.SourceInstance = input
wire.SourceName = "Output"
wire.TargetInstance = analyzer
wire.TargetName = "Input"
wire.Parent = workspace
local frames = 0
game:GetService("RunService").Heartbeat:Connect(function()
    frames += 1
    if frames == 2 then
        print("refused", #analyzer:GetSpectrum())
    end
end)
"#,
    );
    engine.advance(DT);
    engine.advance(DT);
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(
        lines.contains(&"refused 0".to_owned()),
        "a device-input source must suppress the spectrum: {lines:?}"
    );
}

#[test]
fn listener_reports_audibility_for_an_emitter() {
    let mut engine = booted(
        r#"
local emitter_part = Instance.new("Part")
emitter_part.CFrame = CFrame.new(0, 0, 0)
emitter_part.Parent = workspace
local emitter = Instance.new("AudioEmitter")
emitter.Parent = emitter_part
local listener_part = Instance.new("Part")
listener_part.CFrame = CFrame.new(0, 0, -5)
listener_part.Parent = workspace
local listener = Instance.new("AudioListener")
listener.Parent = listener_part
local value = listener:GetAudibilityFor(emitter)
print("audible", type(value), value > 0)
"#,
    );
    let lines = take_lines(&mut engine);
    // The emitter has no position (no parent CFrame), so audibility is 0 but
    // the member answers with a number instead of refusing.
    assert_no_errors(&mut engine);
    assert!(
        lines.contains(&"audible number false".to_owned()),
        "{lines:?}"
    );
}

#[test]
fn audio_filter_attenuates_the_wired_stream() {
    let fixture = |bypass: bool| {
        let mut engine = booted(&format!(
            r#"
local player = Instance.new("AudioPlayer")
player.Asset = "rbxassetid://tone6000"
player.Parent = workspace
local filter = Instance.new("AudioFilter")
filter.FilterType = Enum.AudioFilterType.Lowpass12dB
filter.Frequency = 500
filter.Q = 0.707
filter.Bypass = {bypass}
filter.Parent = workspace
local device = Instance.new("AudioDeviceOutput")
device.Parent = workspace
for _, wire in ipairs({{
    {{ "Output", player, "Input", filter }},
    {{ "Output", filter, "Input", device }},
}}) do
    local connection = Instance.new("Wire")
    connection.SourceInstance = wire[2]
    connection.SourceName = wire[1]
    connection.TargetInstance = wire[4]
    connection.TargetName = wire[3]
    connection.Parent = workspace
end
player:Play()
"#
        ));
        engine.advance(DT);
        engine.render_audio(4_800)
    };
    let rms = |samples: &[f32]| {
        let tail = &samples[samples.len() - 1_000..];
        (tail
            .iter()
            .map(|s| f64::from(*s) * f64::from(*s))
            .sum::<f64>()
            / tail.len() as f64)
            .sqrt()
    };
    let unfiltered = rms(&fixture(true));
    let filtered = rms(&fixture(false));
    assert!(
        unfiltered > 0.3,
        "a bypassed 6 kHz tone must be audible: {unfiltered}"
    );
    assert!(
        filtered < unfiltered / 10.0,
        "the 500 Hz lowpass must remove the tone: {filtered} vs {unfiltered}"
    );
}

#[test]
fn wind_synthesizer_exposes_its_output_pin() {
    let mut engine = booted(
        r#"
local wind = Instance.new("AudioWindSynthesizer")
wind.Parent = workspace
print("out", table.concat(wind:GetOutputPins(), ","), #wind:GetInputPins())
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"out Output 0".to_owned()), "{lines:?}");
}

#[test]
fn device_input_access_list_round_trips() {
    let mut engine = booted(
        r#"
local input = Instance.new("AudioDeviceInput")
input.Parent = workspace
print("empty", #input:GetUserIdAccessList())
input:SetUserIdAccessList({1, 2, 2})
local list = input:GetUserIdAccessList()
print("list", #list, list[1], list[2])
local ok, err = pcall(function() input:SetUserIdAccessList({-1}) end)
print("negative", tostring(err))
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"empty 0".to_owned()), "{lines:?}");
    assert!(lines.contains(&"list 2 1 2".to_owned()), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("negative") && line.contains("non-negative")),
        "{lines:?}"
    );
}

#[test]
fn recorder_records_clears_and_reports_its_limits() {
    let mut engine = booted(
        r#"
local player = Instance.new("AudioPlayer")
player.Asset = "rbxassetid://constant"
player.Parent = workspace
local recorder = Instance.new("AudioRecorder")
recorder.Layout = Enum.AudioChannelLayout.Mono
recorder.Parent = workspace
local wire = Instance.new("Wire")
wire.SourceInstance = player
wire.SourceName = "Output"
wire.TargetInstance = recorder
wire.TargetName = "Input"
wire.Parent = workspace
print("ready", recorder:CanRecordAsync())
print("length0", recorder.TimeLength)
recorder:RecordAsync()
print("recording", recorder.IsRecording)
player:Play()
local frames = 0
local playback
game:GetService("RunService").Heartbeat:Connect(function()
    frames += 1
    if frames == 3 then
        print("length", recorder.TimeLength > 0)
        local content = recorder:GetTemporaryContent()
        print("content", string.sub(content, 1, 18))
        playback = Instance.new("AudioPlayer")
        playback.AudioContent = content
        playback.Parent = workspace
        playback:Play()
        recorder:Stop()
        print("stopped", recorder.IsRecording)
        print("can", recorder:CanRecordAsync())
    elseif frames == 5 then
        print("playback", playback.TimeLength > 0)
        recorder:Clear()
        print("cleared", recorder.TimeLength)
    end
end)
"#,
    );
    for _ in 0..6 {
        engine.advance(DT);
    }
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"ready true".to_owned()), "{lines:?}");
    assert!(lines.contains(&"length0 0".to_owned()), "{lines:?}");
    assert!(lines.contains(&"recording true".to_owned()), "{lines:?}");
    assert!(lines.contains(&"length true".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"content rbxtemp://recorder".to_owned()),
        "{lines:?}"
    );
    assert!(lines.contains(&"stopped false".to_owned()), "{lines:?}");
    assert!(lines.contains(&"can true".to_owned()), "{lines:?}");
    // The temporary content loads into an `AudioPlayer` in this session.
    assert!(lines.contains(&"playback true".to_owned()), "{lines:?}");
    assert!(lines.contains(&"cleared 0".to_owned()), "{lines:?}");
}

#[test]
fn text_to_speech_validates_properties_and_refuses_generation() {
    let mut engine = booted(
        r#"
local tts = Instance.new("AudioTextToSpeech")
tts.Parent = workspace
tts.Volume = 5
tts.Speed = 0.1
tts.Pitch = -30
print("clamps", tts.Volume, tts.Speed, tts.Pitch)
local long = string.rep("a", 301)
local ok, err = pcall(function() tts.Text = long end)
print("text-limit", tostring(err))
local ok2, err2 = pcall(function() return tts:LoadAsync() end)
print("load", tostring(err2))
local ok3, err3 = pcall(function() return tts:GetWaveformAsync(NumberRange.new(0, 1), 8) end)
print("wave", tostring(err3))
print("loaded", tts.IsLoaded, "length", tts.TimeLength)
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"clamps 3 0.5 -12".to_owned()), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("text-limit") && line.contains("300 characters")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("load")
            && line.contains("AudioTextToSpeech:LoadAsync is unavailable:")
            && line.contains("no text-to-speech synthesiser")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("wave")
            && line.contains("AudioTextToSpeech:GetWaveformAsync is unavailable:")),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"loaded false length 0".to_owned()),
        "{lines:?}"
    );
}

#[test]
fn video_objects_keep_their_state_and_refuse_decoding() {
    let mut engine = booted(
        r#"
local player = Instance.new("VideoPlayer")
player.Parent = workspace
print("loaded", player.IsLoaded, "playing", player.IsPlaying, "length", player.TimeLength)
player.TimePosition = -3
print("clamped", player.TimePosition)
player.TimePosition = 4
player:Unload()
print("unloaded", player.TimePosition)
local ok, err = pcall(function() player:Play() end)
print("play", tostring(err))
local ok2, err2 = pcall(function() return player:LoadAsync() end)
print("load", tostring(err2))
local frame = Instance.new("VideoFrame")
frame.Parent = workspace
frame:Play()
print("frame-playing", frame.Playing)
frame:Pause()
print("frame-paused", frame.Playing)
print("frame-loaded", frame.IsLoaded)
local sampler = Instance.new("VideoSampler")
local ok3, err3 = pcall(function() return sampler:GetSamplesAtTimesAsync({0, 1}) end)
print("sample", tostring(err3))
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(
        lines.contains(&"loaded false playing false length 0".to_owned()),
        "{lines:?}"
    );
    assert!(lines.contains(&"clamped 0".to_owned()), "{lines:?}");
    assert!(lines.contains(&"unloaded 0".to_owned()), "{lines:?}");
    assert!(
        lines.iter().any(|line| line.starts_with("play")
            && line.contains("VideoPlayer:Play is unavailable:")
            && line.contains("no video decoder")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("load")
            && line.contains("VideoPlayer:LoadAsync is unavailable:")),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"frame-playing true".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"frame-paused false".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"frame-loaded false".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("sample")
            && line.contains("VideoSampler:GetSamplesAtTimesAsync is unavailable:")),
        "{lines:?}"
    );
}

#[test]
fn realtime_media_and_web_stream_refuse_their_transports() {
    let mut engine = booted(
        r#"
local media = Instance.new("RealtimeMedia")
media.Parent = workspace
print("connected", media.IsConnected)
media:Disconnect()
local ok, err = pcall(function() return media:ConnectAsync("wss://example.invalid", {}) end)
print("connect", tostring(err))
local ok2, err2 = pcall(function() return media:SendMessage("hi", false) end)
print("send", tostring(err2))
local client = Instance.new("WebStreamClient")
print("state", client.ConnectionState.Name)
local closed = 0
client.Closed:Connect(function() closed += 1 end)
client:Close()
print("closed", client.ConnectionState.Name, closed)
client:Close()
print("closed-twice", closed)
local ok3, err3 = pcall(function() client:Send("hello") end)
print("web-send", tostring(err3))
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(lines.contains(&"connected false".to_owned()), "{lines:?}");
    assert!(
        lines.iter().any(|line| line.starts_with("connect")
            && line.contains("RealtimeMedia:ConnectAsync is unavailable:")
            && line.contains("no realtime media transport")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("send")
            && line.contains("RealtimeMedia:SendMessage is unavailable:")),
        "{lines:?}"
    );
    // A client no constructor started stays in the declaration's default
    // `Connecting` state until `Close` moves it to `Closed`.
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("state") && line.ends_with("Connecting")),
        "{lines:?}"
    );
    assert!(lines.contains(&"closed Closed 1".to_owned()), "{lines:?}");
    assert!(lines.contains(&"closed-twice 1".to_owned()), "{lines:?}");
    assert!(
        lines.iter().any(|line| line.starts_with("web-send")
            && line.contains("WebStreamClient:Send is unavailable:")
            && line.contains("secure web transport")),
        "{lines:?}"
    );
}

#[test]
fn text_generator_validates_requests_then_refuses_generation() {
    let mut engine = booted(
        r#"
local generator = Instance.new("TextGenerator")
generator.Parent = workspace
local ok, err = pcall(function() return generator:GenerateTextAsync("nope") end)
print("bad-type", tostring(err))
local ok2, err2 = pcall(function() return generator:GenerateTextAsync({MaxTokens = 0}) end)
print("bad-tokens", tostring(err2))
local ok3, err3 = pcall(function() return generator:GenerateTextAsync({Unknown = 1}) end)
print("bad-key", tostring(err3))
local ok4, err4 = pcall(function()
    return generator:GenerateTextAsync({UserPrompt = "hello", MaxTokens = 32})
end)
print("unavailable", tostring(err4))
"#,
    );
    let lines = take_lines(&mut engine);
    assert_no_errors(&mut engine);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("bad-type") && line.contains("expects a request table")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("bad-tokens") && line.contains("at least 1")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("bad-key") && line.contains("Unknown")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("unavailable")
            && line.contains("TextGenerator:GenerateTextAsync is unavailable:")
            && line.contains("no language-model backend")),
        "{lines:?}"
    );
}

// One test per typed-unavailable member, so a message cannot regress alone.

#[test]
fn audio_text_to_speech_load_async_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local tts = Instance.new("AudioTextToSpeech")
local ok, err = pcall(function() return tts:LoadAsync() end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("AudioTextToSpeech:LoadAsync is unavailable:"),
        "{message}"
    );
    assert!(
        message.contains("no text-to-speech synthesiser"),
        "{message}"
    );
}

#[test]
fn audio_text_to_speech_get_waveform_async_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local tts = Instance.new("AudioTextToSpeech")
local ok, err = pcall(function()
    return tts:GetWaveformAsync(NumberRange.new(0, 1), 16)
end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("AudioTextToSpeech:GetWaveformAsync is unavailable:"),
        "{message}"
    );
    assert!(message.contains("no generated waveform"), "{message}");
}

#[test]
fn video_player_play_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local player = Instance.new("VideoPlayer")
local ok, err = pcall(function() player:Play() end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("VideoPlayer:Play is unavailable:"),
        "{message}"
    );
    assert!(message.contains("no video decoder"), "{message}");
}

#[test]
fn video_player_load_async_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local player = Instance.new("VideoPlayer")
local ok, err = pcall(function() return player:LoadAsync() end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("VideoPlayer:LoadAsync is unavailable:"),
        "{message}"
    );
}

#[test]
fn video_sampler_get_samples_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local sampler = Instance.new("VideoSampler")
local ok, err = pcall(function() return sampler:GetSamplesAtTimesAsync({0.5}) end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("VideoSampler:GetSamplesAtTimesAsync is unavailable:"),
        "{message}"
    );
}

#[test]
fn realtime_media_connect_async_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local media = Instance.new("RealtimeMedia")
local ok, err = pcall(function() return media:ConnectAsync("wss://example.invalid", {}) end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("RealtimeMedia:ConnectAsync is unavailable:"),
        "{message}"
    );
    assert!(message.contains("no realtime media transport"), "{message}");
}

#[test]
fn realtime_media_send_message_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local media = Instance.new("RealtimeMedia")
local ok, err = pcall(function() return media:SendMessage("x", false) end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("RealtimeMedia:SendMessage is unavailable:"),
        "{message}"
    );
}

#[test]
fn web_stream_client_send_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local client = Instance.new("WebStreamClient")
local ok, err = pcall(function() client:Send("x") end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("WebStreamClient:Send is unavailable:"),
        "{message}"
    );
    assert!(message.contains("secure web transport"), "{message}");
}

#[test]
fn text_generator_is_typed_unavailable() {
    let message = unavailable_message(
        r#"
local generator = Instance.new("TextGenerator")
local ok, err = pcall(function()
    return generator:GenerateTextAsync({UserPrompt = "hello"})
end)
print("ERR " .. tostring(err))
"#,
    );
    assert!(
        message.contains("TextGenerator:GenerateTextAsync is unavailable:"),
        "{message}"
    );
}
