# Sound, sound groups and the audio graph

Behavioural specification for audio playback and mixing. This document describes
observable behaviour only; it contains no implementation and no material derived
from the proprietary engine's code.

## 1. Scope

This spec covers two coexisting audio models:

- the **legacy sound model**: `Sound`, `SoundGroup`, `SoundEffect` and its
  subclasses, `SoundService` listener and volume behaviour, and the legacy
  spatialisation rules (distance rolloff, volumetric emission, Doppler);
- the **advanced audio graph**: `AudioPlayer`, `AudioEmitter`, `AudioListener`,
  `Wire`, the effect, device, metering and channel-routing instances, and the
  attenuation curves they expose.

It defines:

- the public properties, methods and events of those classes and their
  observable state machines;
- how loudness is composed from the individual gains in both models, with
  numeric test vectors;
- how a legacy `Sound` decides whether it is positional, how its distance and
  attenuation are computed, and how a `SoundGroup` chain multiplies its volume;
- how streams flow through `Wire`s, what makes a wire connected, how streams
  are summed, and how gains compose along a graph;
- the parts of `SoundService` that select a listener, configure the legacy
  mixer, or gate the advanced system;
- the edge cases where the public reference is silent, as explicit decisions
  plus an open-questions list.

Out of scope:

- the audio codec, resampling and decoding of asset files;
- the exact DSP transfer functions of chorusing, flanging, reverberation,
  equalisation, filtering, distortion and pitch shifting beyond the equations
  the public reference states;
- acoustic simulation (occlusion, diffraction, room reverb) for the advanced
  system; only its gating properties are specified;
- voice chat transport, text-to-speech synthesis, speech recognition and device
  enumeration;
- replication transport; `rbx-net` owns it. This spec states which state is
  replicated per the public reference and the tracker tags;
- Studio-only authoring behaviour, such as the curve editor or asset previews;
- the mixer's sample rate, buffer size and threading. Only the observable
  clock and state transitions are fixed.

## 2. Sources

Public documentation. The class and enum pages are read from the Creator Hub
and from their CC BY 4.0 Markdown sources in the Roblox/creator-docs repository
[S18].

| Key | Source |
|---|---|
| S1 | Roblox Creator Hub, `Sound` class reference: <https://create.roblox.com/docs/reference/engine/classes/Sound> |
| S2 | Roblox Creator Hub, `SoundGroup` class reference: <https://create.roblox.com/docs/reference/engine/classes/SoundGroup> |
| S3 | Roblox Creator Hub, `SoundEffect` class reference: <https://create.roblox.com/docs/reference/engine/classes/SoundEffect> |
| S4 | Roblox Creator Hub, the nine legacy effect class pages (`ChorusSoundEffect`, `CompressorSoundEffect`, `DistortionSoundEffect`, `EchoSoundEffect`, `EqualizerSoundEffect`, `FlangeSoundEffect`, `PitchShiftSoundEffect`, `ReverbSoundEffect`, `TremoloSoundEffect`), under <https://create.roblox.com/docs/reference/engine/classes> |
| S5 | Roblox Creator Hub, `SoundService` class reference: <https://create.roblox.com/docs/reference/engine/classes/SoundService> |
| S6 | Roblox Creator Hub, `RollOffMode` enum: <https://create.roblox.com/docs/reference/engine/enums/RollOffMode> |
| S7 | Roblox Creator Hub, `DistanceAttenuationMode` enum: <https://create.roblox.com/docs/reference/engine/enums/DistanceAttenuationMode> |
| S8 | Roblox Creator Hub, `AudioPlayer` class reference: <https://create.roblox.com/docs/reference/engine/classes/AudioPlayer> |
| S9 | Roblox Creator Hub, `AudioEmitter` class reference: <https://create.roblox.com/docs/reference/engine/classes/AudioEmitter> |
| S10 | Roblox Creator Hub, `AudioListener` class reference: <https://create.roblox.com/docs/reference/engine/classes/AudioListener> |
| S11 | Roblox Creator Hub, `Wire` class reference: <https://create.roblox.com/docs/reference/engine/classes/Wire> |
| S12 | Roblox Creator Hub, audio object effect class pages (`AudioFader`, `AudioEqualizer`, `AudioCompressor`, `AudioLimiter`, `AudioGate`, `AudioFilter`, `AudioEcho`, `AudioReverb`, `AudioChorus`, `AudioFlanger`, `AudioTremolo`, `AudioDistortion`, `AudioPitchShifter`, `AudioChannelMixer`, `AudioChannelSplitter`, `AudioAnalyzer`, `AudioDeviceInput`, `AudioDeviceOutput`): <https://create.roblox.com/docs/reference/engine/classes> |
| S13 | Roblox Creator Hub, Audio objects guide: <https://create.roblox.com/docs/audio/objects> |
| S14 | Roblox Creator Hub, Audio effects guide: <https://create.roblox.com/docs/audio/effects> |
| S15 | Roblox Creator Hub, Sound objects guide: <https://create.roblox.com/docs/sound/objects> |
| S16 | Roblox Creator Hub, Sound groups guide: <https://create.roblox.com/docs/sound/groups> |
| S17 | Roblox Creator Hub, enum pages for `ListenerType`, `RolloutState`, `AudioFilterType`, `AudioChannelLayout`, `AudioWindowSize`, `AudioSimulationFidelity`, `SimulationMode`, `AccessModifierType`, `AssetRepresentation`, `UsageContext`: under <https://create.roblox.com/docs/reference/engine/enums> |
| S18 | Roblox/creator-docs repository (CC BY 4.0), raw class and enum pages used above: <https://github.com/Roblox/creator-docs> |

Engine interface facts:

| Key | Source |
|---|---|
| T1 | `Full-API-Dump.json` from `MaximumADHD/Roblox-Client-Tracker` at commit `4b5c98b994505976bace94f57b458306d223e7f2` (client `0.750.0.7502041`). Only member names, types, tags and defaults are used. The raw dump is uncommitted; see `docs/spec/reflection.md`. |

Staff and community observations, used where the reference is silent, says the
order is unspecified, or where measurements corrected a documentation error.
They are evidence, not guarantees:

| Key | Source |
|---|---|
| C1 | Staff announcement of the new audio API, describing the producer/consumer/effect/wire model, 2D and 3D wiring, multiple listeners and post-listener effects: <https://devforum.roblox.com/t/new-audio-api-beta-elevate-sound-and-voice-in-your-experiences/2848873> |
| C2 | Staff announcement of volumetric sounds, describing `VolumetricAudio` phases, surface-based rolloff and the inside-the-part behaviour: <https://devforum.roblox.com/t/volumetric-sounds-public-release/1894881> |
| C3 | Community measurements of the legacy `RollOffMode` curves, including the observation that a dB meter reports squared amplitude, plus the documented formulas: <https://devforum.roblox.com/t/rolloffmode-documentation/84243> |
| C4 | Staff confirmation that the default `AudioEmitter` distance curve is `4 / distance`, clamped to 1 at or below 4 studs and to 0 at or beyond 10,000 studs, and that `GetAudibilityFor` reports amplitude: <https://devforum.roblox.com/t/audioemitteraudiolistenergetaudibilityfor-does-not-use-inverse-square-law/3491455> |
| C5 | Community report that an inverse-rolloff sound with a zero minimum distance is inaudible and that inverse modes cut off abruptly at the maximum distance: <https://devforum.roblox.com/t/sounds-that-are-loaded-in-with-minrolloffdistance-set-to-0-fail-to-work-as-3d-sound/2624878> |
| C6 | Community measurements of abrupt cut-off and shape differences between `Linear`, `LinearSquare`, `Inverse` and `InverseTapered`: <https://devforum.roblox.com/t/how-to-change-a-sounds-rolloffmode/2945285> |

Where this document says **Decision**, the sources do not define the behaviour,
or define it only as "unspecified". The decision is the canonical rustblox
behaviour; alternatives appear in section 10.

## 3. Terms and architecture

### 3.1 Signals and gains

An audio signal is a sequence of samples for one or more channels. Every gain in
this document is a **linear amplitude multiplier** unless it is explicitly
labelled decibels (dB). The conversions are:

- amplitude from dB: `a = 10^(dB / 20)`;
- dB from amplitude: `dB = 20 * log10(a)`.

A gain of 1 leaves the signal unchanged; 0 is silence. Negative gains do not
occur; property clamps keep them non-negative.

Mixing is linear superposition: when two or more signals arrive at the same
mix point, their samples are added. A source that fans out to several consumers
delivers an independent copy to each, not a division of its energy.

Unless a source says otherwise, gains compose by multiplication. A chain of
stages `g1, g2, ..., gn` has total gain `g1 * g2 * ... * gn`.

Decibels cannot be composed by multiplication; convert each dB value to
amplitude first.

### 3.2 The two audio systems

A running place may contain both systems.

- A **legacy playback** is a `Sound` instance. Its position, emitter, effects,
  group chain and listener are fixed by the rules in sections 4 and 5.
- An **advanced graph** is a set of wirable instances joined by `Wire`s. Sound
  is only produced when a stream reaches an `AudioDeviceOutput`. The legacy
  listener, rolloff scale, distance factor, Doppler scale and ambient reverb do
  not affect the graph; see the compatibility matrix in 8.13.

Both systems ultimately feed the same output device. Nothing in the public
reference defines how the two mix with each other; rustblox sums them at the
device stage (open question 27).

### 3.3 Mixer clock and state transitions

The audio mixer runs on its own monotonic clock. `SoundService:GetMixerTime()`
returns the number of seconds the mixer has processed; the origin is arbitrary
and may differ between processes or machines [S5].

Playback positions advance in the mixer, not in the render frame. A property
read returns the position at the last processed mixer buffer. Consequential
transitions — reaching the end of playback, wrapping a loop, firing
`Ended`/`DidLoop`/`Looped` — are evaluated when the mixer advances past the
boundary, not when a script writes a property. This makes the behaviour
testable against a synthetic mixer clock that advances in fixed steps.

Engine events produced by audio state changes use the ordinary DOM event queue
and the `SignalBehavior` rules of `docs/spec/script-host.md`: under `Immediate`
the handler runs inside the producing call; under `Deferred` it is queued and
drained at the next resumption point. Audio computations themselves never
block on handlers.

### 3.4 Amplitude ranges

The legacy volume properties are documented as 0 to 10 [S1][S2], and so are
`AudioPlayer.Volume` and `AudioFader.Volume` [S8][S12]. `AudioDeviceInput.Volume`
and `AudioTextToSpeech.Volume` are documented as 0 to 3 [S12]. The device output
accepts sample amplitudes in `[-1, 1]`.

**Decision:** a write to a volume property is clamped to its documented range,
silently. NaN writes are rejected with a type-independent script error because
NaN cannot be ordered (open question 24).

## 4. The legacy `Sound`

### 4.1 Positional versus global

A `Sound` is positional when its **direct parent** is a `BasePart` or an
`Attachment`; otherwise it is global [S1][S2]. Only the direct parent is
consulted, not an ancestor.

| Direct parent | Emission | Attenuation | Panning |
|---|---|---|---|
| `Attachment` | the attachment's `WorldPosition` | point-source rolloff | yes |
| block, ball or cylinder `BasePart` | the part's surface, when volumetric audio is on | surface-distance rolloff | yes |
| any other `BasePart` (including `MeshPart`, `TrussPart`, `WedgePart`, `CornerWedgePart`) | the part's centre | point-source rolloff | yes |
| anything else, including `nil`, `Model`, `Folder`, `SoundService`, `Workspace` | throughout the place | none | no |

The `IsSpatial` read-only property reports this decision. It is hidden from the
Properties window but readable from scripts [T1].

Reparenting a playing sound between a positional and a global parent changes
the emitted mix immediately; it does not stop, restart or seek playback.

### 4.2 Property reference

The canonical serialized names are the first column. Deprecated aliases are
listed in 4.3.

| Property | Type | Default | Notes |
|---|---|---|---|
| `SoundId` | `ContentId` | `""` | asset reference; writing restarts the loading state machine |
| `AudioContent` | `Content` | none | newer reference to the same asset; see 4.3 |
| `Volume` | `float` | `0.5` | clamped to 0..10 |
| `PlaybackSpeed` | `float` | `1` | clamped to 0..20; changes speed and pitch |
| `Looped` | `bool` | `false` | repeat at the loop end |
| `Playing` | `bool` | `false` | writable play state; see 4.5 |
| `IsPlaying` | `bool` | `false` | read-only mirror of `Playing`, hidden |
| `IsPaused` | `bool` | `true` | read-only `not Playing`, hidden |
| `TimePosition` | `double` | `0` | current or scripted playhead, in seconds |
| `TimeLength` | `double` | `0` | asset duration; 0 until loaded |
| `IsLoaded` | `bool` | `false` | asset ready to play |
| `PlaybackLoudness` | `double` | `0` | 0..1000 instantaneous loudness |
| `SoundGroup` | `SoundGroup` | `nil` | mix-tree assignment; not a parent relation |
| `RollOffMode` | `RollOffMode` | `Inverse` | see 5.3 |
| `RollOffMinDistance` | `float` | `10` | attenuation starts here |
| `RollOffMaxDistance` | `float` | `10000` | hard audible limit |
| `PlaybackRegionsEnabled` | `bool` | `false` | enables the two regions |
| `PlaybackRegion` | `NumberRange` | `0..60000` | start and stop within the asset |
| `LoopRegion` | `NumberRange` | `0..60000` | repeat window within the playback region |
| `PlayOnRemove` | `bool` | `false` | one-shot playback when detached or destroyed |
| `AcousticSimulationEnabled` | `bool` | `true` | legacy acoustic-simulation opt-in |
| `ChannelCount` | `int` | `0` | read-only, hidden; asset channel count |
| `RollOffGain` | `float` | `1` | read-only, hidden; current distance gain |
| `AssetRepresentation` | `AssetRepresentation` | `FullLength` | hidden; preview versus full asset |
| `UsageContextPermission` | `UsageContext` | `Default` | hidden; asset permission context |

`TimePosition`, `TimeLength`, `PlaybackLoudness`, `IsLoaded`, `IsPlaying` and
`IsPaused` are not replicated [T1]. The tracker marks `PlaybackSpeed`,
`Playing` and `TimePosition` as `NotReplicated` as well, but the reference says
`Playing` always replicates and that `Play()`-driven playback is replicated
subject to `SoundService.RespectFilteringEnabled` [S1][S5]. The compatible rule
is in 4.11; the transport itself belongs to `rbx-net`.

### 4.3 Deprecated aliases

The tracker marks these members deprecated with a preferred descriptor [T1].
They are alternate names for one stored value, not independent values:

| Alias | Canonical property |
|---|---|
| `EmitterSize` | `RollOffMinDistance` |
| `MinDistance` | `RollOffMinDistance` |
| `MaxDistance` | `RollOffMaxDistance` |
| `Pitch` | `PlaybackSpeed` |
| `isPlaying` | `IsPlaying` |

**Decision:** reading or writing any alias reads or writes the canonical value;
`Changed` and `GetPropertyChangedSignal` fire under the canonical name and under
each written alias name, in that order. The hidden `xmlRead_MinDistance_3` and
`xmlRead_MaxDistance_3` members exist only so old place files can load; they map
to the same canonical rolloff values and are not scriptable.

`SoundId` and `AudioContent` are two views of one asset reference: `SoundId`
exposes the URI string and `AudioContent` the `Content` value. Writing either
changes the asset and can restart loading. Whether the original keeps them
fully synchronized is not stated publicly (open question 2).

### 4.4 Loading

`Sound` loading is a four-state machine. Loading is performed by a content
provider; this spec fixes the observable states, not the network.

| State | `IsLoaded` | `TimeLength` | `Loaded` |
|---|---|---|---|
| empty (`SoundId` is empty) | false | 0 | never |
| loading | false | 0 | not yet |
| loaded | true | asset duration | fired once, with the sound id |
| failed | false | 0 | never |

Rules:

- Assigning a non-empty asset reference to a `Sound` that is a descendant of
  the `DataModel` starts loading. Assigning the same reference again is a no-op.
- `Loaded(soundId)` fires once per successful load, with the `SoundId` string as
  it is at completion [S1].
- `TimeLength` is 0 until the load succeeds [S1].
- Replacing the asset while playing resets the position to 0, sets
  `IsLoaded` false and `TimeLength` 0, and stops playback. Whether the original
  restarts an already-playing sound on asset change is not documented (open
  question 3).
- Assigning an empty reference unloads the sound, stops it and zeroes
  `TimeLength`.
- A failed load leaves the instance in the failed state and raises no event.
  Reassigning the asset retries. There is no public retry or timeout rule.
- Asset resolution, caching, streaming and quality selection are content
  provider concerns. A `Content` object held in memory is a valid asset
  reference and loads without a network fetch.
- `TimeLength` is the asset duration and does not change with `PlaybackSpeed`.

`Play()` on a sound that is still loading is allowed. `Playing` becomes true,
`Played` fires with the current sound id, the sound produces silence until the
load succeeds, and playback then begins at the requested position. If loading
fails, `Playing` returns to false without an event (decision).

### 4.5 Playback state machine

The public state is the pair (`Playing`, playback position). `IsPlaying` mirrors
`Playing`; `IsPaused` is its negation [S1].

Operations:

| Operation | `Playing` after | Position after | Events |
|---|---|---|---|
| `Play()` | true | the last script-assigned `TimePosition`, or 0; clamped to the playback region start | `Played` |
| `Stop()` | false | 0 | `Stopped` if it was playing |
| `Pause()` | false | unchanged | `Paused` if it was playing |
| `Resume()` | true | unchanged | `Resumed` if it was not already playing |
| `Playing = false` | false | unchanged | none |
| `Playing = true` | true | unchanged | none |
| natural end | false | 0 (decision) | `Ended` |
| `Destroy()` | false | unchanged | none |

Details:

- `Play()` also clears a previous pause: the sound starts from the scripted
  seek position, not from the live position. The public reference defines
  `Play()` as setting `TimePosition` to the last value set by a script (or 0)
  before setting `Playing` true [S1].
- `Resume()` sets `Playing` true and continues from the live position. The
  reference says it "resumes the Sound and sets `Playing` to `true`", without
  requiring that `Pause()` was the operation that stopped it; a sound stopped
  through `Playing = false` therefore resumes from where it stopped (decision;
  open question 7).
- `Stop()` resets `TimePosition` to 0 [S1]. It also resets the loop counter.
- Writing `Playing = false` does not reset `TimePosition`; writing `Playing =
  true` continues from the stored position [S1].
- `Pause()` on a sound that is already not playing is a no-op and fires no
  event. `Resume()` on a sound that is already playing is a no-op and fires no
  event.
- `Play()` on a sound that is already playing is a no-op and does not fire a
  second `Played`.
- `Ended` is a natural-completion event only: it fires when a non-looped sound
  reaches the end of its playback range [S1]. It does not fire for `Stop()` or
  `Destroy()`.
- On natural completion the live position is reset to 0. The public pages do
  not state the post-`Ended` value; this is a decision (open question 4).
- Natural completion does not change the scripted seek position. A later
  `Play()` therefore starts at the last value a script assigned to
  `TimePosition`, or 0 if none was assigned, exactly as `Play()` specifies
  [S1].
- `IsPaused` is true for a sound that has never played and for one that has
  been stopped, so it is not a reliable "was paused" flag [S1].

The hidden `PlayingReplicator` and `TimePositionReplicator` members and the
events `PlayingUpdatedFromClient`, `PlayingUpdatedFromServer`,
`TimePositionUpdatedFromClient`, `TimePositionUpdatedFromServer` and
`playbackActionSync` are replication plumbing. They are not part of the
compatible scripting surface and tests must not use them [T1].

### 4.6 Time position

- `TimePosition` is in **asset seconds**. It is not scaled by
  `PlaybackSpeed`.
- While playing, the position advances by `PlaybackSpeed` asset seconds per
  second of mixer time [S1]. Speed 2 therefore reaches the end in half the
  duration; speed 0.5 in twice the duration.
- Assigning `TimePosition` seeks; it works both before loading and during
  playback [S1]. Negative values clamp to 0. The assigned value is remembered
  as the scripted seek position used by the next `Play()`.
- A seek does not fire `DidLoop`, even when it jumps backwards [S8 has the
  equivalent rule for `AudioPlayer`].
- Assigning a value greater than `TimeLength` on a looped sound does not wrap;
  the property keeps the assigned value, while the playhead is bounded by the
  playback range [S1]. If the sound is playing, the next mixer update observes
  that the playhead reached the end and completes or loops it.
- `PlaybackSpeed` is clamped to 0..20. At 0 the playhead does not advance; the
  sound remains `Playing` and does not end. Whether the original allows exactly
  0 for a legacy `Sound` is not stated; the advanced range is 0..20 [S8].

### 4.7 Playback and loop regions

Both regions are `NumberRange` values. An invalid range (minimum greater than
maximum, or a NaN endpoint) raises a script error on assignment; the previous
range is kept.

`PlaybackRegion` is active only when `PlaybackRegionsEnabled` is true; otherwise
the whole asset is the playback range. The active range is computed from the
asset length `L`:

- If `PlaybackRegion.Min == PlaybackRegion.Max`, the property is inactive and
  the range is `[0, L]`.
- Otherwise the start is `S = clamp(PlaybackRegion.Min, 0, L)` and the end is
  `E = clamp(PlaybackRegion.Max, 0, L)`.
- If `E <= S` after clamping, the range is `[0, L]` (decision).
- `LoopRegion` narrows the repeat window inside `[S, E]`. Its start is
  `LS = clamp(max(LoopRegion.Min, S), S, E)` and its end is
  `LE = clamp(LoopRegion.Max, S, E)`.
- If `LoopRegion.Min == LoopRegion.Max`, the whole playback range is used:
  `[S, E]`.
- If `LE <= LS` after clamping, the whole playback range is used.

For example, with `L = 10`, `PlaybackRegion = (2, 6)` and
`LoopRegion = (4, 5)`, playback starts at 2, loops between 4 and 5, and stops at
6 when not looped. With `LoopRegion = (0, 4)` the loop window is `[2, 4]`; with
`LoopRegion = (1, 9)` it is `[2, 6]`. The reference's own list contains a
mis-stated bullet about the loop maximum exceeding the playback maximum; the
clamp above is the consistent reading (open question 5).

When regions are enabled, the playback start is at least `S`: `Play()` uses
`max(scripted seek position, S)`. This reconciles the `Play()` rule with the
documented "begins from `PlaybackRegion.Min`" rule (open question 6).

### 4.8 Looping

When a looped sound's playhead reaches the loop end:

- the playhead wraps to the loop start;
- the loop counter increments;
- `DidLoop(soundId, numOfTimesLooped)` fires, with the first loop reporting 1
  [S1].

`Ended` never fires for a looped sound [S1]. `Stop()` resets the loop counter,
so the next `DidLoop` after stopping and playing again reports 1 [S1]. Pausing,
resuming, seeking and changing regions do not reset the counter. Whether
`Play()` after a pause resets it is not stated; it does not (open question 7).

### 4.9 Events

| Event | Arguments | Fires when |
|---|---|---|
| `Loaded` | `soundId: string` | the asset finished loading |
| `Played` | `soundId: string` | `Play()` transitions the sound to playing |
| `Paused` | `soundId: string` | `Pause()` transitions a playing sound to paused |
| `Resumed` | `soundId: string` | `Resume()` transitions a not-playing sound to playing |
| `Stopped` | `soundId: string` | `Stop()` transitions a playing sound to stopped |
| `Ended` | `soundId: string` | non-looped playback reaches the end |
| `DidLoop` | `soundId: string`, `numOfTimesLooped: int` | a loop wrap occurred |

`Played` does not fire when playback starts because `Playing` was written, nor
when `PlayOnRemove` starts a detached playback [S1]. `Paused`, `Resumed` and
`Stopped` do not fire for direct `Playing` writes [S1]. `Stopped` does not fire
on destruction [S1]. `Ended` does not fire on `Stop()` or destruction [S1].

`soundId` is the `SoundId` string at the instant the event fires. If the asset
was assigned through `AudioContent`, the canonical URI string is used
(decision; open question 2).

### 4.10 `PlayOnRemove`

When `PlayOnRemove` is true, detaching the sound from the `DataModel` — by
setting its own parent or an ancestor's parent to `nil`, or by `Destroy()` —
starts one detached playback of the asset with the sound's current volume,
group chain, playback speed and spatialisation [S1].

- The detached playback is not represented by a new instance in the tree.
- `Played` does not fire [S1].
- The playback is one-shot: `Looped` is ignored for it (decision).
- If the sound is destroyed, its `Ended`, `Stopped` and other events cannot be
  observed through the destroyed instance.
- Removing an already-detached sound again has no effect.

### 4.11 Replication notes

The public reference states that `Playing` "will always replicate" and that
`Sound:Play()` from a `LocalScript` is heard by other clients unless
`SoundService.RespectFilteringEnabled` is true [S1][S5]. The tracker instead
tags `Playing` and `TimePosition` as `NotReplicated`, and carries hidden
replication members for them, which suggests a dedicated playback-sync path
rather than ordinary property replication [T1] (open question 23).

Compatible rule for a host with one authoritative state: property writes and
method calls change local state immediately. When the operation originates on a
client and `RespectFilteringEnabled` is false, the resulting play/stop/pause and
seek state is forwarded to the server; when it is true, it stays local.
`PlaybackSpeed` never replicates. `Volume`, `Looped`, `SoundId`, `SoundGroup`,
the rolloff properties, the regions and `PlayOnRemove` replicate as property
state. The transport is `rbx-net`'s concern; a single-process host simply has
one state.

## 5. Legacy spatialisation

### 5.1 The listener

The legacy listener is selected by `SoundService.ListenerType` [S5][S17]:

| `ListenerType` | Listener CFrame |
|---|---|
| `Camera` (default) | `workspace.CurrentCamera.CFrame` |
| `CFrame` | `SoundService.ListenerCFrame` |
| `ObjectPosition` | the position of `ListenerObject`, with the rotation of `CurrentCamera` |
| `ObjectCFrame` | the world CFrame of `ListenerObject` |

`SetListener(listenerType, listener)` sets both the type and its companion value:
`nil` for `Camera`, a `CFrame` for `CFrame`, an `Instance` for the object types.
`GetListener()` returns the type and the companion value, with `nil` for
`Camera` [S5]. An argument of the wrong type is a script error.

**Decision:** `SetListener` is the only operation that validates the
companion value; assigning `ListenerType` directly leaves a stale
`ListenerObject` or `ListenerCFrame` in place and the listener then has no valid
position until the companion is set. If the selected companion is `nil`, the
listener is invalid.

A global sound does not consult the listener at all. A positional sound with an
invalid listener is silent (decision; open question 8). The server normally has
no `CurrentCamera`; it advances playback state but does not render audio.

### 5.2 Emitter position and volumetric audio

The emitter position is:

- the `Attachment.WorldPosition` when the parent is an `Attachment`;
- the part's centre when the parent is any other `BasePart` and volumetric
  audio is off;
- the nearest point on the part's surface when the parent is a block, ball or
  cylinder `BasePart` and volumetric audio is on.

`SoundService.VolumetricAudio` is a `VolumetricAudio` enum with `Disabled`,
`Automatic` and `Enabled` [S5][S17]. `Enabled` turns surface emission on for
block, ball and cylinder parts; `Disabled` uses the centre point. The property
is `NotScriptable`, so scripts cannot change it, but files can.

`Automatic` is a rollout state. During the rollout's first phase it equalled
`Disabled` [C2]. **Decision:** `Automatic` resolves to `Disabled` for rustblox;
the host may expose the resolved policy as a configuration switch. Open
question 9.

Surface distance for the three volumetric shapes, in the part's local frame
`p` and with half-size `h = size / 2`:

- block: `max(0, length(max(|p| - h, 0)))` using component-wise maximum;
- ball: `max(0, |p| - radius)`, where the radius is `min(h)` and the shape is a
  sphere even when the part's size is not cubic;
- cylinder: with the cylinder axis along local X and radius `r`:
  `sqrt(max(0, radial - r)^2 + max(0, |p.x| - h.x)^2)` where
  `radial = sqrt(p.y^2 + p.z^2)`.

The exact surface metric for a non-uniformly scaled ball or cylinder is
rustblox's choice; the formulas above are canonical (open question 10).

A listener inside the part has distance 0, gain 1, and a centred stereo image
[C2]. Other shapes and `MeshPart`, `TrussPart`, `WedgePart` and
`CornerWedgePart` always use the centre point [S15].

Surface emission is the legacy feature. The advanced `AudioEmitter` is always a
point source for distance purposes (it has no volume property; open question 10).

### 5.3 Rolloff formulas

A positional sound has a distance `d` (see 5.2), a minimum distance
`a = RollOffMinDistance` and a maximum distance `b = RollOffMaxDistance`.
`RollOffGain` exposes the resulting gain for testing [T1].

If `b <= a`, the sound uses a step: gain 1 for `d <= a`, 0 for `d > a`, for
every mode (decision; open question 11).

Otherwise the mode gains are:

**Inverse** (default). Unity at or below the minimum, then inverse falloff:

```
g_inverse(d) = 1                         if d <= a
             = a / d                     if a < d < b
             = 0                         if d >= b
```

The maximum distance is a hard gate: the reference says an inverse-mode sound
does not attenuate further because of the maximum distance but becomes
inaudible when the listener reaches it [S1][S6]. A minimum distance of 0 makes
the sound silent for every `d > 0`, which matches the community report [C5].

**Linear.** A straight line from unity at the minimum to zero at the maximum:

```
g_linear(d) = 1                          if d <= a
            = (b - d) / (b - a)          if a < d < b
            = 0                          if d >= b
```

The reference's formula for this mode is printed as `(b / d) / (b - a)`;
that cannot be the intended curve because it is not 1 at the minimum. The form
above is the one that matches the mode's name, the endpoint behaviour and the
measurements [C3][C6] (open question 12).

**LinearSquare.** The square of the linear curve:

```
g_linear_square(d) = g_linear(d)^2
```

This is exactly "squaring `Linear`" as the reference says [S6]. The community
measurement reported the fourth power because its meter read power rather than
amplitude; converting the reported powers back to amplitude gives this square
[C3].

**InverseTapered.** The smaller of the inverse and linear-square curves:

```
g_inverse_tapered(d) = min(g_inverse(d), g_linear_square(d))
```

Near the minimum the inverse branch dominates; near the maximum the
linear-square branch reaches zero, so the curve tapers to silence [S6].

All gains are clamped to `[0, 1]`. Distances are Euclidean in studs. The gain
is independent of `Volume`.

Community measurements of the four shapes are consistent with these formulas
once power is converted to amplitude [C3]; the measurement also confirms the
hard cut-off at the maximum distance [C6].

### 5.4 `RolloffScale`

`SoundService.RolloffScale` (default 1) changes how fast the inverse curve
falls beyond the minimum while keeping the minimum as the start of attenuation
and the maximum as a hard limit [S5].

**Decision:** the scale applies to inverse-style falloff only. For
`d > a`, the inverse distance is replaced by `a + s * (d - a)`:

```
g_scaled(d) = 1                              if d <= a
            = a / (a + s * (d - a))          if a < d < b
            = 0                              if d >= b
```

`InverseTapered` uses the scaled inverse curve and the unscaled linear-square
curve. `Linear` and `LinearSquare` ignore the scale. A scale of 1 reproduces
5.3; a scale of 0 keeps the inverse branch at unity until the maximum cut-off;
a larger scale steepens the falloff. Negative writes clamp to 0.

Whether the original applies the scale to linear modes as well is not stated
publicly; a community recollection says it does not apply to `Linear` (open
question 13).

### 5.5 Doppler

Positional sounds exhibit Doppler shift; global sounds do not [S1]. The shift
depends on the relative velocity of the emitter and the listener.

`SoundService.DistanceFactor` (default 3.33) is the number of studs treated as
one metre, and `SoundService.DopplerScale` (default 1) exaggerates or suppresses
the effect [S5]. The speed of sound is a decision: 343 m/s, so the speed in
studs per second is `c = 343 * DistanceFactor`.

Let `u` be the unit vector from the listener to the source, `v_l` the listener
velocity and `v_s` the source velocity, in studs per second. Define the
towards-source component of the listener and the towards-listener component of
the source:

```
a_l = dot(v_l, u)
a_s = -dot(v_s, u)
```

The pitch multiplier is:

```
doppler = (c + s * a_l) / (c - s * a_s)
```

with `s = DopplerScale`. The denominator is clamped to at least `c / 16` and the
result is clamped to `[1/16, 16]` to keep a source moving at or beyond the
speed of sound finite (decision; open question 14).

The audible pitch multiplier is `PlaybackSpeed * doppler`. **Decision:** Doppler
does not change the `TimePosition` clock; the playhead still advances at
`PlaybackSpeed` asset seconds per second. Whether the original slows or speeds
the timeline with Doppler is not observable from the public documentation
(open question 14).

`DistanceFactor` and `DopplerScale` affect legacy `Sound`s only; they do not
affect `AudioPlayer`, `AudioEmitter` or `AudioListener` [S5].

### 5.6 Volume composition

The amplitude of a legacy playback is the product of:

1. `Sound.Volume`, clamped to 0..10;
2. every `SoundGroup.Volume` along the group chain (6.2), each clamped to 0..10;
3. the rolloff gain from 5.3 and 5.4, or 1 for a global sound.

There is no `SoundService` master volume property [S5][T1]. `AmbientReverb` is
not a gain. `PlaybackLoudness` is not part of the multiplication.

```
gain = clamp(Volume) * product(clamp(Group_i.Volume)) * rolloff_gain
```

Doppler does not change amplitude. A sound that is destroyed, stopped or
outside its playback region contributes silence. An inaudible sound (rolloff
gain 0, volume 0, or muted group) still advances its playback state.

The effective volume of a `PlayLocalSound` copy is the same product evaluated
from the copy's snapshot at the moment it starts (5.8).

### 5.7 Panning

A positional sound is placed in the stereo field from the direction between the
listener CFrame and the emitter, with the listener's right vector as the
left/right axis. A source straight ahead, or a listener inside a volumetric
part, is centred. The exact pan law is not published; tests must assert only
that an emitter to the listener's right is louder in the right channel than in
the left, and the converse (open question 15). Global sounds are unpanned.

### 5.8 `SoundService:PlayLocalSound`

`PlayLocalSound(sound)` starts a client-only playback of a copy of `sound`
[S5]:

- the copy is heard only by the calling client, regardless of where the source
  sound is parented;
- it carries the source's `Volume`, `TimePosition`, `PlaybackSpeed`, spatial
  position and effects, including the `SoundGroup` chain;
- it does not carry `Looped` or `SoundService.AmbientReverb`; the copy plays
  once;
- no instance is inserted into the tree and the source's `Playing`/`IsPlaying`
  state and events are unchanged.

**Decision:** the copy takes a snapshot of the playback state when called; later
changes to the source do not affect a copy that has started. The copy is
destroyed when it finishes or when the client shuts down. The call returns no
value and raises a script error when `sound` is not a `Sound` (open question 16).

## 6. `SoundGroup` and `SoundEffect`

### 6.1 Assignment and nesting

A `SoundGroup` is a mixer node, not a parent container [S2][S16].

- A `Sound` joins a group through its `SoundGroup` property, not by being
  parented to the group [S2].
- A `SoundGroup` nests by being parented **to another `SoundGroup`** [S16].
- A sound belongs to at most one group at a time; assigning another replaces
  the previous membership.
- A group's effects and volume apply to every sound whose chain passes through
  it, including sounds in nested groups.
- The chain stops at the first parent that is not a `SoundGroup` or at `nil`.
- The group tree is a subset of the DOM tree, so the DOM's cycle rejection
  already rules out a group chain that contains itself. Assigning a
  `SoundGroup` property that points into the same chain is accepted but the
  chain walk still terminates because the group tree is acyclic (open
  question 17).
- Groups may live anywhere in the `DataModel` or outside it. A group outside
  the `DataModel` still contributes to the mix, because the relation is the
  property, not the tree (decision).

### 6.2 Volume chain

Each `SoundGroup.Volume` is a multiplier, default 0.5 per the engine dump [T1],
clamped to 0..10 [S2]. Volumes multiply from the sound outward:

```
total = Sound.Volume * Group_nearest.Volume * ... * Group_root.Volume
```

For a sound at volume 0.5 assigned to group A at 0.5, whose parent group B has
volume 2, the total is `0.5 * 0.5 * 2 = 0.5`. The reference gives the
`0.5 * 0.5 = 0.25` two-level example [S2][S16]. The documentation does not
state a default for `SoundGroup.Volume`; the dump's 0.5 is the engine default
(open question 18).

### 6.3 Effect chain and priority

A `SoundEffect` applies when it is a **direct child** of a `Sound` or a
`SoundGroup` [S3]. Effects parented elsewhere are inert. `Enabled` false
bypasses the effect; `Enabled` defaults to true [S3][T1].

`Priority` orders the effects attached to one node: higher priority is applied
earlier [S3]. Priority 0 means "use the effect class's base priority". If two
effects have equal effective priority, the reference says the order is
undetermined [S3].

**Decision:** for determinism, ties break by the order of the effect in the
parent's child list, and the base priority of every built-in effect class is 0.
Tests must use distinct non-zero priorities. The original's per-class base
priorities are not public (open question 19).

The canonical processing order for one sound is:

1. the sound's own effects, highest priority first;
2. `Sound.Volume`;
3. the nearest group's effects, then its `Volume`;
4. the next group's effects, then its `Volume`;
5. and so on to the root group.

The placement of the sound's volume after its own effects is a decision; for
linear effects and for volume-only tests the order is unobservable, but a
compressor or limiter whose threshold depends on level does care (open
question 20).

### 6.4 Legacy effect reference

All legacy effects inherit `Enabled` (bool, true) and `Priority` (int, 0) from
`SoundEffect` [S3][T1]. The subclass defaults below come from the engine dump;
the ranges come from the class pages where they are published.

| Effect | Properties and defaults | Published ranges and notes |
|---|---|---|
| `ChorusSoundEffect` | `Depth` 0.15, `Mix` 0.5, `Rate` 0.5 Hz | modulates delayed copies of the signal |
| `CompressorSoundEffect` | `Attack` 0.1 s, `GainMakeup` 0, `Ratio` 40, `Release` 0.1 s, `SideChain` nil, `Threshold` -40 dB | attack 0.1..1 s, makeup -30..30 dB, threshold -80..0 dB [S4] |
| `DistortionSoundEffect` | `Level` 0.75 | amount of clipping and harmonic content |
| `EchoSoundEffect` | `Delay` 1 s, `DryLevel` 0 dB, `Feedback` 0.5, `WetLevel` 0 dB | delay 0.01..5 s [S4] |
| `EqualizerSoundEffect` | `HighGain` 0 dB, `LowGain` -20 dB, `MidGain` -10 dB | bands: low below 400 Hz, mid 400..4000 Hz, high above 4000 Hz; gains -80..10 dB [S4] |
| `FlangeSoundEffect` | `Depth` 0.45, `Mix` 0.85, `Rate` 5 Hz | short modulated delay |
| `PitchShiftSoundEffect` | `Octave` 1.25 | 0.5..2; multiplier of pitch [S4] |
| `ReverbSoundEffect` | `DecayTime` 1.5 s, `Density` 1, `Diffusion` 1, `DryLevel` -6 dB, `WetLevel` 0 dB | simulated room reflections |
| `TremoloSoundEffect` | `Depth` 1, `Duty` 0.5, `Frequency` 5 Hz | amplitude modulation; duty 0..1 [S4] |

The legacy pages do not publish every range or the exact transfer function.
The DSP behaviour of chorus, flange, distortion, echo, reverb, tremolo and the
equalizer is therefore implementation-defined beyond the qualitative description
and the documented parameter meanings (open question 21). Tests for these
effects assert only `Enabled` bypass, `Priority` ordering, property validation
and defaults.

### 6.5 Compressor, limiter, gate and equalizer equations

Four of the documented effects have enough public detail to fix their gain
behaviour.

**Compressor.** Threshold and makeup gain are in dB. For an input level
`x` dB above the threshold `T`, the output level is
`T + (x - T) / R`, which then receives the makeup gain `M`:

```
gain_db(x) = M                               if x <= T
           = (T + (x - T) / R) - x + M       if x > T
```

Below the threshold the compressor does not reduce the signal, but the makeup
gain still applies. This is the documented meaning of `Ratio`: a ratio of 2
halves the amount by which the signal exceeds the threshold [S12]. `Attack` and
`Release` describe how quickly the reduction engages and disengages; they are
time constants, not part of the steady-state gain. A `SideChain` replaces the
detector signal with the side-chain signal (6.6). The legacy effect uses the
same equation with `GainMakeup` in place of `MakeupGain`.

**Limiter.** For a `MaxLevel` of `M` dB, any input whose level exceeds `M` is
reduced to `M`:

```
gain_db(x) = min(0, M - x)
```

`Release` is the recovery time after the input falls below the limit [S12].

**Gate.** `Threshold` is a `NumberRange` with a low and a high threshold in dB.
The gate starts closed (muted). When the input rises above the high threshold,
it opens over `Attack` seconds. When the input falls below the low threshold, it
closes over `Release` seconds. Between the two thresholds it keeps its current
state, providing hysteresis [S12].

**Equalizer.** Each band gain is in dB and is converted to amplitude with the
20-log rule. The legacy equalizer's bands are fixed at 400 Hz and 4000 Hz; the
advanced equalizer publishes its crossover range as `MidRange` (default
400..4000 Hz) [S4][S12]. The exact band edges and filter slopes are not public
(open question 21).

### 6.6 Compressor side-chain and ducking

`CompressorSoundEffect.SideChain` and `AudioCompressor`'s `Sidechain` input pin
let another signal drive the gain reduction.

- Legacy: `SideChain` is an `Instance`, either a `Sound` or a `SoundGroup`
  [S4]. If it is `nil` or neither type, the compressor detects its own input
  (decision; open question 22).
- Advanced: the `Sidechain` pin receives streams; they are summed into the
  detector signal and are not passed to the main output.
- The detector level is the side-chain signal's current level in dB. Gain
  reduction follows 6.5 with the compressor's threshold and ratio, and the
  main signal is reduced without being replaced.
- A side-chain source that has stopped or is silent produces no reduction.
- Ducking therefore works across groups: place the compressor in the
  lower-priority group and point `SideChain` at the higher-priority sound or
  group [S16].

## 7. `SoundService`

### 7.1 Properties

| Property | Type | Default | Applies to |
|---|---|---|---|
| `RespectFilteringEnabled` | bool | `false` [T1] | legacy replication; the reference prose says true (open question 23) |
| `RolloffScale` | float | `1` | legacy distance attenuation (5.4) |
| `DistanceFactor` | float | `3.33` | legacy Doppler (5.5) |
| `DopplerScale` | float | `1` | legacy Doppler (5.5) |
| `AmbientReverb` | `ReverbType` | `NoReverb` | legacy sounds only |
| `ListenerType` | `ListenerType` | `Camera` | legacy listener (5.1) |
| `ListenerCFrame` | `CFrame` | identity | legacy listener when type is `CFrame` |
| `ListenerObject` | `Instance` | `nil` | legacy listener when type is object-based |
| `VolumetricAudio` | `VolumetricAudio` | `Automatic` | legacy positional sounds; not scriptable |
| `DefaultListenerLocation` | `ListenerLocation` | `Default` | advanced: automatic `AudioListener` creation |
| `AcousticSimulationEnabled` | bool | `false` | advanced global gate |
| `OcclusionEnabled` | bool | `true` | advanced global acoustic gate |
| `DiffractionEnabled` | bool | `true` | advanced global acoustic gate |
| `ReverbEnabled` | bool | `true` | advanced global acoustic gate |
| `CharacterSoundsUseNewApi` | `RolloutState` | `Default` | default character sounds implementation |
| `AudioApiByDefault` | `RolloutState` | `Default` | hidden rollout switch |
| `IsNewExpForAudioApiByDefault` | bool | `false` | hidden rollout switch |

`AmbientReverb` applies one of the `ReverbType` environment presets to all
legacy sounds; it explicitly does not affect `AudioPlayer`/`AudioEmitter`
instances [S5]. The 24 values are enumerated in `ReverbType` [S17]; the
numeric reverb parameters are not public (open question 25).

`CharacterSoundsUseNewApi` decides whether default character sounds are
implemented with `Sound` or with `AudioPlayer`/`AudioEmitter`. The rollout
enums use `Default` to mean "follow the engine-wide phase" [S17]. These are
engine policy switches; rustblox exposes them but the character-sound
implementation is out of scope.

### 7.2 Listener helpers

- `SoundService:SetListener(listenerType, listener)` — see 5.1.
- `SoundService:GetListener()` — returns `(ListenerType, value)`.
- `SoundService:GetListenerWorldCFrame()` — present in the engine dump but
  undocumented. **Decision:** return the world CFrame of the legacy listener
  using the 5.1 table, or the identity CFrame when there is no valid listener
  (open question 26).

The listener helpers do not affect the advanced graph [S5].

### 7.3 Playback helpers

- `PlayLocalSound(sound)` — 5.8.
- `GetMixerTime()` — seconds of processed mixer output, monotonic, arbitrary
  origin, stable enough for sample-accurate scheduling [S5]. It is the time base
  for `AudioPlayer:Play(atTime)` and `AudioPlayer:Stop(atTime)`.

### 7.4 Undocumented members

The engine dump contains several members with no public description:
`GetAudioInstances`, `GetInputDevice`, `GetInputDevices`, `GetOutputDevice`,
`GetOutputDevices`, `SetInputDevice`, `SetOutputDevice`, `SetSoundEnabled`,
`GetPeakLevel`, `GetSoundMemoryData`, `BeginRecording`, `EndRecording`,
`GetRecordingDevices`, `SetRecordingDevice`, `EnableDetachedPlaybackMetadata`,
`DebugClearDetachedPlaybacks`, `GetDetachedPlaybackData`,
`SetAudioApiByDefault`, `GetAudioApiByDefault`, `InsertAsset`,
`OpenAttenuationCurveEditor`, `OpenDirectionalCurveEditor`,
`OpenAudioCompressorEditor`, `OpenAudioEqualizerEditor` and the matching
editor signals [T1].

**Decision:** these are not part of the compatible surface until their
behaviour is documented. They are absent rather than stubbed. Device
enumeration and recording are outside this spec (open question 26).

### 7.5 Events

| Event | Arguments | Fires when |
|---|---|---|
| `AudioInstanceAdded` | `instance: Instance` | an audio instance enters the `DataModel` |
| `AudioDeviceInputAdded` | `audioDeviceInput: AudioDeviceInput` | a device input becomes available |
| `DeviceListChanged` | `newDevices: Tuple` | the host device list changes |

`AudioInstanceAdded` is defined only as "an audio instance was added"; the
breadth of "audio instance" is not specified (open question 26). The device
events depend on host hardware and are out of scope for deterministic tests.

## 8. The advanced audio graph

### 8.1 Model

The graph is a directed processing graph of instances joined by `Wire`s
[S11][S13]:

- **producers** create a stream (`AudioPlayer`, `AudioDeviceInput`,
  `AudioTextToSpeech`);
- **consumers** absorb a stream (`AudioDeviceOutput`, `AudioSpeechToText`,
  `AudioRecorder`, `AudioAnalyzer`);
- **both** transform a stream (`AudioFader`, the spectral effects, the
  emitter, the listener, the channel mixer and splitter);
- `AudioEmitter` broadcasts into the world; `AudioListener` records the world.

A `Wire` carries one stream from a named **output pin** of a source instance to
a named **input pin** of a target instance. Pins are plain strings [S11].

`AudioPlayer` loads and plays an asset. Its output is wired directly to an
`AudioDeviceOutput` for 2D audio, or through an `AudioEmitter` for 3D audio.
For 3D audio a second wire carries the `AudioListener` output to an
`AudioDeviceOutput` [S13][C1].

Nothing is audible unless a connected path reaches an `AudioDeviceOutput`.

### 8.2 Pins

Pins are ordered as listed by `GetInputPins`/`GetOutputPins`. Unknown pin names
return an empty array from `GetConnectedWires`; a non-string argument is a type
error (decision).

| Class | Input pins | Output pins |
|---|---|---|
| `AudioPlayer` | — | `Output` |
| `AudioEmitter` | `Input` | — |
| `AudioListener` | — | `Output` |
| `AudioDeviceOutput` | `Input` | — |
| `AudioDeviceInput` | — | `Output` |
| `AudioTextToSpeech` | — | `Output` |
| `AudioSpeechToText` | `Input` | — |
| `AudioRecorder` | `Input` | — |
| `AudioAnalyzer` | `Input` | — |
| `AudioFader`, `AudioEqualizer`, `AudioCompressor`, `AudioDistortion`, `AudioEcho`, `AudioFlanger`, `AudioPitchShifter`, `AudioReverb`, `AudioTremolo`, `AudioChorus`, `AudioLimiter`, `AudioFilter`, `AudioGate` | `Input` (compressor also `Sidechain`) | `Output` |
| `AudioChannelMixer` | `Input`, `Left`, `Right`, `Center`, `SurroundLeft`, `SurroundRight`, `BackLeft`, `BackRight`, `Sub`, `TopLeft`, `TopRight`, `TopBackLeft`, `TopBackRight` | `Output` |
| `AudioChannelSplitter` | `Input` | `Output`, then the same twelve channel names |
| `VideoPlayer` | — | `Output` (video, outside this spec) |
| `VideoDisplay` | `Input` (video, outside this spec) | — |

`AudioCompressor`'s `Sidechain` is a control input: its streams form the
detector signal and are not mixed into the output.

`AudioChannelMixer` always copies `Input` to `Output` unchanged; `Layout`
selects which additional input pins consume streams. `AudioChannelSplitter`
always copies `Input` to `Output`; `Layout` selects which channel pins produce
copies [S12]. The full pin list is reported regardless of `Layout`.

### 8.3 `Wire`

| Property | Type | Default | Notes |
|---|---|---|---|
| `SourceInstance` | `Instance` | `nil` | producing instance |
| `SourceName` | `string` | `"Output"` | source pin |
| `TargetInstance` | `Instance` | `nil` | receiving instance |
| `TargetName` | `string` | `"Input"` | target pin |
| `Connected` | `bool` | `false` | read-only, not replicated |

`Connected` is true exactly when all of the following hold [S11]:

1. `SourceInstance`, `TargetInstance`, `SourceName` and `TargetName` are all
   set;
2. both instances support stream wiring;
3. `SourceName` is one of the source's output pins;
4. `TargetName` is one of the target's input pins;
5. the new edge would not create a cycle in the connected graph;
6. the wire and both endpoints are descendants of the same `DataModel`
   (decision; see below).

`SourceName` and `TargetName` are compared case-sensitively. An empty source or
target instance makes `Connected` false and removes the edge. A wire may be
parented anywhere; its own parent does not affect connectivity, but a wire
outside the `DataModel` is inert. This last rule is a decision: the guide says
wires can be placed anywhere in the `DataModel` [C1], and treating a detached
wire as connected would make an off-tree object audible, which the public model
does not describe (open question 28).

`Wire.RenameToDefault()` is in the engine dump but undocumented. **Decision:**
it sets `SourceName` to `"Output"` and `TargetName` to `"Input"`; it does not
change the endpoint instances (open question 26).

**Fan-out:** several wires may leave the same output pin. Each target receives
the same stream, unattenuated.

**Fan-in:** several wires may enter the same input pin. The streams are summed
with equal weight. The emitter reference explicitly says one or more wires may
feed its input [S9], and the wiring guide demonstrates a single player feeding
several emitters [C1]. The summing rule is a decision; the alternative would be
an unspecified weighting (open question 29).

**Cycles:** a set of proposed properties that would make the target reach the
source through connected wires does not become `Connected`. The property write
succeeds; the wire simply remains or becomes disconnected. `Sidechain` edges
participate in cycle detection (decision). The original may report an error
instead of silently refusing (open question 28).

**Endpoint destruction:** destroying or detaching either endpoint makes
`Connected` false, removes the edge and fires `WiringChanged(false, ...)` on the
surviving endpoint. Reparenting is a detach, so it has the same effect.
Unparenting the wire itself also disconnects it.

`Connected` is derived state, not stored: a script cannot write it. Its change
is not a `Changed` property write; it is reported by `WiringChanged`.

### 8.4 `WiringChanged`

Every wirable class except `Wire` has:

```
WiringChanged(connected: bool, pin: string, wire: Wire, instance: Instance)
```

It fires after a wire becomes connected or disconnected, when the wire is or
was attached to one of this instance's pins and to another wirable instance
[S8][S9][S10].

Arguments at each endpoint:

- `connected`: true on connection, false on disconnection;
- `pin`: the pin name **on this instance** that the wire uses;
- `wire`: the wire;
- `instance`: the instance at the other end.

Both endpoints receive the event. When a write changes the binding (for
example, the same wire is retargeted to a different instance), the old
endpoints receive `false` and the new endpoints then receive `true`
(decision). Event delivery follows `SignalBehavior` like every other engine
event. The relative order of the two endpoints' events is not documented; the
canonical order is source first, then target (open question 30).

### 8.5 `AudioPlayer`

| Property | Type | Default | Notes |
|---|---|---|---|
| `Asset` | `ContentId` | `""` | asset reference |
| `AssetId` | `string` | `""` | deprecated alias of `Asset`, hidden |
| `AudioContent` | `Content` | none | alternate view of the asset |
| `AutoLoad` | bool | `true` | load on assignment |
| `AutoPlay` | bool | `false` | start when first entering the `DataModel` |
| `IsPlaying` | bool | `false` | read-only to scripts; replicates |
| `IsReady` | bool | `false` | loaded and buffered |
| `Looping` | bool | `false` | repeat at loop end |
| `LoopRegion` | `NumberRange` | `0..60000` | repeat window |
| `PlaybackRegion` | `NumberRange` | `0..60000` | start and stop window |
| `PlaybackSpeed` | `double` | `1` | 0..20 |
| `TimeLength` | `double` | `0` | asset duration; read-only |
| `TimePosition` | `double` | `0` | playhead in asset seconds |
| `Volume` | `float` | `1` | 0..10 |

`Asset`, `AssetId` (deprecated) and `AudioContent` are views of one asset
reference, like the legacy pair. Assigning a new asset:

- resets `IsReady` to false and `TimeLength` to 0;
- stops playback and resets `TimePosition` to 0;
- starts loading when `AutoLoad` is true, or defers until the first `Play()`
  otherwise [S8].

`AutoPlay` starts the player the first time it enters the `DataModel`, for
locally created or deserialized instances only; replicated players do not
auto-play [S8]. `IsReady` can become false again under memory pressure; the
player then behaves as loading.

Playback:

- `Play(atTime?)` starts from the current `TimePosition` [S8]. It does not
  reset the position. With no `atTime`, the action is immediate and the return
  value is `nil`. With `atTime`, the action is scheduled against
  `GetMixerTime()` and a unique `int64` action id is returned.
- `Stop(atTime?)` stops at the current position and leaves `TimePosition`
  unchanged. Without `atTime` it returns `nil`; with `atTime` it returns an
  action id.
- `Cancel(actionId)` cancels a pending scheduled `Play` or `Stop`. It returns
  true when a pending action was found and cancelled, false when the id is
  unknown, already fired, or `nil` [S8].
- A scheduled action applies on the first mixer update at or after its time.
  A past `atTime` applies on the next update (decision).
- `IsPlaying` means "playing or scheduled to play" [S8]: it becomes true when
  `Play()` is called even while the asset is loading or the action is
  scheduled, and becomes false when a `Stop()` takes effect — immediately for
  an unscheduled stop, or at the scheduled mixer time otherwise.
- `Play()` while already playing is a no-op and returns `nil` (decision).
- `Play()` and `Stop()` replicate from server to client; a call made on a
  client affects that client's playback [S8].
- `Ended` fires on natural completion only; a manual `Stop()` fires no event,
  and the reference tells callers to watch `IsPlaying` instead [S8].
- `Looped` fires after each loop wrap. A manual `TimePosition` seek does not
  fire it [S8].
- On natural completion the position resets to 0 (decision; open question 4).
- `PlaybackSpeed` is 0..20. At 0 the playhead freezes while `IsPlaying` stays
  true. Pitch scales with the same multiplier.

Regions use the same clamping as 4.7, but there is no
`PlaybackRegionsEnabled` switch: both ranges are always consulted [S8]. With
the default ranges and a shorter asset, the whole asset plays. `Looping` is
what makes the loop window repeat.

`GetPlaybackState()` is in the engine dump but not in the public reference.
**Decision:** it returns `"Playing"` when `IsPlaying` is true (including a
scheduled start) and `"Stopped"` otherwise. No other strings are produced (open
question 31).

`GetWaveformAsync(timeRange, samples)` yields and returns up to `samples`
amplitudes in `[-1, 1]` for the requested part of the loaded asset, or an empty
array when no waveform is available [S8]. The exact sampling strategy is not
published; canonical: sample the asset at evenly spaced points across
`timeRange`, and tests use a synthetic asset with a known ramp (open question
26).

`AudioPlayer` has one output pin, `Output`, and no input pins. Its methods
`GetConnectedWires`, `GetInputPins` and `GetOutputPins` follow 8.2 and 8.3.

### 8.6 `AudioEmitter`

An emitter is a virtual speaker. Streams wired to its `Input` pin are
broadcast into the world; a listener records them [S9][C1].

| Property | Type | Default | Notes |
|---|---|---|---|
| `AcousticSimulationEnabled` | bool | `true` | per-emitter gate |
| `AngleAttenuation` | `BinaryString` | empty | opaque replication form; use methods |
| `AudioInteractionGroup` | `string` | `""` | listeners must match exactly |
| `DistanceAttenuation` | `BinaryString` | empty | opaque replication form; use methods |
| `DistanceAttenuationBounds` | `NumberRange` | `4..10000` | preset range only |
| `DistanceAttenuationMode` | `DistanceAttenuationMode` | `Custom` | preset or custom curve |
| `DiffractionEnabled` | `SimulationMode` | `Default` | acoustic gate |
| `OcclusionEnabled` | `SimulationMode` | `Default` | acoustic gate |
| `PositionInstance` | `Instance` | `nil` | used when `PositionType` is `Instance` |
| `PositionType` | `EmitterPositionType` | `Parent` | parent CFrame or a chosen instance |
| `ReverbEnabled` | `SimulationMode` | `Default` | acoustic gate |
| `SimulationFidelity` | `AudioSimulationFidelity` | `Automatic` | deprecated; ignored |

Position:

- `Parent` uses the parent's world CFrame when the parent is an `Attachment`,
  `Camera` or `PVInstance` (which includes every `BasePart`). Any other parent
  makes the emitter silent [S9].
- `Instance` uses `PositionInstance`'s world CFrame under the same class rule.
  A `nil` or positionless instance makes the emitter silent [S9].
- `GetWorldCFrame()` returns that CFrame, or `nil` when there is none.

The emitter's world orientation supplies the `LookVector` used by the angle
curve. A `Part` parent therefore emits from its centre, not its surface; the
advanced system has no volumetric emitter (open question 10).

Audibility of one emitter for one listener (8.8):

```
audibility = emitter_distance(d) * emitter_angle(theta_e)
           * listener_distance(d) * listener_angle(theta_l)
```

Each factor is in `[0, 1]`; the product is the amplitude gain the listener
applies to that emitter's stream (decision: the public reference defines the
method as returning the combined volume after both sides' curves [S9][S10]).
`GetAudibilityFor(listener)` returns this value. It returns 0 when the two
interaction groups differ, when either endpoint has no position, or when the
listener's parent is not positionable (decision; open question 32).

`GetInteractingListeners()` returns the listeners that share the emitter's
interaction group and have a valid position, regardless of distance or current
audibility [S9].

### 8.7 `AudioListener`

A listener is a virtual microphone. It records every emitter it can hear and
produces a stream on its `Output` pin [S10].

| Property | Type | Default | Notes |
|---|---|---|---|
| `AcousticSimulationEnabled` | bool | `true` | per-listener gate |
| `AngleAttenuation` | `BinaryString` | empty | opaque |
| `AudioInteractionGroup` | `string` | `""` | must match the emitter |
| `DistanceAttenuation` | `BinaryString` | empty | opaque |
| `DiffractionEnabled` | `SimulationMode` | `Default` | acoustic gate |
| `OcclusionEnabled` | `SimulationMode` | `Default` | acoustic gate |
| `PositionInstance` | `Instance` | `nil` | used when `PositionType` is `Instance` |
| `PositionType` | `ListenerPositionType` | `Parent` | parent CFrame or a chosen instance |
| `ReverbEnabled` | `SimulationMode` | `Default` | acoustic gate |
| `SimulationFidelity` | `AudioSimulationFidelity` | `Automatic` | deprecated; ignored |

Position and `GetWorldCFrame()` follow the same rules as 8.6; a listener whose
parent is not an `Attachment`, `Camera` or `PVInstance` hears nothing [S10].
`GetInteractingEmitters()` is the symmetric query.

`Reset()` is in the engine dump but undocumented. **Decision:** it clears the
listener's internal acoustic-simulation history and has no observable property
effect; in a host without acoustic simulation it is a no-op (open question 33).

### 8.8 Attenuation curves

Both endpoint classes expose a distance curve and an angle curve. Curves are
stored as piecewise-linear maps and are queried by a class method.

**Curve representation.** A table with up to 400 entries. Distance keys are
numbers `>= 0`; angle keys are numbers in `0..180`; values are numbers in
`0..1`. Keys are unique. Ordering in the table is irrelevant; the implementation
sorts by key. Violations raise a script error and leave the previous curve
unchanged (decision; open question 34).

**Interpolation.** For a query `q`, if `q` equals a key, return its value. If
`q` lies between two keys, linearly interpolate. If `q` is below the first key,
return the first key's value; if above the last, return the last key's value.
The curve is a polyline extended outward at constant level [S9][S10].

**Default distance curve.** When no custom distance curve is set and the mode is
`Custom`, an emitter uses the built-in curve observed and confirmed by staff
[C4]:

```
g_default(d) = 1            if d <= 4
             = 4 / d        if 4 < d < 10000
             = 0            if d >= 10000
```

The endpoints 4 and 10,000 are the default `DistanceAttenuationBounds` values.
**Decision:** the built-in curve is fixed and does not change when
`DistanceAttenuationBounds` is edited. The reference calls this curve
"inverse-square law"; as a staff reply explains, the law describes power, while
the audibility value is amplitude, so the amplitude curve is `4 / d` [C4]
(open question 35).

**Default listener distance curve.** An `AudioListener` with no custom curve
does not attenuate. The public method descriptions claim an inverse rolloff
default for both classes, but the measured default audibility is a single
`4 / d` factor, not its square, so the listener side must be unity by default
[C4] (open question 35).

**Default angle curves.** Both sides default to constant 1: the methods return
an empty table when the default is in use, and passing an empty or `nil` table
restores the default [S9][S10].

**Preset distance modes.** `DistanceAttenuationMode` selects a preset instead
of the custom curve [S7]. With `a = DistanceAttenuationBounds.Min` and
`b = DistanceAttenuationBounds.Max`:

| Mode | Gain for distance `d` |
|---|---|
| `Linear` | `1` if `d <= a`; `(b - d) / (b - a)` if `a < d < b`; `0` if `d >= b` |
| `LinearSquared` | the square of `Linear` |
| `Inverse` | `1` if `d <= a`; `a / d` otherwise (no maximum cut-off) |
| `InverseTapered` | `min(Inverse, LinearSquared)` |
| `Custom` | the custom curve, or the built-in default above |

If `b <= a`, the same step rule as 5.3 applies (decision). The advanced
`Inverse` preset is an inverse curve, not an inverse-square curve; the
"inverse-square" wording in the class page describes the default custom curve
via power [S7][C4].

**Angle definition.** `theta_e` is the angle in degrees between the emitter's
`LookVector` and the direction from the emitter to the listener, so 0 means
the listener is directly in front. `theta_l` is the angle between the listener's
`LookVector` and the direction from the listener to the emitter, so 0 means the
emitter is directly in front. Both use the full 3D direction. When the distance
is zero the direction is undefined; the canonical angle is 0 (decision).

**Interaction groups.** An emitter is audible to a listener only when the two
`AudioInteractionGroup` strings are equal. The default empty strings match.
Matching is exact and case-sensitive.

**Acoustic simulation gates.** Acoustic simulation is active only when
`SoundService.AcousticSimulationEnabled`, the emitter's and the listener's
`AcousticSimulationEnabled` are all true. Within that, each feature is gated by
the corresponding `SimulationMode` on both endpoints: `Disabled` turns the
feature off, `Enabled` requests it, and `Default` follows the global policy.
**Decision:** `Default` resolves to enabled while the global switch is on.
Occlusion, diffraction and reverb change the audible result but never the
properties above; their algorithms are out of scope (open question 36).

### 8.9 Advanced effects

All processing effects in this section share `Bypass` (bool, false). `Bypass`
true passes the input stream through unchanged, including for an effect whose
parameters would otherwise reduce or colour the signal. Each one has an `Input`
and an `Output` pin; the compressor additionally has `Sidechain`. The effect
chain is the graph topology; order is whatever the wiring expresses [S14].

Gain and level effects:

| Effect | Properties and defaults | Documented ranges |
|---|---|---|
| `AudioFader` | `Volume` 1 | 0..10 |
| `AudioEqualizer` | `LowGain` 0 dB, `MidGain` 0 dB, `HighGain` 0 dB, `MidRange` 400..4000 Hz, `Editor` false | gains -80..10 dB |
| `AudioCompressor` | `Threshold` -40 dB, `Ratio` 40, `Attack` 0.1 s, `Release` 0.1 s, `MakeupGain` 0 dB, `Editor` false | attack 0.0001..0.5, release 0.01..5, threshold -60..0, ratio 1..50, makeup -30..30 |
| `AudioLimiter` | `MaxLevel` 0 dB, `Release` 0.01 s, `Editor` false | max -12..0, release 0.001..1 |
| `AudioGate` | `Threshold` -36..-24 dB, `Attack` 0.01 s, `Release` 0.1 s | thresholds -80..30, attack/release 0.001..5 |
| `AudioFilter` | `FilterType` `Peak`, `Frequency` 2000 Hz, `Gain` 0 dB, `Q` 0.707, `Editor` false | frequency 20..22000, gain -30..30, Q 0.1..10 |

`AudioFilter:GetGainAt(frequency)` returns the filter's gain in dB at a
frequency [S12]. `Gain` applies only to the peaking and shelving types; `Q`
applies only to the resonant types (exact applicability list is on the class
page [S12]).

Spectral and time effects:

| Effect | Properties and defaults | Documented ranges |
|---|---|---|
| `AudioEcho` | `DelayTime` 1 s, `Feedback` 0.5, `DryLevel` 0 dB, `WetLevel` 0 dB, `RampTime` 0 | delay 0.001..5, feedback 0..1, levels -80..10 |
| `AudioReverb` | `DecayTime` 1.5 s, `DecayRatio` 0.5, `Density` 1, `Diffusion` 1, `DryLevel` 0 dB, `WetLevel` -6 dB, `EarlyDelayTime` 0.02, `LateDelayTime` 0.04, `HighCutFrequency` 20000, `LowShelfFrequency` 250, `LowShelfGain` 0, `ReferenceFrequency` 5000 | see class page [S12] |
| `AudioChorus` | `Depth` 0.45, `Mix` 0.85, `Rate` 5 Hz | depth 0..1 (0..100 ms), mix 0..1, rate 0..20 |
| `AudioFlanger` | `Depth` 0.45, `Mix` 0.85, `Rate` 5 Hz | depth 0.01..1, mix 0..1, rate 0..20 |
| `AudioTremolo` | `Depth` 1, `Duty` 0.5, `Frequency` 5 Hz, `Shape` 0, `Skew` 0, `Square` 0 | depth/duty/shape/square 0..1, skew -1..1, frequency 0.1..20 |
| `AudioDistortion` | `Level` 0.5 | 0..1 |
| `AudioPitchShifter` | `Pitch` 1.25, `WindowSize` `Medium` | pitch 0.5..2 |

`AudioPitchShifter.Pitch` is a frequency multiplier, not an amplitude gain:
1.0 is unchanged, 2.0 is an octave up. Effects that expose `Editor` use it only
for Studio's editor and it does not affect sound. `AudioEcho:Reset()` and
`AudioReverb:Reset()` clear the effect's internal buffers (decision).

The reference does not publish the transfer functions of these effect classes;
only the parameter meanings, ranges and defaults are fixed. Tests assert bypass,
defaults, validation, and the equations in 6.5 where the reference describes
them (open question 21).

### 8.10 Devices, metering and channel routing

`AudioDeviceOutput`:

- one `Input` pin; all streams wired to it are heard [S12];
- `Player` selects the intended listener. `nil` means everyone. On a server,
  `nil` renders the mix for all clients, while a set `Player` renders only for
  that client. On a client, an output whose `Player` is another player is
  silent, and `nil` or the local player is audible (decision; open question 37).

`AudioDeviceInput`:

- one `Output` pin; it produces the chosen player's microphone stream;
- `Player` selects whose device, and should be assigned from the server [S12];
- `Muted` silences the stream; `Active` is set by core scripts;
- `Volume` is a 0..3 multiplier;
- `AccessType` (`Allow` or `Deny`) and the user-id access list filter who may
  hear the stream; `SetUserIdAccessList`/`GetUserIdAccessList` manage it [S12];
- `IsReady` reports that the device and network paths are ready.

`AudioAnalyzer`:

- one `Input` pin and no output; it measures without altering the stream;
- `PeakLevel` and `RmsLevel` are read-only amplitudes updated per buffer, do
  not fire changed signals, and are always 0 on the server [S12];
- `GetSpectrum()` returns root-mean-square amplitudes evenly spaced from 0 to
  24,000 Hz; it returns an empty array when `SpectrumEnabled` is false, when
  any input comes from an `AudioDeviceInput`, or on the server [S12];
- `WindowSize` (`Small`, `Medium`, `Large`) trades resolution against update
  frequency. The exact bin counts per size are not published; the chosen sizes
  and transform parameters are in §8.14.

`AudioChannelMixer` and `AudioChannelSplitter` route channel layouts
(`Mono`, `Stereo`, `Quad`, `Surround_5`, `Surround_5_1`, `Surround_7_1`,
`Surround_7_1_4`). The mixer consumes the channel pins enabled by its layout
and produces one `Output`; the splitter copies its `Input` to `Output` and
produces the enabled channel streams. When a splitter's layout changes, earlier
streams may be up-mixed to the new channel count [S12]. Up-mix and down-mix
coefficients are not public (open question 39).

`AudioRecorder` has one `Input` pin, `IsRecording`, `TimeLength` and `Layout`;
the recording behaviour, the 60 second limit and the temporary content are in
§8.14.

### 8.11 Speech nodes

`AudioTextToSpeech` is a producer with one `Output` pin. `Text` is limited to
300 characters, `VoiceId` selects a built-in voice, `Volume` is 0..3,
`Speed` is 0.5..2, `Pitch` is in semitones (-12..12) and is independent of
speed, `PlaybackSpeed` is 0..20, and `Looping`/`TimePosition`/`TimeLength`/
`IsPlaying`/`IsLoaded` mirror the player surface. `Play()`/`Stop()` and the
`Ended`/`Looped` events follow `AudioPlayer`'s shape [S12].

`AudioSpeechToText` is a consumer with one `Input` pin; it produces `Text`,
`VoiceDetected` and `Enabled`. Speech synthesis, recognition and language
handling are out of scope; `AudioTextToSpeech` refuses generation with the
typed failures in §8.15.

### 8.12 Gain composition and mixing

The graph's amplitude at a listener or device is the sum of the streams that
reach it, each multiplied by the gains along its path:

```
stream = source_signal
       * product(each effect's amplitude gain, unity when bypassed)
       * product(each fader or device-input volume)
       * listener_gain(emitter, listener)
```

The last factor is 8.6's audibility product; it is applied once per emitter and
listener pair at the listener, not at the emitter. It is 0 for a mismatched
interaction group or a missing position. Nodes labelled "effect" that have no
documented gain (reverb, chorus and so on) are not reducible to a scalar; their
bypass state determines whether their transfer function applies.

At an input pin, all connected source streams are summed. At an
`AudioDeviceOutput`, the final sum is clamped to `[-1, 1]` sample amplitude
before rendering (decision; open question 40). On the server, the graph still
computes state, but no samples reach hardware and metering is zero.

`AudioPlayer.Volume`, `AudioFader.Volume`, `AudioDeviceInput.Volume` and the
other documented volume properties compose by multiplication, not addition, and
are clamped before multiplication. Effects with dB parameters are converted to
amplitude first.

### 8.13 Relationship to the legacy system

| Setting | Legacy `Sound` | Advanced graph |
|---|---|---|
| `SoundService.ListenerType` / `SetListener` / `ListenerCFrame` / `ListenerObject` | yes [S5] | no |
| `SoundService.RolloffScale` | yes | no |
| `SoundService.DistanceFactor`, `DopplerScale` | yes | no |
| `SoundService.AmbientReverb` | yes | no |
| `SoundService.VolumetricAudio` | yes | no [S5] |
| `SoundService.AcousticSimulationEnabled` and the feature gates | `Sound.AcousticSimulationEnabled` | yes |
| `SoundService.DefaultListenerLocation` | no | controls automatic listeners |
| `SoundService.RespectFilteringEnabled` | yes | not applicable; the graph's `Connected` is client-derived |

Automatic listener creation: `DefaultListenerLocation` is `Default`, `None`,
`Character` or `Camera` [S17][S13]. `Camera` and `Character` create an
`AudioListener` parented to `Workspace.CurrentCamera` or the local character,
and an `AudioDeviceOutput` under `SoundService` at runtime; `None` creates
nothing; `Default` creates the camera listener only when the host enables voice
chat. These engine-created instances are ordinary instances once created.
Whether an already-existing developer listener suppresses creation is not
documented (open question 41).

The two systems do not share attenuation, effects, volume chains or listeners.
A `SoundGroup` has no effect on an advanced node, and an `AudioEmitter` is not
heard by the legacy listener.

### 8.14 Script streams: readers, writers, analysis, recording and filters

This section records the behaviour of the script-facing stream objects. The
public reference names the members and the shapes but not the buffer sizes, the
transform or the hop, so the choices below are ours; `rbx-audio` implements
them with plain frame counts and no clock.

**Buffers.** `AudioStreamReader`, `AudioStreamWriter` and `AudioRecorder` each
hold one interleaved `f32` ring buffer. `Layout` selects the channel count and
`WindowSize` the capacity:

| `WindowSize` | Frames | Duration at 48 kHz |
|---|---:|---:|
| `Small` | 1024 | 21.3 ms |
| `Medium` | 4096 | 85.3 ms |
| `Large` | 16384 | 341.3 ms |

The reference does not publish these counts (open question 38); the values above
are the decision. Changing `Layout` or `WindowSize` drops the buffered frames
and keeps the diagnostic counters. `SampleRate` reads 48000 and `SampleFormat`
reads `Float32`, both read-only.

**`AudioStreamWriter`.** `Write(audioBuffer)` takes one Luau `buffer` per
channel, little-endian `f32` samples, and copies whole frames into the ring.
It returns the frames copied; a frame that does not fit is dropped and counted
as an overrun. `Space()` returns the frames that can still be written. The
engine drains each writer in the `DataModel` at the device rate: a writer whose
`Output` reaches an `AudioDeviceOutput` is mixed into the device output, and an
unrouted writer's frames are still consumed. Intermediate processors between a
writer and a device are not applied (the drained path is not re-rendered
through the graph).

**`AudioStreamReader`.** `Read(into)` consumes and `Peek(into)` copies without
consuming. Both take one `buffer` per channel and return the frames actually
written; a short read is an underrun, counted but not an error. The number of
buffers must match the layout, and a buffer length must be a multiple of four
bytes. Each scheduler frame the host copies the signal arriving at the reader's
`Input` pin into its ring, so a reader wired to a playing `AudioPlayer` receives
that player's samples at the mixer step.

**`AudioAnalyzer`.** `PeakLevel` and `RmsLevel` are the peak and root-mean-square
amplitude of the most recently metered block, both zero on a server. The host
meters the signal at the analyzer's `Input` pin once per scheduler frame with a
read-only graph tap. `GetSpectrum()` returns a real discrete Fourier transform
of the last window:

- periodic (DFT-even) Hann window;
- transform length equal to the window size (1024, 4096 or 16384);
- hop of half a window, so consecutive spectra overlap by 50 %;
- `window / 2 + 1` bins covering 0 Hz to 24 kHz, spaced `48000 / window` Hz;
- each bin is an RMS amplitude: a full-scale sine centred on a bin reads
  `1 / sqrt(2)` at that bin and half that at each neighbour, and a constant
  `1.0` reads `1.0` at DC and `1 / sqrt(2)` at the first bin.

`GetSpectrum()` returns an empty array when `SpectrumEnabled` is false, on a
server, and when any upstream source is an `AudioDeviceInput`, exactly as the
public reference states. The tap is stateless: stateful processors upstream
(the equalizer, compressor, limiter, gate, `AudioFilter` and the DSP effects)
pass through unchanged, so a spectrum measured through a filter describes the
pre-filter stream.

**`AudioFilter`.** `FilterType` selects an RBJ-cookbook biquad (peak, low
shelf, high shelf, bandpass, notch, lowpass/highpass 12 dB) or a cascade of
identical sections for the 24 dB and 48 dB types, with a one-pole section for
`Lowpass6dB`. `Frequency` is clamped to 20..=20 000 Hz, `Q` to 0.1..=10 and
`Gain` to -60..=60 dB; `Bypass` passes the input through. The mixer runs the
same coefficients the response query uses, and `GetGainAt(frequency)` returns
`20 * log10(|H|)` in dB at that frequency (-120 dB below the float floor), with
non-negative finite frequencies only. The cascade choice is ours because the
public reference does not fix the per-section Qs.

**`AudioRecorder`.** `RecordAsync()` starts recording the signal at its `Input`
pin; it fails when already recording or when the recording has reached the 60
second limit, and `CanRecordAsync()` reports whether a recording can start.
`Stop()` ends it, `Clear()` drops it, and a `Layout` change clears it. The
recording advances with the mixer step while `IsRecording` is true, and
`TimeLength` follows. `GetTemporaryContent()` returns a session-scoped
`rbxtemp://recorder/<id>` content that an `AudioPlayer.AudioContent` can load
directly from the recorder's buffer. `GetUnrecordableInstancesAsync()` walks the
graph upstream of the recorder and returns every reachable `AudioDeviceInput`,
which is the documented unrecordable class.

**`AudioDeviceInput` access list.** `SetUserIdAccessList(userIds)` validates
whole, non-negative user ids, drops duplicates and stores the list in engine
state; `GetUserIdAccessList()` returns it. `AccessType` selects allow or deny.
The list has no audible effect in this host because there is no capture source
or network peer model (a headless device input is silent).

**`AudioWindSynthesizer`.** The class participates in wiring with one `Output`
pin and its `Enabled`, `Volume`, `Profile`, `PositionType` and
`PositionInstance` properties are mirrored. Wind synthesis itself is not
implemented: the node's output carries silence, and a wind generator (a
seeded noise source filtered per profile) is the missing piece.

**Studio-only restriction.** The public reference says `AudioStreamReader` and
`AudioStreamWriter` work only in Studio. rustblox exposes them in play sessions
too, because the deterministic ring buffer is useful for tests and the host has
no separate Studio mode. This is a deliberate deviation.

### 8.15 Video, speech generation, text generation and realtime media

These objects exist so places that reference them load and run. Their state
machines, property validation and wiring are local; the backends they need are
absent, and every member that cannot work raises a message a script author can
search for. The exact messages are asserted by
`crates/player/tests/audio_media_api.rs`.

| Member | Message and missing backend |
|---|---|
| `AudioTextToSpeech:LoadAsync` | `AudioTextToSpeech:LoadAsync is unavailable: this host has no text-to-speech synthesiser; speech audio is generated by Roblox's speech service`. Needs a speech-synthesis backend. |
| `AudioTextToSpeech:GetWaveformAsync` | `AudioTextToSpeech:GetWaveformAsync is unavailable: this host has no text-to-speech synthesiser; there is no generated waveform to sample`. Needs the same backend. |
| `VideoPlayer:Play` | `VideoPlayer:Play is unavailable: this host has no video decoder; VideoContent cannot be decoded or rendered`. Needs a codec stack. |
| `VideoPlayer:LoadAsync` | `VideoPlayer:LoadAsync is unavailable: this host has no video decoder; VideoContent cannot be decoded or rendered`. Needs a codec stack. |
| `VideoSampler:GetSamplesAtTimesAsync` | `VideoSampler:GetSamplesAtTimesAsync is unavailable: this host has no video decoder; frames cannot be sampled`. Needs a codec stack. |
| `RealtimeMedia:ConnectAsync` | `RealtimeMedia:ConnectAsync is unavailable: this host has no realtime media transport`. Needs the realtime media protocol. |
| `RealtimeMedia:SendMessage` | `RealtimeMedia:SendMessage is unavailable: this host has no realtime media transport`. Needs the same transport. |
| `WebStreamClient:Send` | `WebStreamClient:Send is unavailable: the secure web transport is not installed in this host`. `HttpService:CreateWebStreamClient` refuses for the same reason. |
| `TextGenerator:GenerateTextAsync` | `TextGenerator:GenerateTextAsync is unavailable: this host has no language-model backend`. Needs a model service. |

The local behaviour around those failures:

- **`AudioTextToSpeech`** shares the `AudioPlayer` state machine (the graph
  gives it player data), so `Play`, `Stop`, `Cancel`, `Pause`, `TimePosition`,
  `TimeLength` and `IsPlaying` behave as they do for a player with no asset.
  `Unload` clears the loaded state and resets `TimePosition` to 0. `Text` is
  limited to 300 characters; `Volume` clamps to 0..3, `Speed` to 0.5..2, `Pitch`
  to -12..12 and `PlaybackSpeed` to 0..20. `IsLoaded` stays false because
  nothing can be generated. `Ended`/`Looped` therefore never fire.
- **`VideoPlayer`** reads `IsLoaded = false`, `IsPlaying = false`,
  `TimeLength = 0` and `Resolution = (0, 0)`. `TimePosition` accepts any
  finite non-negative value and is clamped at 0; `Unload` resets it to 0.
  `Pause` is a no-op because nothing decodes. `DidEnd`, `DidLoop` and
  `PlayFailed` never fire without a decoder.
- **`VideoFrame:Play`/`Pause`** set the `Playing` property, which is the
  documented effect of those methods; with no decoder `IsLoaded` stays false,
  no frame is drawn, and `Loaded`/`Played`/`Paused`/`Ended`/`DidLoop` never
  fire. `Volume` clamps to 0..100 and `TimePosition` to non-negative finite
  values.
- **`VideoDisplay`** contributes its `Input` wiring pin and its generic
  `GuiObject` surface; it draws nothing because no video stream can exist.
- **`RealtimeMedia`** exposes one `Input` pin and reports `IsConnected`,
  `AudioInputActive` and `IsConnectionWeak` as false. `Disconnect` is a no-op
  because a connection can never be established.
- **`WebStreamClient`** keeps a real `ConnectionState`: an instance starts in
  the declared default `Connecting`, and `Close()` moves it to `Closed` and
  fires `Closed` once on that transition. `Open`, `MessageReceived` and
  `Error` never fire.
- **`TextGenerator`** validates its request document before failing: it must be
  a table, `UserPrompt`/`ContextToken`/`JsonSchema` must be strings,
  `MaxTokens` must be a number of at least 1, and unknown keys are rejected.

## 9. Test vectors

All amplitudes below are linear multipliers unless marked dB. Compute in
`f32` or better and compare with an absolute tolerance of `1e-6` (or a relative
`1e-5` for very small values). The mixer clock is a synthetic clock that the
test advances explicitly.

### T1. Legacy rolloff

Setup: `RollOffMinDistance = 10`, `RollOffMaxDistance = 100`, `Volume = 1`,
no `SoundGroup`, listener at distance `d`. `RollOffGain` must equal the values
below and the audible amplitude must be the same because the volume is 1.

| `d` | `Inverse` | `Linear` | `LinearSquare` | `InverseTapered` |
|---|---|---|---|---|
| 0 | 1.000000 | 1.000000 | 1.000000 | 1.000000 |
| 5 | 1.000000 | 1.000000 | 1.000000 | 1.000000 |
| 10 | 1.000000 | 1.000000 | 1.000000 | 1.000000 |
| 25 | 0.400000 | 0.833333 | 0.694444 | 0.400000 |
| 40 | 0.250000 | 0.666667 | 0.444444 | 0.250000 |
| 80 | 0.125000 | 0.222222 | 0.049383 | 0.049383 |
| 100 | 0.000000 | 0.000000 | 0.000000 | 0.000000 |
| 150 | 0.000000 | 0.000000 | 0.000000 | 0.000000 |

Derivations: at `d = 25`, the linear progress is
`(25 - 10) / (100 - 10) = 1/6`; linear is `5/6`, its square is `25/36`, and
the inverse branch is `10/25`. At `d = 80`, linear is `(100 - 80)/90 = 2/9`,
its square is `4/81`, inverse is `1/8`, so the tapered value is `4/81`.

### T2. Rolloff scale and degenerate ranges

Same sound and listener as T1, `SoundService.RolloffScale = 2`:

| `d` | `Inverse` | `InverseTapered` |
|---|---|---|
| 10 | 1.000000 | 1.000000 |
| 25 | 0.250000 | 0.250000 |
| 40 | 0.142857 | 0.142857 |
| 80 | 0.066667 | 0.049383 |
| 100 | 0.000000 | 0.000000 |

A scale of 0 leaves `Inverse` at 1 for every `d < 100`; `InverseTapered` then
equals `LinearSquare`.

Degenerate ranges, any mode:

| `RollOffMinDistance` | `RollOffMaxDistance` | `d` | Gain |
|---|---|---|---|
| 50 | 50 | 50 | 1.000000 |
| 50 | 50 | 50.001 | 0.000000 |
| 60 | 50 | 60 | 1.000000 |
| 60 | 50 | 60.001 | 0.000000 |

A minimum distance of 0 with `Inverse` gives gain 0 for every `d > 0` and 1 at
`d = 0` (C5).

### T3. Legacy volume composition

Setup: a non-positional `Sound`, or a positional one at rolloff gain 1 unless
stated.

| `Sound.Volume` | Group chain volumes | Rolloff gain | Audible amplitude |
|---|---|---|---|
| 1 | none | 1 | 1.000000 |
| 0.5 | none | 1 | 0.500000 |
| 0.5 | 0.5 | 1 | 0.250000 |
| 0.5 | 0.5, 2 | 1 | 0.500000 |
| 0.5 | 0.5, 0.5 | 1 | 0.125000 |
| 0.5 | 0.5, 0.5 | 0.8 | 0.100000 |
| 1 | 0.5 | 0 | 0.000000 |
| 100 (clamped to 10) | 2 | 1 | 20.000000 |
| -3 (clamped to 0) | 0.5 | 1 | 0.000000 |
| 1 | 12 (clamped to 10), 0.5 | 1 | 5.000000 |

`PlayLocalSound` of the 0.5/0.5/0.5 case must produce 0.125 at the moment of
the call, and the source instance's own playback state must not change.

### T4. Legacy playback state and events

A loaded 10-second sound, `PlaybackSpeed = 1`, no regions, not looped.

| Step | Expected state | Events |
|---|---|---|
| initial | `Playing` false, `IsPaused` true, `TimePosition` 0 | none |
| `Play()` | `Playing` true, position 0 | `Played(soundId)` |
| advance mixer 3 s | position 3 | — |
| `Pause()` | `Playing` false, position 3 | `Paused` |
| `Pause()` again | `Playing` false, position 3 | none |
| `Resume()` | `Playing` true, position 3 | `Resumed` |
| `Resume()` again | `Playing` true, position 3 | none |
| advance mixer 1 s | position 4 | — |
| `Playing = false` | `Playing` false, position 4 | none |
| `Playing = true` | `Playing` true, position 4 | none |
| `TimePosition = 7` | position 7 | none |
| `Stop()` | `Playing` false, position 0 | `Stopped` |
| `Play()` | `Playing` true, position 7 | `Played` |
| advance 3 s to the end | `Playing` false, position 0 | `Ended` |
| `Play()` | `Playing` true, position 7 | `Played` |

The post-`Stop()` `Play()` starts at 7 because `TimePosition` was last assigned
7 by a script, even though `Stop()` reset the visible position to 0. The
post-`Ended` `Play()` also starts at 7 for the same reason (decision; open
question 4). If no script had assigned a position, both would start at 0.

If the sound is destroyed at position 3, no `Stopped`, `Paused` or `Ended`
fires and no further events arrive.

### T5. Looping and regions

A 10-second looped sound (`PlaybackRegionsEnabled = true`,
`PlaybackRegion = (2, 6)`, `LoopRegion = (4, 5)`):

| Step | Position | Events |
|---|---|---|
| `Play()` | 2 | `Played` |
| advance 2 s | 4 | — |
| advance 1 s | 4 (wrapped from 5) | `DidLoop(soundId, 1)` |
| advance 1 s | 4 (wrapped from 5) | `DidLoop(soundId, 2)` |
| `Stop()` | 0 | `Stopped` |
| `Play()` | 2 | `Played` |
| advance 3 s | 4 (wrapped from 5) | `DidLoop(soundId, 1)` |

`Ended` never fires while looped. With `Looping` false at `PlaybackRegion =
(2, 6)`, advancing 4 seconds from position 2 produces `Ended` and no
`DidLoop`.

Region-clamping vectors:

| `PlaybackRegion` | `LoopRegion` | Effective playback | Effective loop |
|---|---|---|---|
| (2, 6) | (0, 4) | [2, 6] | [2, 4] |
| (2, 6) | (1, 9) | [2, 6] | [2, 6] |
| (2, 6) | (3, 3) | [2, 6] | [2, 6] |
| (3, 3) | (0, 0) | [0, 10] | [0, 10] |
| (-5, 4) | (2, 3) | [0, 4] | [2, 3] |
| (8, 20) | (0, 0) | [8, 10] | [8, 10] |

Assigning `PlaybackRegion = (6, 2)` raises an error and leaves the previous
range.

### T6. Doppler

`SoundService.DistanceFactor = 1`, `DopplerScale = 1`, so `c = 343` studs/s.
`PlaybackSpeed = 1`.

| Situation | Velocity (studs/s) | Doppler | Audible pitch multiplier |
|---|---|---|---|
| stationary source and listener | 0 | 1.000000 | 1.000000 |
| source moving away from listener | 34.3 | 0.909091 | 0.909091 |
| source moving toward listener | 34.3 | 1.111111 | 1.111111 |
| listener moving toward stationary source | 34.3 | 1.100000 | 1.100000 |
| listener moving away from stationary source | 34.3 | 0.900000 | 0.900000 |

With `DopplerScale = 2`, the source moving toward the listener at 34.3 studs/s
gives `343 / (343 - 68.6) = 1.250000`.

`TimePosition` must advance at `PlaybackSpeed` only; after 2 seconds of mixer
time at speed 1 it is 2 regardless of Doppler.

A global (non-positional) sound ignores both properties and always reports
Doppler 1.

### T7. Advanced default distance curve

An `AudioEmitter` with `DistanceAttenuationMode = Custom` and no custom curve,
a listener with no custom curve, both in the same interaction group, and a
distance `d`. `GetAudibilityFor` and the audible amplitude must equal:

| `d` | Gain |
|---|---|
| 0 | 1.000000 |
| 3.9 | 1.000000 |
| 4.0 | 1.000000 |
| 4.1 | 0.975610 |
| 4.5 | 0.888889 |
| 5.0 | 0.800000 |
| 10.0 | 0.400000 |
| 1000 | 0.004000 |
| 9000 | 0.000444 |
| 9999 | 0.000400 |
| 10000 | 0.000000 |
| 12000 | 0.000000 |

The values at 4.1, 4.5 and 5.0 reproduce the staff-observed data; the
implementation may use `f32` and should land within `1e-6` of the printed
values (the observed engine value at 4.1 was `0.975609779`).

Listener custom curve: with the emitter default and a listener curve
`{0: 1, 20: 0.5}`, at `d = 10` the listener contributes 0.75 and the product is
`0.4 * 0.75 = 0.300000`.

### T8. Advanced preset modes

`DistanceAttenuationBounds = (4, 100)`:

| `d` | `Linear` | `LinearSquared` | `Inverse` | `InverseTapered` |
|---|---|---|---|---|
| 4 | 1.000000 | 1.000000 | 1.000000 | 1.000000 |
| 52 | 0.500000 | 0.250000 | 0.076923 | 0.076923 |
| 76 | 0.250000 | 0.062500 | 0.052632 | 0.052632 |
| 88 | 0.125000 | 0.015625 | 0.045455 | 0.015625 |
| 100 | 0.000000 | 0.000000 | 0.040000 | 0.000000 |
| 150 | 0.000000 | 0.000000 | 0.026667 | 0.000000 |

`Inverse` has no upper cut-off; `InverseTapered` reaches zero at the upper
bound.

### T9. Advanced curves and angle attenuation

Custom distance curve `{0: 0, 10: 1, 20: 0.5, 100: 0}`:

| `d` | Gain |
|---|---|
| 0 | 0.000000 |
| 5 | 0.500000 |
| 10 | 1.000000 |
| 15 | 0.750000 |
| 20 | 0.500000 |
| 50 | 0.312500 |
| 100 | 0.000000 |
| 150 | 0.000000 |

A one-point curve `{30: 0.25}` returns 0.25 at every distance. Passing `nil`
or an empty table restores the default curve and makes `GetDistanceAttenuation`
return an empty table.

Angle curve `{0: 1, 90: 0.5, 180: 0}`:

| Angle (degrees) | Gain |
|---|---|
| 0 | 1.000000 |
| 45 | 0.750000 |
| 90 | 0.500000 |
| 135 | 0.250000 |
| 180 | 0.000000 |

Combined audibility: emitter distance 0.8, emitter angle 0.75, listener
distance 0.9, listener angle 0.5, groups equal, gives
`0.8 * 0.75 * 0.9 * 0.5 = 0.270000`. Changing the listener group to `"other"`
gives 0.

### T10. Advanced graph gain and mixing

Values are before the output clip unless the row says otherwise.

| Configuration | Path gains | Expected amplitude |
|---|---|---|
| Player 2 -> Fader 0.5 -> Fader 0.25 -> Emitter -> Listener | `2 * 0.5 * 0.25 * 0.8` | 0.200000 |
| Players 1 and 0.5 -> one Fader input 0.5 -> Emitter 0.5 | `(1 + 0.5) * 0.5 * 0.5` | 0.375000 |
| Player 1 -> two Emitters, audibility 0.5 and 0.25, one Listener | `1 * 0.5 + 1 * 0.25` | 0.750000 |
| Two Players 1 and 2, each through its own Emitter at 0.5 and 0.25 | `1 * 0.5 + 2 * 0.25` | 1.000000 |
| Player 1 -> Fader 0 (Bypass true) -> Emitter 0.5 | `1 * 1 * 0.5` | 0.500000 |
| Players 1 and 1 -> Device Output directly | `1 + 1`, clipped | 1.000000 |
| Players 0.5 and 0.5 -> Device Output directly | `0.5 + 0.5` | 1.000000 |
| Mismatched interaction groups | product includes 0 | 0.000000 |

Fan-out does not divide a stream: the two-emitter row uses full amplitude on
each path.

### T11. Wire connectivity

| Source | Source pin | Target | Target pin | `Connected` |
|---|---|---|---|---|
| `AudioPlayer` | `Output` | `AudioDeviceOutput` | `Input` | true |
| `AudioPlayer` | `Output` | `AudioEmitter` | `Input` | true |
| `AudioListener` | `Output` | `AudioDeviceOutput` | `Input` | true |
| `AudioPlayer` | `Output` | `AudioDeviceOutput` | `Sidechain` | false |
| `AudioPlayer` | `Output` | `AudioPlayer` | `Input` | false |
| `AudioPlayer` | `output` | `AudioDeviceOutput` | `Input` | false (case-sensitive) |
| `nil` | `Output` | `AudioDeviceOutput` | `Input` | false |
| `AudioPlayer` | `Output` | `nil` | `Input` | false |
| `AudioFader` A | `Output` | `AudioFader` B | `Input` | true |
| `AudioFader` B | `Output` | `AudioFader` A | `Input` | false, because A -> B is already connected |
| `AudioCompressor` A | `Output` | `AudioCompressor` B | `Sidechain` | true |

Additional assertions:

- A wire whose own parent is `nil` is not connected, even when both endpoints
  are valid and in the `DataModel`.
- A valid wire becomes disconnected when either endpoint is destroyed or
  unparented, and the surviving endpoint receives `WiringChanged(false, ...)`.
- `GetConnectedWires("Output")` returns the connected wires that leave that pin
  only; an unknown pin name returns an empty array.
- `GetInputPins` and `GetOutputPins` return the lists in 8.2, in the order
  shown.
- `RenameToDefault()` changes the pin names to `Output` and `Input` without
  changing the endpoint instances.

### T12. Advanced playback

A loaded 8-second asset, `AutoLoad = true`, `AutoPlay = false`,
`PlaybackSpeed = 1`, no looping, default regions.

| Step | Expected state | Events |
|---|---|---|
| initial (before assignment) | `IsPlaying` false, `IsReady` false, `TimePosition` 0 | none |
| assign asset, load completes | `IsReady` true, `TimeLength` 8 | none (no `Loaded` event exists for `AudioPlayer`) |
| `Play()` | `IsPlaying` true, return `nil` | none |
| advance 3 s | `TimePosition` 3 | none |
| `Stop()` | `IsPlaying` false, `TimePosition` 3, return `nil` | none |
| `Play()` | `IsPlaying` true, starts at 3 | none |
| advance to 8 s | `IsPlaying` false, `TimePosition` 0 | `Ended` |

Scheduling, with `GetMixerTime()` equal to `T`:

- `Play(T + 2)` returns a unique integer id and leaves `IsPlaying` true
  (scheduled) with the position not advancing until the mixer reaches `T + 2`.
- `Cancel(id)` before `T + 2` returns true; after the action fires it returns
  false. `Cancel(nil)` returns false.
- `Play(T - 1)` schedules an action that applies on the next mixer update.
- Two scheduled actions each keep their own id; cancelling one does not affect
  the other.

Looping with `Looping = true` and `LoopRegion = (2, 4)`: playback wraps from 4
to 2 and fires `Looped` with no arguments each time; `Ended` never fires.

`PlaybackSpeed = 2`: after 1 second of mixer time the position has advanced 2.
At speed 0 it does not advance and no `Ended` fires.

### T13. Effect gain equations

The `Input` column is the signal level in dB relative to full scale. The
`Output` column is the resulting level; the `Gain` column is the amplitude
multiplier the effect applies, converted with `10^(dB/20)`.

| Effect | Input | Parameters | Output | Gain |
|---|---|---|---|---|
| Compressor | -4 dB | threshold -20 dB, ratio 4, makeup 0 | -16 dB | 0.251189 |
| Compressor | -4 dB | threshold -20 dB, ratio 4, makeup +6 dB | -10 dB | 0.501187 |
| Compressor | -30 dB | threshold -20 dB, ratio 4, makeup 0 | -30 dB | 1.000000 |
| Compressor | -30 dB | threshold -20 dB, ratio 4, makeup +6 dB | -24 dB | 1.995262 |
| Compressor | -4 dB | threshold -20 dB, ratio 1, makeup 0 | -4 dB | 1.000000 |
| Limiter | +6 dB | max level 0 dB | 0 dB | 0.501187 |
| Limiter | -6 dB | max level 0 dB | -6 dB | 1.000000 |
| Equalizer low band | 0 dB | low gain -6 dB | -6 dB | 0.501187 |
| Equalizer low band | 0 dB | low gain +6 dB | +6 dB | 1.995262 |
| Fader | 1.0 | volume 0.25 | — | 0.250000 |
| Fader | 1.0 | volume 0.25, bypass true | — | 1.000000 |

Gate hysteresis: thresholds -36 dB (low) and -24 dB (high). The gate starts
closed. An input of -20 dB opens it; after `Attack` the gain is 1. An input of
-30 dB leaves it open (between the thresholds). An input of -40 dB closes it;
after `Release` the gain is 0. The open/close state is not observable as a
property in either system.

### T14. Clamping and validation

| Write | Stored/effective value |
|---|---|
| `Sound.Volume = 12` | 10 |
| `Sound.Volume = -1` | 0 |
| `SoundGroup.Volume = 12` | 10 |
| `AudioPlayer.Volume = 12` | 10 |
| `AudioFader.Volume = 12` | 10 |
| `AudioDeviceInput.Volume = 5` | 3 |
| `Sound.PlaybackSpeed = 25` | 20 |
| `AudioPlayer.PlaybackSpeed = -1` | 0 |
| `Sound.TimePosition = -4` | 0 |
| `Sound.TimePosition = NaN` | error, unchanged |
| `PlaybackRegion = (6, 2)` | error, unchanged |
| `SetDistanceAttenuation({0: 1.5})` | error, previous curve kept |
| `SetAngleAttenuation({200: 0.5})` | error, previous curve kept |
| `SetDistanceAttenuation(nil)` | default curve restored |
| `SetAngleAttenuation(nil)` | constant 1 restored |

## 10. Open questions

Each entry states the canonical rustblox choice made above.

1. **Legacy rolloff formulas.** The enum page's `Linear` formula is
   dimensionally wrong, and a community measurement reported `Inverse` as
   `(a/x)^2` and `LinearSquare` as the fourth power because the meter read
   power. Canonical: the amplitude formulas in 5.3 (inverse `a/d`, linear
   `(b-d)/(b-a)`, square for `LinearSquare`). If the engine is later measured
   as amplitude and differs, the measurement wins.
2. **`SoundId` versus `AudioContent`.** The tracker declares both, and the
   reference does not state whether they are aliases or independent inputs to
   one playback engine. Canonical: two views of one asset, with the last write
   winning and `soundId` event arguments using the URI string.
3. **Asset changes during playback.** Canonical: changing the asset stops
   playback, resets `TimePosition` to 0 and unloads. The reference only says
   loading restarts.
4. **Position after natural end.** Canonical: 0, so a later `Play()` starts at
   the scripted seek value or 0. The reference does not state whether a
   completed sound keeps `TimePosition == TimeLength`.
5. **Loop-region clamping.** The reference's bullet "if `LoopRegion.Max` is
   greater than `PlaybackRegion.Max`, the loop starts at
   `PlaybackRegion.Max`" uses the wrong verb. Canonical: the loop end is
   clamped to the playback end. The other bullets are implemented literally.
6. **Playback start with regions.** `Play()` is documented to seek to the last
   script value or 0, while `PlaybackRegion.Min` is documented to be the start.
   Canonical: start at `max(seek, PlaybackRegion.Min)` when regions are active.
7. **Resume and the loop counter.** `Resume()` sets `Playing` true regardless
   of which operation stopped the sound, so it resumes a sound stopped through
   `Playing = false` as well as one paused by `Pause()`; it fires `Resumed` on
   any transition from not playing to playing. Only `Stop()` resets the loop
   counter; `Play()` after `Pause()` does not. The reference defines `Resume()`
   by its effect on `Playing` but does not enumerate the states it accepts.
8. **No valid legacy listener.** Canonical: positional sounds are silent and
   global sounds still play. The server is expected to advance state without
   rendering.
9. **`VolumetricAudio.Automatic`.** The release announcement defines phases in
   which `Automatic` changes meaning. Canonical: `Disabled` (phase one), with
   the phase exposed as host configuration. Revisit when the engine's phase is
   known.
10. **Volumetric advanced emitters.** The advanced emitter has no bounds or
    volume; its position is a point. Canonical: point source, no surface
    emission, regardless of `SoundService.VolumetricAudio`.
11. **Degenerate legacy rolloff ranges.** If `RollOffMaxDistance <=
    RollOffMinDistance`, the formulas divide by zero or contradict the gate.
    Canonical: the step rule in 5.3.
12. **The `Linear` formula as printed.** Canonical: the endpoint-correct form
    `(b - d)/(b - a)`. The published formula would give 1 at neither endpoint.
13. **`RolloffScale` scope and formula.** Canonical: it scales the inverse
    falloff only, using `a / (a + s*(d-a))`; it is ignored by `Linear` and
    `LinearSquare`. The original's exact formula is unverified.
14. **Doppler constants.** Canonical: 343 m/s, scaled by `DistanceFactor`;
    scaled velocity components and a `[1/16, 16]` clamp. Doppler shifts pitch
    but not the `TimePosition` clock. The engine's speed of sound, clamp and
    timeline behaviour are not public.
15. **Pan law.** Not public. Canonical: derive left/right gains from the
    listener's right vector and the direction to the emitter; tests assert
    only relative channel loudness.
16. **`PlayLocalSound` copy lifetime.** Canonical: snapshot at call, one-shot,
    ephemeral, source events untouched. Whether the copy tracks later property
    changes is not documented.
17. **`SoundGroup` property cycles.** The DOM prevents parent cycles, but the
    `SoundGroup` property could point to a group in a different tree. Canonical:
    accept it; the chain is still finite because group parents form a tree.
18. **`SoundGroup.Volume` default.** The dump says 0.5; the reference states no
    default. Canonical: 0.5.
19. **Effect base priorities.** The reference mentions per-class base
    priorities for `Priority == 0` but does not publish them. Canonical: all
    zero, ties by child order, so tests must use non-zero priorities.
20. **Effect/volume stage order.** Canonical: sound effects, then sound
    volume, then each group's effects and volume from nearest to root. Only
    level-dependent effects can observe the difference.
21. **DSP transfer functions.** The documented parameter meanings are fixed,
    but the exact filters, modulation depths, reverb topology and distortion
    curve are not public. Canonical: qualitative behaviour, bypass, defaults
    and the compressor/limiter/gate equations only.
22. **Compressor side-chain types.** Canonical: a `Sound` or `SoundGroup` for
    the legacy property; anything else behaves like `nil`. The reference says
    "the Sound or SoundGroup" without stating the fallback.
23. **`RespectFilteringEnabled` default.** The reference prose says true; the
    engine dump says false. Canonical: the engine dump's `false` (engine
    defaults win in this repository), with the conflict recorded. The
    replication rule itself follows the prose.
24. **Volume clamps and NaN.** Canonical: clamp to the documented range; NaN
    raises. The reference says "can be set between" without stating the
    out-of-range behaviour.
25. **Reverb presets.** The enum lists 24 values but the mapping to decay,
    density and diffusion is not public. Canonical: expose the enum, leave the
    numeric preset table implementation-defined.
26. **Undocumented members and sampling.** `GetListenerWorldCFrame`,
    `RenameToDefault`, `Wire.Connected` transitions, `GetPlaybackState`, the
    device enumeration, recording and debug functions have no public
    description, and `GetWaveformAsync` does not publish its sampling grid.
    Canonical behaviours are stated where the meaning is clear; the rest are
    absent from the compatible surface. `RenameToDefault` resets the two pin
    names; `GetListenerWorldCFrame` returns the listener CFrame;
    `GetWaveformAsync` samples evenly across the requested range; device and
    recording members are not implemented until documented.
27. **Mixing legacy and advanced audio at the device.** No public rule exists
    for priority, ducking or clipping between the two systems. Canonical: sum
    both at the output device and clamp.
28. **Wire placement and cycles.** Canonical: a wire must be in the same
    `DataModel` as both endpoints; a cycle-creating wire stays disconnected
    without an error. The original may error or may connect off-tree wires.
29. **Fan-in weighting.** Canonical: equal-weight summation at an input pin.
    The reference says an emitter may be fed by one or more wires but does not
    define weighting.
30. **`WiringChanged` order across endpoints.** Canonical: source first, then
    target, then deferred per `SignalBehavior`. The reference does not state
    an order.
31. **`GetPlaybackState` strings.** Undocumented. Canonical: `"Playing"` or
    `"Stopped"` only. The original may return additional states such as
    `"Loading"`.
32. **`GetAudibilityFor` eligibility.** Canonical: returns 0 for a mismatched
    interaction group, a missing position or an invalid listener. The
    reference only says it accounts for distance and angle curves.
33. **`AudioListener:Reset`.** Undocumented. Canonical: clears acoustic
    simulation history and is otherwise a no-op.
34. **Curve validation.** Canonical: reject out-of-range keys/values and tables
    over 400 entries with a script error, leaving the old curve. The reference
    states the expected ranges but not the failure mode.
35. **Default advanced distance curve and listener default.** Canonical: the
    emitter default is the fixed `4/d` curve from 4 to 10,000 studs, with no
    listener default attenuation; `DistanceAttenuationBounds` affects presets
    only. The staff reply confirms the emitter curve; the listener default is
    inferred from the observed single factor and contradicts the method
    descriptions' "inverse rolloff" wording.
36. **Acoustic simulation.** Canonical: gating only; `Default` resolves to
    enabled when the global switch is on. The occlusion, diffraction and
    reverb algorithms are not implemented.
37. **`AudioDeviceOutput.Player` routing.** Canonical: `nil` is audible to
    everyone; a set player is audible only to that player; a client-side
    output for another player is silent.
38. **`AudioWindowSize` resolution.** The reference says larger windows give
    more spectrum data but does not publish bin counts. Decided in §8.14: the
    window is 1024/4096/16384 frames, the transform length equals the window,
    the hop is half a window and the spectrum has `window / 2 + 1` bins with a
    periodic Hann window. Tests assert 513 bins for `Small` and that a 6 kHz
    tone peaks at bin 128.
39. **Channel up/down-mix coefficients.** Not public. Canonical: preserve
    matching channels and leave unmatched channels silent; do not invent
    weighting. Tests assert pin routing, not sample values.
40. **Output clipping.** Canonical: hard clamp each sample to `[-1, 1]` after
    summing. The reference does not describe the limiter at the device.
41. **Automatic listener creation.** Canonical: create only the instances
    listed for `Camera` and `Character`, do not replace an existing developer
    listener, and treat `Default` as none unless the host enables voice. The
    precedence between the developer listener and the automatic one is not
    documented.

## 11. Non-goals and compatibility notes

- This spec does not define an asset format, decoder, resampler or mixer
  implementation. It defines which numbers the implementation must produce and
  when.
- It does not define replication. The tags in T1 are quoted to explain which
  state is local; a networked host must reproduce the documented replication
  behaviour in `rbx-net`.
- It does not define acoustic simulation, voice transport, recording, text to
  speech or speech recognition. Only their instance surfaces and gating
  properties are described.
- It does not reproduce undocumented engine internals: no internal property
  names, no hidden replication events and no base-priority tables are treated
  as compatible surface.
- Where the public reference and the pinned dump disagree, the dump wins for
  engine defaults and member shapes, while the reference wins for documented
  behaviour. Each such conflict appears in section 10.
- The numeric vectors assume a synthetic mixer clock and a content provider
  that can supply a deterministic asset of a known duration and waveform.
  Tests must not use the network, wall-clock timing or real audio hardware.

## 12. Implementation notes (rustblox)

`crates/rbx-audio` implements this spec without `rbx-dom`: instances are
plain structs keyed by `u64`, and decoded audio enters through the
`SampleSource` trait. The notes below record choices the numeric sections do
not pin down.

- **Legacy stage order.** `legacy_stages` builds, in order, the sound's enabled
  effects by descending `Priority`, `Sound.Volume`, each group's effects and
  volume from nearest to root, and the rolloff gain. Ties inside one node keep
  child-list order.
- **Level detection in the offline mixer.** The compressor, limiter and gate
  read the peak absolute sample of the current interleaved frame (the sidechain
  frame for a compressor with a connected `Sidechain`). The gate advances by
  `1 / sample_rate` per frame and ramps linearly over `Attack`/`Release`.
- **Legacy effects without published transfer functions.** Chorus, distortion,
  echo, flange, pitch shift, reverb and tremolo keep their properties,
  defaults, priority and bypass semantics but pass the signal through in the
  offline mixer. The equalizer's one-pole band split and the equalizer,
  compressor, limiter and gate gains follow 6.5.
- **Channel mapping.** Output buffers are interleaved; a source channel maps to
  the output channel with the same index and unmatched output channels stay
  silent. The graph mixer defaults to mono and its channel count is
  configurable.
- **Derived wire connectivity.** `Connected` is recomputed from wire properties
  and the node tree. Wires are considered in ascending creation id order, so a
  cycle is rejected for the later wire and the earlier edge survives.
  `Sidechain` edges participate. Recomputing after a wire is removed can
  connect a previously cycle-blocked wire.
- **`WiringChanged` delivery.** Source endpoint first, then target. An endpoint
  that has been destroyed or removed receives no event; the surviving endpoint
  still does.
- **Spatial coupling in the offline graph.** A listener's output is the sum of
  the streams arriving at every emitter's `Input`, weighted by that emitter's
  audibility for the listener. Evaluator memoisation is per frame; a spatial
  path that feeds a listener back into one of its own emitters contributes
  silence for that frame instead of recursing.
- **Scheduled player state.** `AudioPlayer.IsPlaying` is true while a scheduled
  `Play` is pending. Cancelling the only pending `Play` clears it. A scheduled
  `Stop` keeps `IsPlaying` true until its mixer time arrives.
- **Asset replacement.** Replacing a legacy `Sound` asset clears the scripted
  seek position along with the live position, because the new asset has not
  been seeked within. The spec's `Play()` rule then starts the new asset at its
  region start.
- **Loop event bound.** One `advance` call materialises at most 1,000,000
  `DidLoop`/`Looped` events. A larger (pathological) step still advances the
  loop counter fully and emits one event carrying the final count.

### 12.1 Host integration (this revision)

`crates/player/src/engine/audio.rs` connects `rbx-audio` to the DOM and the
Luau host. The boundary itself lives in the new `rbx-script` module
`audio.rs`, so the script host never depends on the audio crate. These notes
record the choices the numeric sections leave open.

- **The service boundary.** `rbx_script::AudioService` is the host-facing
  trait: it advances the mixer, queues observable events, answers
  host-computed properties, routes host-owned writes and dispatches methods.
  `rbx_script::SoundAssetResolver` is the content-provider trait; it returns
  already decoded interleaved PCM as a `SoundAsset`. The host exposes a
  service's methods only when `has_method` reports them, and reads
  host-computed properties through the service before falling back to the
  stored tree value.
- **Frame row.** The scheduler advances the mixer once per frame, after the
  physics step and before `PostSimulation` dispatch, using the frame's
  wall-clock delta rather than `simDelta`. The mixer therefore keeps its own
  monotonic clock and is not limited by the physics 16-step cap. Boundary
  events are drained immediately after the advance and follow
  `SignalBehavior`. A zero-length frame still synchronises the tree (asset
  changes, loads and graph edits) but does not move any playhead.
- **Legacy mirroring.** Each frame walks the tree in preorder. Every `Sound`
  gets a `rbx_audio::Sound`; `Volume`, `PlaybackSpeed`, `Looped`, the regions,
  the rolloff properties and the `SoundGroup` property are mirrored. Direct
  child `SoundEffect` instances update the legacy effect chain in child-list
  order; `SoundGroup` nesting comes from the group's parent chain, and each
  group's direct children update its effects.
- **Legacy positions.** A positional sound's emitter is the parent
  `Attachment`'s world frame (the owning part's `CFrame` composed with the
  attachment's local frame) or the parent `BasePart`'s centre. A sound whose
  parent is anything else is global and has rolloff gain 1. The legacy
  listener follows `SoundService.ListenerType`; a tree without a
  `SoundService` uses the `Camera` default. Positional sounds with no valid
  listener get gain 0, and global sounds ignore the listener. Emitter and
  listener velocities for Doppler are the per-frame world-position deltas of
  the emitter and the listener, divided by the scheduler delta; the
  `DistanceFactor`/`DopplerScale` values come from `SoundService` and default
  to 3.33 and 1. The gains are refreshed every frame, so a moving part or
  camera updates rolloff, panning and pitch without an audio property write.
- **Deprecated aliases.** `Sound.EmitterSize`/`MinDistance` read and write
  `RollOffMinDistance`, `MaxDistance` reads and writes `RollOffMaxDistance`,
  `Pitch` reads and writes `PlaybackSpeed`, and `isPlaying` reads and writes
  `Playing`, all through the canonical host-owned path so their clamps match
  the canonical property.
- **Advanced mirroring.** The graph is synchronised in two passes (all nodes,
  then parents and node data, then wires), followed by removal of detached
  nodes and wires. Emitter and listener frames come from `PositionType`:
  `Parent` or `PositionInstance`, resolved through `Attachment`, `Camera` or a
  `BasePart`'s `CFrame`. `AudioPlayer`, device nodes, faders, equalizer,
  compressor, limiter, gate and channel layouts copy their documented
  properties into the graph; spectral effects keep their pins and bypass
  state.
- **Wiring.** Endpoint and pin writes are applied eagerly to the graph, not
  only at the next frame, so a wire connects as soon as its properties are
  set. `Connected` is always derived from the graph. `WiringChanged` is
  delivered to both endpoints with the source first; because the audio graph's
  change record names the other end and the pin but not the receiving
  endpoint, the endpoint is derived from the wire's current binding, with a
  fallback to the surviving side after a retarget or detach.
- **Asset loading.** A new asset reference is resolved on the next
  synchronisation or on the first playback/property access, whichever comes
  first. A successful resolution calls the state machine's load entry point
  and queues `Loaded`; a miss leaves the instance unloaded without an event.
  Without a resolver the state stays loading and playback is silent.
- **Decode worker.** The player's content phase calls
  `ContentProvider::step_background`. The first such call starts one persistent
  decode thread with a 64-task bounded queue. Bytes are still read on the frame
  thread, so a local package read and its failure stay in request order, but
  every audio decode runs on the worker; image, mesh and container decodes
  keep running in the content phase so their readiness timing is unchanged.
  Completed
  jobs are applied on the frame thread strictly from the front of an in-flight
  queue: a slow first decode delays every later terminal transition, so
  `Loading`, `Success`, `Failure`, `AssetFetchFailed` and consumer events keep
  request order. The call never blocks; an unfinished job stays in flight for a
  later phase. `ContentProvider::step` stays synchronous for tests and for
  callers that need the result immediately. A content phase that resumes a
  parked `PreloadAsync` or `InsertService:LoadAsset` uses the blocking step,
  so those calls observe their snapshot's terminal status in that phase rather
  than depending on thread scheduling. Dropping the provider closes the task
  channel and joins the worker.
- **`PlayLocalSound`.** The copy is a new mixer voice holding the source's
  asset, volume, speed, rolloff and group chain, positioned at the source's
  current `TimePosition`. It is not looped, has no observable events, and the
  source's `Playing` state is untouched. It is dropped when its one-shot
  playback completes.
- **Rendering hooks.** `AudioHost::render_mix(frames)` renders mono 48 kHz
  interleaved `f32` from the current state without moving playheads;
  `AudioHost::render_mix_stereo(frames)` is the two-channel variant that applies
  the stored legacy pan gains and calls `GraphMixer::render_stereo`. The
  scheduler's row is the only thing that advances the clock. Legacy voices
  start at the sound's current `TimePosition`; the advanced graph is rendered
  from a clone of its state through `GraphMixer`, and both systems are summed
  at the device before the final `[-1, 1]` clamp. Both hooks allocate their
  output, so a device host pulls them from a producer thread and never from a
  real-time callback.
- **Not covered by this revision.** `PlayOnRemove` detached playback,
  `GetWaveformAsync`, device enumeration, recording, speech nodes and the
  acoustic-simulation algorithms remain property-only or absent; their
  properties and pins exist, but this revision does not render them.

### 12.2 Stereo panning and the stereo mixer

- Legacy panning (5.7) uses the listener's `right` axis and the direction from
  the listener to the emitter with a constant-power law:
  `lateral = clamp(dot(direction, right), -1, 1)`,
  `theta = (lateral + 1) * pi / 4`, `left = cos(theta)` and
  `right = sin(theta)`. A coincident source, a zero axis or non-finite input is
  centred. `rbx_audio::math::pan_gains` implements the law.
- `LegacyVoice::mix_into_stereo` runs the voice's processing stages on the
  left/right pair and then applies the pan gains. A mono source feeds both
  pre-pan channels; a stereo source keeps its first two channels. The player
  host computes each playing sound's `(left, right)` gains during its per-frame
  tree sync: a positional sound uses `pan_gains(listener_right, emitter -
  listener_position)`, a positional sound with no valid listener gets
  `(0, 0)`, and a global sound gets `(1, 1)` so it is duplicated at full
  amplitude rather than attenuated by the centre gains.
- `GraphMixer::render_stereo` switches the mixer to two channels. Each listener
  down-mixes an emitter's stream to its first channel and pans that mono
  contribution with the same law; non-spatial paths are duplicated to both
  channels, and a genuinely stereo source keeps its channels. The mono
  `render` path is unchanged.
- The constant-power law makes the two channel gains satisfy
  `left^2 + right^2 = 1`, so tests assert relative channel loudness rather than
  a particular centre level, per open question 15.

### 12.3 System device output (rustblox choice)

`player play` connects the host's stereo render hook to cpal's default output
device. `crates/player/src/client/audio_out.rs` owns this path; `rbx-audio`
stays device-independent.

- **Rate.** The mixer stays at 48 kHz and the device keeps its default
  configuration. The producer converts mixer frames to the device rate with a
  streaming linear interpolator whose fractional position and previous frame
  carry across blocks. A 44.1 kHz device therefore plays at wall-clock pace
  instead of being forced to open at 48 kHz.
- **Threading.** The frame loop is the only producer. After each scheduler
  frame it renders `Engine::render_audio_stereo` into a bounded
  single-producer/single-consumer ring and tops the ring up to 60 ms of device
  frames. The ring stores 500 ms at most and travels as atomic `f32` bit
  patterns, so the producer never waits for the consumer and no lock or
  `unsafe` storage is needed.
- **Consumer.** cpal's callback is the only consumer. It copies whole stereo
  frames into the device buffer and maps them to the device's channel layout:
  mono averages the pair, stereo keeps it, and extra channels stay silent. It
  reuses a scratch buffer and does not lock, resample or call the engine.
- **Underruns.** An empty ring leaves the remainder of the device buffer at the
  sample format's silence value. A short silence is preferable to blocking the
  frame loop or fabricating samples.
- **Device loss.** A stream error is reported as one typed warning and the
  producer stops; the host and all scripts keep running with silent audio.
- **No device.** A missing default output device, an unsupported sample format
  or a stream that cannot start or play is likewise a warning, not an error.
  The command keeps the window and the session alive.
- **Mute.** `player play --mute` skips device discovery and produces no
  warning. It is the deterministic choice for tests and headless CI.
- **Scope.** Device enumeration, output-device selection and recording remain
  absent; the host always uses the default output device. The mixer clock and
  script-observable playback state are unaffected by how much audio the ring
  holds.
- **Master volume.** `UserGameSettings.MasterVolume` reaches the mixer through
  `AudioHost::set_master_volume`. The host settings code calls it when the
  setting changes; the mixer multiplies the finished legacy and advanced sum by
  the clamped `[0, 1]` value before the device clamp, so a master volume of 0
  is silent and 1 is unity. Server contexts leave it at 1.

### 12.4 Null backend, capture and frame budget

`player play --audio null` and every `--audio-capture` run use the null
backend. It never opens a device. The output advances by the same `delta` the
scheduler used, accumulates `delta * 48_000` mixer frames, renders them in
blocks of at most 1,024 frames (21.3 ms) and discards or records them. A
recording is interleaved stereo signed 16-bit PCM at 48 kHz with a patched WAV
header. Because the frame loop is the clock, a fixed `--dt` produces exactly
the same number of frames and samples for the same run.

Threading and latency:

- the mixer and all rendering run on the frame thread; only the optional cpal
  consumer and the content decode worker have threads;
- device mode targets 60 ms of buffered device audio, holds at most 500 ms and
  lets the device callback convert one callback-sized block at a time;
- null and capture mode have no device queue beyond the in-flight block, so the
  added latency is one 1,024-frame block (21.3 ms) while a block is rendered;
- the content worker's queue holds 64 tasks; extra requests wait in the
  provider's request queue for a later frame.

**Measured cost.** On the reference workstation (release build, 48 kHz stereo,
800-frame frames), rendering the engine mix plus the per-frame sound
synchronisation took about **0.4 ms per frame for 17 simultaneous voices**,
including one positional voice; a debug build measured about **1.4 ms per
frame** for the same place. Both leave the 16.7 ms frame budget intact for a
60 fps client. These are measurements of the null backend, not a guarantee for
much larger voice counts.

### 12.5 Script streams, metering and the absent media backends (this revision)

- **Buffers and analysis** live in `rbx-audio`: `stream::StreamRing` is the
  fixed-capacity interleaved ring with its overrun/underrun counters,
  `analysis::SpectrumAnalyzer` is the windowed FFT and meter, and
  `effects::FilterParams`/`FilterProcessor` are the `AudioFilter` response and
  processor. All three are clock-free and unit-tested.
- **The frame tap** is `rbx-audio::tap::GraphTap`: a read-only evaluation of
  the graph upstream of one pin over a fixed frame count. The host calls it
  once per scheduler frame, before advancing playheads, to meter analyzers,
  fill readers and append to a recording. The tap is stateless by design; the
  stateful processors it skips are listed in §8.14.
- **The host wiring** is `player::engine::audio::AudioHost`: it owns one
  `StreamRing` per stream node, one `SpectrumAnalyzer` per analyzer and one
  recording per recorder, mirrors `Layout`/`WindowSize`/`SpectrumEnabled`
  from the tree on the ordinary sync pass, drains writers at the device rate
  and resolves `rbxtemp://recorder/<id>` content without a resolver.
- **Typed failures** use `rbx_script::AudioServiceError::Unavailable`, which
  renders as `<Class>:<Member> is unavailable: <reason>`. The video, stream and
  media members are dispatched by `AudioHost`; `TextGenerator` and
  `WebStreamClient` are in `rbx-script`'s `media_api` because they have no
  audio graph role. The exact messages in §8.15 are asserted one per member by
  `crates/player/tests/audio_media_api.rs`.
- **Server contexts** carry a `server` flag on the audio host: analyzers meter
  zero and `GetSpectrum` is empty there, while stream buffers and recordings
  still work because they are script-side state.
- **What a future revision needs.** Video playback, frame sampling and
  waveform/spectrum-from-speech need a codec or synthesis backend; text
  generation needs a language-model service; `RealtimeMedia` and
  `WebStreamClient` need their transports. None of them can be emulated from
  local data, which is why the members raise instead of returning silence or
  empty values.
