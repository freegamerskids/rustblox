# Particle effects, beams, trails and explosions

Behavioural specification for the particle and effect instances: `ParticleEmitter`,
`Beam`, `Trail`, the legacy `Fire`, `Smoke` and `Sparkles`, and `Explosion`.
It describes only observable results: emitted counts, motion, appearance
sequences, geometry, blast effects and the point in the frame at which each
result is produced. It contains no engine code, no decompiled material and no
original art assets.

## 1. Scope

This spec covers:

- `ParticleEmitter`: every class property, the natural `Rate` emission and the
  `Emit`, `Clear` and `FastForward` methods, particle motion, shape sampling,
  sequences and envelopes, flipbooks, the Detail/Warp/AlphaErosion layers,
  orientation and lighting of particle quads, and the procedural default
  particle texture;
- `Beam`: the Attachment pair, the cubic Bézier curve, `Segments`, widths,
  colour and transparency across the span, `FaceCamera`, texture modes,
  `TextureLength`, `TextureSpeed`, `SetTextureOffset`, `ZOffset` and lighting;
- `Trail`: recording of attachment positions, `MinLength`, `MaxLength`,
  `Lifetime`, `WidthScale`, `FaceCamera`, texture modes and `Clear`;
- `Fire`, `Smoke` and `Sparkles` as legacy effects rendered with
  rustblox-original procedural looks;
- `Explosion`: `BlastRadius`, `BlastPressure`, `DestroyJointRadiusPercent`,
  `Position`, the `Hit` event, the blast impulse model, joint breaking and the
  cleanup timer;
- the placement of the visual effects simulation in `frame-pipeline.md` and
  the explosion blast phase;
- the deterministic random-number policy shared by all of these effects;
- the original procedural textures that replace the engine's default particle
  art.

Out of scope:

- the exact GPU shader, sampling hardware, texture compression and original
  Roblox textures or meshes;
- `ParticleEmitter2D`, UI particles, `Clouds`, `Terrain` grass animation and
  audio-visual synchronisation;
- the replication wire format for `Emit()` and `Clear()`; this spec states that
  they replicate and when clients apply them, while `net-replication.md` owns
  the encoding;
- physics solver details. `physics.md` owns masses, assemblies, contacts and
  worldsteps; this spec only fixes the blast impulse and joint-breaking
  results;
- exact terrain crater geometry and material edge variation; §3.10.5 fixes the
  observable volume rule and leaves the voxel shape to `terrain.md`;
- editor-only diagnostics, particle collision, and the design of any future
  particle-instancing optimisation.

## 2. Sources

The Creator Documentation snapshot is commit
`8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10), the same snapshot
used by the other specs in this directory.

### 2.1 Public documentation

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, `ParticleEmitter` class reference: <https://create.roblox.com/docs/reference/engine/classes/ParticleEmitter> | Property meanings, defaults stated in prose, `Rate`, `Lifetime`, `Speed`, `SpreadAngle`, `Shape`, sequence interpolation, `Emit`, `Clear`, `LightEmission`, `LightInfluence`, `ZOffset`, `VelocitySpread`, `LocalTransparencyModifier` |
| S2 | Roblox Creator Hub, *Particle emitters* guide: <https://create.roblox.com/docs/effects/particle-emitters> | Default sparkle texture, 20 s maximum lifetime, 400 particles/s desktop limit, shape styles, `ShapePartial`, squash, flipbook usage, `WindAffectsDrag` |
| S3 | Roblox Creator Hub, `Beam` class reference: <https://create.roblox.com/docs/reference/engine/classes/Beam> | Attachment parents, cubic Bézier control points, segments, widths, texture modes, `TextureSpeed`, `SetTextureOffset`, `ZOffset` |
| S4 | Roblox Creator Hub, *Beams* guide: <https://create.roblox.com/docs/effects/beams> | Curve, width, texture length/mode and `FaceCamera` examples |
| S5 | Roblox Creator Hub, `Trail` class reference: <https://create.roblox.com/docs/reference/engine/classes/Trail> | Per-frame recording, `MinLength`, `MaxLength`, `Lifetime`, `WidthScale`, `FaceCamera`, texture modes, `Clear` |
| S6 | Roblox Creator Hub, *Trails* guide: <https://create.roblox.com/docs/effects/trails> | Stretch, Wrap and Static texture behaviour |
| S7 | Roblox Creator Hub, `Fire` class reference: <https://create.roblox.com/docs/reference/engine/classes/Fire> | Two-layer flame model, `Heat`, `Size`, `Color`, `SecondaryColor`, removal behaviour |
| S8 | Roblox Creator Hub, `Smoke` class reference: <https://create.roblox.com/docs/reference/engine/classes/Smoke> | `Opacity`, `RiseVelocity`, `Size`, removal behaviour |
| S9 | Roblox Creator Hub, `Sparkles` class reference: <https://create.roblox.com/docs/reference/engine/classes/Sparkles> | `SparkleColor`, hidden `Color`, removal behaviour |
| S10 | Roblox Creator Hub, `Explosion` class reference: <https://create.roblox.com/docs/reference/engine/classes/Explosion> | Blast radius and pressure meaning, joint break radius, `Hit`, `Visible`, `TimeScale`, unparent-after-a-while behaviour |
| S11 | Roblox Creator Hub, *Global wind* guide: <https://create.roblox.com/docs/environment/global-wind> | `WindAffectsDrag` applies `Workspace.GlobalWind` only while `Drag > 0` |
| S12 | Roblox staff announcement, *New procedural particle emitter shapes*, Developer Forum, 2021-10-20: <https://devforum.roblox.com/t/new-procedural-particle-emitter-shapes/1517642> | Box emits from one side, shape volume/surface, outward/inward direction, `ShapePartial` meanings, non-uniform parent size makes the shape elliptical |
| S13 | Roblox staff announcement, *ParticleEmitter secondary detail texture, warp and alpha erosion*, Developer Forum, 2026-12-04: <https://devforum.roblox.com/t/studio-beta-particleemitter-secondary-detail-texture-warp-and-alpha-erosion-effects/5016333> | Detail and Warp property groups, built-in default textures, 0.1 UV warp scale, AlphaErosion, detail compositing rule |
| S14 | Roblox Creator Hub, `TextureMode` enum: <https://create.roblox.com/docs/reference/engine/enums/TextureMode> | `Stretch`, `Wrap`, `Static` values |
| S15 | Roblox Creator Hub, `NormalId` enum: <https://create.roblox.com/docs/reference/engine/enums/NormalId> | Face order `Right`, `Top`, `Back`, `Left`, `Bottom`, `Front` |
| S16 | Roblox Creator Hub, `ParticleOrientation` enum: <https://create.roblox.com/docs/reference/engine/enums/ParticleOrientation> | Four orientation modes |
| S17 | Roblox Creator Hub, `ParticleFlipbookLayout` and `ParticleFlipbookMode` enums: <https://create.roblox.com/docs/reference/engine/enums/ParticleFlipbookLayout>, <https://create.roblox.com/docs/reference/engine/enums/ParticleFlipbookMode> | Flipbook grids and playback modes |

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041`, as recorded in the generated `rbx-reflection` database | Exact member names, types, default values, tags, security and enum values for all classes in this spec |

Only functional facts (names, types, enum values, flags, security and
defaults) were taken from the tracker. No description text, asset, shader or
other directory outside the allowed list in `AGENTS.md` was used. No
decompiled or disassembled output was used for this specification.

### 2.3 Public observations

These fill gaps the reference documentation leaves open. They are not treated
as guarantees of the original engine; where this document says **Decision**
or **rustblox choice**, the rule below is the canonical rustblox behaviour.

| Key | Observation |
|:---:|:------------|
| C1 | Developer Forum measurement, 2020: the original scales a particle's source velocity by `2^(-Drag * t)` when `Acceleration` is zero, i.e. `Drag` is a half-life in seconds. The same thread notes that the original's acceleration-plus-drag path does not match a simple continuous model. <https://devforum.roblox.com/t/how-does-robloxs-particle-emitter-drag-affect-the-acceleration-of-the-particle-is-there-a-way-to-trace-the-path/876765> |
| C2 | Developer Forum experiment, 2023: the original's explosion velocity is proportional to `BlastPressure` and inversely proportional to part mass, with an approximate `v = direction * BlastPressure / mass / 6080`. The same post says the documented "force" description is misleading because the effect is instantaneous. <https://devforum.roblox.com/t/blastpressure-to-velocity-calculationexplosion-behaviour/2230038> |
| C3 | Developer Forum measurements and a staff follow-up, 2024: an `Explosion` unparents itself after approximately `3 - 1 / BlastRadius` seconds for `BlastRadius >= 1`, and `3` seconds below that; the delay was changed to account for `TimeScale`. <https://devforum.roblox.com/t/explosions-cleanup-timer-is-too-primitive-to-comprehensively-wait-for-vfx-time/2876299> |
| C4 | Developer Forum reports, 2023: removing a `ParticleEmitter` from `Workspace`, `ReplicatedStorage` or `Lighting`, or destroying it, makes its currently emitted particles disappear immediately. The legacy classes document the same removal rule. <https://devforum.roblox.com/t/particle-emitters-should-have-a-playonremove-property/2639993> |
| C5 | Developer Forum bug report, 2020: `ParticleEmitter:Emit()` called on the server is networked to clients, and a call made in the same frame as parenting the emitter can be observed out of order. This is used only to establish that `Emit` is replicated, not to copy the original's ordering bug. <https://devforum.roblox.com/t/particleemitteremit-doesnt-work/758953> |
| C6 | `docs/spec/frame-pipeline.md` §3.5 and §3.6: the client row 11 ends with `PreRender` and its deferred drain; row 13 is the asynchronous render; the server row 5 is the physics phase. |
| C7 | `docs/spec/rendering.md` §3.1: the renderer receives an immutable snapshot after the `PreRender` deferred drain and never reads the live `DataModel`. |
| C8 | `docs/spec/math-color-udim.md` §Number sequences: sequence evaluation is linear between adjacent keypoints at `t`; envelopes are sampled per particle, not by the sequence type. |
| C9 | `docs/spec/assets.md` §9 and §12: content references are resolved through the local store; a missing texture is never replaced by an unrelated asset. |
| C10 | `docs/spec/physics.md` §3.4 and §3.10.3: part mass is density × solid volume in RMU; an assembly wakes when an explosion affects it. |

### 2.4 Conventions

Where the sources do not define a result, a **Decision** or **rustblox choice**
fixes the canonical rustblox behaviour; the corresponding open question in
section 5 records what is unknown about the original.

All random values in this spec are produced by the deterministic generator of
§3.2. A test that fixes the emitter path, session seed, frame delta and
property values is reproducible exactly; no test may depend on `math.random`,
wall-clock time or allocation order.

## 3. Behaviour

### 3.1 Terms and placement in the frame pipeline

- **Effect instance**: a `ParticleEmitter`, `Beam`, `Trail`, `Fire`, `Smoke`,
  `Sparkles` or `Explosion`.
- **Visual state**: particles, trail cross-sections, beam polygon vertices and
  the procedural looks of the legacy effects. Visual state exists only on a
  peer that renders; it is not replicated and cannot be inspected by a script.
- **Effect time**: the accumulated time used by the visual simulation. It is
  `frameDelta * TimeScale`, with `TimeScale` clamped to `0..1`. A
  `TimeScale` of 0 freezes the effect; 0.5 advances it at half speed.
- **Blast**: one detonation of an `Explosion`, applied once per instance and
  never repeated.

The placement is fixed as follows.

**Decision — visual effects phase (client only).** Particle emitters, beams,
trails, the legacy effects and the visual burst of an explosion are advanced
once per scheduler frame in a dedicated effects phase inside row 13 of
`frame-pipeline.md` §3.5 [C6]. It runs after every `BindToRenderStep` callback,
after `RenderStepped`, after the synchronous `PreRender` dispatch and after
the `PreRender` deferred drain, and immediately before the immutable render
snapshot of `rendering.md` §3.1 is built [C7]. It uses the frame's `frameDelta`,
not `simDelta`: a client that keeps rendering while simulation is paused still
advances its visual effects, and a 30 FPS frame advances them twice as far as
a 60 FPS frame.

Consequences:

- `PreRender` code that moves an attachment, changes a property or calls
  `Emit()` is visible in that frame's snapshot.
- `Heartbeat` code runs before the effects phase in the same frame; its
  changes are also visible. Row 12 (legacy waiting scripts) also runs before
  row 13, so a write made there is visible in the same frame's effects phase.
- A client host without a renderer (a headless scheduler) produces no visual
  state and runs no visual effects phase.
- The visual effects phase is not a Luau resumption point. It runs no scripts
  and fires no signals.

**Decision — blast phase (client and server).** An `Explosion` blast is
simulation work, not visual work. It runs once for an instance at row 5 of
`frame-pipeline.md` §3.5/§3.6, after the frame's physics worldsteps and the
write-back of simulated transforms, and before the `Touched`/`TouchEnded`
dispatch. On a server this is the authoritative blast. On a client it applies
only to assemblies the client simulates and never overrides a server-owned
result. The visual fireball is created later, in the same frame's visual
effects phase.

- If an `Explosion` becomes a DataModel descendant after row 5 of a frame, it
  detonates at row 5 of the next frame.
- If it is removed from the DataModel before that row, it does not detonate.
  An instance moved outside `Workspace` still detonates and runs its cleanup
  timer, but has no blast, terrain or visual effect.
- The cleanup timer of §3.10.6 advances at row 5 on every peer that has the
  explosion; it uses `frameDelta`.

**Decision — no server visuals.** A server has no visual effects phase and
never creates particles, trails, beams or procedural fire/smoke/sparkle
geometry. It still stores the properties, applies `Explosion` physics and
replicates `Emit()`/`Clear()` requests to clients.

### 3.2 Determinism and random-number policy

Every effect instance that needs randomness owns one deterministic stream.
The generator is SplitMix64. Its state is a `u64`; each draw advances the
state and returns a value:

```text
state = state + 0x9E3779B97F4A7C15
z = state
z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9
z = (z ^ (z >> 27)) * 0x94D049BB133111EB
return z ^ (z >> 31)
```

A uniform value in `[0, 1)` is `((draw >> 11) as f64) * 2^-53`. A uniform value
in `[a, b]` is `a + (b - a) * u`. An integer in `0..n-1` is `floor(u * n)`.

#### 3.2.1 Seeding

- The engine has one **session effects seed**, a `u64`. Its default is `0`;
  a host may configure a different value, but it is not script-visible and not
  replicated.
- When an effect instance first enters the `DataModel`, its seed is
  `fnv1a64(utf8(full_name)) XOR session_effects_seed`, where `fnv1a64` is the
  64-bit FNV-1a hash with offset basis `0xcbf29ce484222325` and prime
  `0x100000001b3`, and `full_name` is the instance's `GetFullName()` at that
  moment.
- The stream is not re-seeded by a rename, re-parent, `Clear()`, `Enabled`
  change or `TimeScale` change. A new instance gets a new stream even when its
  name matches an earlier instance. Two simultaneously existing instances with
  the same full name intentionally share a seed but keep independent particle
  state; give same-named siblings distinct names for independent patterns.
- The order of draw consumption is fixed by §3.2.2. It never depends on frame
  rate: the same sequence of emitted particles consumes the same stream, and
  frame rate only changes how many particles one update spawns.

#### 3.2.2 Draw order per particle

Each spawned particle consumes draws in this order. A draw is performed even
when the corresponding range is degenerate (`min == max`), so adding a
zero-width range does not shift the stream.

1. `Lifetime` (`NumberRange`).
2. `Speed` (`NumberRange`).
3. `SpreadAngle.X` (uniform in `[-x, +x]`) and then `.Y` (uniform in
   `[-y, +y]`).
4. `Rotation` (`NumberRange`).
5. `RotSpeed` (`NumberRange`).
6. For each `NumberSequence` in the fixed order below, for each keypoint in
   sequence order whose envelope is greater than zero: one uniform in
   `[-envelope, +envelope]`. The fixed order is `Size`, `Transparency`,
   `Squash`, `AlphaErosion`, `DetailSize`, `DetailSquash`,
   `DetailScrollSpeedX`, `DetailScrollSpeedY`, `WarpSize`, `WarpSquash`,
   `WarpScrollSpeedX`, `WarpScrollSpeedY`, `BaseWarpStrength`,
   `DetailWarpStrength`.
7. `FlipbookFramerate` (`NumberRange`).
8. One uniform for `FlipbookStartRandom`, used only when that property is
   true.
9. `DetailRotation`, `DetailRotSpeed`, `WarpRotation`, `WarpRotSpeed`
   (`NumberRange` each).
10. Any additional draw that a legacy profile in §3.10 defines.

Shape sampling draws are inserted between steps 2 and 3, in the order fixed by
§3.5.3. A point emitter (an `Attachment` parent) makes no shape draws. A
`Box` makes three draws for either style, a sphere makes three for `Volume`
and two for `Surface`, a cylinder makes three for either style, and a disc
makes two for either style. When `ShapeInOut = InAndOut`, one more uniform
draw follows the shape draws and selects the sign; `u < 0.5` means inward.
`Emit(n)` spawns `n` particles sequentially, so particle 2 starts where
particle 1's draws ended.

**Decision:** all random choices are made when the particle is emitted and
stored on the particle. Changing a `NumberRange` property never re-rolls an
existing particle. Changing a `NumberSequence` property does affect existing
particles: the next effects phase discards the stored envelope offsets for
that sequence and draws new offsets for every active particle in emission
order. If several sequences changed in the same frame, they are processed in
the fixed order above, and within each sequence in particle emission order.
A `ColorSequence` has no envelope; its fifth value is ignored.

### 3.3 `ParticleEmitter` properties

The type, default and tags are from the generated reflection database [T1].
A property whose default is written as a sequence is a constant sequence with
two keypoints at times 0 and 1 and zero envelope unless stated otherwise.
`NS(a→b)` means keypoints `(0, a, 0)` and `(1, b, 0)`.

#### 3.3.1 Emission and simulation properties

| Property | Type | Default | Behaviour |
|:---------|:-----|:--------|:----------|
| `Enabled` | bool | `true` | Enables natural `Rate` emission. Setting it false stops new natural particles but leaves existing ones alive. `Emit()` still works while false. |
| `Rate` | float | `20` | Natural emission rate in particles per second. Effective rate is `clamp(stored, 0, 400)`. Negative values emit nothing. Changing it does not change the credit already accumulated. |
| `Lifetime` | NumberRange | `(5, 10)` | Per-particle age limit in seconds. Each particle draws a uniform value; the effective value is clamped to `0..20`. A drawn value of 0 or less prevents that particle from being created. Changes affect only future particles. |
| `Speed` | NumberRange | `(5, 5)` | Per-particle speed in studs/s along the emission direction. Negative samples reverse the direction. Changes affect only future particles. |
| `SpreadAngle` | Vector2 | `(0, 0)` | Maximum angular deviation from the emission direction, in degrees, per local axis. `(360, 360)` covers all directions. See §3.5.4. |
| `EmissionDirection` | NormalId | `Top` | Parent face used as the base emission direction and as the shape's north axis [S15]. Mapping is `Right=+X`, `Top=+Y`, `Back=+Z`, `Left=-X`, `Bottom=-Y`, `Front=-Z` in the parent's local frame. |
| `Rotation` | NumberRange | `(0, 0)` | Initial particle rotation in degrees, positive clockwise as seen from the particle's front. Changes affect only future particles. |
| `RotSpeed` | NumberRange | `(0, 0)` | Angular speed in degrees/s. Changes affect only future particles. |
| `Acceleration` | Vector3 | `(0, 0, 0)` | Constant world-space acceleration in studs/s². Changes affect current and future particles. |
| `Drag` | float | `0` | Exponential velocity damping. The source velocity halves every `1/Drag` seconds when `Acceleration` is zero. Negative values grow the velocity. Changes affect current and future particles. |
| `VelocityInheritance` | float | `0` | Fraction of the parent assembly's velocity at the emitter position added to the new particle's velocity. Applies only at emission. |
| `LockedToPart` | bool | `false` | When true, the particle's position is stored in the emitter parent's local space and follows parent motion. See §3.5.5. |
| `WindAffectsDrag` | bool | `false` | When true and `Drag > 0`, the drag target is `Workspace.GlobalWind` instead of zero. See §3.6.1. |
| `TimeScale` | float | `1` | Effect-time multiplier, clamped to `0..1` for this effect. Changes affect all particles. |
| `Brightness` | float | `1` | Scales emitted light when `LightInfluence < 1`; clamped to `0..10000`. Changes affect all particles. |
| `LightEmission` | float | `0` | Blend between normal alpha (`0`) and additive (`1`); clamped to `0..1`. Changes affect all particles. |
| `LightInfluence` | float | `0` | How much scene lighting affects the particle colour; clamped to `0..1`. Changes affect all particles. |
| `ZOffset` | float | `0` | Camera-space depth bias in studs, positive toward the camera. It does not change screen size. Changes affect all particles. |
| `LocalTransparencyModifier` | float | `0` | Hidden, not replicated. Combines with sampled transparency using `1 - (1 - t) * (1 - m)` before rendering. |

**Decision — `LightInfluence` default.** The class page says a Studio-inserted
emitter has `1` while `Instance.new` has `0`; the reflection database default
is `0`. rustblox uses `0` for every construction path. A place that wants the
Studio default serialises `1` explicitly. This is a compatibility question in
§5.

**Decision — `Rate` and `Lifetime` limits.** The guide's desktop limit of 400
particles/s and maximum lifetime of 20 s [S2] are enforced as effective clamps
in the effects system. The stored property value is unchanged, so reading the
property returns what the script wrote. A host may use the mobile 100/s limit
for a mobile quality target; a deterministic test uses 400/s or less.

#### 3.3.2 Appearance properties

| Property | Type | Default | Behaviour |
|:---------|:-----|:--------|:----------|
| `Color` | ColorSequence | white → white | RGB multiplier across the particle's life. Sampled linearly at `age / lifetime`; affects current and future particles. |
| `Transparency` | NumberSequence | `NS(0→0)` | Alpha across life: `0` opaque, `1` invisible. Sampled value is clamped to `0..1`. Envelopes are per-particle. |
| `Size` | NumberSequence | `NS(1→1)` | Square world size in studs. Sampled value is clamped below at `0`. Envelopes are per-particle. |
| `Squash` | NumberSequence | `NS(0→0)` | Non-uniform aspect over life. Positive values narrow horizontally and heighten vertically; negative values widen and flatten. Formula in §3.6.2. |
| `Orientation` | ParticleOrientation | `FacingCamera` | Billboard orientation mode: `FacingCamera`, `FacingCameraWorldUp`, `VelocityParallel`, `VelocityPerpendicular` [S16]. |
| `Texture` | ContentId | `rbxasset://textures/particles/sparkles_main.dds` | Legacy content reference. The tracker default is the engine sparkle; rustblox maps that exact URI to the original procedural sparkle of §3.6.7. An empty value draws a solid quad, and any other value is resolved through the content store. |
| `TextureContent` | Content | empty | Newer content reference. A non-empty assignment updates `Texture` and takes precedence. Empty means "use `Texture`". |
| `AlphaErosion` | NumberSequence | `NS(0→0)` | Dissolve amount over life, clamped `0..1`; see §3.6.6. |
| `DetailEnabled` | bool | `false` | Enables the Detail layer when the resolved detail content is non-empty. |
| `DetailContent` | Content | empty | Detail texture. Empty with `DetailEnabled=true` selects the procedural cloud default. |
| `DetailSize` | NumberSequence | `NS(1→1)` | Detail UV scale over life. |
| `DetailSquash` | NumberSequence | `NS(0→0)` | Detail aspect over life, same formula as `Squash`. |
| `DetailRotation` | NumberRange | `(0, 0)` | Initial Detail rotation in degrees. |
| `DetailRotSpeed` | NumberRange | `(0, 0)` | Detail angular speed in degrees/s. |
| `DetailScrollSpeedX` | NumberSequence | `NS(0→0)` | Detail horizontal UV scroll speed in UV/s over life; integrated over age. |
| `DetailScrollSpeedY` | NumberSequence | `NS(0→0)` | Detail vertical UV scroll speed in UV/s over life. |
| `DetailWarpStrength` | NumberSequence | `NS(1→1)` | Detail UV distortion strength; applies when Detail and Warp are both enabled. |
| `WarpEnabled` | bool | `false` | Enables the Warp layer when the resolved warp content is non-empty. |
| `WarpContent` | Content | empty | Warp displacement texture. Empty with `WarpEnabled=true` selects the procedural noise default. |
| `BaseWarpStrength` | NumberSequence | `NS(1→1)` | Base-texture distortion strength; 1 means ±0.1 UV at full channel value. |
| `WarpSize` | NumberSequence | `NS(1→1)` | Warp-field UV scale over life. |
| `WarpSquash` | NumberSequence | `NS(0→0)` | Warp-field aspect over life. |
| `WarpRotation` | NumberRange | `(0, 0)` | Initial Warp-field rotation. |
| `WarpRotSpeed` | NumberRange | `(0, 0)` | Warp-field angular speed in degrees/s. |
| `WarpScrollSpeedX` | NumberSequence | `NS(0→0)` | Warp-field horizontal UV scroll speed in UV/s over life. |
| `WarpScrollSpeedY` | NumberSequence | `NS(0→0)` | Warp-field vertical UV scroll speed in UV/s over life. |

All appearance properties affect existing and future particles. The per-keypoint
envelope offsets of a `NumberSequence` are stored per particle; when the
sequence changes, the offsets are re-drawn as §3.2.2 describes.

**Decision — content precedence.** `TextureContent` is authoritative when
non-empty. Assigning `Texture` sets `TextureContent`; assigning
`TextureContent` sets the legacy `Texture` view. Reading `Texture` after
setting `TextureContent` returns the new content string. The one exception is
the tracker's `rbxasset://textures/particles/sparkles_main.dds` value, which
the renderer maps to the procedural sparkle rather than the content store.

#### 3.3.3 Shape properties

| Property | Type | Default | Behaviour |
|:---------|:-----|:--------|:----------|
| `Shape` | ParticleEmitterShape | `Box` | Sampling shape: `Box`, `Sphere`, `Cylinder`, `Disc`. |
| `ShapeStyle` | ParticleEmitterShapeStyle | `Volume` | `Volume` samples the interior; `Surface` samples the boundary. |
| `ShapeInOut` | ParticleEmitterShapeInOut | `Outward` | `Outward` uses the outward normal, `Inward` reverses it, `InAndOut` chooses the sign per particle with one uniform draw (`u < 0.5` inward). |
| `ShapePartial` | float | `1` | Shape-specific factor: cylinder top-radius proportion, disc inner-radius proportion, sphere hemispherical-angle proportion. Clamped to `0..1`. Box ignores it. |

#### 3.3.4 Flipbook properties

| Property | Type | Default | Behaviour |
|:---------|:-----|:--------|:----------|
| `FlipbookLayout` | ParticleFlipbookLayout | `None` | `None`, `Grid2x2`, `Grid4x4`, `Grid8x8`, `Custom`. |
| `FlipbookMode` | ParticleFlipbookMode | `Loop` | `Loop`, `OneShot`, `PingPong`, `Random`. |
| `FlipbookFramerate` | NumberRange | `(1, 1)` | Frames/s range, sampled per particle and clamped to `0..30`. |
| `FlipbookSizeX` | int | `1` | Columns for `Custom`; clamped to `1..64`. |
| `FlipbookSizeY` | int | `1` | Rows for `Custom`; clamped to `1..64`. |
| `FlipbookStartRandom` | bool | `false` | Starts each particle at a uniformly random phase/frame. |
| `FlipbookBlendFrames` | bool | `true` | Crossfades adjacent frames instead of swapping instantly. |
| `FlipbookIncompatible` | string | `Particle texture must be 1024 by 1024 to use flipbooks.` | Diagnostic string only; rustblox never displays it and never swaps in a replacement texture. |

#### 3.3.5 Methods and hidden members

| Member | Signature | Behaviour |
|:-------|:----------|:----------|
| `Clear` | `(): ()` | Removes every active particle immediately. Does not reset the emission credit or the RNG stream. Fires the hidden `OnClearRequested` event internally and is replicated from a server to clients. |
| `Emit` | `(particleCount: int = 16): ()` | Spawns exactly `particleCount` particles at the current effects phase, bypassing `Rate` and `Enabled`. A count of 0 or less does nothing. Fires the hidden `OnEmitRequested` event internally and is replicated from a server to clients. |
| `FastForward` | `(numFrames: int): ()` | `RobloxScriptSecurity`; not callable from ordinary scripts. Engine use advances the emitter's visual state by `numFrames / 60` seconds without rendering, consuming the same RNG draws and emission credit as normal updates. |
| `OnClearRequested` | event, hidden | Engine-internal notification used by replication. Hidden from the supported script API. |
| `OnEmitRequested` | event `(particleCount: int)`, hidden | Engine-internal notification used by replication. Hidden from the supported script API. |
| `VelocitySpread` | float, default `0`, deprecated, not replicated | Compatibility alias. Writing `v` sets both `SpreadAngle` components to `clamp(v, 0, 360)`; reading returns `max(SpreadAngle.X, SpreadAngle.Y)`. |

**Decision — replication of calls.** A server-side `Emit(n)` or `Clear()` is
sent to clients once, reliably and in call order per emitter. Clients apply
the request at the next visual effects phase, after all received property
updates. A client-side call is local. The transport may coalesce a run of
`Emit` calls into one request with the summed count; the observable result is
the same. This spec does not fix the wire representation; `net-replication.md`
owns it.

#### 3.3.6 When a property change is observed

All writes are observed at the next visual effects phase; a write made inside
`PreRender` is observed in the same frame, a write made after the effects
phase is observed in the next frame. The effect on existing particles is:

| Properties | Existing particles |
|:-----------|:-------------------|
| `Lifetime`, `Speed`, `Rotation`, `RotSpeed`, `SpreadAngle`, `EmissionDirection`, `Shape`, `ShapeStyle`, `ShapeInOut`, `ShapePartial`, `VelocityInheritance`, `FlipbookFramerate`, `FlipbookStartRandom` | Unchanged; the new value applies only to particles emitted later. |
| `Acceleration`, `Drag`, `WindAffectsDrag`, `TimeScale` | Motion is updated from the next phase. |
| `Size`, `Transparency`, `Color`, `Squash`, `AlphaErosion`, `Texture`, `TextureContent`, `DetailContent`, `DetailEnabled`, `DetailSize`, `DetailSquash`, `DetailRotation`, `DetailRotSpeed`, `DetailScrollSpeedX`, `DetailScrollSpeedY`, `DetailWarpStrength`, `WarpContent`, `WarpEnabled`, `WarpSize`, `WarpSquash`, `WarpRotation`, `WarpRotSpeed`, `WarpScrollSpeedX`, `WarpScrollSpeedY`, `BaseWarpStrength`, `Orientation`, `LightEmission`, `LightInfluence`, `Brightness`, `ZOffset`, `LocalTransparencyModifier`, `FlipbookLayout`, `FlipbookMode`, `FlipbookBlendFrames` | Existing particles use the new value immediately. A changed `NumberSequence` also re-draws its envelope offsets (§3.2.2). |
| `LockedToPart` | Existing particles are rebased between local and world space as §3.5.5 describes. |
| `Rate`, `Enabled` | Natural emission changes; existing particles are unchanged unless the parent becomes invalid. |
| `Clear()` | Every particle is removed immediately. |

### 3.4 Emission over time

Each active emitter has an **emission credit** in particles, initially 0.

Each visual effects phase for an active emitter does the following, in order:
it advances the particles' ages by `dt`, removes every particle whose age has
reached its lifetime, applies parent lock-step and the motion update of §3.6.1
to the survivors, and only then performs the emission steps below. A particle
spawned by those steps starts at age 0 and is not integrated again in the same
phase.

For the emission part of one visual effects phase with effect delta `dt`:

1. If the emitter is not active (no valid parent or not a Workspace
   descendant), set the credit to 0 and skip natural emission.
2. If `Enabled` is false, set the credit to 0 and skip natural emission.
   `Emit()` still works.
3. Add `clamp(Rate, 0, 400) * dt` to the credit.
4. Let `n = floor(credit + 1e-9)`. If `n > 0`, subtract `n` and spawn `n`
   particles at the current effect time, in sequence, consuming the draws of
   §3.2.2.

The `1e-9` tolerance makes an exact multiple such as `12 * (1/60) * 5`
produce one particle rather than none due to floating-point rounding.

- A particle spawned by `Emit()` or by the natural credit is created at the
  current effect time, with age 0. All natural particles produced by one
  update share that time, even when `n > 1`.
- When the emitter becomes inactive or `Enabled` changes to false, the credit
  is discarded. It does not create a catch-up burst when the emitter is
  re-enabled.
- `Clear()` does not change the credit, so natural emission continues on its
  existing schedule.
- `Rate=0` emits nothing naturally; `Rate<0` is treated as 0. `Emit()` ignores
  both.
- A particle whose sampled lifetime is 0 or less is not created, but its
  random draws are still consumed.

The active emitter condition is:

- the emitter is a descendant of `Workspace`; and
- its parent is a `BasePart`, or an `Attachment` whose ancestor is a
  `BasePart` or `Workspace.Terrain`.

An emitter under any other parent is dormant: no natural emission, no
`Emit()`, and any existing particles are removed. Re-entering a valid parent
starts a fresh emission credit and does not reset the RNG stream.

**Decision — parent removal clears particles.** Removing the emitter from the
Workspace, re-parenting it outside the Workspace, or destroying it removes all
of its particles immediately. This matches the legacy-class documentation and
the public reports in [C4]. Re-parenting to a different valid part keeps the
particles only if the emitter did not leave the Workspace; if the parent
changes, existing particles remain world-space unless `LockedToPart` is true,
in which case they are rebased to the new parent.

### 3.5 Particle emission geometry

#### 3.5.1 Emitter frame

The emitter's local frame is the parent's world CFrame:

- parent is a `BasePart`: the part's `CFrame`;
- parent is an `Attachment`: the attachment's `WorldCFrame`, which is its
  parent part's `CFrame * Attachment.CFrame` (or the terrain attachment's
  CFrame);
- anything else: the emitter is dormant.

The parent's local axes are the axes of this CFrame. `EmissionDirection`
selects one of them using the mapping in §3.3.1.

If the parent is an `Attachment`, particles spawn at the attachment's world
position; `Shape`, `ShapeStyle`, `ShapeInOut` and `ShapePartial` do not move
the spawn point. If the parent is a `BasePart`, the shape is the part's
bounding box: a box of dimensions `Size`, or the ellipsoid/cylinder/disc
inscribed in that box. A non-uniform part makes the non-box shapes elliptical
[S12].

#### 3.5.2 Lifetime, speed, rotation

- `lifetime = uniform(Lifetime.Min, Lifetime.Max)`, clamped to `0..20`.
- `speed = uniform(Speed.Min, Speed.Max)` in studs/s. Its sign selects the
  direction relative to the shape's outward normal; a zero sample produces a
  stationary particle.
- `rotation0 = uniform(Rotation.Min, Rotation.Max)` in degrees.
- `rot_speed = uniform(RotSpeed.Min, RotSpeed.Max)` in degrees/s.
- The rendered rotation is `rotation0 + rot_speed * age`, wrapped to
  `[0, 360)`. Positive is clockwise as seen from the particle's front.

#### 3.5.3 Shape sampling

Shape sampling produces a local offset `p` from the emitter origin and an
outward unit normal `n`. The parent box has half-extents
`h = max(Size, 0.001) / 2` in the parent's local axes. The shape's north axis
is `axis`, the local axis selected by `EmissionDirection`.

- **Box.** Volume: `p = (u1*h.x, u2*h.y, u3*h.z)` with three uniform draws.
  Surface: choose one of the six faces with probability proportional to its
  area, then sample that face uniformly. The outward normal is the face
  normal. The base emission direction is `axis`, not the sampled face normal,
  so a box emitter emits through the face named by `EmissionDirection`, as in
  the shape announcement [S12].
- **Sphere.** The shape is the ellipsoid with semi-axes `h`.
  `ShapePartial = q` limits the polar angle from the `axis` to
  `theta_max = pi * q`. For volume sampling draw
  `r = u1^(1/3)`, `cos_theta = 1 - u2*(1 - cos(theta_max))`,
  `phi = 2*pi*u3`; for surface sampling `r = 1` with the same angular
  distribution. If `q = 0`, the point is the north pole.
  The outward normal is `normalize(p / h²)` (the ellipsoid normal).
- **Cylinder.** The cylinder's axis is `axis`, its half-height is the
  half-extent along that axis, and its radius profile is
  `r(t) = h_radial * (1 - (1 - q) * (t + 1)/2)`, where `t` runs from -1 at
  the south end to +1 at the north end and `q = ShapePartial` scales the
  north radius. Volume: sample height uniformly, radius with area weighting,
  angle uniformly. Surface: one draw chooses the lateral surface or one of the
  two caps with probability proportional to its area, then two more draws
  sample the chosen surface uniformly. The outward normal is radial on the
  side and ±`axis` on a cap.
- **Disc.** The disc lies in the plane perpendicular to `axis`, with outer
  radius `h_radial` and inner radius `h_radial * q`. Volume and Surface both
  sample the annulus with area weighting:
  `r = sqrt(r_in² + u1*(r_out² - r_in²))`, `phi = 2*pi*u2`. The disc has zero
  thickness; the outward normal is ±`axis`.

The local point is then `p = CFrame * local_offset`. The normal `n` is rotated
into world space by the parent CFrame.

**Decision — shape details.** The public documentation describes the shape
families and `ShapePartial`, but not the exact distributions, the ellipse
metric or which direction a `Box` volume uses. The rules above are the
canonical rustblox behaviour and are listed in §5.

#### 3.5.4 Emission direction and spread

The base direction `d` is:

- `Box` and `Disc`: the `EmissionDirection` axis, reversed for `Inward`, and
  randomly signed per particle for `InAndOut` using the draw of §3.2.2;
- `Sphere` and `Cylinder`: the outward normal `n` at the sampled point,
  reversed for `Inward`, and randomly signed per particle for `InAndOut`.
  When the sampled point is the centre or the normal is otherwise zero, fall
  back to the `EmissionDirection` axis.

Then apply `SpreadAngle` as two independent rotations. Negative components
are treated as 0, and components above 360 are treated as 360.

1. Build a stable right/up basis around `d`:
   `right = normalize(cross(world_up, d))`, or `+X` when `d` is parallel to
   world up; `up = normalize(cross(d, right))`.
2. Draw `ax` uniformly in `[-SpreadAngle.X, +SpreadAngle.X]` degrees and `ay`
   uniformly in `[-SpreadAngle.Y, +SpreadAngle.Y]` degrees.
3. Rotate `d` around `up` by `ax`, then around `right` by `ay`, and normalize.

For a `Top` emission direction this makes the X component spread around the
world X axis and the Y component spread around the world Z axis, matching the
documented `(X, Z)` description [S1]. At `(360, 360)` the result covers the
whole sphere. The final initial velocity is `direction * speed` (including the
sign of the speed sample), plus velocity inheritance.

**Decision — cone interpretation.** A `SpreadAngle` component of `v` means a
maximum deviation of `v` degrees on each side of the axis, not a total cone of
`v` degrees. The guide's example of `45` covering 0° to 45° is the basis for
this reading.

#### 3.5.5 Velocity inheritance and `LockedToPart`

At emission, let `v_parent` be the parent assembly's linear velocity at the
emitter world position:

```text
v_parent = AssemblyLinearVelocity
         + AssemblyAngularVelocity × (emitter_world_position - AssemblyCenterOfMass)
```

If the assembly is anchored or no physics body is available, `v_parent` is
zero. The particle's initial world velocity is

```text
v0 = direction * speed + v_parent * VelocityInheritance
```

For `LockedToPart`, the particle stores its position in the parent's local
space, `local_p = parent_cframe⁻¹ * world_p`, and its velocity in world space.
At the start of each update, recompute `world_p = parent_cframe * local_p` so
the particle follows the parent's translation and rotation exactly; then
integrate the world velocity and acceleration; then store
`local_p = parent_cframe⁻¹ * world_p` again. Toggling `LockedToPart` from
false to true rebases every particle with the current parent CFrame; toggling
it off leaves the current world positions unchanged. `VelocityInheritance` is
added only at emission and is not a continuous parent-follow force.

### 3.6 Particle simulation and appearance

#### 3.6.1 Motion formula

For each particle, let `v0`, `p0` be the world velocity and position at the
start of the update, `dt` the effect delta, `a = Acceleration`, `D = Drag` and
`w` the drag target. `w` is `Workspace.GlobalWind` when `WindAffectsDrag` is
true and `D > 0`, otherwise `(0,0,0)` [S11].

With `k = D * ln(2)`:

- If `|k| < 1e-9`:
  ```text
  v1 = v0 + a*dt
  p1 = p0 + v0*dt + 0.5*a*dt²
  ```
- Otherwise, with `e = exp(-k*dt)`:
  ```text
  v1 = w + (v0 - w)*e + (a/k)*(1 - e)
  p1 = p0 + w*dt + (v0 - w)*(1 - e)/k + (a/k)*(dt - (1 - e)/k)
  ```

All operations are component-wise vectors. With `w = 0`, `a = 0`, this gives
`v(t) = v0 * 2^(-Drag*t)`, matching the measured half-life [C1]. With
`w = GlobalWind`, the velocity approaches the wind vector; with `a = 0` and
`D > 0`, it approaches `w` exponentially. A negative `D` makes the velocity
grow; the same formula is used. The formula is applied once per visual effects
phase; no substepping is required because it is exact for constant `a`, `w`
and `D`.

**Decision — acceleration and drag.** The public observation does not determine
how the original combines acceleration with drag. rustblox uses the continuous
damped model above. It is frame-rate independent and yields the documented
half-life when acceleration is zero. The alternative measured by the
community (`v = 2^(-D*t) * (v0 + a*t)`) is listed in §5.

#### 3.6.2 Sequences, envelopes, size and squash

Let `age_fraction = clamp(age / lifetime, 0, 1)`. A sequence is sampled by
linear interpolation between its adjusted keypoints; exactly 1 returns the
last keypoint [C8]. The per-particle envelope offsets are chosen at emission
(§3.2.2) and stored.

- `Size`: `s = max(0, sampled Size)`. The base quad is a square of `s` studs
  before squash.
- `Transparency`: `t = clamp(sampled Transparency, 0, 1)`; coverage is
  `1 - t`.
- `Squash`: `q = sampled Squash`.
  ```text
  if q >= 0:  width_scale = 1 / (1 + q);  height_scale = 1 + q
  else:       width_scale = 1 - q;        height_scale = 1 / (1 - q)
  ```
  The quad's local X is `width_scale * s`, local Y is `height_scale * s`.
  `q = 0` is the unstretched square.
- `Color`: `c = sampled ColorSequence` at `age_fraction`. This is an RGB
  multiplier; alpha comes only from `Transparency` and the texture.
- `LocalTransparencyModifier`, when present, combines as
  `t_eff = 1 - (1 - t) * (1 - clamp(m, 0, 1))`.

**Decision — negative and out-of-range sequence values.** `Size` below zero
is clamped to zero and the particle is not drawn. `Transparency` outside
`0..1` is clamped. `Squash` outside a sensible range is used by the formula
directly; a host may reject non-finite property assignments at the DOM layer.
A particle with `s = 0` or `t_eff = 1` contributes no fragments and no draw
call.

#### 3.6.3 Orientation

The particle quad's local axes are `right` and `up`; its front normal is
`cross(right, up)`. Let `view = normalize(camera_position - particle_position)`
and let `cam_right`, `cam_up` be the current camera's right and up vectors.

- `FacingCamera`: `right = cam_right`, `up = cam_up`.
- `FacingCameraWorldUp`: `right = normalize(cross(world_up, view))`;
  `up = normalize(cross(view, right))`. If `view` is parallel to world up,
  use `+X` for `right`.
- `VelocityParallel`: `up = normalize(velocity)` when the velocity is non-zero;
  `right = normalize(cross(up, view))`; normal `= cross(right, up)`. If the
  velocity is zero, fall back to `FacingCamera`.
- `VelocityPerpendicular`: `normal = normalize(velocity)`; choose
  `right = normalize(cross(world_up, normal))`, or `+X` if parallel;
  `up = cross(normal, right)`. If the velocity is zero, fall back to
  `FacingCamera`.

Then apply the rendered rotation `theta` clockwise about the front normal:

```text
right' = cos(theta)*right - sin(theta)*up
up'    = sin(theta)*right + cos(theta)*up
```

`ZOffset` is not applied here; it is a depth bias of the rendered quad
described in §3.6.4.

#### 3.6.4 Colour, lighting, blending and `ZOffset`

Let `tex` be the sampled base texture (after UV warp and flipbook selection),
`color` the sampled `ColorSequence`, and `L = scene_light(position)` the
scene's irradiance at the particle position, normalised so a fully lit white
surface is `(1,1,1)`. `scene_light` uses the same lighting model as
`rendering.md` §§3.8–3.10 (ambient, outdoor ambient, sun/moon and local
lights).

```text
influence = clamp(LightInfluence, 0, 1)
lit       = lerp((1,1,1), L, influence)
bright    = max(0, 1 + (Brightness - 1) * (1 - influence))
rgb       = color * tex.rgb * lit * bright
alpha     = (1 - t_eff) * tex.a
```

Detail, warp and erosion modify `tex` and `alpha` first, as §3.6.6 describes.
`LightEmission e = clamp(LightEmission, 0, 1)` selects the blend:

```text
dst.rgb = rgb * alpha + dst.rgb * (1 - alpha * (1 - e))
```

So `e=0` is ordinary source-over alpha and `e=1` is additive; intermediate
values interpolate the destination retention. Dark colours naturally contribute
less under additive blending. `Brightness` has no effect at
`LightInfluence=1`, matching the reference wording [S1][S3].

**Decision — `ZOffset`.** The particle's projected position and size are
computed from its unbilled position. For depth testing and transparent
sorting, its camera-space depth is replaced by `distance - ZOffset` (clamped
to at least the near plane). Positive values therefore move the particle
toward the camera without changing its screen size. The same rule applies to
beams and legacy quads. The original's exact depth-bias units are not public.

#### 3.6.5 Flipbooks

The flipbook layout selects a grid of frames from the base texture [S17].
`None` draws the whole texture. `Grid2x2`, `Grid4x4` and `Grid8x8` are 2×2,
4×4 and 8×8; `Custom` uses `FlipbookSizeX × FlipbookSizeY`, each clamped to
`1..64`. Frames are row-major from the top-left of the image. The texture must be
exactly divisible by the grid; if it is not, the emitter draws the whole
texture as a static image and the `FlipbookIncompatible` string has no effect
beyond being readable.

For frame index `i` in `0..count-1`, the sampled UV rectangle is
`[col/count_x, (col+1)/count_x] × [row/count_y, (row+1)/count_y]`.

- `FlipbookFramerate` is sampled per particle, with endpoints ordered
  `min..max` and clamped to `0..30`.
- `Loop`: `p = start + framerate*age`; index `floor(p) mod count`.
- `OneShot`: the framerate property is ignored. If `FlipbookStartRandom` is
  false, `index = min(count-1, floor(age/lifetime * count))`. If true, the
  starting index is `floor(u*count)` and the index advances at
  `count/lifetime` frames/s from there, clamped to `count-1`.
- `PingPong`: `period = max(1, 2*count - 2)`;
  `p = (start + framerate*age) mod period`;
  `index = p <= count-1 ? floor(p) : 2*count-2-floor(p)`.
- `Random`: every `1/framerate` seconds (0 means never), choose uniformly from
  the frames other than the current one and crossfade to it. The first frame
  is 0 unless `FlipbookStartRandom` picks one.
- `FlipbookStartRandom`: for Loop and PingPong, adds a uniform phase between 0
  and the period; for Random, chooses the first frame; for OneShot, chooses
  the starting frame as above. With framerate 0 and StartRandom true, the
  particle is a static random frame [S1].
- `FlipbookBlendFrames`: when true, at fractional frame progress `f`,
  the sampled colour/alpha is `lerp(frame_i, frame_next, f)`. When false, the
  frame index is floored and no blend occurs. The final frame's `next` is the
  same frame for OneShot; for Loop it wraps to frame 0; for PingPong it is
  the reverse neighbour.

#### 3.6.6 Detail, Warp and AlphaErosion

The three layers are independent and only run when their toggle is true and a
texture is available. The base texture is always layer 0.

Let `uv` be the particle's base UV in `[0,1]`, `age` the particle age, and
`sample(tex, uv)` a bilinear sample with repeat addressing.

**Detail layer.** If `DetailEnabled` and a detail texture exists:

```text
detail_size  = max(DetailSize(age), 0.001)
detail_squash = DetailSquash(age)
detail_scale = (detail_size * width_scale(detail_squash),
                detail_size * height_scale(detail_squash))
rot          = radians(DetailRotation(age) + DetailRotSpeed(age)*age)
uv_d         = rotate(uv - 0.5, rot) / detail_scale + 0.5
              + (integral of DetailScrollSpeed over 0..age)
d            = sample(detail_texture, uv_d)
combined.rgb = base.rgb * lerp((1,1,1), d.rgb, d.a)
combined.a   = base.a * d.a
```

`width_scale`/`height_scale` use the squash formula of §3.6.2 with the
sampled `DetailSquash`. Scroll speeds are in UV/s and are integrated by
piecewise-linear interpolation of the sequence over age.

**Warp layer.** If `WarpEnabled` and a warp texture exists, let
`strength_base = BaseWarpStrength(age)` and, when Detail is active,
`strength_detail = DetailWarpStrength(age)`. Compute the warp-field UV:

```text
warp_size   = max(WarpSize(age), 0.001)
warp_scale  = (warp_size * width_scale(WarpSquash(age)),
               warp_size * height_scale(WarpSquash(age)))
warp_rot    = radians(WarpRotation(age) + WarpRotSpeed(age)*age)
uv_w        = rotate(uv - 0.5, warp_rot) / warp_scale + 0.5
              + (integral of WarpScrollSpeed over 0..age)
w           = sample(warp_texture, uv_w).rg
delta_base   = (w.rg - 0.5) * 0.2 * strength_base
delta_detail = (w.rg - 0.5) * 0.2 * strength_detail
```

The `0.2` factor makes a full red or green channel (1.0, i.e. 0.5 away from
the neutral 0.5) produce ±0.1 UV at strength 1, as the beta announcement states
[S13]. Add `delta_base` to `uv` before sampling the base texture, and
`delta_detail` to `uv_d` before sampling the detail texture. Each layer
samples the warp field at its own un-warped UV; warp does not recurse.

**Alpha erosion.** `e = clamp(AlphaErosion(age), 0, 1)` applies to the base
texture alpha before detail compositing:

```text
erode(a, e) = e >= 1 ? 0 : clamp((a - e) / (1 - e), 0, 1)
base.a = erode(base_texture.a, e)
```

Lower-alpha regions vanish first; a fully opaque region survives until
`e = 1`, when it vanishes. Detail is composited afterwards and multiplies the
resulting alpha, so it can never increase the particle's opacity.

**Decision — missing layer content.** An enabled layer with empty content uses
the procedural default of §3.6.7. An enabled layer with an explicit content
reference that cannot be resolved is skipped (no image, no substitute), as
`assets.md` requires for missing content. Disabling a layer removes it from
the composite and from the draw.

#### 3.6.7 Textures and the original procedural defaults

The engine ships no Roblox particle art. The following textures are generated
at startup from the rules below and are labelled **rustblox choice**. They are
64×64 RGBA8, sampled bilinearly. Custom image content uses the content store;
the base particle texture (including a flipbook atlas) uses clamp addressing,
while detail and warp use repeat addressing. Beam and trail texture sampling
repeats along the length coordinate and clamps across the width.

All procedural textures share this value-noise function:

```text
hash32(x) = x ^= x >> 16; x *= 0x7feb352d; x ^= x >> 15; x *= 0x846ca68b; x ^= x >> 16
lattice(ix, iy, seed) = hash32(ix*0x9E3779B1 ^ iy*0x85EBCA77 ^ seed)
value_noise(u, v, seed) = bilinear, smoothstep-interpolated lattice values
fbm(u, v, seed) = (n(4u,4v,seed) + 0.5*n(8u,8v,seed+1)
                   + 0.25*n(16u,16v,seed+2) + 0.125*n(32u,32v,seed+3)) / 1.875
```

In the table, `dx = (x+0.5)/64 - 0.5`, `dy = (y+0.5)/64 - 0.5`,
`r = length(dx, dy) / 0.5`, `n(u,v,seed)` is the `value_noise` above,
`noiseA = n(4u,4v,1)`, and `noiseB = n(4u,4v,2)`. In the `sparkle` row,
`diag` is the same ray expression evaluated after rotating `(dx,dy)` by 45°
and multiplied by 0.5.

| Name | RGB | Alpha / usage |
|:-----|:----|:--------------|
| `sparkle` | white | `d = length((x+0.5)/64 - 0.5, (y+0.5)/64 - 0.5) / 0.5`; `core = clamp(1 - d/0.35, 0, 1)²`; `rays = max(clamp(1 - abs(dy)/0.045, 0, 1) * clamp(1 - abs(dx)/0.48, 0, 1), the swapped x/y term)`; two weaker diagonal rays with half weight; `alpha = clamp(0.8*core + 0.9*rays + 0.3*diag, 0, 1)`. Used by the default `ParticleEmitter` texture and `Sparkles`. |
| `flame` | white | Teardrop `a = clamp(1 - (dx/0.45)² - (dy/0.60)², 0, 1)^1.5`, multiplied by `0.55 + 0.45*fbm` and tapered toward the top; used by `Fire` and the explosion fireball. |
| `smoke` | grey `0.85..1.0` | Round puff `a = clamp(1 - r, 0, 1)² * (0.45 + 0.55*fbm)`, peak alpha 0.8; used by `Smoke` and the explosion puff. |
| `detail_cloud` | grey `0.55 + 0.45*fbm` | alpha 1; default `DetailContent`. |
| `warp_noise` | `R = 0.5 + 0.45*noiseA`, `G = 0.5 + 0.45*noiseB`, `B = 0` | alpha 1; default `WarpContent`; repeat addressing. |

The default `ParticleEmitter.Texture` is the tracker's
`rbxasset://textures/particles/sparkles_main.dds`. rustblox maps that exact
string, wherever it appears on an effect texture reference, to the procedural
`sparkle` without attempting a fetch. An explicitly empty `Texture` with
empty `TextureContent`, or any other texture that cannot be resolved, renders
as a solid coloured quad with texture alpha 1; no substitute image is loaded
[C9]. `Beam` and `Trail` have no default texture: empty content means a solid
line or ribbon, as their documentation states [S3][S5].

**Decision — detail and warp defaults.** The beta announcement says the
content properties come pre-populated with engine textures [S13], while the
tracker records empty content. rustblox keeps the tracker's empty stored value
and selects `detail_cloud` or `warp_noise` only while the corresponding toggle
is true. This avoids shipping the original assets while preserving the
announced "enable and experiment" behaviour.

### 3.7 `Beam`

A `Beam` draws only when all of these hold:

- it is a descendant of `Workspace`;
- `Enabled` is true;
- `Attachment0` and `Attachment1` are non-null, distinct attachments that are
  descendants of `Workspace`;
- the beam's curve has non-zero length.

If any condition fails, nothing is drawn and no texture phase advances.

| Property | Type | Default | Notes |
|:---------|:-----|:--------|:------|
| `Attachment0` | Attachment | nil | Start of the curve. |
| `Attachment1` | Attachment | nil | End of the curve. |
| `Brightness` | float | `1` | Light-emission scale; clamped `0..10000`. |
| `Color` | ColorSequence | white → white | RGB along the span. |
| `CurveSize0` | float | `0` | Bézier control offset from `Attachment0` along its +X axis. |
| `CurveSize1` | float | `0` | Bézier control offset from `Attachment1` along its −X axis. |
| `Enabled` | bool | `true` | Draws the beam when true. |
| `FaceCamera` | bool | `false` | Twists the ribbon to face the camera. |
| `LightEmission` | float | `0` | Normal (`0`) to additive (`1`) blend, clamped. |
| `LightInfluence` | float | `0` | Scene-light influence, clamped `0..1`. |
| `LocalTransparencyModifier` | float | `0` | Hidden, not replicated; combines with sampled transparency. |
| `Segments` | int | `10` | Straight segments; effective `clamp(value, 1, 100)`. |
| `Texture` | ContentId | empty | Legacy texture view; empty means a solid line. |
| `TextureContent` | Content | empty | Authoritative texture view when non-empty. |
| `TextureLength` | float | `1` | Texture repeat unit; values below 0.001 are treated as 0.001. |
| `TextureMode` | TextureMode | `Stretch` | `Stretch`, `Wrap` or `Static`. |
| `TextureSpeed` | float | `1` | Texture cycles/s; negative reverses direction. |
| `Transparency` | NumberSequence | constant `0.5` | Alpha along the span. |
| `Width0` | float | `1` | Total width at `Attachment0`; clamped at 0. |
| `Width1` | float | `1` | Total width at `Attachment1`; clamped at 0. |
| `ZOffset` | float | `0` | Camera-space depth bias. |

`SetTextureOffset(offset = 0)` sets the stored texture phase offset described
in §3.7.4. It has no visible effect when no texture is set.

#### 3.7.1 Curve and cross-sections

Let `P0 = Attachment0.WorldPosition` and `P3 = Attachment1.WorldPosition`.
The control points are:

```text
P1 = P0 + Attachment0.CFrame.RightVector * CurveSize0
P2 = P3 - Attachment1.CFrame.RightVector * CurveSize1
```

The centreline is the cubic Bézier of the beams guide [S4]:

```text
B(u) = (1-u)³ P0 + 3(1-u)² u P1 + 3(1-u) u² P2 + u³ P3,  u in [0,1].
```

`Segments` is clamped to `1..100`; call the effective value `S`. The drawn
polyline has `S+1` cross-sections at `u_i = i/S`. `Width0` and `Width1` are
clamped at 0; the width at sample `i` is `w_i = Width0 + (Width1-Width0)*i/S`.
The curve is sampled per effects phase from the current attachment transforms.
There is no history and no persistence.

#### 3.7.2 Orientation and width axis

For each sample, let `T` be the normalised tangent (from `B(u_{i+1}) - B(u_{i-1})`
at the ends, or the local segment direction). The width axis is:

- `FaceCamera = true`: `side = normalize(cross(view, T))`, where
  `view = normalize(camera_position - B(u_i))`. If `T` and `view` are parallel,
  use the camera's up vector projected off `T`.
- `FaceCamera = false`: interpolate the two attachments' local up vectors
  `U = normalize(lerp(Attachment0.CFrame.UpVector, Attachment1.CFrame.UpVector, u_i))`
  and orthogonalise: `side = normalize(U - T * dot(U, T))`. If that is
  degenerate, fall back to the camera-facing rule.

The quad corners at sample `i` are `B(u_i) ± side * w_i/2`. Consecutive
cross-sections form one quad each. The material front is the side whose
normal is `cross(T, side)`; the sign is chosen so that a camera-facing beam's
front points at the camera. Beams are drawn double-sided, so a view from the
back reaches the same colour and alpha.

**Decision — non-camera width axis.** The documentation says the segments
follow the attachments' orientation but does not give the interpolation rule.
The up-vector interpolation above is the canonical rustblox behaviour. A test
that does not assert orientation may set both `FaceCamera=false` and both
attachment orientations to identity, where the beam lies in the XZ plane.

#### 3.7.3 Colour, transparency, lighting and `ZOffset`

`Color` and `Transparency` are sampled by span position `u_i`, not by age.
Each cross-section gets the sampled RGB and `t_i`; the quad interpolates them
between its two ends. `t_i` is clamped `0..1`, combined with
`LocalTransparencyModifier` using the same formula as particles, and the
resulting alpha is `1 - t_eff`.

The lighting and blend formula is the particle formula of §3.6.4, with the
beam's `Brightness`, `LightEmission` and `LightInfluence`. `Beam` has no
`TimeScale`; its texture animation uses `frameDelta`. `ZOffset` is the same
camera-space depth bias.

#### 3.7.4 Texture modes and animation

`TextureMode` is `Stretch` (0), `Wrap` (1) or `Static` (2) [S14].

Let `s_i` be the cumulative chord length along the sampled polyline from
`P0` to sample `i`, and `s_total` the total. Let `L = max(TextureLength, 0.001)`.
A beam does not persist across frames, so `Wrap` and `Static` are identical
for it. The along-length texture coordinate is:

```text
Stretch: v_i = (i/S) * TextureLength + phase - offset
Wrap:    v_i = s_i / L              + phase - offset
Static:  v_i = s_i / L              + phase - offset
```

`phase` starts at 0 and advances by `TextureSpeed * frameDelta` each effects
phase; it is not wrapped explicitly, because the sampler repeats. `offset`
starts at 0 and is replaced by `SetTextureOffset(offset)`. A larger `offset`
moves the texture in the opposite direction to a positive `TextureSpeed`, per
the reference. The across-width coordinate is 0 at one edge and 1 at the
other.

If `Texture` and `TextureContent` are empty or the image cannot be resolved,
no texture is sampled: the beam is a solid line whose RGB comes from `Color`
and whose alpha comes from `Transparency`.

`SetTextureOffset(offset = 0)` sets the stored offset; the default argument is
0. It does nothing observable when no texture is set.

### 3.8 `Trail`

A `Trail` draws only when it is a Workspace descendant, `Enabled` is true, and
both attachments are non-null distinct Workspace descendants. Changing either
attachment removes every recorded cross-section and starts a fresh baseline.

| Property | Type | Default | Notes |
|:---------|:-----|:--------|:------|
| `Attachment0` | Attachment | nil | First edge of the recorded cross-section. |
| `Attachment1` | Attachment | nil | Second edge of the recorded cross-section. |
| `Brightness` | float | `1` | Light-emission scale; clamped `0..10000`. |
| `Color` | ColorSequence | white → white | RGB over each cross-section's life. |
| `Enabled` | bool | `true` | Records new cross-sections while true. |
| `FaceCamera` | bool | `false` | Twists the ribbon to face the camera. |
| `Lifetime` | float | `2` | Cross-section age limit in seconds; effective `clamp(value, 0.01, 20)`. |
| `LightEmission` | float | `0` | Normal (`0`) to additive (`1`) blend, clamped. |
| `LightInfluence` | float | `0` | Scene-light influence, clamped `0..1`. |
| `LocalTransparencyModifier` | float | `0` | Hidden, not replicated; combines with sampled transparency. |
| `MaxLength` | float | `0` | Maximum centreline length in studs; `0` is unlimited. |
| `MinLength` | float | `0.1` | Minimum attachment movement before a new cross-section. |
| `Texture` | ContentId | empty | Legacy texture view; empty means a solid ribbon. |
| `TextureContent` | Content | empty | Authoritative texture view when non-empty. |
| `TextureLength` | float | `1` | Texture repeat unit; values below 0.001 are treated as 0.001. |
| `TextureMode` | TextureMode | `Stretch` | `Stretch`, `Wrap` or `Static`. |
| `Transparency` | NumberSequence | constant `0.5` | Alpha over each cross-section's life. |
| `WidthScale` | NumberSequence | `NS(1→1)` | Width multiplier over each cross-section's life, clamped `0..1`. |

`Clear()` removes every recorded cross-section; the next update records a new
baseline. Setting `Enabled` from false to true also records a fresh baseline,
so a segment never bridges the disabled interval. `OnClearRequested` is a
hidden engine-internal event outside the supported script API. `Trail` has no
`TextureSpeed`, no `ZOffset` and no `TimeScale`; its ages and texture motion
use `frameDelta` directly.

#### 3.8.1 Recording and segments

The trail records its attachment positions once per visual effects phase, after
the frame's final transforms (including `PreRender` changes). A **cross-section**
is the pair `(A0, A1)` of attachment world positions. The first update after
the trail becomes active records a baseline and draws no segment.

On a later update, let `last` be the most recent recorded cross-section and
`cur` the current pair. Let

```text
d = max(|cur.A0 - last.A0|, |cur.A1 - last.A1|)
```

- If `d < max(MinLength, 0)`, create no new cross-section. Update the newest
  recorded cross-section's positions to `cur` (its birth time and its width/
  colour sampling age are unchanged).
- Otherwise append `cur` as a new cross-section with the current effect time
  as its birth time.

A segment is the quad between consecutive cross-sections. Its centreline
length is `|mid(cur) - mid(prev)|`, where `mid = (A0 + A1)/2`. Only movement of
the midpoints contributes to length; the width may change independently.
A completely stationary update with `MinLength = 0` does not append a
degenerate cross-section; `d = 0` is treated as "no new segment".

#### 3.8.2 Width, colour, transparency and lifetime

Each cross-section has an age fraction `f = clamp((now - birth) / Lifetime, 0, 1)`
with `Lifetime` clamped to `0.01..20` seconds. Its:

- width is `|A1 - A0| * clamp(WidthScale(f), 0, 1)`, centred on its midpoint;
- colour is `Color(f)`;
- alpha is `1 - clamp(Transparency(f), 0, 1)`, combined with
  `LocalTransparencyModifier`.

A segment uses the values of its two cross-sections, so a trail can taper and
change colour along its length. When `Lifetime` changes, every existing
cross-section immediately uses the new value for its age fraction; any whose
age is at least the new lifetime is removed at the next update. This matches
the reference's immediate-update rule [S5].

`MaxLength = 0` is unlimited. When positive, after appending a cross-section,
remove the oldest cross-sections while the summed centreline length is greater
than `MaxLength`, but always keep at least the newest segment (the single
newest segment may therefore exceed `MaxLength`). A cross-section whose age
reaches `Lifetime` is removed; if that leaves fewer than two cross-sections,
nothing is drawn.

**Decision — `MaxLength` and one long segment.** The reference does not say
whether a single over-long segment is clipped or kept. Canonical: keep the
newest segment; clipping its geometry would make the trail end in mid-air.

#### 3.8.3 Orientation and `FaceCamera`

Each segment has a centreline direction `L = mid(cur) - mid(prev)`. For each
cross-section, let `W = A1 - A0` be its width direction and `w` its scaled
width.

- `FaceCamera = false`: the quad edges are `mid ± normalize(W) * w/2`. The
  ribbon is exactly the attachment-to-attachment span, scaled about the
  midpoint by `WidthScale`.
- `FaceCamera = true`: `side = normalize(cross(view, L))` where
  `view = normalize(camera_position - mid)`. Each edge is
  `mid ± side * w/2`; the ribbon twists to face the camera and no longer
  coincides with the attachment endpoints. If `L` and `view` are parallel,
  use the camera up vector projected off `L`.

`FaceCamera` affects all existing and future segments immediately.

#### 3.8.4 Texture modes and UVs

`TextureMode` has the three values of §3.7.4 [S6], but a trail persists, so
all three differ:

- `Stretch`: the along-trail coordinate of a cross-section is
  `(s_i / s_total) * TextureLength`, where `s_i` is the cumulative centreline
  length from the oldest to cross-section `i` and `s_total` is the current
  total. If `s_total` is 0, every coordinate is 0. The texture stretches and
  shrinks as the trail's length changes.
- `Wrap`: `s_i / max(TextureLength, 0.001)`. The texture tiles in world space
  as the trail grows and remains stationary relative to the attachments.
- `Static`: each cross-section stores its `s_i` at the time it is recorded.
  The coordinate is `s_i / max(current TextureLength, 0.001)`, so a
  `TextureLength` change updates every existing segment immediately. The
  stored `s_i` is not recomputed as the trail grows; when the newest
  cross-section is extended without a new record, its stored `s_i` is updated
  to the current cumulative length. The texture is "stamped" in place as the
  attachments move.

The across-width coordinate is 0 at one edge and 1 at the other. Empty or
unresolved texture content draws a solid ribbon coloured by `Color`. Colour,
lighting and blending use the particle formula of §3.6.4 with the trail's
`Brightness`, `LightEmission` and `LightInfluence`. `Trail` has no
`TextureSpeed` and no `ZOffset`.

`Clear()` removes every recorded cross-section; the next update records a new
baseline. It does not change `Enabled` or the attachments.

### 3.9 Legacy `Fire`, `Smoke` and `Sparkles`

These classes are preconfigured emitters whose original textures and particle
parameters are engine assets. rustblox renders them as **rustblox-original**
procedural looks. Their internal profiles use the same particle motion,
sequence, lighting and RNG machinery as §3.6; the numbers below are canonical
choices, not copies of engine data.

Common rules:

- They emit only while `Enabled` and parented to a valid `BasePart` or
  `Attachment` in Workspace, using the same activity rule as `ParticleEmitter`.
- Their particles spawn at the parent's position. If the parent is a
  `BasePart`, the legacy look may use the part's bounds as described below.
  `Attachment` parenting makes the position and orientation follow the
  attachment.
- `TimeScale` is clamped to `0..1` and scales effect time.
- Setting `Enabled = false` stops new particles; existing particles finish.
  Removing the instance or an ancestor from Workspace clears all its particles
  immediately. Destroying it has the same effect.
- `LocalTransparencyModifier` combines with the internal alpha using the
  particle formula.
- The classes have no `Clear()` or `Emit()` method. `FastForward` is
  `RobloxScriptSecurity` and is not callable from ordinary scripts; engine use
  advances the look by `numFrames/60` seconds.
- Their `Color` properties tint existing and future particles; `Size` changes
  affect only newly spawned particles unless stated otherwise.

| Class | Property | Type | Default | Tags / notes |
|:------|:---------|:-----|:--------|:-------------|
| `Fire` | `Color` | Color3 | `(0.92549, 0.545098, 0.27451)` | Outer flame tint. |
| `Fire` | `Enabled` | bool | `true` | Natural emission toggle. |
| `Fire` | `Heat` | float | `9` | Not replicated; range `-25..25`, controls direction/rate. |
| `Fire` | `LocalTransparencyModifier` | float | `0` | Hidden, not replicated. |
| `Fire` | `SecondaryColor` | Color3 | `(0.545098, 0.313726, 0.215686)` | Inner flame tint. |
| `Fire` | `Size` | float | `5` | Not replicated; range `2..30`. |
| `Fire` | `TimeScale` | float | `1` | Clamped `0..1`. |
| `Fire` | `size` | float | `5` | Deprecated compatibility alias: writing sets `Size`, reading returns `Size`. |
| `Smoke` | `Color` | Color3 | white | Particle tint. |
| `Smoke` | `Enabled` | bool | `true` | Natural emission toggle. |
| `Smoke` | `LocalTransparencyModifier` | float | `0` | Hidden, not replicated. |
| `Smoke` | `Opacity` | float | `0.5` | Not replicated; range `0..1`, inverse of transparency. |
| `Smoke` | `RiseVelocity` | float | `1` | Not replicated; range `-25..25`. |
| `Smoke` | `Size` | float | `1` | Not replicated; range `0.1..100`. |
| `Smoke` | `TimeScale` | float | `1` | Clamped `0..1`. |
| `Smoke` | `opacity_xml`, `riseVelocity_xml`, `size_xml` | float | matching values | Hidden serialization aliases; not scriptable. |
| `Sparkles` | `Color` | Color3 | white | Hidden, not replicated; alias for `SparkleColor`. |
| `Sparkles` | `Enabled` | bool | `true` | Natural emission toggle. |
| `Sparkles` | `LocalTransparencyModifier` | float | `0` | Hidden, not replicated. |
| `Sparkles` | `SparkleColor` | Color3 | `(0.564706, 0.0980392, 1)` | Particle tint. |
| `Sparkles` | `TimeScale` | float | `1` | Clamped `0..1`. |

`FastForward(numFrames)` exists on all three classes with
`RobloxScriptSecurity` and the engine-only meaning above.

#### 3.9.1 `Fire`

`Fire` is two internal point emitters sharing a procedural flame atlas.

Let `h = clamp(Heat, -25, 25)`, `dir = sign(h)` (with `dir = 1` for `h = 0`),
`a = |h|`, and `S = clamp(Size, 2, 30)`.

| Internal parameter | Outer layer (larger, `Color`) | Inner layer (smaller, `SecondaryColor`) |
|:-------------------|:------------------------------|:----------------------------------------|
| Rate | `clamp(6 + 2a, 0, 400)` | `clamp(3 + a, 0, 400)` |
| Lifetime | `(0.55 + 0.03S) .. (0.85 + 0.05S)` | `(1.20 + 0.06S) .. (1.80 + 0.08S)` |
| Speed | `2 + 0.1a` | `1 + 0.15a` |
| Acceleration | `(0, dir*(3 + 0.4a), 0)` | `(0, dir*(4 + 0.5a), 0)` |
| Drag | `1.0` | `1.0` |
| Size | `0.45S` constant | `0.25S` constant |
| SpreadAngle | `(12, 12)` | `(8, 8)` |
| Rotation / RotSpeed | `(0, 360)` / `(-30, 30)` | `(0, 360)` / `(-20, 20)` |
| Colour | `Color` at birth fading toward `Color * 0.25` | `SecondaryColor` at birth fading toward `SecondaryColor * 0.2` |
| Transparency | `0` at birth, `0` at 0.6, `1` at 1 | `0`, `0`, `1` (steeper) |
| LightEmission | `0.2` | `1.0` |
| LightInfluence | `0.5` | `0.5` |
| Texture | `flame` | `flame` |
| Orientation | `FacingCamera` | `FacingCamera` |

Both internal layers set `WindAffectsDrag = true`, matching the guide's
statement that `Fire` and `Smoke` follow global wind by default [S11]. The
outer layer is the larger, slower/outer flame; the inner layer is smaller and
has the longer lifetime, matching the documented two-emitter model [S7].
Positive `Heat` emits upward and negative downward. The layers are internal
and cannot be enumerated as children. `Fire` emits no light into the
environment; its `LightEmission` only selects blending.

#### 3.9.2 `Smoke`

Let `S = clamp(Size, 0.1, 100)`, `O = clamp(Opacity, 0, 1)`,
`R = clamp(RiseVelocity, -25, 25)`.

| Parameter | Value |
|:----------|:------|
| Rate | `10 /s` |
| Lifetime | `(2.0, 4.0)` s |
| Speed | `R` (negative moves down) |
| Drag | `0.5` |
| WindAffectsDrag | `true` |
| Size | sequence `0.6 * 2.5S` at birth to `1.2 * 2.5S` at death |
| SpreadAngle | `(20, 20)` |
| Rotation / RotSpeed | `(0, 360)` / `(-15, 15)` |
| Colour | `Color` |
| Transparency | `0` at birth to `1` at death |
| LightEmission | `0` |
| LightInfluence | `0.8` |
| Texture | `smoke` |

The final alpha is `O * (1 - age_fraction) * smoke_texture.a`; the texture's
peak alpha of 0.8 means `Opacity = 1` is still visibly translucent, as the
reference describes [S8]. `Opacity` changes affect all particles; `Size`
changes affect only new particles; `RiseVelocity` changes affect only new
particles.

#### 3.9.3 `Sparkles`

Let `C = SparkleColor` (the hidden `Color` is a compatibility alias).

| Parameter | Value |
|:----------|:------|
| Rate | `25 /s` |
| Lifetime | `(0.6, 1.1)` s |
| Speed | `(0.2, 1.0)` |
| Drag | `0` |
| Size | `(0.15, 0.35)` constant per particle |
| SpreadAngle | `(180, 180)` |
| Orientation | `FacingCamera` |
| Texture | `sparkle` |
| LightEmission | `0.6` |
| LightInfluence | `0` |
| Colour | `C * greenish` at birth, `C * reddish` at half life, `C * greenish` at death |
| Transparency | `(0, 1)` over life, multiplied by a twinkle |

The natural colour modulation uses `greenish = (0.90, 1.00, 0.90)` and
`reddish = (1.00, 0.90, 0.90)`, so a white `SparkleColor` shows the subtle
green/red shift the reference mentions [S9]. The twinkle factor is
`0.55 + 0.45 * sin(2*pi*3*age_fraction + phase)`, where `phase` is one
additional uniform draw at spawn. Sparkles spawn in the parent's volume when
the parent is a `BasePart` and at the attachment point otherwise; a position
inside the parent gives the sparkle cloud its spread. The class page says the
particles emit from the parent's centre; the volume spawn is a rustblox choice
that reproduces the documented sparkle-covered character look. `SparkleColor`
changes affect existing and future particles.

### 3.10 `Explosion`

`Explosion` is a one-shot simulation effect and a short procedural visual. It
has no `Enabled` property; becoming a DataModel descendant arms it.

| Property | Type | Default | Notes |
|:---------|:-----|:--------|:------|
| `BlastPressure` | float | `500000` | Effective `max(value, 0)`; 0 disables impulse and terrain damage but not `Hit`. |
| `BlastRadius` | float | `4` | Effective `clamp(value, 0, 100)` studs; visual size is independent. |
| `DestroyJointRadiusPercent` | float | `1` | Effective `clamp(value, 0, 1)` of the radius. |
| `ExplosionType` | ExplosionType | `Craters` | `NoCraters` (0) or `Craters` (1). |
| `LocalTransparencyModifier` | float | `0` | Hidden, not replicated; visual-only, clamped `0..1`. |
| `Position` | Vector3 | `(0,0,0)` | World-space blast centre. |
| `TimeScale` | float | `1` | Visual and cleanup time scale, clamped `0..1`. |
| `Visible` | bool | `true` | Hides the visual only; blast still applies. |
| `Hit` | event `(part: BasePart, distance: float)` | — | Fires once per qualifying part. |

#### 3.10.1 Detonation

An `Explosion` has a `detonated` flag, initially false. At each blast phase
(row 5 placement of §3.1):

- if the instance is a descendant of the `DataModel` and not yet detonated,
  set the flag, clamp the parameters below and start the cleanup timer;
- otherwise leave the flag unchanged.

The blast query itself runs only when the instance is a Workspace descendant.
An `Explosion` under `ReplicatedStorage` or another non-Workspace parent still
detonates and still unparents after its cleanup delay, but has no physical,
terrain or visual effect [S10].

For a Workspace-descendant detonation, in order:

1. use the clamped values
   `r = clamp(BlastRadius, 0, 100)`,
   `p = max(BlastPressure, 0)` and
   `j = clamp(DestroyJointRadiusPercent, 0, 1)`;
2. query every `BasePart` that is a Workspace descendant, in depth-first child
   order;
3. for each part whose closest distance to the explosion position is at most
   `r`, apply the impulse of §3.10.3 and then dispatch `Hit(part, distance)`;
   under `Immediate` the handler therefore observes the post-blast velocity;
4. break joints within the joint radius of §3.10.4;
5. when `p > 0` and `ExplosionType = Craters`, request terrain crater removal
   (§3.10.5);
6. on a client, create the visual of §3.10.7 when `Visible` is true.

Obstacles never block the query: a part behind another part is still hit
[S10]. `Terrain` is not a `BasePart` and never fires `Hit`.

The flag is not reset by re-parenting. Once detonated, moving the explosion or
re-parenting it does not detonate it again. `BlastRadius`, `BlastPressure`,
`DestroyJointRadiusPercent`, `ExplosionType` and `Position` are read once at
detonation; later writes do not alter that blast. `Visible` and
`LocalTransparencyModifier` affect only the visual, while `TimeScale`
continues to affect the running cleanup and visual. The instance remains for
the cleanup timer and then becomes unparented, not destroyed.

**Decision — one-frame arming.** The reference says an explosion sets off
"immediately" on parenting. rustblox defers the blast to the next row-5 blast
phase so that all property assignments made before parenting take effect and
the blast is deterministic. A connection to `Hit` made before parenting
receives the event. The exact original delay is not public.

#### 3.10.2 `Hit` distance and ordering

For a part, the query uses the closest point on its oriented bounding box:

```text
local_q = clamp(part.CFrame:PointToObjectSpace(explosion.Position),
                -max(part.Size, 0.001)/2, +max(part.Size, 0.001)/2)
world_q = part.CFrame * local_q
distance = |explosion.Position - world_q|
```

The part is in range when `distance <= r`. A part whose box contains the
explosion position has distance 0. A part that only partially overlaps the
sphere is included; a part entirely outside is not. `Hit` receives this
closest-point distance in studs. For a small part several studs away, this is
the centre distance to within its size.

Parts are visited in a depth-first pre-order walk of `Workspace.Children`,
each child list in document order. The ordering is a snapshot taken before
the first `Hit` dispatch; a handler that removes a later part does not change
that order, but a part that is no longer a Workspace descendant at its turn
is skipped. `Hit` fires exactly once per qualifying part. Under
`Immediate` signal behaviour the handler runs inline during the blast phase;
under `Deferred` it is queued in the blast phase's resumption queue and
drained after the synchronous blast work. The arguments are the `BasePart`
and the distance at emission time.

#### 3.10.3 Impulse model

For a qualifying unanchored part, when `p > 0`:

```text
direction = normalize(part.CFrame.Position - explosion.Position)
            or (0,1,0) when the two positions coincide
impulse   = direction * (p / 6080)          // RMU * stud/s
dv        = impulse / AssemblyMass          // stud/s
```

Apply `dv` as an instantaneous change to the assembly's linear velocity at its
centre of mass; this also wakes the assembly [C10]. No angular impulse is
applied; the model is a pure linear push. The impulse does not vary with distance inside the radius: every part in
range receives the same `impulse` magnitude, matching the reference's
statement that the force does not vary with distance [S10]. An anchored part,
or a part with zero/infinite assembly mass, receives no velocity change but
still receives `Hit`.

If several parts of one assembly are in range, each contributes its own
impulse; the assembly's total velocity change is the sum divided by its mass.
The public observation's constant is approximately 6080 [C2]; it is a
rustblox choice and is listed in §5.

The impulse affects the next worldstep. It never moves a part at the blast
phase itself.

#### 3.10.4 Joint breaking

Let `joint_radius = j * r`.

When `p > 0` and `joint_radius > 0`, remove every `JointInstance` and
`WeldConstraint` whose world joint point is within `joint_radius` of the
explosion position. For a `JointInstance` the world point is
`Part0.CFrame * C0`; for a `WeldConstraint` it is the midpoint of the two
attached parts' positions. `Constraint` objects are not broken [S10]. The
removal is a normal instance removal from the DataModel; connections to the
joint's removal signals observe it. An anchored part's joint can be broken.

Humanoid death is the character subsystem's result of the resulting joint
loss; this spec does not add a second kill path. A `ForceField` child of a
character prevents the explosion's kill effect as documented; that protection
is implemented by the character/damage layer, which sees the `Hit` event and
the joint break.

**Decision — joint point.** The reference says joints between parts within the
radius break but does not define which point represents the joint. The
`Part0.CFrame * C0` point and the weld midpoint above are canonical.

#### 3.10.5 Terrain and `ExplosionType`

`ExplosionType` is `NoCraters` (0) or `Craters` (1). `NoCraters` leaves terrain
untouched. When `p > 0`, `Craters` requests removal of every non-water terrain
voxel whose centre lies within `r` studs of the explosion position, at the
blast phase. The surface becomes air; no debris instances are created. The
exact crater rim roughness and material-dependent edge variation are out of
scope and listed as an open question. The visual effect is independent of
`ExplosionType`.

#### 3.10.6 Cleanup timer

The cleanup delay is the public observation of [C3]:

```text
base = r < 1 ? 3 : 3 - 1/r
```

The timer advances by `frameDelta * clamp(TimeScale, 0, 1)` at each row-5
blast phase on the peer that owns the instance. When the accumulated effect
time reaches `base`, set `Parent = nil`. If `TimeScale = 0`, the timer never
expires while frozen; if `TimeScale` is later raised, it resumes. The instance
is not destroyed, so connections and references survive the unparenting.

#### 3.10.7 Visual burst

If `Visible` is true at detonation, the client queues a fixed-size procedural
burst for the same frame's visual effects phase. The burst does not change
size with `BlastRadius` and is not parented to the explosion's parent; moving
the explosion after detonation does not move the burst. Removing the
`Explosion` instance between the blast phase and the visual effects phase does
not cancel the queued burst.

- A fireball quad using `flame`, white RGB tinted by
  `(1.0, 0.85, 0.55) → (0.8, 0.25, 0.08) → (0.15, 0.03, 0.02)` over 0.6 s,
  scaling from 2 to 6 studs, additive `LightEmission = 1`.
- A smoke puff using `smoke`, scaling from 4 to 10 studs over 1.2 s, fading
  from alpha 0.8 to 0 by 1.2 s.
- The maximum visual extent is 10 studs in every direction, independent of
  `BlastRadius`.

`Visible = false` removes the visual only; the blast, `Hit`, impulse, joint
breaking and terrain removal still happen. `LocalTransparencyModifier` is
clamped `0..1`; values above 0 multiply the burst alpha and 1 hides the burst
for the local client only. `TimeScale` scales the burst's effect time.

The burst is not a `ParticleEmitter` instance and is not observable through
the DataModel. Its geometry and colour are the specified visual contract; a
host may use any GPU representation.

## 4. Test vectors

All vectors use a deterministic test harness that can drive one visual effects
phase with a fixed `frameDelta = 1/60`, inspect the effect state, and, for the
blast, advance the physics row. Unless stated, `TimeScale = 1`,
`SignalBehavior = Immediate`, the session effects seed is 0, and no custom
texture is used. Floating comparisons use an absolute tolerance of `1e-6`
unless the value is exact.

### V1. Natural emission count at `Rate`

An attachment-parented emitter with `Rate = 12`, `Lifetime = (10, 10)`,
`Speed = (0, 0)`, `SpreadAngle = (0, 0)` and `Enabled = true` is advanced one
frame at a time. The harness counts active particles.

| Frame | Time (s) | Credit after add | Particles emitted this frame | Active count |
|------:|---------:|-----------------:|-----------------------------:|-------------:|
| 0 | 0.000000 | 0.0 | 0 | 0 |
| 1 | 0.016667 | 0.2 | 0 | 0 |
| 4 | 0.066667 | 0.8 | 0 | 0 |
| 5 | 0.083333 | 1.0 | 1 | 1 |
| 10 | 0.166667 | 1.0 | 1 | 2 |
| 20 | 0.333333 | 1.0 | 1 | 4 |
| 60 | 1.000000 | 1.0 | 1 | 12 |

With `Lifetime = (1, 1)` instead, the active count at 60 frames is still 12;
at 120 frames it is 12, because each new particle replaces one that has just
expired. With `Rate = 20` and `Lifetime = (0.5, 0.5)`, the steady counts are
10 after 60 frames and 10 after 120 frames. With `Rate = 3` and
`Lifetime = (10, 10)`, the counts are 3 after 60 frames and 6 after 120.

Assertions:

- a particle is emitted when the credit reaches an exact integer within the
  `1e-9` tolerance; no frame emits more than `floor(credit + 1e-9)`;
- `Emit()` additive counts match V2 even when `Enabled = false`;
- no particle is drawn after removal from Workspace.

### V2. `Emit`, `Clear` and `Enabled`

The first four rows are independent scenarios. The last four rows are one
sequence starting from a cleared emitter with no particles.

| Action | Expected active count |
|:-------|----------------------:|
| Fresh emitter, `Emit(5)` | 5 |
| Fresh emitter, `Emit()` (default) | 16 |
| `Emit(0)` or `Emit(-3)` | unchanged |
| `Clear()` after 5 particles | 0 |
| `Enabled = false`, advance 1 s | 0 |
| then `Emit(5)` while disabled | 5 |
| `Enabled = true`, `Rate = 0`, advance 1 s | 5 |
| set `Rate = 12`, advance 1 s | 17 |

The last row starts with zero emission credit because `Rate` was 0 during the
preceding second. A `Rate` change alone does not reset the credit. The
particles emitted while disabled remain alive.

### V3. Drag-only motion

An emitter at the origin, `EmissionDirection = Top`, `SpreadAngle = (0, 0)`,
`Speed = (8, 8)`, `Acceleration = (0,0,0)`, `Lifetime = (10, 10)`, and one
particle via `Emit(1)`.

`D = 1`, `k = ln 2`, `v(t) = 8 * 2^(-t)`,
`y(t) = 8 * (1 - 2^(-t)) / ln 2`.

| t (s) | Velocity y | Position y |
|------:|-----------:|-----------:|
| 0.5 | 5.656854249 | 3.380444754 |
| 1.0 | 4.000000000 | 5.770780164 |
| 2.0 | 2.000000000 | 8.656170245 |

With `D = 0`, at `t = 1` the velocity is 8 and the position is 8. With
`D = -1`, at `t = 1` the velocity is 16 and the position is
`8 * (2 - 1) / ln 2 = 11.541560327`.

### V4. Acceleration with drag

Same setup as V3, but `Speed = (0, 0)` and `Acceleration = (0, -20, 0)`.
With `D = 1`, `a = -20`, `w = 0`:

```text
v(t) = (a/k)*(1 - e^(-k t))
y(t) = (a/k)*(t - (1 - e^(-k t))/k)
```

| t (s) | Velocity y | Position y |
|------:|-----------:|-----------:|
| 0.5 | -8.451111886 | -2.234573201 |
| 1.0 | -14.426950409 | -8.040211008 |
| 2.0 | -21.640425613 | -26.487266920 |

An emitter with initial velocity `(10, 0, 0)` and the same downward
acceleration has, at `t = 1`, velocity `(5, -14.426950409, 0)` and position
`(7.213475204, -8.040211008, 0)`.

Starting from rest with `D = 0`, at `t = 1` the velocity is `(0, -20, 0)` and
the position is `(0, -10, 0)`. Starting from rest with `D = 1` and
`a = (0,-10,0)`, at `t = 1` the velocity is `(0, -7.213475204, 0)` and the
position is `(0, -4.020105504, 0)`.

### V5. Wind as the drag target

`Drag = 1`, `WindAffectsDrag = true`, `Workspace.GlobalWind = (10,0,0)`,
`Speed = (0,0)`, `Acceleration = (0,0,0)`, one particle at rest:

```text
v(t) = w + (v0 - w) * 2^(-t)
x(t) = w*t + (v0 - w) * (1 - 2^(-t)) / ln 2
```

With `w = 10` and `v0 = 0` this is `v(t) = 10 * (1 - 2^-t)` and
`x(t) = 10*t - 10*(1 - 2^-t)/ln 2`.

| t (s) | Velocity x | Position x |
|------:|-----------:|-----------:|
| 0.5 | 2.928932188 | 0.774444057 |
| 1.0 | 5.000000000 | 2.786524796 |
| 2.0 | 7.500000000 | 9.179787193 |

### V6. Bézier beam

Two attachments are parented to one anchored part at identity CFrame:
`Attachment0.Position = (0,0,0)`, `Attachment1.Position = (0,0,10)`, both
`Orientation = (0,0,0)`. `Beam.Attachment0/1` point at them,
`CurveSize0 = 2`, `CurveSize1 = -2`, `Segments = 4`, `Width0 = 1`,
`Width1 = 2`.

Control points: `P0=(0,0,0)`, `P1=(2,0,0)`, `P2=(2,0,10)`, `P3=(0,0,10)`.

| i | u | B(u) | width |
|--:|--:|:-----|------:|
| 0 | 0.00 | (0, 0, 0) | 1.00 |
| 1 | 0.25 | (1.125, 0, 1.5625) | 1.25 |
| 2 | 0.50 | (1.5, 0, 5.0) | 1.50 |
| 3 | 0.75 | (1.125, 0, 8.4375) | 1.75 |
| 4 | 1.00 | (0, 0, 10) | 2.00 |

A `Color` sequence red at 0, green at 0.5, blue at 1 gives vertex colours
`(1,0,0)`, `(0.5,0.5,0)`, `(0,1,0)`, `(0,0.5,0.5)`, `(0,0,1)`.
A `Transparency` sequence 0, 0.5, 1 gives `0`, `0.25`, `0.5`, `0.75`, `1`.
If `FaceCamera = false` and both attachment up vectors are `+Y`, the width
axis is `+Y` (the beam lies in the XZ plane); the corners at sample 2 are
`(1.5, ±0.75, 5.0)`.

### V7. Beam texture coordinates

A straight beam from `(0,0,0)` to `(0,0,10)`, `CurveSize0 = CurveSize1 = 0`,
`Segments = 2`, `TextureLength = 4`, `TextureSpeed = 0`,
`SetTextureOffset(0)`.

| Mode | texture `v` at sample 0 | at sample 1 | at sample 2 |
|:-----|------------------------:|------------:|------------:|
| `Stretch` | 0 | 2 | 4 |
| `Wrap` | 0 | 1.25 | 2.5 |
| `Static` | 0 | 1.25 | 2.5 |

With `TextureSpeed = 1` after 0.5 s, add 0.5 to every value:
`Stretch` becomes `0.5, 2.5, 4.5`; `Wrap` and `Static` become
`0.5, 1.75, 3.0`. With `SetTextureOffset(0.25)`, subtract 0.25:
`−0.25, 1.75, 3.75` for `Stretch` and `−0.25, 1.0, 2.25` for `Wrap` and
`Static`.

### V8. Trail segment lengths

A part with two attachments at local `(-1,0,0)` and `(1,0,0)` moves `+Z` by
1 stud per frame. `Trail.MinLength = 0.1`, `MaxLength = 0`,
`Lifetime = 5`, `WidthScale = 1`.

| Frame | Part Z | Recorded cross-sections | Segment lengths (studs) | Width per cross-section |
|------:|-------:|------------------------:|:------------------------|------------------------:|
| 0 | 0 | 1 (baseline) | none | 2 |
| 1 | 1 | 2 | 1.0 | 2 |
| 2 | 2 | 3 | 1.0, 1.0 | 2 |
| 4 | 4 | 5 | 1.0 ×4 | 2 |

With movement `0.05`/frame and `MinLength = 0.1`:

| Frame | Displacement since last record | New cross-section? | Segments | Lengths |
|------:|-------------------------------:|:-------------------|---------:|:--------|
| 1 | 0.05 | no | 0 | none |
| 2 | 0.10 | yes | 1 | 0.10 |
| 4 | 0.10 | yes | 2 | 0.10, 0.10 |
| 6 | 0.10 | yes | 3 | 0.10 ×3 |

With 1.0/frame and `MaxLength = 2.5`:

| Frame | Cross-sections | Retained segments | Total length |
|------:|---------------:|------------------:|-------------:|
| 1 | 2 | 1 | 1.0 |
| 2 | 3 | 2 | 2.0 |
| 3 | 4 | 2 (oldest removed) | 2.0 |
| 4 | 5 | 2 | 2.0 |

`Lifetime = 0.1`, 1.0/frame, 60 Hz: at frame 7 the oldest segment (birth
≈0.0167 s) is removed and a new one is added, leaving 6 segments; the count
stays 6 on later frames while the movement continues. A `WidthScale` sequence
`0 → 0.5`, `1 → 0` makes a cross-section that is 2 studs apart at birth have
width 1.0, at half life width 0.5, and at expiry width 0.

### V9. Explosion impulses and `Hit`

An `Explosion` at `(0,0,0)`, `BlastRadius = 4`,
`DestroyJointRadiusPercent = 1`, `ExplosionType = NoCraters`, and small
unanchored parts at the stated positions. `BlastPressure = 500000`.

`J = p / 6080 = 82.236842105` RMU·stud/s. `dv = J / AssemblyMass`.

| Part distance (studs) | In range | `Hit` | `distance` arg | `J` | `dv` for mass 1 | `dv` for mass 10 |
|----------------------:|:---------|:------|---------------:|----:|----------------:|-----------------:|
| 0.0 | yes | yes | 0.0 | 82.236842 | 82.236842 | 8.223684 |
| 2.0 | yes | yes | 2.0 | 82.236842 | 82.236842 | 8.223684 |
| 3.999 | yes | yes | 3.999 | 82.236842 | 82.236842 | 8.223684 |
| 4.000 | yes (closest point ≤ r) | yes | 4.000 | 82.236842 | 82.236842 | 8.223684 |
| 4.001 | no | no | — | 0 | 0 | 0 |

With `BlastPressure = 100000`, every in-range row has
`J = 16.447368421` and the mass-1 `dv` is 16.447368421. With
`BlastPressure = 0`, every in-range row has `J = 0` and `Hit` still fires.

Direction: a part at `(3,0,0)` receives `dv` along `+X`; a part at `(0,2,0)`
receives `+Y`. A part whose centre coincides with the explosion receives
`+Y` because the direction is degenerate.

Partial containment: a box part spanning `x = 3..5` at `y=z=0` has closest
point `x=3`, so it is in range for `r=4` and receives distance 3.0. A box
spanning `x=5..6` is out of range. An anchored part still fires `Hit` but
receives no velocity. `Hit` fires once per part, in depth-first Workspace
order.

Joint break with `r=4`:

| `DestroyJointRadiusPercent` | `joint_radius` | Joint at 1.5 | Joint at 2.5 | Joint at 3.5 |
|:----------------------------|---------------:|:-------------|:-------------|:-------------|
| 1.0 | 4.0 | broken | broken | broken |
| 0.5 | 2.0 | broken | not broken | not broken |
| 0.0 | 0.0 | not broken | not broken | not broken |

### V10. Explosion cleanup timer

At `TimeScale = 1`:

| `BlastRadius` | Base delay (s) |
|--------------:|---------------:|
| 0.0 | 3.0 |
| 0.5 | 3.0 |
| 1.0 | 2.0 |
| 4.0 | 2.75 |
| 10.0 | 2.9 |

At `BlastRadius = 4`, `TimeScale = 0.5` the instance unparents after 5.5 s of
wall time; at `TimeScale = 0` it never unparents while frozen. Changing
`TimeScale` while the timer runs changes the remaining wall time accordingly.
Unparenting does not destroy the instance; `Hit` connections stay connected.

### V11. Sequence envelope draw

Create an emitter with the full name `Workspace.P.Att.ParticleEmitter` before
it first enters the DataModel, session effects seed 0, `Lifetime = (1,2)`,
`Speed = (0,10)`, all other ranges zero, and `Size` keypoints
`(0, 1, 0.5)` and `(1, 3, 0)`. Set `TextureContent` to a custom 1×1 opaque
white image or use the procedural sparkle; the texture does not change the
draw order. Call `Emit(1)`.

The seed is FNV-1a-64 of `"Workspace.P.Att.ParticleEmitter"` =
`0x71f1e8790d8f013f`. The first 12 uniform draws are:

| Draw | Uniform value | First use |
|-----:|--------------:|:----------|
| 1 | 0.102850615 | `Lifetime` = 1.102850615 |
| 2 | 0.155576496 | `Speed` = 1.555764958 |
| 3 | 0.214897387 | `SpreadAngle.X` (zero range) |
| 4 | 0.512820908 | `SpreadAngle.Y` (zero range) |
| 5 | 0.753512588 | `Rotation` (zero range) |
| 6 | 0.923600519 | `RotSpeed` (zero range) |
| 7 | 0.853442509 | `Size` keypoint 0 envelope |
| 8 | 0.521717884 | `FlipbookFramerate` |
| 9 | 0.062197970 | `FlipbookStartRandom` |
| 10 | 0.345684050 | `DetailRotation` |
| 11 | 0.761130202 | `DetailRotSpeed` |
| 12 | 0.389982178 | `WarpRotation` |

The `Size` envelope at keypoint 0 is `-0.5 + 0.853442509 * 1.0 =
0.353442509`, so the adjusted keypoint is `1.353442509`. At age fraction 0 the
size is `1.353442509`; at age fraction 0.5 it is
`1.353442509 + (3 - 1.353442509) * 0.5 = 2.176721254`. At age fraction 1 it
is 3.0. The first particle's lifetime is `1.102850615` s.

If the emitter's full name differs, the seed and all values differ; the test
must build the exact path above. The session seed is XORed with the FNV value,
so seed 1 would change the first draw.

### V12. Visual phase placement and `TimeScale`

A harness with a render snapshot exposes the effects state for each frame.

- Set `Rate = 0` and call `Emit(1)` from a `PreRender` handler. The same
  frame's effects phase runs after `PreRender` and the snapshot contains one
  particle at the attachment position.
- Call `Emit(1)` from a `Heartbeat` handler. The current frame's effects phase
  has already run, so the current snapshot has no new particle; the next
  frame's snapshot has one.
- `Rate = 12`, `Lifetime = (10,10)`, `Enabled = true`, `TimeScale = 0.5`:
  after 60 wall frames at 1/60 s, effect time is 0.5 s and the active count is
  6. At `TimeScale = 0`, the count stays 0 for any number of frames, and an
  existing particle's age does not advance.
- A `Trail` whose part moves 1 stud per frame records one segment per frame;
  if the client renders at 30 FPS, two frames of wall time produce two
  segments of 1 stud, not one segment of 2 studs, because the trail samples
  once per visual effects phase.

## 5. Open questions

1. **Drag with acceleration.** The public measurement [C1] establishes
   `2^(-Drag*t)` for the source velocity but does not say how acceleration is
   combined. Canonical: the continuous damped model of §3.6.1. The original
   may use `2^(-Drag*t) * (v0 + a*t)` or a different update order.
2. **Explosion impulse constant.** The 6080 divisor comes from one public
   experiment [C2], not from documentation. Canonical: `J = BlastPressure /
   6080` RMU·stud/s, independent of distance. The original's exact units and
   any size/density dependence are unknown.
3. **`Hit` distance.** The reference says "distance of the part from
   `Explosion.Position`" without defining the reference point. Canonical:
   closest point on the part's oriented box, which makes partial containment
   consistent with the range test. The original may use the part's centre.
4. **One-frame explosion arming.** Canonical: the blast runs in the next
   row-5 phase after the instance becomes a Workspace descendant. The
   original may run inside the `Parent` assignment. A test that needs the
   original's exact timing cannot rely on this vector.
5. **Particle shape distributions.** The public sources describe the shape
   families and the `ShapePartial` meanings but not the exact random
   distributions, ellipse normals or cap weighting. Canonical: §3.5.3. The
   original may use different area weighting, especially for cylinder caps and
   box faces.
6. **Box emission direction.** The shape announcement says a box emits from
   one side and that `ShapeInOut` chooses outward/inward relative to the
   shape centre. Canonical: a box's base direction is the
   `EmissionDirection` axis, while a sphere/cylinder uses its sampled normal.
   The original's exact box-volume direction is unknown.
7. **Per-frame integration.** Canonical: the exact analytic update of §3.6.1
   once per visual effects phase. The original may subdivide or use an Euler
   update at a different rate; a test at a different frame delta could expose
   that.
8. **`Rate` and `Lifetime` clamps.** The guide states 400 particles/s and a
   20 s maximum lifetime; the tracker allows any float. Canonical: effective
   clamps without changing the stored value. The original's mobile 100/s
   limit and its exact overflow behaviour are not public.
9. **`LightInfluence` default.** The class page says Studio inserts `1` and
   `Instance.new` creates `0`; the tracker default is `0`. Canonical: `0` for
   both. A place that relies on the Studio default must serialise it.
10. **`TimeScale` above 1.** The reference describes `0..1`; the tracker has
    no range. Canonical: clamp to `0..1`. The original's behaviour above 1 is
    not public.
11. **Default particle texture.** The tracker's default is the engine sparkle
    URI. Canonical: map that exact string to the procedural `sparkle`; an
    empty or unresolved texture is a solid quad. The original's fallback for
    an empty `Texture` is not documented.
12. **Detail and Warp compositing.** The beta announcement specifies the
    0.1 UV warp scale and that detail never increases opacity, but not the
    exact blend curve, envelope integration or default texture dimensions.
    Canonical: §3.6.6 and the 64×64 procedural textures of §3.6.7.
13. **Flipbook frame rules.** Canonical: top-left row-major frames, Loop,
    OneShot, PingPong and Random as in §3.6.5. The original's exact
    `FlipbookStartRandom` phase and its handling of a texture whose dimensions
    do not divide the grid are not public.
14. **`Emit` and `Clear` replication.** Canonical: reliable, per-emitter
    ordered requests applied at the client's next visual effects phase; the
    transport may coalesce. The original has a reported same-frame ordering
    bug [C5]; rustblox deliberately does not reproduce it.
15. **Legacy profiles.** `Fire`, `Smoke` and `Sparkles` originally use engine
    textures and undisclosed parameters. The profiles of §3.9 are
    rustblox-original looks, not compatibility numbers. Only their exposed
    properties, removal rules and broad two-layer/opacity/colour behaviour are
    claimed.
16. **Explosion visual size and cleanup.** The reference says the visual size
    is independent of `BlastRadius`, but not its fixed size or duration.
    Canonical: 10 studs maximum, 1.2 s effect time. The cleanup formula is a
    public observation [C3].
17. **Terrain crater shape.** Canonical: remove every non-water voxel whose
    centre is within the clamp radius. The original's rim roughness,
    material-dependent edge and debris behaviour are not public.
18. **Joint break point.** Canonical: `Part0.CFrame * C0` for a
    `JointInstance` and the weld midpoint for a `WeldConstraint`. The original
    may test the part positions instead.
19. **`VelocitySpread`.** Canonical: a write alias for both `SpreadAngle`
    components; a read returns the larger component. The original's stored
    field may be independent.
20. **Beam width orientation and Static mode.** Canonical: interpolated
    attachment up vectors when `FaceCamera=false`, and `Static` equals `Wrap`
    for a beam because a beam has no persistent history. The original's exact
    interpolation and Static texture phase are not public.
21. **Trail `FaceCamera` geometry.** Canonical: the ribbon twists about the
    centreline and its edges no longer coincide with the attachments when
    `FaceCamera=true`. The original may keep the edges and rotate only the
    material normal.
22. **Emitter activity with a Terrain attachment.** Canonical: an
    `Attachment` whose ancestor is `Workspace.Terrain` is a valid emitter
    anchor. The public class wording only says "BasePart or Attachment"; its
    Terrain case is not explicit.
23. **`ZOffset` units.** Canonical: one stud of camera-space depth bias,
    positive toward the camera, with no change in projected size. The
    original's exact depth-buffer mapping is not public.
24. **Sequence re-enveloping.** Canonical: changing a `NumberSequence`
    property re-draws per-keypoint envelopes for all active particles at the
    next effects phase, in emission order. The original may keep the stored
    offsets or re-draw only for new particles.
25. **Beam segment cap.** Canonical: `Segments` is clamped to `1..100`. The
    reference does not state a maximum or the result of zero/negative values;
    the original may permit a larger count or clamp differently.
26. **Sparkles emission point.** The class page says the parent centre, while
    the observed look covers the parent's extent. Canonical: sample the
    parent's volume for a `BasePart`, as §3.9.3 records. The original's exact
    spawn distribution is not public.

## 6. Non-goals and compatibility notes

- This spec fixes the observable effect result, not a GPU API, shader
  language, texture format or particle-instancing strategy. A software or
  hardware renderer is acceptable if it produces the vectors and formulas.
- No original Roblox particle, beam, trail, fire, smoke, sparkle or explosion
  texture is shipped. The procedural textures of §3.6.7 are the complete
  default set and are rustblox-original.
- Particle counts, trail cross-sections and beam samples are visual state, not
  DataModel instances. Scripts cannot enumerate them, and replication does not
  carry them. `Emit()` and `Clear()` are the only replicated particle
  operations.
- `ParticleEmitter2D`, UI particles, particle collisions, GPU particles and
  the editor's particle preview are out of scope.
- Effects do not affect physics except through `Explosion` and through the
  parent part's existing motion. Particles do not collide with parts, do not
  cast shadows, and do not create lights; `LightEmission` is a blend mode, not
  an emitter.
- A host that cannot render still runs the scheduler and the blast phase; it
  simply has no visual state. A server never supplies visual state.
- The renderer may cull particles, beams and trails by the same frustum and
  quality rules as other transparent geometry; the per-frame effects phase
  still advances state for effects that are off screen so that they are
  correct when they return. A future quality tier may reduce the maximum
  particle count or disable flipbooks/detail/warp, but must not change the
  deterministic draw order for the particles it keeps.

## 7. Integration requirements

These are the contracts the eventual implementation must satisfy; they are
recorded here so the owning crates can be wired without changing the
behaviour above.

- **Effect simulation state.** The visual effects phase needs a client-side
  store of active particles, trail cross-sections and beam texture phases,
  driven by `frameDelta`, the parent `CFrame`s and the camera. It must be
  reachable from the render snapshot builder after the `PreRender` drain.
- **Render primitives.** The snapshot builder needs billboard quads with
  per-vertex RGB, alpha, UV, depth bias and a blend mode derived from
  `LightEmission`; beam and trail triangle strips with the same attributes;
  and the procedural textures of §3.6.7 generated once per host.
- **Physics.** The blast phase needs a query over Workspace `BasePart`s with
  oriented-box distance, a way to apply a linear impulse to an assembly at
  its centre of mass, joint removal for `JointInstance`/`WeldConstraint`, and
  a wake request for affected assemblies (`physics.md` §3.10.3 already lists
  an active explosion as a wake condition).
- **Terrain.** The `ExplosionType.Craters` path needs a voxel-removal request
  over a sphere; the exact implementation belongs to `terrain.md`.
- **Script host.** `ParticleEmitter:Emit`, `Clear` and the hidden
  `OnEmitRequested`/`OnClearRequested` hooks need to be exposed as typed
  script methods with the default arguments above. `FastForward` must remain
  inaccessible to ordinary scripts. `Beam:SetTextureOffset` and `Trail:Clear`
  need their typed methods.
- **Reflection.** The class names, property types, defaults and security in
  this spec match the embedded reflection database; no new class or enum is
  required.
- **Assets.** The content store must resolve beam, trail, particle, detail and
  warp textures; the procedural defaults are selected before any store lookup
  for the empty/default content cases. `TextureContent` and `Texture` remain
  aliases as described in §3.3.2.

## 8. Implementation notes (`rbx-effects`)

These notes record the crate's entry points and the concrete readings the
implementation uses where §3 leaves a free choice. They do not change any
vector above.

- **Phases.** `Effects::blast_phase(frame_delta, &BlastWorld)` implements the
  row-5 blast work and returns ordered `BlastEvent` records; the host applies
  impulses, joint removal, craters and unparenting. `Effects::step(frame_delta,
  &SceneInput)` is the single client visual phase and returns `FrameEffects` in
  registry insertion order, with queued explosion bursts last. Both take an
  `f64` delta so the analytic motion vectors are not limited by `f32` time
  precision; effect properties stay `f32`.
- **Host inputs.** An emitter or legacy instance receives an `EmitterAnchor`
  (active flag, parent world CFrame, optional part size, parent velocity at the
  emitter). Beams and trails receive `AttachmentPair`s with distinct ids and a
  Workspace flag. The host owns the Workspace-descendant checks that are not
  representable in these records; removing an instance calls `Effects::remove`.
- **Immediate local calls.** A local `Emit(n)` spawns immediately and
  `Clear()` removes immediately, which makes a subsequent phase observe the
  result. A replicated request is queued by the host and delivered before its
  next visual phase. `FastForward(n)` runs `n` steps of `1/60` effect-scaled
  seconds with no output.
- **Shape sampling.** Box volume draws are uniform in `[-h, h]` per axis.
  Box surface uses the NormalId face order `Right, Top, Back, Left, Bottom,
  Front` and area-proportional selection. Sphere/cylinder north is the signed
  `EmissionDirection` axis; the two remaining axes are taken in cyclic order
  `X→(Y,Z)`, `Y→(Z,X)`, `Z→(X,Y)`. Cylinder cap selection uses the elliptical
  area approximation `π·h_b·h_c` with the mean-radius slant for the lateral
  area. A disc normal is the signed axis. An `InAndOut` sign draw is made for
  point (attachment) emitters too; it is a direction draw, not a shape draw.
- **Sequence changes.** A changed `NumberSequence` redraws offsets slot-major:
  slots in the §3.2.2 order, and within one slot in particle emission order.
  Unchanged slots keep their offsets even when another slot's keypoint count
  shifts the flattened buffer.
- **Lifetimes.** Particle ages accumulate per step; the removal test allows a
  `1e-9` boundary tolerance so an exact `1/60 × N` lifetime is not kept one
  frame too long. Trail ages use `now - birth` and an exact `>= Lifetime`
  test, which reproduces V8's frame-7 count.
- **Trail `MinLength`.** The recorded cross-section remains the comparison
  origin until a new cross-section is recorded. V8 requires this: it reports a
  `0.10` stud segment when 0.05 stud steps are accumulated over two frames. The
  alternative sentence in §3.8.1 (moving the newest recorded positions on
  every under-threshold update) would measure only the last 0.05 step and
  cannot produce V8's segment lengths. Static-mode `stored_s` is therefore set
  when a cross-section is recorded.
- **Random flipbooks.** Frame changes happen during the phase, so they cannot
  use the emitter's main stream without making later emission draws depend on
  frame rate. Each particle gets a private SplitMix64 stream seeded from the
  effect seed and its emission serial; the main stream still performs exactly
  the §3.2.2 draws, including the `FlipbookStartRandom` draw.
- **Legacy draw order.** Each legacy spawn consumes `Lifetime`, `Speed`,
  `SpreadAngle.X`, `SpreadAngle.Y`, `Rotation`, `RotSpeed`, then the
  profile's extra draws: Sparkles adds a size sample, a twinkle phase and, for
  a `BasePart` parent, three volume-position draws, in that order.
- **Explosion timing.** The cleanup timer also advances on the detonation
  frame, with a `1e-9` comparison tolerance; V10's 5.5 s at `TimeScale = 0.5`
  therefore unparents after 330 frames. A burst is a separate queued visual,
  so removing the `Explosion` between the blast and visual phases does not
  cancel it. The burst reads `TimeScale` and `LocalTransparencyModifier` live
  from the explosion while it exists and keeps its last values afterwards.
- **Textures.** Content strings resolve through `TextureSet`; the tracker's
  sparkle URI always resolves to the procedural sparkle. An empty or unknown
  base content is a solid colour (`None` texture in the output). Enabled
  detail/warp layers with empty content use `detail_cloud`/`warp_noise`; an
  explicitly unresolved layer is skipped. `sample_layered_texture` exposes
  the §3.6.6 compositing for a renderer, with per-particle `ParticleLayers`
  carrying sampled sizes, rotations and integrated scroll offsets.

### 8.1 Engine wiring (this revision)

The integration lives in `player::engine`; `rbx-effects` remains
dom-independent and `rbx-render` receives only immutable snapshot data.

- **Instance mirror.** `EffectsHost` walks the DataModel preorder and maps
  every `ParticleEmitter`, `Beam`, `Trail`, `Fire`, `Smoke`, `Sparkles` and
  `Explosion` onto its referent-based `EffectId`. It copies the reflection
  properties each frame, resolves each emitter's/beam's/trail's attachment
  anchors (including `Workspace.Terrain` attachments), and supplies the parent
  assembly velocity at the emitter point for `VelocityInheritance`. Removing
  an instance from the tree removes its effect and its visual state. Effect
  ids are the instance referents, so a `Hit` or impulse record maps straight
  back to a `BasePart`.
- **Row-5 blast.** `PhysicsWorldProvider` runs `Effects::blast_phase` after the
  frame's worldsteps and pose/velocity write-back and before touch dispatch,
  on both the server provider and the client's combined character/blast step.
  It applies `BlastEvent::Impulse` as `delta_velocity * assembly mass` through
  `World::apply_impulse` (which wakes the assembly), destroys broken
  `JointInstance`/`WeldConstraint` instances, requests
  `TerrainEngine::crater_sphere`, queues `Explosion.Hit` emissions in
  `PhysicsStepOutput::blast_signals`, and unparents an expired explosion by
  writing `Parent = nil`. The host fires `blast_signals` before the frame's
  touch transitions, so an immediate `Hit` handler sees the post-blast
  velocity.
- **Row-13 visual phase.** `Engine::advance` calls `Effects::step(frameDelta)`
  after the script scheduler's `PreRender` drain and before the render
  snapshot is built, on client hosts only. A client without a camera still
  advances state; a server never creates visual state. The phase is not a
  Luau resumption point.
- **Render hand-off.** `player::engine::scene` converts `FrameEffects` into
  `rbx_render::EffectDraw` items: quads for every particle orientation mode
  and explosion burst sprite, and triangle strips for beams and trails. A
  vertex carries world position and normal, RGB/alpha, the flipbook frame pair
  and crossfade, `(LightEmission, LightInfluence, Brightness, ZOffset)`, the
  per-particle Detail/Warp/AlphaErosion values of §3.6.6 and the flipbook
  frame rectangle. Emitter draws also carry the resolved detail and warp
  textures. `rbx-render`'s authored `effects.wgsl` pass applies scene lighting
  scaled by `LightInfluence`, the premultiplied destination-retention blend
  that interpolates between source-over and additive `LightEmission`, and a
  camera-space depth bias. It draws after opaque/transparent scene and terrain
  with depth testing and no depth writes. Base particle textures and flipbook
  atlases come from the content store when the reference resolves, otherwise
  the procedural defaults; beams and trails draw solid when empty.
- **Script API.** `rbx_script::EffectService` supplies
  `ParticleEmitter:Emit(particleCount = 16)`, `ParticleEmitter:Clear`,
  `Beam:SetTextureOffset(offset = 0)` and `Trail:Clear`; `FastForward` is not
  exposed. `Explosion.Hit` is an ordinary named event raised through
  `SignalEmission`, so the workspace signal behaviour and deferred queue rules
  apply unchanged.
- **Layered compositing.** `effects.wgsl` implements §3.6.6: it maps the
  frame-local UV to the flipbook rectangle, samples base layers with clamp
  addressing and detail/warp layers with repeat addressing, applies the warp
  field's `0.2 * strength` UV delta to the base and detail layers separately,
  erodes the base alpha before the detail product, and multiplies the detail
  RGB by `lerp(1, detail.rgb, detail.a)` and the alpha by `detail.a`. An
  absent (disabled or unresolved) layer texture leaves that layer out; the
  simulator already selected `detail_cloud`/`warp_noise` for the enabled empty
  content cases. Beams, trails and explosion sprites use the default identity
  layer values.
