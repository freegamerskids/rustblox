# Tweening and skeletal animation

## 1. Scope

This spec covers the two time-driven property systems of the engine:

- **TweenService** — `TweenInfo`, `TweenService:Create`, `TweenService:GetValue`,
  `TweenBase:Play/Pause/Cancel`, `TweenBase.PlaybackState`, the `Completed`
  event, channel conflicts on one property, and the interpolation rules for
  every tweenable property type.
- the deprecated `GuiObject:TweenPosition`/`TweenSize`/`TweenSizeAndPosition`
  helpers, which are a thin, conflict-checked front end over the same timeline
  (section 6.10).
- The **animation system** — `Animator`, `AnimationTrack`, `AnimationController`,
  `Animation`, `KeyframeSequence`, `Keyframe`, `Pose`, `KeyframeMarker`, the
  pose-easing styles, marker and keyframe events, weight/priority blending,
  and the application of a blended pose to `Motor6D.Transform`.

It also states where in the frame each system updates, refining rows 3, 4 and
8 of `docs/spec/frame-pipeline.md`.

It does **not** cover:

- `TweenService:SmoothDamp` (a separate spring helper, not part of the tween
  lifecycle);
- binary or XML layouts of `KeyframeSequence` (covered by the format specs);
- character movement, Humanoid state machines, or `AnimationConstraint` rigs
  (covered by `physics.md`);
- replication wire formats (covered by `net-replication.md`);
- animation graph / curve animation assets, inverse kinematics, facial
  animation and root-motion driven locomotion.

Values are `f32` unless a section says otherwise. Test tolerances are stated
per vector group. The word **Decision** marks a canonical rustblox choice where
the public sources are silent or contradictory; those choices are repeated in
the open-questions section.

## 2. Sources

### 2.1 Roblox Creator Documentation

- [S1] `TweenInfo` datatype:
  <https://create.roblox.com/docs/reference/engine/datatypes/TweenInfo>
- [S2] `TweenService` class:
  <https://create.roblox.com/docs/reference/engine/classes/TweenService>
- [S3] `TweenBase` class:
  <https://create.roblox.com/docs/reference/engine/classes/TweenBase>
- [S4] `Tween` class:
  <https://create.roblox.com/docs/reference/engine/classes/Tween>
- [S5] `EasingStyle` enum:
  <https://create.roblox.com/docs/reference/engine/enums/EasingStyle>
- [S6] `EasingDirection` enum:
  <https://create.roblox.com/docs/reference/engine/enums/EasingDirection>
- [S7] `PlaybackState` enum:
  <https://create.roblox.com/docs/reference/engine/enums/PlaybackState>
- [S8] `Animator` class:
  <https://create.roblox.com/docs/reference/engine/classes/Animator>
- [S9] `AnimationTrack` class:
  <https://create.roblox.com/docs/reference/engine/classes/AnimationTrack>
- [S10] `AnimationController` class:
  <https://create.roblox.com/docs/reference/engine/classes/AnimationController>
- [S11] `Animation` class:
  <https://create.roblox.com/docs/reference/engine/classes/Animation>
- [S12] `KeyframeSequence` class:
  <https://create.roblox.com/docs/reference/engine/classes/KeyframeSequence>
- [S13] `Keyframe` class:
  <https://create.roblox.com/docs/reference/engine/classes/Keyframe>
- [S14] `Pose` class:
  <https://create.roblox.com/docs/reference/engine/classes/Pose>
- [S15] `PoseBase` class:
  <https://create.roblox.com/docs/reference/engine/classes/PoseBase>
- [S16] `KeyframeMarker` class:
  <https://create.roblox.com/docs/reference/engine/classes/KeyframeMarker>
- [S17] `AnimationClip` class:
  <https://create.roblox.com/docs/reference/engine/classes/AnimationClip>
- [S18] `AnimationPriority` enum:
  <https://create.roblox.com/docs/reference/engine/enums/AnimationPriority>
- [S19] `Motor6D` class:
  <https://create.roblox.com/docs/reference/engine/classes/Motor6D>
- [S20] `JointInstance` class:
  <https://create.roblox.com/docs/reference/engine/classes/JointInstance>
- [S21] `PoseEasingStyle` enum:
  <https://create.roblox.com/docs/reference/engine/enums/PoseEasingStyle>
- [S22] `PoseEasingDirection` enum:
  <https://create.roblox.com/docs/reference/engine/enums/PoseEasingDirection>
- [S23] *UI animation/tweens*, the engine's tweening guide:
  <https://create.roblox.com/docs/ui/animation>
- [S24] `GuiObject` class, including the deprecated `TweenPosition`,
  `TweenSize` and `TweenSizeAndPosition`:
  <https://create.roblox.com/docs/reference/engine/classes/GuiObject>

### 2.2 Tracker facts

- [T1] `Full-API-Dump.json` from
  `MaximumADHD/Roblox-Client-Tracker` at commit
  `4b5c98b994505976bace94f57b458306d223e7f2` (client `0.750.0.7502041`),
  read through the project's generated reflection database
  (`crates/rbx-reflection/data/reflection.bin`). Used for member names,
  parameter lists, tags, enum item names and values. The raw dump is not
  vendored.
- [T2] The same tracker revision's `ReflectionMetadata.xml` was **not** used;
  no description text from it appears here.

The reflection database confirms, among other facts:

- `TweenService` is a `NotCreatable, Service` class with `Create`,
  `GetValue`, `GetValueFromTweenInfo`, and `SmoothDamp`.
- `TweenBase` declares `PlaybackState`, `Play`, `Pause`, `Cancel`, and the
  `Completed` event; `Tween` adds `Instance` and `TweenInfo`.
- `Animator` is an ordinary `Instance` with `LoadAnimation`, `GetPlayingAnimationTracks`,
  `GetTrackByAnimationId`, `StepAnimations`, and `AnimationPlayed`.
- `AnimationTrack` is `NotCreatable`, with `Animation`, `IsPlaying`, `Length`,
  `Looped`, `Priority`, `Speed`, `TimePosition`, `WeightCurrent`, `WeightTarget`,
  `Play`, `Stop`, `AdjustSpeed`, `AdjustWeight`, `GetMarkerReachedSignal`,
  `GetTimeOfKeyframe`, and the `DidLoop`, `Ended`, `KeyframeReached` and
  `Stopped` events.
- `KeyframeSequence` inherits `AnimationClip` and has `Loop`, `Priority`,
  `Length`, `AddKeyframe`, `GetKeyframes`, `RemoveKeyframe`.
- `PoseBase` declares `EasingStyle`, `EasingDirection` and `Weight`; `Pose`
  adds `CFrame`.
- Enum item values: `EasingStyle` `Linear=0`, `Sine=1`, `Back=2`, `Quad=3`,
  `Quart=4`, `Quint=5`, `Bounce=6`, `Elastic=7`, `Exponential=8`,
  `Circular=9`, `Cubic=10`, `Bezier=11`, `Spring=12`; `EasingDirection`
  `In=0`, `Out=1`, `InOut=2`; `PlaybackState` `Begin=0`, `Delayed=1`,
  `Playing=2`, `Paused=3`, `Completed=4`, `Cancelled=5`;
  `AnimationPriority` `Idle=0`, `Movement=1`, `Action=2`, `Action2=3`,
  `Action3=4`, `Action4=5`, `Core=1000`; `PoseEasingStyle` `Linear=0`,
  `Constant=1`, `Elastic=2`, `Cubic=3`, `Bounce=4`, `CubicV2=5`;
  `PoseEasingDirection` `In=0`, `Out=1`, `InOut=2`.

### 2.3 Community observations

- [C1] Community reimplementation of the tween easing curves with measured
  maximum absolute error against `TweenService:GetValue` per curve:
  <https://devforum.roblox.com/t/custom-tweening/3897708/3>.
  The measured errors are below `5e-7` for every curve. This is the source of
  the exact Elastic constants used here; the other curves are the standard
  polynomial, sine, circular, exponential, bounce and back forms.
- [C2] Community easing-library thread listing the same standard forms:
  <https://devforum.roblox.com/t/luau-easing-styles-implementation/2806396>.
- [C3] Developer Forum request for the easing equations, including a staff
  confirmation by omission that the curves are internal and a community note
  that `GetValue` returns `0` for alpha below `0` and `1` for alpha above `1`:
  <https://devforum.roblox.com/t/provide-the-equations-used-for-easing-styles/4301251>.
- [C4] MicroProfiler observation that tween updates are batched once per
  `Heartbeat`, after physics and before the render step, and run serially:
  <https://devforum.roblox.com/t/server-sided-tweens-vs-server-sided-animations-which-is-more-performance-heavy/4327690>.
- [C5] Community confirmation that `DelayTime` delays only the start of the
  tween, not the time between repeats:
  <https://devforum.roblox.com/t/how-to-add-delaytime-to-tween-to-make-it-wait-then-reverse/2317151>,
  <https://devforum.roblox.com/t/how-to-get-tween-to-wait-between-reverse/405562>.
- [C6] Community confirmation that `Cancel` leaves the properties where they
  are and resets the tween's progress variables:
  <https://devforum.roblox.com/t/has-tweencancel-behaviour-been-changed/98684>.
- [C7] Community reports of the property/type validation error text and of
  enum-backed properties being reported as `int`/`token` instead of `EnumItem`:
  <https://devforum.roblox.com/t/create-property-cannot-be-tweened-due-to-type-mismatch/2277197>,
  <https://devforum.roblox.com/t/tweenservicecreate-property-named-material-cannot-be-tweened-due-to-type-mismatch-property-is-a-int-but-given-type-is-token/3163468>.
- [C8] Community report of the legacy `Cubic` pose-easing direction reversal
  and the workaround of swapping `In` and `Out`:
  <https://devforum.roblox.com/t/issue-with-animation-playing-only-with-keyframes-with-cubic-easing-style/530128>.
- [C9] Community statement of the joint equation
  `Part0.CFrame * C0 * Transform == Part1.CFrame * C1`:
  <https://devforum.roblox.com/t/how-do-i-convert-poses-cframe-to-motor6ds-c1/2461324>.
- [C10] Community mirror of the engine API reference, used to confirm the
  default `TweenInfo` field values:
  <https://robloxapi.github.io/ref/class/Tween.html>.
- [C11] Community guide listing the same tweenable type set and the
  "newest play wins" property-conflict rule:
  <https://tween.chizmotools.com/guide/tweeninfo>.
- [C12] Community report that an explicitly supplied `nil` argument to
  `TweenInfo.new` raises instead of selecting the default:
  <https://devforum.roblox.com/t/tweeninfonew-with-any-arguments-explicitely-nil-raises-an-error-instead-of-using-default-arguments/3172141>.
- [C13] Older community report that TweenService runs at `Stepped` rather
  than at the render step, which conflicts with the more recent Heartbeat
  observation [C4]:
  <https://devforum.roblox.com/t/what-is-smoother-bindtorenderstep-or-tween/1331705>.

### 2.4 Internal specifications

- [I1] `docs/spec/frame-pipeline.md` — phase ordering, `frameDelta` versus
  `simDelta`, signal resumption points.
- [I2] `docs/spec/math-cframe.md` — rotation and quaternion conventions,
  `CFrame:Lerp` shortest-arc slerp.
- [I3] `docs/spec/math-color-udim.md` — `Color3`, `UDim`, `UDim2`, `Rect`,
  `NumberRange` and sequence storage and lerp rules.
- [I4] `docs/spec/dom-instance.md` — property write and change-signal rules.
- [I5] `docs/spec/physics.md` — Motor6D assemblies and the physics phase.
- [I6] `docs/spec/math-vectors.md` — the int16 constructor's floor-then-wrap
  conversion rule.

## 3. Terms and conventions

- **Tween**: one `Tween` instance created by `TweenService:Create`, with a
  fixed goal table and a fixed `TweenInfo`.
- **Channel**: one property entry of a tween's goal table. All channels of one
  tween share one clock and one eased alpha; each has its own start value and
  goal.
- **Leg**: one traversal from the start values to the goals, or (when
  reversed) from the goals back to the start values. A leg lasts `Time`
  seconds.
- **Cycle**: the unit that `RepeatCount` counts. With `Reverses = false` a
  cycle is one forward leg; with `Reverses = true` a cycle is one forward leg
  followed by one reverse leg.
- **Play clock**: the tween's own elapsed time, accumulated from frame deltas
  while the tween is playing. Pausing freezes it; cancelling resets it.
- **Frame clock**: `frameDelta` from `frame-pipeline.md`, the wall-clock time
  between scheduler frames. Tweens use this clock.
- **Simulation clock**: `simDelta` from `frame-pipeline.md`, quantised to
  1/240 s. Animations use this clock.
- **Track**: one `AnimationTrack`, created by `Animator:LoadAnimation`.
- **Pose channel**: the per-joint transform contributed by one track, obtained
  by evaluating that track's keyframes for one `Pose.Name`.
- **Rest transform**: the identity `CFrame` of a `Motor6D.Transform`, meaning
  "the joint is at its `C0`/`C1` rest arrangement". Poses are deviations from
  this rest arrangement.
- **Priority rank**: `Action4` (highest) > `Action3` > `Action2` > `Action` >
  `Movement` > `Idle` > `Core` (lowest). `Core` has the numeric value 1000
  but the lowest rank; numeric comparison of `AnimationPriority` values is
  never used for blending.

## 4. TweenInfo

### 4.1 Fields and defaults

`TweenInfo` is an immutable value datatype with six fields:

| Field | Type | Default | Meaning |
|:------|:-----|:--------|:--------|
| `Time` | number (seconds) | `1` | Duration of one leg. |
| `EasingStyle` | `EasingStyle` | `Quad` (3) | Shape of the eased alpha. |
| `EasingDirection` | `EasingDirection` | `Out` (1) | Direction in which the shape is applied. |
| `RepeatCount` | number | `0` | Additional cycles after the first. `-1` (and any negative value, Decision) means indefinitely. |
| `Reverses` | boolean | `false` | Whether each cycle contains a reverse leg back to the start values. |
| `DelayTime` | number (seconds) | `0` | Delay between `Play()` and the first leg. Applied once per `Play()`, never between cycles. |

The defaults are confirmed by the engine's own reference [S1][S4] and by the
API mirror's recorded default `TweenInfo(Time:1 DelayTime:0 RepeatCount:0
Reverses:False EasingDirection:Out EasingStyle:Quad)` [C10].

`TweenInfo.Time` is also called the tween's **duration**; it is the duration
of one leg, not of the whole repeated tween.

### 4.2 Construction

```
TweenInfo.new(time?, easingStyle?, easingDirection?, repeatCount?, reverses?, delayTime?)
```

- Omitted arguments take the defaults above.
- An explicitly supplied `nil` is an argument error, not an omitted argument.
  This matches the observed `TweenInfo.new(nil)` behaviour [C12] and differs
  from APIs that treat `nil` as "use the default". (See open question 7.)
- `easingStyle` must be an `EasingStyle` enum item. `Bezier` and `Spring` are
  rejected with an error; they exist in the enum but have no TweenService
  curve [S1][S2].
- `easingDirection` must be an `EasingDirection` enum item.
- `repeatCount` is a number; it is converted to a signed 32-bit integer by
  truncation toward zero. Any negative result means **indefinite repetition**,
  not "repeat −N times". Positive infinity saturates to `i32::MAX`; NaN
  becomes zero; finite values outside the `i32` range saturate.
- `reverses` must be a boolean.
- `time` and `delayTime` accept numbers. Negative values are clamped to zero.
  NaN is an argument error. Positive infinity is accepted and means "never
  reaches the end of the leg". These validation rules are a Decision; the
  public documentation does not describe them (open question 8).
- The constructor never reads or writes an instance.

### 4.3 Immutability

All six fields are read-only after construction. Assigning to
`info.Time`, `info.EasingStyle`, and so on raises a property-write error.
`TweenInfo` values may be passed to `GetValueFromTweenInfo` and to
`TweenService:Create` any number of times; the tween copies the settings it
needs.

## 5. Easing

### 5.1 One base curve per style

Every tween style is defined by one **forward (In) curve** `B(t)` on
`[0, 1]`, and the three directions are derived from it. This matches the
documented meaning of `EasingDirection`: `In` applies the style in the forward
direction, `Out` applies it in reverse, and `InOut` applies it forward for the
first half and in reverse for the second [S6].

For alpha `t` after clamping to `[0, 1]`:

```
E_In(t)    = B(t)
E_Out(t)   = 1 - B(1 - t)
E_InOut(t) = t < 0.5 ? B(2t) / 2
                     : 1 - B(2 - 2t) / 2
```

The endpoints are exact: `E(0) = 0` and `E(1) = 1` for every style and
direction. The implementation may evaluate `B` in `f64` and round the result
to `f32`; the test tolerance covers the difference.

On `Linear`, all three directions produce `t`; the direction is ignored.

### 5.2 The eleven TweenService base curves

Let `t` be the clamped alpha. All arithmetic is real-valued; constants are
exact decimals.

| Style | `B(t)` |
|:------|:-------|
| `Linear` | `t` |
| `Sine` | `1 - cos(pi*t/2)` |
| `Quad` | `t^2` |
| `Cubic` | `t^3` |
| `Quart` | `t^4` |
| `Quint` | `t^5` |
| `Exponential` | `0` if `t == 0`, else `2^(10*t - 10)` |
| `Circular` | `1 - sqrt(1 - t^2)` |
| `Back` | `(c + 1)*t^3 - c*t^2`, with `c = 1.70158` |
| `Bounce` | `1 - OutBounce(1 - t)` (definition below) |
| `Elastic` | `2^(10*t - 10) * sin(6.5*pi*t)` |

`OutBounce(u)` for `u` in `[0, 1]`:

```
if u < 4/11:       7.5625 * u^2
elif u < 8/11:     7.5625 * (u - 6/11)^2 + 0.75
elif u < 10/11:    7.5625 * (u - 9/11)^2 + 0.9375
else:              7.5625 * (u - 21/22)^2 + 0.984375
```

Notes:

- `7.5625 = 121/16`, `4/11 = 1/2.75`, and the offsets `6/11`, `9/11`, `21/22`
  are the standard bounce breakpoints.
- The `Elastic` constants deserve a note. The curve above is the
  community-measured curve that matches `TweenService:GetValue` to below
  `5e-7` [C1]. Its angular frequency is `6.5*pi`, i.e. a period of `4/13`
  seconds, and it passes through `(0,0)`, `(0.5, -0.022097)`, `(0.75, 0.067650)`
  and `(1,1)`. The more common "easings.net" elastic curve has a slightly
  different period and phase and is *not* the engine's curve. (open question 1)
- `Back` uses `1.70158` in the forward curve. The `InOut` construction above
  applies the same constant in both halves; it does not multiply it by
  `1.525` as some generic easing libraries do. The measured data [C1] agrees
  with this reading.
- The `Bounce` and `Back` curves are the standard ones; the measured data
  [C1] gives maximum absolute errors of `2.5e-7` and `2.2e-7` respectively.

### 5.3 Bezier and Spring

`Enum.EasingStyle.Bezier` (11) and `Enum.EasingStyle.Spring` (12) exist as
enum items [T1], but:

- `TweenInfo.new` raises an error if `easingStyle` is either of them [S1].
- `TweenService:GetValue` raises an error if `easingStyle` is either of them
  [S2].
- They therefore have no tween curve, no `E` function, and cannot appear in a
  `TweenInfo` used by `Create`.

A successful tween can never carry those styles. They are not TweenService
styles; no tween easing formula is defined for them here. Tests must assert
the error, not its message text.

### 5.4 `TweenService:GetValue`

```
TweenService:GetValue(alpha: float, easingStyle: EasingStyle,
                       easingDirection: EasingDirection): float
```

- `alpha` is clamped to `[0, 1]` before evaluation: values below zero behave
  as zero, values above one behave as one [S2][C3].
- Returns `E(alpha)` in `f32`.
- Raises an error for `Bezier` and `Spring`, and for an invalid enum item.
- `Linear` returns the clamped alpha unchanged for every direction.
- Non-finite `alpha` is an open question (open question 6). The canonical
  choice is: `-inf` behaves as zero, `+inf` as one, and NaN propagates as NaN.

`TweenService:GetValueFromTweenInfo(tweenInfo, alpha)` is exactly
`GetValue(alpha, tweenInfo.EasingStyle, tweenInfo.EasingDirection)`; the
other four fields are ignored.

### 5.5 Numeric stability

The easing functions are pure functions of `alpha`, style and direction. They
must be deterministic across calls. An implementation may use `f64`
intermediates, but the returned value is `f32`. The test vectors in section
11 (V2) are rounded to six decimal places; the comparison tolerance is
`1e-5` absolute.

## 6. TweenService and Tween

### 6.1 `TweenService:Create`

```
TweenService:Create(instance: Instance, tweenInfo: TweenInfo,
                    propertyTable: Dictionary): Tween
```

`Create` validates its arguments and records the goal values. It never writes
a property and never starts playback.

Validation, in order:

1. `instance` must be an `Instance`. Otherwise: argument error.
2. `tweenInfo` must be a `TweenInfo`. Otherwise: argument error.
3. `propertyTable` must be a table. Otherwise: argument error.
4. Every key must be a string naming a script-visible, writable property that
   exists on the instance's class or an ancestor class. Otherwise: unknown-
   property error. Key lookup is case-sensitive.
5. Every value must have exactly the property's value type. For enum-valued
   properties, the goal must belong to the same enumeration. A mismatch is a
   `TypeMismatch` error. The observed engine error has the shape
   `property named 'X' cannot be tweened due to type mismatch (property is a
   'T', but given type is 'U')` [C7]; tests must assert the error kind, not
   the text.
6. The property type must be one of the tweenable types in section 6.3.
   Otherwise: `UnsupportedType` error. This is where `NumberSequence`,
   `ColorSequence`, `NumberRange`, `Ray`, strings, instance references,
   content ids, `Vector3int16` and other non-listed types fail even when the
   supplied goal has the matching type.
7. The property must be writable by ordinary scripts: `ReadOnly`,
   `NotScriptable` and `WriteOnly` properties fail. (`WriteOnly` properties
   cannot be read at `Play`, so they are not tweenable.)

Goal values are copied at `Create` time. Mutating the Lua table afterwards,
or changing a goal object after the call, does not change the tween. Values
of the tweenable types are immutable value objects, so the copy is a value
copy.

An empty `propertyTable` is accepted. It creates a tween with no channels
which completes on its first update after `Play`. (Decision; open question 9.)

The returned `Tween` is an `Instance` that cannot be created through
`Instance.new("Tween")` [S4]. Its `Parent` is `nil`. `Tween.Instance` and
`Tween.TweenInfo` are read-only views of the arguments.

### 6.2 Channels and the goal snapshot

Each property entry becomes one independent channel:

- all channels of one tween share the same `TweenInfo` and therefore the same
  play clock and eased alpha;
- each channel keeps its own start value and goal;
- a channel whose start value equals its goal performs no write for that
  update (the equal-value assignment rule of `dom-instance.md` [I4]) but still
  participates in completion.

The tween's goal values are fixed at `Create`. Start values are captured at
each `Play` (section 6.5), so replaying a completed tween re-reads the
instance's current values.

### 6.3 Tweenable property types

The following types are tweenable. This is the documented set [S2] minus
`NumberSequence`/`ColorSequence`, which the documentation does not list and
which community reports confirm are rejected [C7]. The engine's UI guide
demonstrates the number, `UDim2` and `Color3` rows on ordinary GUI properties
[S23].

| Type | Interpolation rule |
|:-----|:-------------------|
| number (float-backed properties) | linear between start and goal |
| `boolean` | discrete: start until the end of the leg, then goal |
| `Vector2` | component-wise linear |
| `Vector3` | component-wise linear |
| `Vector2int16` | component-wise linear in `f64`, then floor toward negative infinity and wrap modulo 2^16 into `i16` [I6] |
| `CFrame` | position linear, rotation shortest-arc slerp |
| `Color3` | component-wise linear in R, G, B |
| `UDim` | scale linear; offset linear then truncate toward zero |
| `UDim2` | each axis as `UDim` |
| `Rect` | `Min` and `Max` component-wise linear, preserving the stored order |
| `EnumItem` | discrete: start until the end of the leg, then goal |

Everything else is rejected. In particular:

- **`NumberSequence` is not tweenable.** This is the assignment's "where
  allowed" case: it is not allowed. A `Create` call with a `NumberSequence`
  goal raises `UnsupportedType` even if the property is a `NumberSequence`.
  The same applies to `ColorSequence` and `NumberRange`; neither appears in
  the engine's tweenable-type list [S2][C11].
- `IntValue.Value`, `IntConstrainedValue.Value` and other integer-backed
  properties are not "number" properties and are not tweenable. Only
  float-backed properties are.
- Strings, `BrickColor`, `Content`, `ContentId`, instance references, `Ray`,
  `Region3`, `Vector3int16`, `NumberSequence`, `ColorSequence` and
  `NumberRange` are rejected.
- Tweening a hidden non-scriptable property, including `Motor6D.Transform`,
  is not allowed by the ordinary property rules even though the property is
  internally writable. A plugin or engine path that bypasses scriptability
  may write it; the tween service itself does not. (Decision; open question 10.)

The `EnumItem` row is a Decision (open question 4). The engine's API
documentation lists `EnumItem`, but enum-backed properties are stored as
tokens and some engine versions reject them with a type-mismatch error [C7].
rustblox accepts the documented case and treats the transition as discrete.

### 6.4 Interpolation formulas

For a channel with start `S`, goal `G`, and eased alpha `e = E(a)`, where `a`
is the leg progress in `[0, 1]`:

| Type | Value |
|:-----|:------|
| number | `S + (G - S) * e` |
| `Vector2`, `Vector3` | per component `S_c + (G_c - S_c) * e` |
| `Vector2int16` | per component, compute in `f64`, then floor toward negative infinity and wrap in two's complement into `i16` (the math-vector constructor rule [I6]) |
| `CFrame` | `S:Lerp(G, e)` — position linear, rotation shortest-arc slerp [I2] |
| `Color3` | per component `S_c + (G_c - S_c) * e`, no clamping |
| `UDim` | `scale = S.scale + (G.scale - S.scale) * e`; `offset = trunc(S.offset + (G.offset - S.offset) * e)` |
| `UDim2` | the `UDim` rule independently on each axis |
| `Rect` | the component rule on `Min` and `Max` |
| `boolean`, `EnumItem` | `S` while `a < 1`; `G` when `a == 1` |

Notes:

- `CFrame:Lerp` uses the shortest rotation arc; if the start and goal rotations
  are identical, the math spec's normalized-linear fallback is used [I2].
- `Color3` interpolation is in the stored RGB components. It is not HSV
  interpolation and does not clamp to `0..1` [I3].
- `UDim`/`UDim2` offsets are integer fields; the float interpolation result is
  truncated toward zero, matching the datatype's constructor rule [I3].
- Discrete channels ignore the easing curve entirely. A `Back` or `Elastic`
  curve does not make a boolean flicker; the value changes once, at the end
  of the leg. On a forward leg the value is `S` until the end, then `G`; on a
  reverse leg it is `G` until the end, then `S`.
- All channels reach their endpoints at the same time, because they share
  `e`. This is why a multi-property tween looks synchronized [S2].

### 6.5 Playback lifecycle

The tween starts in `PlaybackState.Begin` immediately after `Create`. It has
not been played, owns no channels, and does not update.

#### `Play()`

`Play()` takes no arguments and returns nothing.

| Current state | Effect |
|:--------------|:-------|
| `Begin` | Capture the current value of every channel as its start value. Reset the play clock and delay clock. If `DelayTime > 0`, enter `Delayed`; otherwise enter `Playing` and begin consuming time on the next tween update. Claim all channels (section 6.8). |
| `Paused` | Resume `Playing` from the frozen play clock. Do not re-capture start values and do not re-apply the delay. |
| `Completed` or `Cancelled` | Restart exactly like `Begin`: capture fresh start values, reset both clocks, enter `Delayed` or `Playing`. |
| `Delayed` or `Playing` | No effect. `Play` does not restart a tween that is already queued or running [S3]. |

Start values are therefore read from the instance at the start of each run,
not at `Create`. Cancelling and re-playing a mid-flight tween tweens from the
value at the moment of cancellation to the original goal over a full
`Time` [C6].

#### `Pause()`

`Pause()` takes no arguments.

- From `Playing`: enter `Paused`; the play clock stops advancing and no
  property writes occur.
- From any other state: no effect. In particular, a tween in `Delayed` is not
  paused; it still starts after its delay [S3].

`Pause()` does not fire `Completed` and does not change `PlaybackState` from
`Completed` or `Cancelled`.

#### `Cancel()`

`Cancel()` takes no arguments.

- From `Begin`, `Delayed`, `Playing` or `Paused`: leave every property at its
  current value; reset the play and delay clocks; release all channels; enter
  `Cancelled`; fire `Completed(Cancelled)`. Firing the event for a `Begin`
  tween that never ran is a Decision (open question 33).
- From `Completed` or `Cancelled`: no effect; no second event.

Cancelling does not restore the start values [S3][C6]. A later `Play()`
starts a fresh run from the values the properties have at that moment.
Replaying a completed forward-only tween therefore usually produces no visible
motion: the instance is already at the goal when the new run captures its
start value.

#### `PlaybackState`

| Value | When it is observed |
|:------|:--------------------|
| `Begin` (0) | From `Create` until the first `Play()`. Never entered again. |
| `Delayed` (1) | After `Play()` while `DelayTime > 0` and the delay has not elapsed. |
| `Playing` (2) | While a leg is running. |
| `Paused` (3) | After `Pause()` from `Playing`, until `Play()` resumes. |
| `Completed` (4) | After the final leg reaches its endpoint. |
| `Cancelled` (5) | After `Cancel()`, or when the tween is displaced by a conflicting tween (section 6.8). |

State changes are ordinary property changes: `PlaybackState` is a read-only
property and its change signals fire under the normal rules [I4].

`PlaybackState.Begin` and `PlaybackState.Playing` are distinct; code that
checks `tween.PlaybackState == Enum.PlaybackState.Playing` immediately after
`Play()` with a non-zero delay will see `Delayed`, and immediately after
`Play()` with zero delay will see `Playing` (the state changes inside `Play`,
before the first update).

#### `Completed`

`Completed(playbackState: PlaybackState)` fires exactly once per run when the
run ends in `Completed` or `Cancelled`:

- natural completion at the end of the last leg: argument `Completed`;
- `Cancel()`: argument `Cancelled`;
- displacement by a newly played tween that targets one of the same
  properties: argument `Cancelled`;
- destruction of the target instance: argument `Cancelled` on the next update
  (Decision; open question 11).

`Pause()` never fires it. `Play()` after a terminal state starts a new run and
a later `Completed` event.

With `Immediate` signal behaviour the event dispatches inside the update that
completed or cancelled the tween; with `Deferred` behaviour it is queued and
runs at the Heartbeat resumption point [I1].

### 6.6 Timeline and repeats

Only the `Playing` state advances the play clock. Each tween update at
`Heartbeat` adds `frameDelta` to the play clock (section 10.1).

#### Delay

While `Delayed`, the delay clock accumulates `frameDelta`. When it reaches
`DelayTime`, the tween enters `Playing` and carries the overshoot into the play
clock. A delay of zero enters `Playing` immediately at `Play()`.

`DelayTime` is applied once per `Play()`. It is **not** inserted between
repeats or before a reverse leg, despite one misleading code-sample comment in
the `TweenBase` documentation [S3]; community confirmations are consistent
and explicit [C5]. (open question 2)

No property writes occur during `Delayed` or `Paused`.

#### Legs and cycles

Let `T = Time`, `R = RepeatCount`, and `reverses = Reverses`.

- If `reverses` is false, each cycle is one forward leg; leg `n` starts at
  play-clock time `n*T` and ends at `(n+1)*T`.
- If `reverses` is true, each cycle contains a forward leg and a reverse leg;
  cycle `n` starts at `n*2T`, the forward leg ends at `n*2T + T`, and the
  reverse leg ends at `(n+1)*2T`.
- The number of cycles is `R + 1` for `R >= 0`. For `R < 0` the cycle repeats
  forever.
- Total duration is `T * (R + 1) * (reverses ? 2 : 1)` for a finite `R`.
- At the exact end of a leg, the endpoint is the value for that instant. The
  next leg (if any) starts at the same instant; an update that lands exactly
  on a non-final boundary observes the endpoint, and the following update
  observes the next leg.
- At a cycle boundary with `reverses = false`, the value jumps from the goal
  back to the start before the next leg's first update.
- At a cycle boundary with `reverses = true`, the value is continuous at the
  goal: the forward leg ends at the goal and the reverse leg starts there.

For a play-clock time `u`, first test completion. Let
`total = T * (R + 1) * (reverses ? 2 : 1)` for `R >= 0`. If `R >= 0` and
`u >= total`, apply the final endpoint and complete. Otherwise map `u` to a
leg:

```
if R >= 0 and u >= total:
    value = reverses ? S : G
    complete

elif reverses:
    cycle = floor(u / (2T)); w = u - cycle*2T
    if w < T:
        a = w / T
        value = lerp(S, G, E(a))
    else:
        a = (w - T) / T
        value = lerp(G, S, E(a))

else:
    if u > 0 and u is an exact multiple of T:
        # Exact non-final boundary: observe the leg that just ended.
        value = G
    else:
        a = (u - floor(u / T) * T) / T
        value = lerp(S, G, E(a))
```

The exact-boundary rule matters because a non-reversing tween jumps from `G`
back to `S` at a cycle boundary. An update that lands exactly on the boundary
observes `G`; the following update observes the new cycle's value. With
reversing tweens the value is continuous at every leg boundary, so the
ordinary mapping already gives the right endpoint.

The reverse leg replays the same easing curve backwards in time. This is
equivalent to `lerp(S, G, 1 - E(a))` and produces a mirror-image motion.

At the end of the final leg:

- `reverses = false`: value is exactly `G`;
- `reverses = true`: value is exactly `S`.

The tween writes the endpoint even if the eased curve overshot it earlier
(for example `Back` or `Elastic`), then enters `Completed` and fires
`Completed(Completed)`.

If `T == 0`, the first update after `Play()` (and after any delay) applies the
endpoint and completes. An empty goal table completes the same way.

#### Direction and easing per leg

Every leg uses the same `EasingStyle` and `EasingDirection`. The reverse leg
does not swap `In` and `Out`; it reverses the alpha progression instead, as
described above.

### 6.7 Property writes during playback

At each update, for every channel whose value changed, the tween assigns the
computed value through the normal property-set path. Consequences:

- `Changed` and `GetPropertyChangedSignal` fire under the ordinary equality
  rule: assigning the same value again is a no-op for signals [I4].
- A channel that has not moved (delay, pause, zero-length leg, constant curve)
  produces no change signals.
- The write occurs at `Heartbeat`, so a `Heartbeat` handler that runs after
  the tween update observes the new value. Whether the tween update runs
  before or after the `Heartbeat` signal dispatch is a Decision (open question
  3); rustblox runs the tween batch at the start of the Heartbeat phase, before
  the signal dispatch.
- Property writes are serial and in tween creation order. Two tweens cannot
  own the same property simultaneously (section 6.8), so the order is
  observable only as "all writes of an earlier tween happen before those of a
  later one" on different properties.

### 6.8 Overlapping tweens on the same property

A tween owns its channels from a successful `Play()` until it reaches a
terminal state (`Completed` or `Cancelled`). `Delayed` and `Paused` tweens
continue to own their channels.

When `Play()` is called on tween `B`:

1. For every channel property of `B`, find the tween `A` that currently owns
   it, if any.
2. If `A` exists and is not `B`, cancel `A` entirely: `A` enters `Cancelled`,
   releases **all** of its channels (not only the overlapping one), stops
   updating all its properties, and fires `Completed(Cancelled)` once.
3. `B` then claims all of its channels and captures its start values.

The "cancel the whole tween" rule is a Decision. The engine's documentation
speaks of "the initial tween is cancelled and overwritten by the most recent
tween" without saying whether non-overlapping channels of the older tween
survive [S2][S4]. rustblox cancels the whole older tween so a `Completed`
event always describes a tween that has genuinely stopped. (open question 5)

Consequences:

- Two tweens created in advance do not conflict until both are played.
- Playing a tween that overlaps a paused tween cancels the paused one.
- Playing a tween that overlaps a delayed tween cancels the delayed one.
- Different properties of the same instance can be animated by different
  tweens at the same time.
- The conflicting property keeps the value it had at the moment of
  cancellation; `B` captures that value as its start, so the motion is
  continuous [S2][C11].

Example: `Position` is tweened from 0 to 100 over one second. At 0.5 s the
instance is at 50. A second tween from the current value to 0 is played. The
first tween fires `Completed(Cancelled)` and stops; the second starts at 50
and reaches 0 one second later.

### 6.9 `TweenService:GetValue` summary

`GetValue` has no relation to a `Tween` instance or to an instance's
properties. It is the pure easing function of section 5.4. It is the supported
way to evaluate a curve for custom interpolation loops [S2][C3].

### 6.10 Deprecated `GuiObject` transition methods

Every `GuiObject` (and therefore every subclass: `Frame`, `TextLabel`,
`VideoFrame`, `CanvasGroup`, ...) still declares the three legacy helpers. The
argument list, defaults and the Bezier/Spring error are recorded by the pinned
API dump [T1] and documented in [S24]:

```text
GuiObject:TweenPosition(endPosition, easingDirection = Out,
    easingStyle = Quad, time = 1, override = false, callback = nil) -> bool
GuiObject:TweenSize(endSize, easingDirection = Out,
    easingStyle = Quad, time = 1, override = false, callback = nil) -> bool
GuiObject:TweenSizeAndPosition(endSize, endPosition, easingDirection = Out,
    easingStyle = Quad, time = 1, override = false, callback = nil) -> bool
```

- Each call is `TweenService:Create` with
  `TweenInfo.new(time, easingStyle, easingDirection, 0, false, 0)` and then
  `Play`, so the motion, frame timing and property write rules are exactly
  sections 5-6. `TweenPosition` animates `Position`; `TweenSize` animates
  `Size`; `TweenSizeAndPosition` animates both.
- The start value is captured when the transition starts, not when it is
  created. A superseded transition keeps the value it reached and the
  replacement starts from there.
- `Animated` is not involved; the `time` argument is the duration. Negative
  times clamp to zero; `EasingStyle.Bezier` and `Spring` are rejected by
  `TweenInfo` validation.
- **Conflict rule.** A legacy transition that is still running on an owned
  property is the only conflict source. With `override = false` a call whose
  property set intersects a running legacy transition returns `false` and
  changes nothing: the earlier transition keeps running. With `override = true`
  the superseded transition is cancelled first — it stops at its current value
  and invokes its callback with `TweenStatus.Canceled` — and the new transition
  starts from that value and returns `true`. `TweenSizeAndPosition` owns both
  channels, so it conflicts with a running `TweenPosition`, a running
  `TweenSize`, or both. A transition on a different property never conflicts.
- A `TweenService` tween that owns the same property is not a conflict source
  for the `false` return, but starting the legacy transition cancels it through
  the normal channel-ownership rule (section 6.8) and its `Completed(Cancelled)`
  still fires.
- **Callback.** The optional callback receives exactly one argument, the
  `TweenStatus` enum: `Completed` when the final leg reaches the endpoint (or
  completes at time zero), `Canceled` when the transition is superseded, when a
  `TweenService` tween takes the property, or when the target is destroyed. It
  is called once and never again; the call happens on the frame the transition
  ends, before `Heartbeat` handlers.
- The helpers return `false` only for the conflict case; argument errors raise
  the ordinary Luau argument error. They are available in every context that
  has the tween provider, including a server that never renders the GUI.

## 7. Animation object model

### 7.1 `Animator`

`Animator` owns animation playback for one rig. It is an ordinary `Instance`
that may be a child of a `Humanoid` or an `AnimationController`; it may also
be parented directly to a model for non-Humanoid rigs.

#### `Animator:LoadAnimation(animation)`

- `animation` must be an `Animation` instance. Otherwise: argument error.
- The Animator must be a descendant of `Workspace`, or the call fails with a
  script error, mirroring the engine's requirement that the Animator be in the
  Workspace before loading [S8]. (Decision; this is a simplification of the
  engine's provider lookup.)
- Resolution of the animation data is a rustblox choice:
  1. if the `Animation` has a `KeyframeSequence` child, that child is used;
  2. otherwise the `AnimationId` is resolved through the content/asset store;
  3. if neither yields a sequence, the call raises an `AnimationNotResolved`
     script error.

  Original Roblox stores the sequence inside the uploaded asset, not as a
  child of `Animation`; the child-of-`Animation` form is an original rustblox
  authoring mechanism, labelled **rustblox choice**.
- Every call creates and returns a **new** `AnimationTrack`; loaded tracks are
  never reused [S8]. `GetTrackByAnimationId` is the lookup method.
- The track snapshots the resolved keyframes, poses, markers and sequence
  settings at load time. Editing the source `KeyframeSequence` afterwards does
  not change the track. (Decision; open question 12.)
- Resolution is synchronous in rustblox. `AnimationTrack.Length` is therefore
  available immediately after `LoadAnimation` for a resolved clip. The
  original engine may return `0` until an asset download completes [S9].
  This is an observable compatibility difference.
- The track's `Parent` is `nil`. The Animator keeps it alive while it is
  active; Lua references keep it alive otherwise.

Track defaults from the sequence:

| Track property | Initial value |
|:---------------|:--------------|
| `Animation` | the supplied `Animation` |
| `Length` | `KeyframeSequence.Length` |
| `Looped` | `KeyframeSequence.Loop` |
| `Priority` | `KeyframeSequence.Priority` |
| `Speed` | `1` |
| `TimePosition` | `0` |
| `IsPlaying` | `false` |
| `WeightCurrent` | `0` |
| `WeightTarget` | `1` |

#### `Animator:GetPlayingAnimationTracks()`

Returns the Animator's active tracks in creation order. "Active" means every
track that has been played and has not yet reached `Stopped`/`Ended`. This
includes tracks that are fading out, and it does **not** filter on
`IsPlaying` [S8]. A track whose weight has reached zero after a stop is
removed and is no longer returned.

Loaded-but-never-played tracks are not returned.

#### `Animator:GetTrackByAnimationId(animationId)`

Returns the first track, in creation order, whose `Animation.AnimationId`
equals `animationId`. It searches every loaded track, including tracks that
are not currently playing and tracks that have stopped; it never creates a
track. `nil` when there is no match [S8]. Content-id comparison is by the
`ContentId` value, not by string normalization.

#### `Animator.AnimationPlayed`

Fires for every successful `AnimationTrack:Play()` call on a track owned by
this Animator, with the track as its only argument. A restart through `Play()`
fires again. It does not fire on `LoadAnimation` [S8].

#### `Animator:StepAnimations(deltaTime)`

A plugin/command-bar-only manual step. It advances every active track by
`deltaTime` using the same rules as the automatic animation phase, evaluates
the poses, and applies the joint transforms. It does not accumulate any extra
time and does not change the scheduler. Regular scripts get a security error.
This spec treats the manual step as "one animation update with the supplied
delta". (open question 13)

#### `Animator.EvaluationThrottled` and LOD

- `PreferLodEnabled` is stored with default `true`.
- `EvaluationThrottled` is read-only and is `false` on every frame in
  rustblox: there is no distance-based animation LOD yet. A later LOD system
  may set it to `true` on frames where the Animator reused the previous pose
  [S8].
- `RootMotion` and `RootMotionWeight` are read-only and hidden. rustblox
  computes them as the blended root-pose transform and its accumulated weight
  (section 9.6); they do not move the rig in this spec.

### 7.2 `AnimationController`

`AnimationController` is a compatibility shell around an `Animator` [S10].

- `AnimationController:LoadAnimation(animation)` is deprecated. It finds the
  controller's first `Animator` child; if none exists, it creates a child
  named `Animator` (or `Animator1`, `Animator2`, … if that name is taken) and
  parents it to the controller. It then delegates to `Animator:LoadAnimation`
  and returns that track.
- `AnimationController:GetPlayingAnimationTracks()` delegates to the first
  Animator child, or returns an empty array when there is none.
- `AnimationPlayed` fires when the delegated Animator fires it.
- If a controller has several Animator children, only the first in child order
  is used by the deprecated methods. New code should parent and use an
  Animator directly.
- The controller itself does not animate, evaluate poses or own tracks.

A `Humanoid` that owns an Animator follows the same Animator rules; Humanoid
state and movement are outside this spec.

### 7.3 `Animation`, `KeyframeSequence`, `Keyframe`, `Pose`, `KeyframeMarker`

#### `Animation`

| Member | Type | Meaning |
|:-------|:-----|:--------|
| `AnimationId` | `ContentId` | Asset reference. |
| `AnimationContent` | `Content` | Alternate content reference. |

rustblox resolution order is described in 7.1. Both members may be empty when
the animation data is supplied by a `KeyframeSequence` child.

#### `KeyframeSequence`

Inherits `AnimationClip` [S17]:

| Member | Type | Default | Meaning |
|:-------|:-----|:--------|:--------|
| `Length` | float, read-only | computed | Maximum `Keyframe.Time` in the sequence; `0` when there are no keyframes. |
| `Loop` | boolean | `false` | Copied to `AnimationTrack.Looped` at load. |
| `Priority` | `AnimationPriority` | `Core` (Decision) | Copied to `AnimationTrack.Priority` at load. |
| `AddKeyframe`, `GetKeyframes`, `RemoveKeyframe` | methods | — | Parent/unparent operations, no type check [S12]. |

- `GetKeyframes()` returns the child keyframes in instance order (the order
  they were added). Playback builds its own time-sorted list; equal times
  keep child order.
- The `Length` is computed from the stored keyframes, not from a settable
  field. It is `0` for an empty sequence.
- `Priority` defaulting to `Core` is a Decision: the reflection database has
  no curated default and the public reference does not state one. `Core` is
  the engine's lowest rank and the priority of the default character
  animations [S18]; using it as the unset default keeps a developer animation
  from unexpectedly overriding locomotion. (open question 14)

#### `Keyframe`

| Member | Type | Default | Meaning |
|:-------|:-----|:--------|:--------|
| `Time` | float | `0` | Position in the sequence, seconds. |
| `Name` | string (from `Instance`) | `Keyframe` | Fires `KeyframeReached` only when not equal to the default. |
| `AddPose`, `GetPoses`, `RemovePose` | methods | — | Parent/unparent operations. |
| `AddMarker`, `GetMarkers`, `RemoveMarker` | methods | — | Parent/unparent operations. |

- Negative `Time` values are clamped to `0` when the sequence is loaded. NaN
  is rejected at load. (Decision; open question 15.)
- Child `Pose` and `KeyframeMarker` instances are the meaningful children;
  other child classes are ignored for playback.
- Equal `Time` values are allowed; the later child-order keyframe is the one
  in effect at that exact time.

#### `Pose`

`Pose` inherits `PoseBase` [S15][S14]:

| Member | Type | Default | Meaning |
|:-------|:-----|:--------|:--------|
| `CFrame` | `CFrame` | identity | Transform applied to the corresponding Motor6D, relative to the joint's rest arrangement. |
| `EasingStyle` | `PoseEasingStyle` | `Linear` | Easing used from this pose to the next pose of the same channel [S21]. |
| `EasingDirection` | `PoseEasingDirection` | `In` (Decision; see open question 31) | Direction of that easing [S22]. |
| `Weight` | float | ignored | Legacy per-pose weight. |
| `MaskWeight` | float | ignored | Deprecated. |

- A `Pose` is named after the **child** part it controls, i.e. the part
  attached to `Motor6D.Part1`. The parent `Pose` in the hierarchy is named
  after the joint's `Part0` [S14].
- The pose hierarchy mirrors the rig's joint hierarchy. It is used for
  matching, not for composing transforms: each pose's `CFrame` is already a
  local joint transform.
- A top-level `Pose` (direct child of a `Keyframe`) is a **root pose**. It
  has no parent joint; it feeds the Animator's root-motion values and does
  not set a Motor6D.
- A pose may have sub-poses via `AddSubPose`; they are children in the
  instance tree. Only `Pose` children are considered.
- `Weight` and `MaskWeight` are accepted but do not affect playback in
  rustblox. Blending weight is per track, through `AnimationTrack` [S15]
  (Decision; open question 16).

#### `KeyframeMarker`

| Member | Type | Default | Meaning |
|:-------|:-----|:--------|:--------|
| `Value` | string | `""` | Argument passed to the marker's signal when the keyframe is reached. |

Markers are named through `Instance.Name`. Multiple markers with the same name
on one keyframe produce one signal firing per marker, each with that marker's
`Value` [S16].

### 7.4 Loading validation and errors

`LoadAnimation` rejects:

- a missing `Animation` argument or a non-`Animation` value (`InvalidArgument`);
- an Animator outside `Workspace` (`NotInWorkspace`);
- an animation with no resolvable keyframe data (`AnimationNotResolved`);
- a `KeyframeSequence` whose keyframe times are non-finite or whose poses
  contain a non-finite `CFrame` (`InvalidAnimationData`).

Tests assert the error kind, not the message text. The engine's actual error
strings are not part of the contract.

## 8. Animation playback

### 8.1 Track states

An `AnimationTrack` is in one of these internal states:

| State | Meaning |
|:------|:--------|
| **loaded** | Created by `LoadAnimation`, never played. `IsPlaying = false`. |
| **playing** | `Play()` has succeeded and the track has not stopped. `IsPlaying = true`. |
| **stopping** | `Stop()` has been called; `IsPlaying = false`, `WeightCurrent` is fading to zero, the pose is frozen at the stop time. |
| **ended** | Weight reached zero after a stop or a natural non-looped end; the track is removed from the active list and `Ended` has fired. |

There is no `Paused` state on an AnimationTrack. Setting `Speed = 0` through
`AdjustSpeed(0)` freezes time but the track remains **playing** and
`IsPlaying` remains `true`.

### 8.2 `AnimationTrack:Play`

```
AnimationTrack:Play(fadeTime?: float = 0.1, weight?: float = 1,
                    speed?: float = 1)
```

Effects, in order:

1. Cancel any stop fade in progress. The track stops being **stopping** and
   becomes **playing** again.
2. Set `TimePosition = 0`.
3. Set `Speed = speed`.
4. Set `WeightTarget = weight`.
5. Fade `WeightCurrent` from its current value to `WeightTarget` over
   `fadeTime`. A fresh track starts at `WeightCurrent = 0`, so the common case
   is "increase from 0 to 1 over `fadeTime`" [S9]. A restart from a non-zero
   weight fades from that value instead of jumping to zero; this is a
   Decision (open question 17).
6. Set `IsPlaying = true`.
7. Fire `Animator.AnimationPlayed(track)` on the owning Animator.

A `fadeTime` of `0` snaps `WeightCurrent` to `WeightTarget` immediately.
Negative `fadeTime` is clamped to zero. Negative `weight` is clamped to zero;
NaN is treated as zero. `speed` may be negative, zero or positive.

`Play()` on a **playing** track restarts it from `TimePosition = 0`, applies
the new weight/speed settings, and fires `AnimationPlayed` again [S9]. This is
why the common "play or adjust" pattern checks `IsPlaying` first.

The first update after `Play()` treats keyframes at time `0` as reached and
fires their markers and `KeyframeReached` events (Decision; open question 18).

### 8.3 `AnimationTrack:Stop`

```
AnimationTrack:Stop(fadeTime?: float = 0.1)
```

- If the track is **loaded** or already **ended**, `Stop()` has no effect and
  does not fire `Stopped`.
- Otherwise:
  1. `IsPlaying = false` immediately.
  2. Freeze `TimePosition` at its current value.
  3. Set `WeightTarget = 0`.
  4. Fade `WeightCurrent` from its current value to `0` over exactly
     `fadeTime` seconds. A `fadeTime` of `2` takes two seconds regardless of
     the current weight [S9].
  5. Fire `Stopped` immediately (at the `Stop()` call).
  6. When `WeightCurrent` reaches `0`, enter **ended**, remove the track from
     the Animator's active list, and fire `Ended`.

`fadeTime = 0` snaps the weight to zero and fires `Ended` in the same update.

While a track is **stopping**:

- a second `Stop()` is ignored;
- `AdjustWeight()` is ignored;
- `AdjustSpeed()` and `TimePosition` writes have no effect because the track
  is not playing;
- `Play()` restarts the track and cancels the stop fade, as in 8.2 [S9].

`Stopped` and `Ended` are distinct:

| Event | Fires when |
|:------|:-----------|
| `Stopped` | Playback stops: an explicit `Stop()`, or a non-looped track reaches its last keyframe. |
| `Ended` | The track no longer affects the rig: its weight has reached zero and the pose is no longer applied. This is after the stop fade, and it is the point at which the track leaves `GetPlayingAnimationTracks()` [S9]. |

`Ended` also fires after a natural non-looped end. The natural end uses an
implicit fade of zero in rustblox, so `Stopped` and `Ended` fire in the same
update. (Decision; open question 19.)

### 8.4 Weight and speed

#### Weight fade

`WeightCurrent` always moves linearly toward `WeightTarget` over the fade
duration of the most recent weight-changing call:

```
WeightCurrent(t) = W0 + (W1 - W0) * clamp(elapsed / fadeTime, 0, 1)
```

where `W0` is the value at the start of the fade and `W1` is `WeightTarget`.
The linear fade shape is a Decision; the reference only says the weight moves
from current to target over the fade time (open question 32). A new `Play`,
`Stop` or `AdjustWeight` during a fade replaces the target and the duration;
the fade restarts from the current `WeightCurrent`.

Weight is a plain float. It is not clamped to `[0, 1]`; weights above one are
allowed [S9] and are resolved by the priority blending budget (section 9.3).
Negative weights are clamped to zero. NaN is zero. `WeightTarget` is
read-only; use `Play`, `Stop` or `AdjustWeight` to change it.

#### `AdjustWeight`

```
AnimationTrack:AdjustWeight(weight?: float = 1, fadeTime?: float = 0.1)
```

- Sets `WeightTarget = weight` and fades `WeightCurrent` to it over
  `fadeTime`.
- Only meaningful while the track is **playing**. On a loaded, stopping or
  ended track it is ignored; the documentation explicitly says a fading-out
  track must be `Play()`ed first to make `AdjustWeight` work [S9].
- `fadeTime = 0` snaps; negative fades clamp to zero.

#### `AdjustSpeed`

```
AnimationTrack:AdjustSpeed(speed?: float = 1)
```

- Sets `Speed`. Positive values advance time forward; negative values
  advance it backward; `0` freezes it.
- Works while the track is playing. On a stopping or ended track it has no
  visible effect because time is not advancing.
- The time a non-looped track takes to finish is `Length / abs(speed)` from
  the current position. With `speed = 0` it never finishes.

#### `TimePosition`

- Read/write float, clamped to `[0, Length]` on assignment.
- Writing is effective only while the track is playing; on a loaded,
  stopping or ended track the write is ignored [S9].
- Writing `TimePosition` repositions playback without firing markers or
  `KeyframeReached` events for the skipped interval. The event cursor is
  moved to the new position. (Decision; open question 20.)
- Writing `Length` to a non-looped track makes it finish on the next update;
  on a looped track it wraps to zero on the next update.
- The property is not replicated.

#### `Speed` and `Length` reads

`Speed` and `Length` are read-only. `Length` is the loaded clip length; a
track whose clip could not be resolved never exists because `LoadAnimation`
errors instead (section 7.1).

#### `IsPlaying`

Read-only. `true` from a successful `Play()` until `Stop()` or a natural
non-looped end. It is `false` during the stop fade, even though the track is
still affecting the rig with a decreasing weight.

### 8.5 Time advance, looping and rate

The animation phase advances every **playing** track by:

```
TimePosition += simDelta * Speed
```

Weight fades advance by `simDelta` as well. With `simDelta = 0`, neither time
nor weight changes.

A loaded track with `Length == 0` (for example a sequence whose only
keyframes are at time zero) cannot advance. On its first update after `Play`
it applies its time-zero pose, fires `Stopped` and `Ended`, and is removed,
**regardless of `Looped`**; a zero-length loop would otherwise spin forever.
(Decision; open question 21.)

#### Non-looped track, positive speed

When the advanced `TimePosition` reaches or exceeds `Length`:

1. clamp it to `Length`;
2. evaluate and apply the pose at `Length` for this update;
3. set `IsPlaying = false`, `WeightTarget = 0`;
4. fire `Stopped`, then `Ended` (implicit zero fade);
5. remove the track from the active list.

The last keyframe is therefore visible for the update in which the track ends.

#### Looped track, positive speed

When the advanced `TimePosition` reaches or exceeds `Length`:

```
wraps = floor(TimePosition / Length)
TimePosition = TimePosition - wraps * Length
```

- `DidLoop` fires once per wrap, in the update that detects it, after the
  time has been wrapped and before marker processing for the new cycle.
- At exactly `Length`, the track wraps to `0` and fires `DidLoop`; the pose at
  time `0` is applied, not the pose at `Length`. (Decision; open question 21.)
- Markers and keyframes crossed during the wrap are processed in order: first
  the interval `(previous, Length]`, then the wrap event, then `[0, new]`.
- A keyframe exactly at `Length` is reached during the wrap; a keyframe
  exactly at `0` is reached at the start of the new cycle.

#### Looped track, negative speed

Time decreases. When it reaches or goes below zero, add `Length` (once per
missed cycle), fire `DidLoop`, and process the markers in the reverse order.
At exactly `0`, wrap to `Length` for a looped track. (Decision; the engine's
negative-speed loop rule is inferred from the `Looped` documentation [S9].)

#### Non-looped track, negative speed

When time reaches or goes below zero, clamp to `0`, apply the first pose, and
end exactly like a non-looped forward end (Stopped, Ended, removal).

#### `Looped` changes

Changing `Looped` while playing takes effect at the next loop boundary [S9].
It does not immediately wrap or un-wrap the current position. `Priority`
changes take effect immediately at the next blend.

### 8.6 Markers and `KeyframeReached`

For each playing track, the animator keeps an **event cursor** at the time
processed by the previous update. Immediately after `Play()`, the cursor is
treated as `0⁻` so that a keyframe exactly at time zero is included in the
first update's interval. This is the same Decision as section 8.2's
time-zero rule.

On every update, for forward playback:

1. Collect keyframes whose `Time` lies in `(cursor, new_time]`, in ascending
   order. Equal times keep child order.
2. For each keyframe, in order:
   - for each `KeyframeMarker` child, in child order, fire the marker signal
     registered for that marker's `Name`, passing `marker.Value`;
   - then, if `Keyframe.Name != "Keyframe"`, fire
     `KeyframeReached(keyframe.Name)`.
3. Move the cursor to `new_time`.

Reverse playback uses the mirrored interval `[new_time, cursor)` and processes
keyframes in descending time, then child order reversed within an equal-time
group. Wrapping composes the two intervals as described in 8.5.

Rules:

- `KeyframeReached` fires every time a named keyframe is crossed, including
  repeats of the same name and crossings caused by reverse playback. The
  default name `Keyframe` never fires it [S9].
- `GetMarkerReachedSignal(name)` returns a signal for the given marker name.
  The signal fires with the string `Value` of every marker with that name on
  a reached keyframe. Multiple same-named markers on one keyframe produce
  multiple firings [S16].
- A marker signal connected after a crossing does not receive the past event.
- Setting `TimePosition` moves the cursor without firing events (8.4).
- The ordering "all markers of the keyframe, then `KeyframeReached`" is a
  Decision; the public documentation does not order them (open question 22).

`AnimationTrack:GetTimeOfKeyframe(name)` returns the time of the earliest
keyframe with that name. It raises an error when the name does not exist or
when the track has no resolved clip [S9].

## 9. Pose evaluation and blending

### 9.1 Channels and joint matching

For one track at one time, the evaluator produces a map from **joint key** to
local `CFrame`. The joint key is the pose's name path: the names of the pose
and its ancestors from the root pose down to the pose itself.

Matching a pose to a Motor6D:

- The pose named `P` with parent pose named `Q` matches a `Motor6D` whose
  `Part1.Name == P` and `Part0.Name == Q`.
- A root pose does not match a Motor6D; it is the root channel.
- If several Motor6Ds match, the first in depth-first child order of the
  Animator's model wins.
- If no Motor6D matches, the channel has no effect on any joint and is
  omitted from the blend. It does not contribute identity weight to some
  other joint; each joint key is matched independently. (Decision; matching
  in the original engine is by part names and an unmatched pose is
  effectively invisible.)
- A Motor6D with `Enabled == false`, or with either `Part0` or `Part1` unset,
  is not animated.
- A Motor6D outside the Animator's model subtree is not animated. The
  Animator's model is its nearest ancestor `Model`; if there is none, its
  parent instance and that instance's descendants. (Decision.)

Part names must be unique within a rig for unambiguous matching, as the
reference documentation warns [S13]. Duplicate names resolve to the first
match in the traversal order.

### 9.2 Keyframe interpolation

Build an **effective keyframe list** from the resolved keyframes:

- sort by `Time` ascending;
- when several keyframes share a time, keep only the last one in child order
  as the representative for that time; zero-length segments never
  interpolate.

For a time `time` and a channel key:

1. If the list is empty, the track produces no channels.
2. If `time` is before the first effective keyframe, use the first effective
   keyframe's poses. Channels absent from it contribute nothing.
3. If `time` is at or after the last effective keyframe, use the last
   effective keyframe's poses. Channels absent from it contribute nothing.
4. Otherwise find the pair `i`, `i+1` with
   `t_i <= time < t_{i+1}`. If `time == t_i`, use the poses of keyframe
   `i` directly.
5. For every channel present in keyframe `i` or keyframe `i+1`:
   - the channel value at `i` is the pose's `CFrame` if present, otherwise
     the identity `CFrame`;
   - the value at `i+1` is defined the same way;
   - `a = (time - t_i) / (t_{i+1} - t_i)`;
   - read the easing style and direction from the **outgoing** pose in
     keyframe `i`; if that keyframe has no pose for the channel, use
     `Linear`;
   - compute `e = pose_ease(a, style, direction)` (section 9.3) and
     `value_i:Lerp(value_{i+1}, e)`.
6. A channel present in neither endpoint contributes nothing for this
   interval. It is not identity; the track simply does not animate that joint
   during this interval. (Decision; open question 23.)

A channel that is present at one endpoint and absent at the other therefore
eases between that pose and the rest transform. This is the chosen contract;
the original engine may hold the previous pose or ignore the channel instead.

Interpolation is along the shortest rotation arc, via `CFrame:Lerp` [I2];
positions interpolate linearly.

### 9.3 Pose easing

`PoseEasingStyle` uses the same base shapes as the tween easing styles, but
`PoseEasingDirection` has inverse naming for legacy reasons: `Out` means the
forward curve, `In` means the reversed curve, and `InOut` means the
forward/reverse pair [S22].

Let `B` be the base curve of the pose style:

| Pose style | Base curve `B(t)` |
|:-----------|:------------------|
| `Linear` | `t` |
| `Elastic` | the `Elastic` curve of section 5.2 |
| `Cubic` | `t^3` |
| `CubicV2` | `t^3` |
| `Bounce` | the `Bounce` curve of section 5.2 |
| `Constant` | discrete (below) |

Pose alpha for direction `In`, `Out`, `InOut`:

```
Pose_Out(t)   = B(t)                       -- forward
Pose_In(t)    = 1 - B(1 - t)               -- reversed
Pose_InOut(t) = t < 0.5 ? B(2t)/2
                        : 1 - B(2 - 2t)/2
```

This is the same construction as the tween directions, but `In` and `Out`
play the opposite roles: a `PoseEasingStyle.CubicV2` pose with
`PoseEasingDirection.Out` uses `t^3`; with `In` it uses `1 - (1 - t)^3`.

`Constant`:

- `Out`: value stays at the current keyframe's value until the next keyframe,
  then snaps.
- `In`: value takes the next keyframe's value immediately at the current
  keyframe (the reversed step).
- `InOut`: stepped at the midpoint (`a < 0.5` uses the current value,
  `a >= 0.5` uses the next value). (Decision; the enum description only says
  it "snaps to the keyframe indicated by the direction".)

`Cubic` is the legacy spelling. The reference records a known direction
reversal between the Animation Editor and runtime and recommends `CubicV2`
[S21][C8]. rustblox implements `Cubic` as `CubicV2` with `In` and `Out`
swapped, and `CubicV2` with the mapping above. `Linear` ignores the
direction. (Decision; open question 24.)

Pose easing is evaluated in `f32`. The leg progress `a` is clamped to
`[0, 1]`; the eased result `e` is **not** clamped. Overshoot from
`Elastic`/`Bounce`-style curves therefore leaves the `[0,1]` range for the
interpolated `CFrame`, and the `CFrame:Lerp` path extrapolates per the math
spec [I2].

### 9.4 Track weights and priority blending

Each Motor6D joint is blended **per joint**, not per track [S18]. Tracks that
animate a joint contribute in descending priority rank. Within one rank,
weights combine proportionally.

For one joint:

1. Collect every active track that produces a channel for the joint's key.
2. Drop tracks with `WeightCurrent <= 0` (negative or zero weight contributes
   nothing).
3. Group the remaining tracks by priority rank.
4. Walk the groups from highest rank to lowest. Maintain a remaining budget
   `remaining`, initially `1`.
5. For a group, let `S` be the sum of its members' `WeightCurrent` values.
   If `S == 0`, skip the group.
6. Let `take = min(S, remaining)`.
7. Each member contributes weight `w * take / S`, where `w` is that member's
   `WeightCurrent`. This normalizes a group only when it would overflow the
   remaining budget; when `S <= remaining`, each member contributes its raw
   weight.
8. Subtract `take` from `remaining`. If `remaining <= 0`, stop; lower-priority
   groups contribute nothing.
9. If `remaining > 0` after all groups, add the rest transform (identity) with
   weight `remaining`.

The final contribution weights sum to exactly `1` (rest included), so the
blend is a convex combination.

Consequences:

- Two tracks at the same priority with weights `0.5` and `0.5` contribute
  half each.
- Two tracks at the same priority with weights `2` and `2` are normalized to
  half each.
- A high-priority track with weight `1` completely hides every lower-priority
  track, even if the lower track has a much larger weight.
- A high-priority track with weight `0.5` leaves `0.5` of the budget for the
  next priority group; that group is normalized to `0.5` if its own sum
  exceeds it.
- A single track with weight `0.5` leaves half the joint at its rest
  transform, which is what makes "half weight" visually half of the pose.

The "walk while the weight sum is below one" reading follows the
`AnimationPriority` reference text: tracks are evaluated from high to low
"while the total track weight sum remains less than 1.0", and same-priority
tracks blend "proportional to their track weights (normalized if the sum
exceeds 1)" [S18]. (open question 25)

### 9.5 Blending `CFrame`s

A weighted `CFrame` blend is computed as follows.

- **Position**: `p = sum(w_i * p_i)`, where the rest contribution has position
  zero.
- **Rotation**: convert every contributing rotation to a unit quaternion
  `(x, y, z, w)` in the convention of `math-cframe.md` (identity is
  `(0, 0, 0, 1)`, and a rotation of angle `theta` about an axis is
  `(axis * sin(theta/2), cos(theta/2))`) [I2].
  1. Pick a reference quaternion from the first contributing pose (the
     highest-priority group's first member, in track creation order).
  2. For every other quaternion, negate it when its dot product with the
     reference is negative, so the short arc is taken.
  3. Sum the quaternions with their blend weights.
  4. Normalize the sum. If the norm is below `1e-6`, use the reference
     quaternion.
  5. Convert the result back to a rotation matrix.
- The rest contribution uses the identity quaternion `(0, 0, 0, 1)`.

This is a normalized weighted average of quaternions (nlerp-style), not a
chain of pairwise `CFrame:Lerp` calls. For two equal-weight poses it agrees
with slerp at the midpoint. For unequal weights it is the documented
"weighted average" of the poses rather than a pairwise slerp [S9]. A
different order of the same tracks produces the same result. (Decision; open
question 26.)

A blend of rotations that are more than 180 degrees apart is resolved by the
hemisphere choice above; the result is the short-arc representative.

### 9.6 Applying the pose to `Motor6D.Transform`

After blending every joint, the Animator writes the blended `CFrame` to the
matching `Motor6D.Transform`. It does **not** modify `C0` or `C1` [S14][S19].

The joint equation is:

```
Part0.CFrame * C0 * Transform = Part1.CFrame * C1
```

so:

```
Part1.CFrame = Part0.CFrame * C0 * Transform * C1:Inverse()
```

[S20][C9]. `Transform` is the pose deviation; `C0`/`C1` retain the rig's
rest arrangement.

Application order:

1. Obtain the rig's root part and walk the joint tree depth-first, parent
   before child.
2. For each animated Motor6D, compute `Part1.CFrame` with the equation above
   and assign it.
3. Children processed afterwards read the updated `Part0.CFrame`, so a chain
   of poses composes correctly.
4. The batch is applied after `PreSimulation` and immediately before the
   physics worldsteps, not at the instant the Animator evaluates the pose
   [S19]. Section 10.2 gives the pipeline placement.

The root pose:

- The blended root pose `CFrame` is stored in `Animator.RootMotion`.
- `Animator.RootMotionWeight` is the total weight assigned to the root
  channel (including the rest remainder), clamped to `[0, 1]`.
- rustblox does not translate the rig from `RootMotion`; locomotion that
  consumes root motion is outside this spec. (Decision; open question 27.)

If the Animator is destroyed or leaves the Workspace, its tracks stop and the
joints are left at their last blended transform; they are not automatically
reset to identity. Scripts can reset `Motor6D.Transform = CFrame.identity`.
(Decision; open question 28.)

## 10. Frame pipeline placement

This section refines `docs/spec/frame-pipeline.md` [I1].

### 10.1 Tween updates

- Tweens update **once per scheduler frame**, on both client and server.
- The update happens in the **Heartbeat phase**: after `PostSimulation` and
  the waiting-thread resumption, and before the render phase. The
  MicroProfiler observation is "Simulation → Heartbeat (tween update) →
  Render" [C4].
- The tween batch is serial. All active tweens are advanced by the frame's
  `frameDelta`, then their channels are written.
- The batch is evaluated at the start of the Heartbeat phase, before the
  `Heartbeat` signal dispatch (Decision; see open question 3). Consequently:
  - with `Immediate` signals, a `Heartbeat` connection sees the freshly
    written values;
  - with `Deferred` signals, a tween's `Completed` invocation is queued and
    drains at the Heartbeat resumption point.
- A server frame has the same Heartbeat placement; the server does not render.
- A tween is not advanced by `PreSimulation`, `Stepped`, `RenderStepped`,
  `PreRender` or the render step. A paused simulation does not pause tweens;
  they use the frame clock.
- If a frame has no Heartbeat (host without a render loop), active tweens do
  not advance.

### 10.2 Animation updates

- Animator time advancement, weight fades, pose evaluation and per-joint
  blending happen in **row 3, "Animation and Humanoid"**, after
  `PreAnimation` and before `Stepped`/`PreSimulation` [I1].
- The phase uses `simDelta`, so animation time is quantised to 1/240 s and is
  independent of the render frame rate.
- Animation events (`AnimationPlayed`, `KeyframeReached`, marker signals,
  `DidLoop`, `Stopped`, `Ended`) dispatch during this phase. With
  `Immediate` behaviour they run inside the update; with `Deferred` they
  queue and drain at the `PreSimulation` resumption point.
- The blended `Motor6D.Transform` values are **written** in row 3, but their
  effect on `Part1.CFrame` is applied in the batch immediately after
  `PreSimulation`, before the physics worldsteps [S19]. This matches the
  `Motor6D` documentation: transforms are not applied immediately but in a
  batch after `PreSimulation` [S19].
- The server runs the same row 3 animation update; it uses the server's
  `simDelta`.
- `Animator:StepAnimations(dt)` is a manual out-of-band version of this
  update and does not wait for row 3.

### 10.3 Interaction between the two systems

- A tween that targets a normal instance property writes at Heartbeat, after
  the animation phase. A tween and an Animator that both target the same
  property (including `Motor6D.Transform` through a privileged path) fight:
  the tween writes at Heartbeat, while the Animator writes its `Transform`
  in row 3 of the next frame. The Animator's write wins on the next animation
  update. Animations own the joints they animate; do not tween them.
- A tween on `Motor6D.Transform` is not reachable through the ordinary
  scriptable-property rule (section 6.3), so this is an engine-internal edge
  case only.
- Both systems fire their events through the normal signal machinery, so
  `SignalBehavior` and the re-entrancy rules of `frame-pipeline.md` apply
  unchanged.

### 10.4 Summary table

| Work | `frame-pipeline.md` phase | Clock | Observable write |
|:-----|:--------------------------|:------|:-----------------|
| Animator time, weight fades, pose evaluation, blending, animation events | Row 3, Animation and Humanoid, after `PreAnimation` | `simDelta` | `Motor6D.Transform` |
| Motor6D transform batch | Boundary after `PreSimulation`, before physics | none | `Part1.CFrame` via the joint equation |
| Tween playback and channel writes | Row 8, Heartbeat, at the start of the phase | `frameDelta` | The tweened instance properties |
| Nothing in the render phases | Rows 10-13 | `frameDelta` | These systems do not run there |

## 11. Test vectors

Tolerances:

- Easing: absolute error `<= 1e-5` against the six-decimal values below.
- Tween scalar values: `<= 1e-5` absolute for the stated units.
- `CFrame` positions: `<= 1e-5` per component.
- `CFrame` rotation matrices: `<= 1e-5` per entry.
- Quaternions: `<= 1e-6` per component after normalization.
- Time values: exact at the stated frame times; an implementation may
  accumulate floating error of `1e-6` seconds.

### V1. TweenInfo defaults and construction

| Expression | Expected |
|:-----------|:---------|
| `TweenInfo.new()` | `Time=1`, `EasingStyle=Quad`, `EasingDirection=Out`, `RepeatCount=0`, `Reverses=false`, `DelayTime=0` |
| `TweenInfo.new(2)` | `Time=2`, other defaults |
| `TweenInfo.new(2, Enum.EasingStyle.Linear, Enum.EasingDirection.In, 3, true, 0.5)` | all six fields as supplied |
| `TweenInfo.new(nil)` | error |
| `TweenInfo.new(1, Enum.EasingStyle.Bezier)` | error |
| `TweenInfo.new(1, Enum.EasingStyle.Spring)` | error |
| `TweenInfo.new(1, Enum.EasingStyle.Linear, Enum.EasingDirection.Out, -1)` | indefinite repetition |
| `info.Time = 5` | error (read-only) |
| `TweenService:GetValue(0.5, Enum.EasingStyle.Quad, Enum.EasingDirection.Out)` | `0.75` |

### V2. Easing values for every style and direction

Rows are styles, columns are alpha `0`, `0.25`, `0.5`, `0.75`, `1`; each
style has an `In`, `Out` and `InOut` row. Values are `E(alpha)` rounded to six
decimals.

| Style | Direction | 0 | 0.25 | 0.5 | 0.75 | 1 |
|:------|:----------|--:|-----:|----:|-----:|--:|
| Linear | In | 0.000000 | 0.250000 | 0.500000 | 0.750000 | 1.000000 |
| Linear | Out | 0.000000 | 0.250000 | 0.500000 | 0.750000 | 1.000000 |
| Linear | InOut | 0.000000 | 0.250000 | 0.500000 | 0.750000 | 1.000000 |
| Sine | In | 0.000000 | 0.076120 | 0.292893 | 0.617317 | 1.000000 |
| Sine | Out | 0.000000 | 0.382683 | 0.707107 | 0.923880 | 1.000000 |
| Sine | InOut | 0.000000 | 0.146447 | 0.500000 | 0.853553 | 1.000000 |
| Quad | In | 0.000000 | 0.062500 | 0.250000 | 0.562500 | 1.000000 |
| Quad | Out | 0.000000 | 0.437500 | 0.750000 | 0.937500 | 1.000000 |
| Quad | InOut | 0.000000 | 0.125000 | 0.500000 | 0.875000 | 1.000000 |
| Cubic | In | 0.000000 | 0.015625 | 0.125000 | 0.421875 | 1.000000 |
| Cubic | Out | 0.000000 | 0.578125 | 0.875000 | 0.984375 | 1.000000 |
| Cubic | InOut | 0.000000 | 0.062500 | 0.500000 | 0.937500 | 1.000000 |
| Quart | In | 0.000000 | 0.003906 | 0.062500 | 0.316406 | 1.000000 |
| Quart | Out | 0.000000 | 0.683594 | 0.937500 | 0.996094 | 1.000000 |
| Quart | InOut | 0.000000 | 0.031250 | 0.500000 | 0.968750 | 1.000000 |
| Quint | In | 0.000000 | 0.000977 | 0.031250 | 0.237305 | 1.000000 |
| Quint | Out | 0.000000 | 0.762695 | 0.968750 | 0.999023 | 1.000000 |
| Quint | InOut | 0.000000 | 0.015625 | 0.500000 | 0.984375 | 1.000000 |
| Exponential | In | 0.000000 | 0.005524 | 0.031250 | 0.176777 | 1.000000 |
| Exponential | Out | 0.000000 | 0.823223 | 0.968750 | 0.994476 | 1.000000 |
| Exponential | InOut | 0.000000 | 0.015625 | 0.500000 | 0.984375 | 1.000000 |
| Circular | In | 0.000000 | 0.031754 | 0.133975 | 0.338562 | 1.000000 |
| Circular | Out | 0.000000 | 0.661438 | 0.866025 | 0.968246 | 1.000000 |
| Circular | InOut | 0.000000 | 0.066987 | 0.500000 | 0.933013 | 1.000000 |
| Back | In | 0.000000 | -0.064137 | -0.087698 | 0.182590 | 1.000000 |
| Back | Out | 0.000000 | 0.817410 | 1.087697 | 1.064137 | 1.000000 |
| Back | InOut | 0.000000 | -0.043849 | 0.500000 | 1.043849 | 1.000000 |
| Bounce | In | 0.000000 | 0.027344 | 0.234375 | 0.527344 | 1.000000 |
| Bounce | Out | 0.000000 | 0.472656 | 0.765625 | 0.972656 | 1.000000 |
| Bounce | InOut | 0.000000 | 0.117188 | 0.500000 | 0.882812 | 1.000000 |
| Elastic | In | 0.000000 | -0.005104 | -0.022097 | 0.067650 | 1.000000 |
| Elastic | Out | 0.000000 | 0.932350 | 1.022097 | 1.005104 | 1.000000 |
| Elastic | InOut | 0.000000 | -0.011049 | 0.500000 | 1.011049 | 1.000000 |

`Bezier` and `Spring` have no values: the same expression raises an error
(section 5.3).

### V3. `GetValue` clamping and errors

| Expression | Expected |
|:-----------|:---------|
| `GetValue(-0.5, Quad, Out)` | `0.000000` |
| `GetValue(0.0, Quad, Out)` | `0.000000` |
| `GetValue(0.25, Quad, Out)` | `0.437500` |
| `GetValue(0.5, Quad, Out)` | `0.750000` |
| `GetValue(0.75, Quad, Out)` | `0.937500` |
| `GetValue(1.25, Quad, Out)` | `1.000000` |
| `GetValue(0.5, Linear, In)` | `0.500000` |
| `GetValue(0.5, Linear, Out)` | `0.500000` |
| `GetValue(0.5, Linear, InOut)` | `0.500000` |
| `GetValue(0.5, Bezier, Out)` | error |
| `GetValue(0.5, Spring, Out)` | error |
| `GetValueFromTweenInfo(TweenInfo.new(1, Quad, Out), 0.5)` | `0.750000` |
| `GetValueFromTweenInfo(TweenInfo.new(1, Linear, In, 7, true, 3), 0.5)` | `0.500000` |

### V4. Number tween over time

Start `0`, goal `100`, `Time = 2`, `EasingStyle = Quad`,
`EasingDirection = Out`, `RepeatCount = 0`, `Reverses = false`,
`DelayTime = 0`. The tween is updated exactly at the times listed.

| Frame time (s) | Leg progress `a` | `E(a)` | Value |
|---------------:|-----------------:|-------:|------:|
| 0.0 | 0.00 | 0.000000 | 0.000000 |
| 0.5 | 0.25 | 0.437500 | 43.750000 |
| 1.0 | 0.50 | 0.750000 | 75.000000 |
| 1.5 | 0.75 | 0.937500 | 93.750000 |
| 2.0 | 1.00 | 1.000000 | 100.000000 |

After the 2.0 s update the state is `Completed` and `Completed(Completed)`
fires once.

### V5. Delay and pause

Start `0`, goal `100`, `Time = 1`, `Linear`, `DelayTime = 0.5`,
`Reverses = false`, `RepeatCount = 0`.

| Frame time (s) | Event | Clock | State | Value |
|---------------:|:------|:------|:------|------:|
| 0.0 | `Play()` | delay 0 | `Delayed` | 0 |
| 0.25 | update | delay 0.25 | `Delayed` | 0 |
| 0.50 | update | delay 0.50, play clock 0 | `Playing` | 0 |
| 0.75 | update | play clock 0.25 | `Playing` | 25 |
| 0.75 | `Pause()` | frozen at 0.25 | `Paused` | 25 |
| 2.00 | update | frozen | `Paused` | 25 |
| 2.00 | `Play()` | resumes at 0.25 | `Playing` | 25 |
| 2.25 | update | play clock 0.50 | `Playing` | 50 |
| 2.75 | update | play clock 1.00 | `Completed` | 100 |

`Completed` does not fire at the pause, and the delayed segment does not
write the property. `Play()` from `Paused` does not re-apply the 0.5 s delay.

### V6. Repeat, reverse and delay interaction

Start `0`, goal `10`, `Time = 1`, `Linear`, `RepeatCount = 1`,
`Reverses = false`, `DelayTime = 0`. Total duration is 2 s.

| Frame time | Value |
|-----------:|------:|
| 0.0 | 0 |
| 0.5 | 5 |
| 1.0 | 10 |
| 1.25 | 2.5 |
| 2.0 | 10 |

At 1.0 s the first leg ends at 10; at the next update past 1.0 the second
cycle starts at 0 and 1.25 s gives `0.25 * 10 = 2.5`.

Start `0`, goal `10`, `Time = 1`, `Linear`, `RepeatCount = 0`,
`Reverses = true`, `DelayTime = 0`. Total duration is 2 s.

| Frame time | Leg | Value |
|-----------:|:----|------:|
| 0.0 | forward | 0 |
| 0.5 | forward | 5 |
| 1.0 | forward end | 10 |
| 1.5 | reverse | 5 |
| 2.0 | reverse end | 0 |

The final value is the start value, and `Completed(Completed)` fires at 2.0 s.

Start `0`, goal `10`, `Time = 1`, `Linear`, `RepeatCount = 1`,
`Reverses = true`, `DelayTime = 0`. Total duration is 4 s: forward, reverse,
forward, reverse; the values at 0, 0.5, 1, 1.5, 2, 2.5, 3, 3.5, 4 are
0, 5, 10, 5, 0, 5, 10, 5, 0.

### V7. Overlapping tweens on one property

- `tween1`: start `0`, goal `100`, `Time = 1`, `Linear`.
- `tween2`: goal `0`, `Time = 1`, `Linear`, created before `tween1` is
  played but played at 0.5 s.

| Frame time | Event | Value |
|-----------:|:------|------:|
| 0.0 | `tween1:Play()` | 0 |
| 0.5 | update | 50 |
| 0.5 | `tween2:Play()` | `tween1` becomes `Cancelled`; `tween1.Completed` fires with `Cancelled`; `tween2` starts at 50 |
| 1.0 | update | 25 |
| 1.5 | update | 0; `tween2.Completed` fires with `Completed` |

`tween1` must not write the property after 0.5. `tween2`'s start value is the
value at the instant it is played (50), not the value captured at its
creation.

### V8. Property type interpolation

All vectors use `a = 0.5` unless stated. `e = E(a)`; with `Linear`, `e = a`.

| Type | Start | Goal | Expected |
|:-----|:------|:-----|:---------|
| number | `0` | `100` | `50` at `a=0.25` → `25` |
| `Vector2` | `(2, 4)` | `(6, 0)` | `(3, 3)` at `a=0.25` |
| `Vector3` | `(1, 2, 3)` | `(5, 4, 1)` | `(3, 3, 2)` |
| `Vector2int16` | `(0, 0)` | `(100, 51)` | `(50, 25)` |
| `Color3` | `(0.2, 0.4, 0.6)` | `(1.0, 0.8, 0.2)` | `(0.6, 0.6, 0.4)` |
| `UDim` | scale `0`, offset `10` | scale `1`, offset `20` | at `a=0.25`: scale `0.25`, offset `12` |
| `UDim2` | `fromOffset(100, 50)` | `fromScale(1, 1)` | `{0.5, 50}, {0.5, 25}` |
| `Rect` | min `(0,0)`, max `(100,50)` | min `(10,10)`, max `(200,100)` | min `(5,5)`, max `(150,75)` |
| `CFrame` | pos `(0,0,0)`, identity | pos `(10,0,0)`, yaw 90° | pos `(5,0,0)`, yaw 45° |
| `boolean` | `false` | `true` | `false` at `a=0.5`; `true` at `a=1` |
| `EnumItem` | `Material.Plastic` | `Material.Neon` | `Plastic` at `a=0.5`; `Neon` at `a=1` |

The `CFrame` rotation matrix at 45° (row-major, math-cframe convention) is:

```
[[0.70710678, 0.0, 0.70710678],
 [0.0,        1.0, 0.0       ],
 [-0.70710678,0.0, 0.70710678]]
```

An `IntValue.Value` target (`goal 10`) is rejected; so is
`NumberSequence.new(1)` for a `NumberSequence` property, and
`ColorSequence.new(Color3.new(1,0,0))` for a `ColorSequence` property.

### V9. CFrame tween rotation

Start `CFrame.new(0,0,0)`, goal
`CFrame.new(10,0,0) * CFrame.Angles(0, pi/2, 0)`, `Time = 1`, `Linear`.
At `a = 0.5`:

- position `(5, 0, 0)`;
- rotation matrix
  `[[0.70710678, 0, 0.70710678], [0, 1, 0], [-0.70710678, 0, 0.70710678]]`;
- yaw 45° about +Y.

At `a = 0.25` the yaw is 22.5° and the position is `(2.5, 0, 0)`. The
rotation takes the shortest arc; a goal with yaw 270° (equivalent to −90°)
interpolates toward −45°, not +135°.

### V10. Animation track fade and advancement

Track: `Length = 2`, `Looped = false`, `Priority = Movement`, `Speed = 1`.
`Play(fadeTime = 0.5, weight = 1, speed = 1)` at frame time 0. The simulation
advances by `simDelta = 1/60` per frame.

| After | Frames | `TimePosition` | `WeightCurrent` | `WeightTarget` | `IsPlaying` |
|:------|-------:|---------------:|----------------:|---------------:|:------------|
| 0.0 s | 0 | 0.000000 | 0.0 | 1.0 | true |
| 0.25 s | 15 | 0.250000 | 0.5 | 1.0 | true |
| 0.5 s | 30 | 0.500000 | 1.0 | 1.0 | true |
| 2.0 s | 120 | 2.000000 | 0.0 | 0.0 | false |

At 2.0 s the non-looped track clamps to `Length`, applies its final pose with
its then-current weight of 1 for that update, then fires `Stopped` and
`Ended`, sets `WeightCurrent = 0`, and is removed from
`GetPlayingAnimationTracks()`. The implicit end fade is zero, so the 0.0 in
the table is the state after the ending update.

Now call `Stop(fadeTime = 1)` at 0.5 s instead of letting the track end. At
the call:

- `IsPlaying = false`, `Stopped` fires, `TimePosition` freezes at 0.5;
- `WeightTarget = 0`;
- after 0.5 s of simulation, `WeightCurrent = 0.5`;
- after 1.0 s, `WeightCurrent = 0`, `Ended` fires, and the track is removed.

`AdjustSpeed(2)` at 0.5 s makes `TimePosition` advance by 1/30 per frame; the
remaining 1.5 s of clip finishes in 0.75 s.

### V11. Keyframe interpolation

One track, one channel:

- keyframe `k0` at `Time = 0`, Pose name `RightArm`, `CFrame = identity`,
  `EasingStyle = Linear`;
- keyframe `k1` at `Time = 1`, Pose name `RightArm`,
  `CFrame = CFrame.Angles(0, pi/2, 0)`;
- `Length = 1`, `Speed = 1`, no loop.

| `TimePosition` | `a` | Rotation |
|---------------:|----:|:---------|
| 0.0 | 0.0 | yaw 0° |
| 0.25 | 0.25 | yaw 22.5° |
| 0.5 | 0.5 | yaw 45° |
| 0.75 | 0.75 | yaw 67.5° |
| 1.0 | 1.0 | yaw 90° |

The yaw 45° matrix is the V9 matrix. The position stays `(0,0,0)` because
both poses have zero position.

### V12. Pose easing

Same two keyframes as V11, but `k0`'s pose has
`EasingStyle = CubicV2`, `EasingDirection = Out`.

At `a = 0.5`, `Pose_Out(0.5) = 0.5^3 = 0.125`, so the rotation is
`0.125 * 90° = 11.25°` about +Y. The matrix is:

```
[[0.98078528, 0, 0.19509032],
 [0,          1, 0         ],
 [-0.19509032,0, 0.98078528]]
```

With `EasingDirection = In`, the eased value is `1 - 0.5^3 = 0.875`, so the
rotation is `78.75°`:

```
[[0.19509032, 0, 0.98078528],
 [0,          1, 0         ],
 [-0.98078528,0, 0.19509032]]
```

With `EasingStyle = Constant` and `Out`, the rotation stays 0° for
`0 <= a < 1` and becomes 90° only at the next keyframe.

### V13. Blended pose for two tracks at equal priority

Rig:

- `Part0` of the motor is `Torso`, `Part1` is `RightArm`.
- `Motor6D.Transform` starts at identity.
- Both tracks are `Movement` priority and have `WeightCurrent = 0.5`.
- Both tracks are at time 1.0 with a static pose.

| Track | Pose | Position | Rotation |
|:------|:-----|:---------|:---------|
| A | `RightArm` | `(0, 1, 0)` | yaw +60° |
| B | `RightArm` | `(0, 3, 0)` | yaw −20° |

Blend weights: `0.5`, `0.5`; total `1.0`; no rest remainder.

Quaternions:

- A: `(0, sin 30°, 0, cos 30°) = (0, 0.500000, 0, 0.866025)`;
- B: `(0, sin −10°, 0, cos −10°) = (0, -0.173648, 0, 0.984808)`;
- sum with 0.5 each: `(0, 0.163176, 0, 0.925416)`;
- normalized: `(0, 0.173648, 0, 0.984808)`, which is yaw +20°.

Blended `Motor6D.Transform`:

- position `(0, 2, 0)`;
- rotation yaw +20°;
- matrix
  `[[0.93969262, 0, 0.34202014], [0, 1, 0], [-0.34202014, 0, 0.93969262]]`.

This is the value written to `Motor6D.Transform`. The parts then follow the
joint equation in V15.

A second vector with the same tracks but weights `0.75` and `0.25` gives
position `(0, 1.5, 0)` and quaternion
`(0, 0.347167, 0, 0.937803)`, i.e. yaw `40.628210°`. This vector distinguishes
the normalized weighted-average rule from a pairwise slerp.

### V14. Priority override and budget

All rotations are identity; only positions differ.

| Track | Priority | Weight | Pose position |
|:------|:---------|-------:|:--------------|
| A | `Action` | 0.5 | `(0, 2, 0)` |
| B | `Movement` | 1.0 | `(0, 0, 0)` |

Blend:

- `Action` group sum = 0.5, `take = 0.5`; A contributes 0.5.
- `remaining = 0.5`; `Movement` group sum = 1.0, `take = 0.5`;
  B is normalized to 0.5.
- result `= 0.5*(0,2,0) + 0.5*(0,0,0) = (0, 1, 0)`.

If A has weight 1.0 instead, `take = 1.0`, `remaining = 0`, B is ignored
entirely, and the result is `(0, 2, 0)` regardless of B's weight.

If A and B both have priority `Action` and weights 1.0, the group sum is 2.0
and `take = 1.0`; both are normalized to 0.5, giving `(0, 1, 0)`.

### V15. Motor6D transform and the joint equation

Use the blended transform from V13 and the following rig values:

| Value | CFrame |
|:------|:-------|
| `Part0.CFrame` | position `(10, 0, 0)`, identity rotation |
| `C0` | position `(0, 1, 0)`, identity rotation |
| `Transform` | position `(0, 2, 0)`, yaw +20° |
| `C1` | position `(0, 0, 0)`, yaw +90° |

Then:

```
Part1.CFrame = Part0.CFrame * C0 * Transform * C1:Inverse()
```

Expected:

- position `(10, 3, 0)`;
- rotation yaw `20° - 90° = -70°`;
- matrix
  `[[0.34202014, 0, -0.93969262], [0, 1, 0], [0.93969262, 0, 0.34202014]]`.

`C0` and `C1` are unchanged after the update. A child motor processed after
this one uses the new `Part1.CFrame` as its `Part0.CFrame`.

### V16. Markers and `KeyframeReached`

Sequence keyframes:

| Time | Name | Markers |
|-----:|:-----|:--------|
| 0.0 | `Start` | none |
| 0.5 | `Hit` | `Footstep` value `"left"`, `Dust` value `"1"` |
| 1.0 | `End` | none |

Track playing forward from cursor 0.4 to 0.6 in one update. Expected events,
in order:

1. marker signal `Footstep` fires with `"left"`;
2. marker signal `Dust` fires with `"1"`;
3. `KeyframeReached("Hit")`.

A keyframe named `Keyframe` (the default) produces no `KeyframeReached`
event but its markers still fire. A looped track crossing `Length` fires
`DidLoop` and then processes markers of the new cycle. A `TimePosition` jump
from 0.4 to 0.6 suppresses these three events. (This last rule is the
Decision of section 8.4.)

### V17. Looping and speed

Track `Length = 1`, `Looped = true`, `Speed = 1`, no weights involved.
Starting at `TimePosition = 0.9`, one update with `simDelta = 0.2`:

- new time 1.1;
- `wraps = floor(1.1 / 1.0) = 1`;
- `TimePosition = 0.1`;
- `DidLoop` fires once;
- the pose at 0.1 is applied;
- keyframes in `(0.9, 1.0]` and then `[0, 0.1]` are processed.

At exactly `TimePosition = 1.0` after the update, the wrap occurs, the pose
at 0 is applied, and `DidLoop` fires. The pose at the final keyframe (1.0) is
not held for a frame.

With `Speed = 2`, one update of `simDelta = 0.1` advances by 0.2. With
`Speed = -1` from `TimePosition = 0.1` and `simDelta = 0.2`, time becomes
-0.1, wraps to 0.9, and `DidLoop` fires.

## 12. Open questions

1. **Exact Elastic constants.** The Elastic curve uses the community-measured
   constants (`6.5*pi` frequency, phase 7π), not the common easings.net
   constants. Measurements [C1] agree to below `5e-7`, but the engine's exact
   floating-point expression is not public. The values in V2 are the
   canonical rustblox values.
2. **`DelayTime` between repeats.** The `TweenBase` code sample comments
   suggest a delay between repeats [S3], while the `TweenInfo` description,
   the `TweenService` looping sample and community reports say the delay is
   only at the start [S1][S2][C5]. rustblox implements start-only.
3. **Tween update phase and ordering.** The MicroProfiler shows a tween batch
   inside Heartbeat [C4], but not whether it runs before or after the
   `Heartbeat` connections; older reports place the update at `Stepped`
   instead [C13]. rustblox runs it at the start of Heartbeat, before the
   signal dispatch.
4. **Boolean and EnumItem tweening.** The engine's type list includes them
   [S2], but enum-backed properties are stored as tokens and have been
   reported as rejected [C7]. rustblox accepts both and uses a discrete step
   at the end of the leg.
5. **Conflict scope.** When tween B overlaps one channel of tween A, does A
   lose only that channel or the whole tween? The docs say the initial tween
   "is cancelled" [S2][S4]; rustblox cancels the whole tween and fires one
   `Completed(Cancelled)`.
6. **NaN in `GetValue`.** The clamp rule covers ordinary values [S2]; NaN is
   not described. rustblox propagates NaN.
7. **Explicit `nil` in `TweenInfo.new`.** The reference shows optional
   parameters [S1]; a community report observes an error for explicit `nil`.
   rustblox rejects explicit `nil`.
8. **Negative and non-finite `TweenInfo` numbers.** The public reference does
   not define them. The canonical clamps are in section 4.2.
9. **Empty goal table.** rustblox allows it and completes on the first
   update; the engine may reject it at `Create`.
10. **Tweening hidden properties.** rustblox follows scriptability and rejects
    `Motor6D.Transform`; the engine's internal tween path may permit it.
11. **Target destroyed mid-tween.** rustblox cancels on the next update and
    fires `Completed(Cancelled)`; the engine's exact event is unknown.
12. **Snapshot versus live keyframes.** rustblox snapshots the sequence at
    `LoadAnimation`. The engine loads a published asset, so live edits to a
    source `KeyframeSequence` are not observable; for rustblox's child
    sequence mechanism the snapshot rule is a choice.
13. **`Animator:StepAnimations` details.** Its `options` variant
    (`StepAnimationsInternal`), the exact plugin-security boundary, and
    whether it fires normal track events are not fully documented.
14. **Default `KeyframeSequence.Priority`.** The reflection database has no
    curated default. rustblox uses `Core`.
15. **Negative keyframe times and NaN times.** rustblox clamps negative times
    to zero and rejects non-finite times; the engine's serialized assets
    normally guarantee non-negative times.
16. **`Pose.Weight` semantics.** The property exists but has no description
    [S15]. rustblox ignores it; per-track weight is the only blending weight.
17. **`Play()` on a live track: weight start.** The docs describe a fade from
    0 for a fresh play [S9]. rustblox fades from the current weight on a
    restart to avoid a pop; the engine may reset to 0.
18. **Keyframes at time 0.** rustblox fires their markers and
    `KeyframeReached` on the first update after `Play`. The engine may fire
    them at `Play` or not at all.
19. **Natural-end fade.** rustblox uses an immediate end fade for a non-looped
    track and fires `Stopped` and `Ended` together. The engine may use a
    short implicit fade.
20. **`TimePosition` jumps and events.** rustblox suppresses events for the
    skipped interval. The engine's exact marker behaviour on a jump is not
    documented.
21. **Exact loop boundary and `DidLoop` timing.** rustblox wraps at
    `TimePosition >= Length`, applies the time-0 pose at the boundary, and
    fires `DidLoop` in the update that detects the wrap. The engine may show
    the last pose for the boundary frame and fires `DidLoop` "on the next
    update" per its documentation [S9].
22. **Marker versus `KeyframeReached` order.** rustblox fires all marker
    signals first, then `KeyframeReached`. The documentation does not order
    them.
23. **Missing poses.** rustblox treats a missing pose in an endpoint keyframe
    as identity. The engine may hold the previous pose or skip the channel.
24. **Pose curve details.** The reference describes the pose styles only
    qualitatively. rustblox assumes `CubicV2` is the same `t^3` curve as
    `EasingStyle.Cubic`, that pose `Elastic` and `Bounce` reuse the tween
    curves, and that legacy `Cubic` swaps `In`/`Out` to model the documented
    direction-reversal bug [S21][C8]. The exact engine curves and the precise
    bug direction are not public.
25. **Priority budget corner cases.** The "sum until 1.0" rule is documented
    [S18]; the exact normalization when a same-priority group overflows the
    remaining budget is inferred. rustblox normalizes to the remaining
    budget.
26. **Quaternion blend method.** rustblox uses a normalized weighted average
    of quaternions. The engine may use pairwise `CFrame:Lerp` or slerp-weighted
    blending, which differs for more than two tracks or unequal weights.
27. **Root motion consumption.** `RootMotion`/`RootMotionWeight` are computed
    but not applied to the rig. The engine consumes them for character
    locomotion, which is outside this spec.
28. **Animator removal.** rustblox stops tracks when the Animator is destroyed
    or leaves `Workspace`, leaving joints at their last transform. The engine's
    cleanup pose and event order are not documented.
29. **Animation replication.** The rules in 7.1 are local loading semantics;
    which `Play`/`Stop`/`AdjustWeight` calls replicate and when is covered by
    `net-replication.md`. The animation asset itself is not sent by this
    system.
30. **Frame-pipeline row 8.** `frame-pipeline.md` currently does not mention
    tween evaluation in its Heartbeat row. This spec places it at the start of
    that phase; the pipeline document should be updated to say so when it is
    next revised.
31. **Default `Pose.EasingDirection`.** The reference states only that the
    `Pose.EasingStyle` defaults to `Linear` [S21]; with `Linear` the direction
    is unobservable. rustblox uses `In`. The engine's default for a
    non-linear style set later by script is not documented.
32. **Weight fade shape.** The reference says only that `WeightCurrent` moves
    to `WeightTarget` over the fade time [S9]. rustblox uses a linear ramp;
    the engine may use a smooth curve.
33. **`Completed` after cancelling a `Begin` tween.** rustblox fires
    `Completed(Cancelled)` even when the tween was never played. The engine
    may reserve the event for a started tween.
34. **`Vector2int16` tween rounding.** rustblox uses the datatype
    constructor's floor-then-wrap rule [I6]. The engine's tween path may
    truncate toward zero or clamp instead.

## 13. Non-goals and compatibility notes

- `TweenService:SmoothDamp` is a separate critically damped spring helper for
  numbers, vectors and `CFrame` [S2]. It is not part of the tween timeline and
  is left to a future spec.
- `TweenService:GetValueFromTweenInfo` is specified; no other datatype methods
  on `TweenInfo` are.
- `Animator:SynchronizeWith`, `Animator:ApplyJointVelocities`, animation graph
  parameters, stream animations and `AnimationStreamTrack` are out of scope.
- `AnimationConstraint`-based rigs and the Avatar Joint Upgrade are covered by
  `physics.md`; this spec's pose application targets `Motor6D`.
- `Humanoid` state machines, default character animations, and the default
  `Animate`/camera/control scripts are out of scope. rustblox ships no Roblox
  animation assets; an experience must provide its own `KeyframeSequence`s.
- `KeyframeSequence.AuthoredHipHeight` and provider services are out of scope.
- The `KeyframeSequence`-child-of-`Animation` loading path and the
  `AnimationNotResolved` error are rustblox choices, not engine behaviour.
- The default `KeyframeSequence.Priority = Core` and the discrete interpolation
  of `boolean`/`EnumItem` are rustblox choices; they are flagged above.
- Numeric values in this spec are canonical rustblox values. Where the
  original engine's curve is only known through measurements, the test
  tolerance is the contract; bit-for-bit equality with the original engine is
  not promised.

## 14. Implementation notes (`rbx-anim`)

The crate `rbx-anim` implements this spec over plain ids, independently of
`rbx-dom`. These notes record the choices its public surface makes where the
spec leaves the Rust mapping open. They do not change any behaviour above.

- **Argument model.** `TweenInfo::from_args` takes `Optional<T>` arguments so
  a host can distinguish an omitted argument from an explicitly supplied
  `nil`. `TweenInfo::new` is the all-defaults constructor; `from_parts` takes
  all six values.
- **Property access.** `TweenService` advances through a `PropertySource`
  trait (`read`, `write`, `exists`); the host maps instance ids and property
  names. `PropertyStore` is the in-memory implementation. A `ChannelSpec`
  validates the goal against the property's declared `PropertyKind`, returning
  `TypeMismatch` before `UnsupportedType` in the order of section 6.1.
- **Write suppression.** Each channel remembers the value it last observed
  (the captured start at `Play`, then the last written value) and skips a
  write when the computed value is unchanged, matching the equal-value rule
  of section 6.7.
- **Time comparisons.** Boundary tests (leg end, loop wrap, fade end) use a
  `1e-5` second tolerance so that an endpoint reached by many `f32` additions
  still clamps or wraps on the intended update. Reported times remain within
  the `1e-6` second accumulation budget of section 11 after clamping.
- **`Stop(0)`.** A zero-length stop fade sets `WeightCurrent = 0` and fires
  `Stopped` and `Ended` in the `Stop` call.
- **Pose-to-joint matching.** A channel path whose terminal pose name equals
  `Part1` is preferred when its parent pose name equals `Part0` (section 9.1);
  when no parent-qualified channel exists, a top-level pose named `Part1` is
  matched instead. This accepts flat keyframe pose sets such as the V13/V15
  rigs while keeping the parent-qualified rule authoritative.
- **Root channels.** Top-level (single-name) channels that matched no joint
  feed the root blend; the same priority budget applies, and
  `root_motion_weight` is the consumed budget clamped to `[0, 1]`.
- **Joint output.** `Animator::advance` returns `Motor6D.Transform` values
  keyed by `Part1` name. `Rig::apply_transforms` walks the joints in their
  stored depth-first order and applies the section 9.6 equation, so a child
  joint reads the updated `Part0.CFrame`.
- **Loading.** `Animator::load_animation` takes an already resolved
  `KeyframeSequence`; asset resolution and the `Workspace` requirement of
  section 7.1 belong to the host. The sequence is snapshotted and validated
  (`InvalidAnimationData`) at that call.

## 15. Host wiring notes (`rbx-script` and `player`)

This section records how the script surface and the engine meet the behaviour
above. It does not change any value in sections 4–11.

- **Provider boundary.** `rbx-script` defines an `AnimProvider` trait, in the
  same shape as its `WorldQueries`/`PhysicsStep` boundaries. The host supplies
  `TweenInfo` settings, goal values and instance ids; the provider owns the
  timelines, track state, pose evaluation and channel-conflict registry. Every
  provider method that would write a property returns the writes with the
  frame's events instead, and the host applies them after releasing the
  provider borrow. A propagation script can therefore call back into
  `TweenService` or `Animator` from a `Changed` handler without re-entering a
  borrowed provider.
- **`TweenInfo`.** The datatype owns construction validation (explicit `nil`,
  `Bezier`/`Spring`, negative and non-finite numbers, repeat-count
  truncation) and exposes read-only fields. It is a value userdata, not a tree
  instance. `Time` and `DelayTime` are stored as `f64` at the boundary and
  narrowed to `f32` for the timeline.
- **Host-owned instances.** `Tween` and `AnimationTrack` are host-owned
  userdata rather than nodes in the instance tree. They expose the documented
  members (properties, methods and signals); the tree-only members that the
  reference inherits from `Instance` (`Parent`, `Name`, `IsA`, …) are not
  modelled. Signals are keyed by the provider handle, so two exposures of the
  same `AnimationTrack` share connections and identity, and
  `Animator.AnimationPlayed` passes the same userdata that
  `LoadAnimation` returned.
- **`Create` validation.** The script host resolves each goal key against the
  class metadata, converts the value with the declared property type and checks
  that enum goals belong to the property's enumeration. The provider repeats
  the check against the property registry, rejects `ReadOnly`,
  `NotScriptable` and `WriteOnly` declarations, then builds the channel. Goal
  entries are processed in sorted property-name order so a property table's
  Lua iteration order is not observable.
- **Timeline placement.** The provider's tween batch runs at the start of the
  Heartbeat phase with `frameDelta`, after timer resumption and before the
  `Heartbeat` signal. Animation time, weight fades, pose evaluation and
  blending run after the `PreAnimation` resumption point with `simDelta`.
  `Motor6D.Transform` is written in that row; the joint-equation batch that
  writes `Part1.CFrame` runs after the `PreSimulation` resumption point and
  before the physics worldsteps. The joint batch reads the current `C0`, `C1`
  and `Part0.CFrame` at application time and composes chains through a local
  overlay, so a child joint sees its parent's new pose in the same batch.
- **Rig discovery.** An `Animator`'s rig is its nearest ancestor `Model` (or,
  without one, its parent subtree). Parts and `Motor6D`s are collected in
  preorder; a joint is animated only when both part references resolve to
  `BasePart`s in that subtree. The first matching joint in preorder wins. The
  animator must be inside `Workspace` at `LoadAnimation`.
- **Animation data.** The only supported resolution path is a
  `KeyframeSequence` child of the `Animation`; `AnimationId` content-store
  resolution is not implemented, so an `Animation` without a child sequence
  raises `AnimationNotResolved`. This is the rustblox authoring path described
  in section 7.1 and remains a compatibility difference from the engine.
- **Tests.** `crates/player/tests/tween_animation.rs` drives the Luau surface
  through `player::engine`: a linear `Position` tween at its midpoint and goal
  with `Completed`, a `Color3` midpoint, pause and cancel, the "newest play
  wins" conflict, and a locally authored sequence whose sampled pose writes
  the expected `Motor6D.Transform` and `Part1.CFrame`.
