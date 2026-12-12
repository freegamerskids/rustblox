# Humanoids, characters, spawning and the default camera and controls

Behavioural specification for the `Humanoid` character controller, the player
character lifecycle, spawning and the default camera, control and animation
behaviour. This document describes observable behaviour only. It contains no
implementation copied from the proprietary engine, no decompiled material and
no Roblox avatar, animation or script asset.

Where this document says **Decision**, the public sources do not fix the
behaviour and the rule below is the rustblox contract. Where it says
**rustblox choice**, the rule describes our own replacement for behaviour that
the original engine implements with an asset (a character model, an animation
clip or a default script) that this project must not ship.

## 1. Scope

This spec covers:

- the `Humanoid` object: its public properties, property write rules, methods
  and events;
- the `HumanoidStateType` state machine: states, enabled flags, automatic
  transitions, `ChangeState` and the per-state events;
- humanoid movement: `WalkSpeed`, `MoveDirection`, `Move`, `MoveTo`,
  `JumpPower`, `JumpHeight`, `UseJumpPower`, `HipHeight`, `AutoRotate`,
  `MaxSlopeAngle` and the floor/water/climb sensors;
- health, `MaxHealth`, `TakeDamage`, `ForceField`, death, `Died`,
  `BreakJointsOnDeath` and the interaction with player respawning;
- R6 and R15 rigs as part and joint topologies, including the names and
  parent/child relations of their `Motor6D` joints and the rig-validity death
  rules;
- a rustblox-original default character: primitive parts, stated sizes, stated
  joints and stated colours, used when a player has no custom character;
- `HumanoidDescription` at the level of its stored fields, the apply/reset
  operations, colours, scales, accessory and emote bookkeeping;
- real avatar loading: the public avatar API documents, the R15 and R6 rigs
  from the runtime `content-avatar` package, body-part meshes, faces, 2D
  clothing compositing and rigid accessories;
- the player character lifecycle: `Players.CharacterAutoLoads`,
  `Players.RespawnTime`, `Player:LoadCharacter` / `LoadCharacterAsync`, the
  event order, character removal and respawn, `Player.Character`,
  `CharacterAdded` and `CharacterRemoving`;
- `SpawnLocation` selection, spawn placement and orientation, spawn
  forcefields and team spawning;
- the default player camera and the default player controls, specified as
  observable input-to-motion rules and camera CFrames;
- the rustblox procedural replacement for the default player character
  animation behaviour.

Out of scope:

- the rigid-body solver, contact generation, gravity integration and the
  worldstep schedule. `docs/spec/physics.md` owns those; this spec only names
  the worldstep and the contact inputs the Humanoid consumes;
- the raw input pipeline: device enumeration, `UserInputService`, GUI input
  sinking and `ContextActionService`. `docs/spec/input.md` owns those; this
  spec starts from logical actions;
- replication of Humanoid state, network ownership and client prediction.
  `docs/spec/net-replication.md` owns those;
- rendering, lighting and the projection maths. `docs/spec/rendering.md` owns
  those; this spec only defines the default controller's yaw, pitch, distance
  and focus policy;
- `Terrain` water voxels beyond the `WaterAt(point)` predicate in 3.6.7, seat
  and vehicle physics beyond the `SeatPart` link, tool equipping, pathfinding,
  mesh deformation, facial animation, layered clothing and
  `AnimationTrack` playback from fetched assets. Avatar asset delivery is
  covered by 3.15, but only for public assets: authenticated content is a
  typed failure;
- `PlayerGui`, `Backpack`, `PlayerScripts` and `StarterCharacterScripts`
  content semantics except where the lifecycle explicitly clears or clones
  them.

## 2. Sources

### 2.1 Documentation

| Key | Source | Used for |
|:----|:-------|:---------|
| S1 | Roblox Creator Hub, `Humanoid` class: <https://create.roblox.com/docs/reference/engine/classes/Humanoid> | Property meanings, defaults stated in prose, method and event contracts, R6/R15 rules, death, state events |
| S2 | Roblox Creator Hub, `HumanoidStateType` enum: <https://create.roblox.com/docs/reference/engine/enums/HumanoidStateType> | State names, values and one-line meanings |
| S3 | Roblox Creator Hub, `HumanoidDescription` class: <https://create.roblox.com/docs/reference/engine/classes/HumanoidDescription> | Field-level description, apply semantics, emote and accessory methods |
| S4 | Roblox Creator Hub, `Players`, `Player`, `SpawnLocation`, `Team` and `StarterPlayer` classes: <https://create.roblox.com/docs/reference/engine/classes/Players>, `.../Player`, `.../SpawnLocation`, `.../Team`, `.../StarterPlayer` | Character auto-loading, respawn time, load methods, spawn eligibility, team rules, starter defaults |
| S5 | Roblox Creator Hub, *Character name/health display*: <https://create.roblox.com/docs/characters/name-health-display> | Display distance modes, health display types, name occlusion |
| S6 | Roblox Creator Hub, *Input* default bindings: <https://create.roblox.com/docs/input> | Default movement, jump, camera and mouse-lock bindings |
| S7 | Roblox Creator Hub, *Customize the camera*: <https://create.roblox.com/docs/workspace/camera> | Camera mode, zoom, occlusion and movement-mode descriptions |
| S8 | Roblox Creator Hub, *Character body specifications* and *R6 to R15 conversion*: <https://create.roblox.com/docs/avatar/character-bodies/specifications>, <https://create.roblox.com/docs/characters/r6-only-to-r15-only> | R15 body-part names and the R6-to-R15 joint mapping |
| S9 | Roblox Creator Hub, *Players* guide: <https://create.roblox.com/docs/players> | Character despawn after `RespawnTime` |
| S10 | Roblox Creator Hub, `Camera` class: <https://create.roblox.com/docs/reference/engine/classes/Camera> | `CameraType`, `CameraSubject`, `Camera.Focus` and default-camera interaction |
| S11 | Roblox Creator Hub, `ForceField` class: <https://create.roblox.com/docs/reference/engine/classes/ForceField> | Spawn-protection object |
| S12 | Roblox Creator Hub, `Teams` and `Team` pages | Auto-assignment, team colour and spawn interaction |

### 2.2 Tracker reference

| Key | File | Version | Used for |
|:----|:-----|:--------|:---------|
| T1 | `Full-API-Dump.json` from `MaximumADHD/Roblox-Client-Tracker` | commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041` | Member names, member kinds, value types, parameter lists, security and serialization flags |

The dump is consulted as a list of interface facts only. Its raw file is not
committed and no description text is copied.

### 2.3 Community observations

| Key | Source | Used for |
|:----|:-------|:---------|
| C1 | Developer Forum, *Need help understanding how Humanoid applies force when jumping*: <https://devforum.roblox.com/t/need-help-understanding-how-humanoid-applies-force-to-character-when-jumping/2930052> | The jump impulse sets the root assembly's vertical velocity to `JumpPower` |
| C2 | Developer Forum, *Help with this formula*: <https://devforum.roblox.com/t/help-with-this-formula/988618> | The free-flight apex relation `h = JumpPower² / (2·Gravity)` |
| C3 | Developer Forum, *Player spawning off-centered and above the spawner*: <https://devforum.roblox.com/t/player-spawning-off-centered-and-above-the-spawner/269216> | Spawns are spread over the spawn's top face and placed above it |
| C4 | Developer Forum, *Spawn makes character face wrong direction*: <https://devforum.roblox.com/t/spawn-makes-character-face-wrong-direction/645033> | A character spawns facing the spawn's front direction |
| C5 | Developer Forum, *Player.CameraZoomDistance*: <https://devforum.roblox.com/t/playercamerazoomdistance/13240> | The default third-person distance is 12.5 studs |
| C6 | Developer Forum, *Errors in transition from jumping to falling*: <https://devforum.roblox.com/t/errors-in-transition-from-jumping-to-falling-in-humanoidstatetype/1671998> | `Jumping` is a brief notification state and `Freefall` is the airtime state |
| C7 | Developer Forum, *How to disable half stepping on part?*: <https://devforum.roblox.com/t/how-to-disable-half-stepping-on-part/4167151> | Humanoids step over small vertical obstructions |
| C8 | Developer Forum, *After a few minutes Humanoid:ChangeState(Jumping) stops working*: <https://devforum.roblox.com/t/after-a-few-minutes-humanoidchangestateenumhumanoidstatetypejumping-stops-working/2336541> | `Jump` is a one-shot request that resets to `false` immediately after being consumed |
| C9 | `robloxapi.github.io` reference mirror, `Humanoid` and `HumanoidDescription` pages: <https://robloxapi.github.io/ref/class/Humanoid.html>, `.../HumanoidDescription.html` | Default values that the narrative pages do not state (used as a cross-check, not as code) |
| C10 | Public avatar web API, `GET https://avatar.roblox.com/v2/avatar/users/{userId}/avatar` and `/v1/users/{userId}/avatar`, observed 2026-12-12 | Document fields: `scales`, `playerAvatarType`, `bodyColor3s`, `bodyColors`, `assets[].assetType`, `defaultShirtApplied`, `defaultPantsApplied`, `emotes[]` |
| C11 | Public asset delivery, `GET https://assetdelivery.roblox.com/v1/asset?id={id}` | Body-part, face, clothing-descriptor and accessory containers; an unauthenticated request for a restricted asset answers HTTP 200 with a JSON `code: 11` error body, a typed failure |
| C12 | `content-avatar.zip` from the pinned deploy manifest (runtime package, never committed) | Rig templates `character.rbxm` / `characterR15.rbxm`, the `compositing/*.mesh` unwrap meshes, and the classic `textures/face.png` reference |
| C13 | Roblox Creator Hub, `Players:GetCharacterAppearanceInfoAsync` and `Players:CreateHumanoidModelFromDescriptionAsync` pages: <https://create.roblox.com/docs/reference/engine/classes/Players> | The returned appearance dictionary shape and the model-creation contract |

## 3. Behaviour

### 3.1 Terms and the Humanoid's place in the world

- Units are studs and seconds. `+Y` is up. A character faces its local `-Z`
  axis; its local `+X` is its right side. `CFrame` semantics are those of
  `docs/spec/math-cframe.md`.
- The simulation advances in worldsteps of `dt = 1/240 s` during the physics
  phase of `docs/spec/frame-pipeline.md`. This spec counts worldsteps; a
  scheduler frame runs zero or more of them.
- A `Humanoid` is an `Instance` whose `Parent` is a `Model`. That model is the
  character. The character is normally an assembly of `BasePart`s joined by
  `Motor6D`s, with a part named `HumanoidRootPart`.
- The Humanoid does not perform its own collision detection. It consumes the
  floor/water/ladder/seat sensors of 3.6.7 from the physics world and writes a
  velocity target for the root assembly. The root assembly's contacts are
  solved by `rbx-physics`.
- The Humanoid's control law is evaluated once per scheduler frame in the
  animation/Humanoid phase (phase 3 of `frame-pipeline.md`). Its state machine
  and its velocity target are evaluated once per worldstep around the physics
  integration; 3.6.3 gives the order.

**Decision (kinematic movement).** The public material does not specify the
forces or impulses by which the original engine reaches `WalkSpeed`. rustblox
uses a kinematic horizontal velocity target: on every worldstep on which the
Humanoid is in a movement state, the root assembly's horizontal velocity is
set to the target vector, and the vertical velocity/position is handled as in
3.5.6. This makes ordinary walking deterministic and independent of solver
iteration counts. The exact original force curve is unverified; see open
question 3.

### 3.2 Humanoid properties

#### 3.2.1 Public property table

These are the properties that a script can read or write (subject to the
write rules below). Defaults are for a newly created `Humanoid` that has not
been configured by a `StarterHumanoid` or a player spawn. The value after a
player spawn is in 3.4.4.

| Property | Type | Default | Observable behaviour |
|:---------|:-----|:--------|:---------------------|
| `AutoJumpEnabled` | `bool` | `true` | Touch-input auto-jump is allowed for this Humanoid. Ignored on keyboard/mouse and gamepad. 3.13.3. |
| `AutoRotate` | `bool` | `true` | While moving on the ground, the root yaw turns toward the movement direction at the rate of 3.5.7. |
| `AutomaticScalingEnabled` | `bool` | `true` | While true, the six scale `NumberValue`s under the Humanoid resize an R15 rig. Has no geometric effect on R6. 3.9.3. |
| `BreakJointsOnDeath` | `bool` | `true` | If true, the character's joints are destroyed when the Humanoid enters `Dead`. 3.7.4. |
| `CameraOffset` | `Vector3` | `(0,0,0)` | Offset added to the default camera's focus point in the root part's object space. Not serialized. 3.12.2. |
| `DisplayDistanceType` | `HumanoidDisplayDistanceType` | `Viewer` | Selects whose name/health display distances apply. 3.2.4. |
| `DisplayName` | `string` | `""` | Name shown above the character; an empty string falls back to the character model's `Name`. |
| `EvaluateStateMachine` | `bool` | `true` | While false, the automatic locomotion state machine and its forces/sensors are off. 3.6.6. |
| `FloorMaterial` | `Material` | `Air` | Read-only support material. `Air` when no walkable floor is under the root. 3.6.7. |
| `Health` | `float` | `100` | Current health, clamped to `[0, MaxHealth]`. Dead Humanoids are locked to 0. 3.7.1. |
| `HealthDisplayDistance` | `float` | `100` | Health-bar visibility distance in studs. 3.2.4. |
| `HealthDisplayType` | `HumanoidHealthDisplayType` | `DisplayWhenDamaged` | When a health bar is shown. 3.2.4. |
| `HipHeight` | `float` | `0` (R6) / `2` (R15) | Standing offset between the floor and the root part. 3.5.6. |
| `Jump` | `bool` | `false` | A jump request. Writing `true` requests one jump; the engine resets it to `false` when it consumes the request. 3.5.5. |
| `JumpHeight` | `float` | `7.2` | Desired jump apex in studs when `UseJumpPower` is false. Clamped to `[0, 1000]`. |
| `JumpPower` | `float` | `50` | Takeoff vertical velocity in studs/s when `UseJumpPower` is true. Clamped to `[0, 1000]`. |
| `MaxHealth` | `float` | `100` | Health ceiling. A write below the current `Health` clamps `Health`. 3.7.1. |
| `MaxSlopeAngle` | `float` | `89` | Largest walkable slope angle in degrees, clamped to `[0, 89]`. 3.5.6. |
| `MoveDirection` | `Vector3` | `(0,0,0)` | Engine-written world-space unit direction of the current move request; zero when stopped. Script writes are ignored. |
| `NameDisplayDistance` | `float` | `100` | Name visibility distance in studs. 3.2.4. |
| `NameOcclusion` | `NameOcclusion` | `OccludeAll` | Whether names/health bars hide behind geometry. 3.2.4. |
| `PlatformStand` | `bool` | `false` | While true the Humanoid is in `PlatformStanding`, cannot move, and cannot jump out. Not serialized. |
| `RequiresNeck` | `bool` | `true` | If true, losing the `Neck` joint kills the Humanoid. 3.3.3. |
| `RigType` | `HumanoidRigType` | `R6` | Selects the R6 or R15 part/joint topology. 3.3. |
| `RootPart` | `BasePart` | `nil` until resolved | Read-only reference to the part named `HumanoidRootPart`. 3.3.4. |
| `SeatPart` | `BasePart` | `nil` | Read-only seat currently occupied. 3.6.7. |
| `Sit` | `bool` | `false` | While true the Humanoid is in `Seated`. Jumping clears it. Not serialized. |
| `TargetPoint` | `Vector3` | `(0,0,0)` | Obsolete experimental-mode property. Stored, no effect. |
| `UseJumpPower` | `bool` | `true` | Chooses `JumpPower` (true) or `JumpHeight` (false) for the takeoff impulse. |
| `WalkSpeed` | `float` | `16` | Maximum ground speed in studs/s. Negative values behave as 0. |
| `WalkToPart` | `BasePart` | `nil` | Part whose local frame the `MoveTo` goal follows. Not serialized. 3.5.3. |
| `WalkToPoint` | `Vector3` | `(0,0,0)` | World-space point the current `MoveTo` is steering toward. Not serialized. 3.5.3. |

#### 3.2.2 Hidden, deprecated and internal properties

These exist in `T1`, but they are hidden, non-scriptable, deprecated,
serialization aliases or engine-owned. They are listed so an implementation
does not invent a different meaning for them. None of them changes the public
behaviour of this spec except where a row says so.

| Property | Status | Meaning in rustblox |
|:---------|:-------|:--------------------|
| `BodyPartsCollidableOnDeath` | Hidden, RobloxSecurity | Internal death-collision switch. Default false. Not part of the scriptable contract. |
| `CameraMaxDistance`, `CameraMinDistance`, `CameraMode` | Hidden, not scriptable | Legacy camera hints. The default camera uses `StarterPlayer`/`Player` settings, not these. |
| `CollisionType` | Deprecated, PluginSecurity | `OuterBox` (0) or `InnerBox` (1). Stored but has no effect in rustblox. |
| `Strafe` | Hidden, not scriptable | With `Players.UseStrafingAnimations`, selects strafing locomotion. The native R6 animator ignores it. |
| `FinishedState` | Hidden | Internal state-machine completion flag. |
| `Health_XML` | Hidden serialization alias | Reads/writes the same storage as `Health`. |
| `InternalAnimationHipHeight` | Hidden, RobloxScriptSecurity | Animation-time hip height. Equal to `HipHeight` unless an R15 scale changes it. |
| `InternalAvatarRulesRootPartSize`, `InternalAvatarRulesRootPartSizeScalesWithBody` | Hidden | Avatar-rules bookkeeping. No effect. |
| `InternalBodyScale`, `InternalHeadScale` | Hidden, not replicated/scriptable | Last applied scale factors. `InternalBodyScale` defaults to `(1,1,1)`, `InternalHeadScale` to `1`. |
| `InternalDisplayName` | Hidden, RobloxScriptSecurity | Cached display name. Mirrors `DisplayName` for player characters. |
| `InternalOriginalHipHeight` | Hidden | Hip height before scaling. |
| `LeftLeg`, `RightLeg`, `Torso` | Hidden, deprecated, read-only | Aliases of the R6 parts named `Left Leg`, `Right Leg` and `Torso`; `nil` for R15. |
| `MoveDirectionInternal` | Hidden | Steering direction before clamping; equal to `MoveDirection` except while blocked. |
| `NetworkHumanoidState` | Hidden | Replicated state field. Replication is out of scope. |
| `NoFloorTimerState`, `TimerState` | Hidden | Internal timers; 3.6.8 gives the observable timing. |
| `OverrideDefaultCollisions` | Hidden, deprecated alias | Preferred descriptor name `UsesAvatarCollider`; no effect. |
| `RotationType` | Hidden, RobloxSecurity | `MovementRelative` (0) or `CameraRelative` (1). The default camera controller writes `CameraRelative` while first-person or mouse-locked. |
| `UsesAvatarCollider` | Hidden | Avatar-collider bookkeeping. No effect. |
| `WalkAngleError`, `WalkDirection` | Hidden | Internal steering diagnostics. |
| `maxHealth` | Deprecated serialization alias | Same storage as `MaxHealth`. |
| `JumpReplicate` | Hidden | Jump request replicated from a client. Replication is out of scope. |

#### 3.2.3 Property write rules

- `Health` and `MaxHealth` are finite, non-negative floats. Writing a
  non-finite value is an error. Writing `MaxHealth` first clamps itself to
  `>= 0`, then clamps `Health` to the new ceiling. Writing `Health` clamps to
  `[0, MaxHealth]`. See 3.7.1 for the death interaction.
- `JumpPower` and `JumpHeight` clamp to `[0, 1000]`. `MaxSlopeAngle` clamps to
  `[0, 89]`. `WalkSpeed` clamps to `>= 0`.
- `HipHeight` is a finite float with no public upper or lower bound. A
  negative value lowers the standing root below the floor line and is allowed.
- `WalkToPoint` and `WalkToPart` are ordinary writable properties, but writing
  either while a `MoveTo` is active cancels that operation with
  `MoveToFinished(false)`; it does not start a new operation. `MoveTo` is the
  only way to start one.
- `RootPart`, `SeatPart`, `MoveDirection`, `FloorMaterial` and the deprecated
  R6 part aliases are engine-owned. Script writes to them are ignored.
- `DisplayName` may be empty. The name display falls back to the character
  model's `Name` (3.2.4).
- `RigType` is writable, but changing it to a topology that does not match the
  model kills the Humanoid at the next validation (3.3.3).

#### 3.2.4 Name and health display properties

These properties do not affect simulation; they select what a viewer sees
above the character's `Head`. The name is `DisplayName` when non-empty,
otherwise the character model's `Name`. The health bar is drawn when the
chosen `HealthDisplayType` allows it:

| `HealthDisplayType` | Bar visible when |
|:--------------------|:-----------------|
| `DisplayWhenDamaged` (0) | `0 < Health < MaxHealth` |
| `AlwaysOn` (1) | `Health > 0`, including full health |
| `AlwaysOff` (2) | never |

`DisplayDistanceType` selects whose distance values apply:

| Mode | Rule |
|:-----|:-----|
| `Viewer` (0) | A viewer uses its own Humanoid's `NameDisplayDistance` and `HealthDisplayDistance`; a viewer without a Humanoid uses the local `Player` values. This is the lowest-priority mode. |
| `Subject` (1) | The subject Humanoid's own distances are used for every viewer. |
| `None` (2) | The name and bar are never shown. |

A distance of `0` hides that element. Distance is measured from the local
camera to the `Head` position. `NameOcclusion` decides whether geometry hides
the display: `NoOcclusion` (0) never hides it, `EnemyOcclusion` (1) hides it
only from viewers on a different `Team`, and `OccludeAll` (2) always hides it
behind an occluder. An occluder counts only when its `Transparency` is at most
`0.99`; another character model does not occlude. Pixel layout and fonts are
outside this spec.

#### 3.2.5 Methods

The movement, state, death and description methods are specified in their own
sections. The remaining public methods have these observable contracts:

| Method | Contract |
|:-------|:---------|
| `GetState()` | Returns the current `HumanoidStateType`. |
| `GetStateEnabled(state)` | Returns the enabled flag of 3.6.2; `None` returns false. |
| `SetStateEnabled(state, enabled)` | Sets the flag, no-ops for `None`, and enqueues `StateEnabledChanged` on a real change. |
| `ChangeState(state)` | The rules of 3.6.5. |
| `GetMoveVelocity()` | The intended velocity of 3.5.1, or `(0,0,0)` without a request or `RootPart`. |
| `GetRelativeVelocityAtFloor()` | The actual velocity relative to the floor of 3.5.8, or `(0,0,0)` without a `RootPart`. |
| `LoadAnimation(animation)` | Creates and returns an `AnimationTrack` for the supplied `Animation`. The track plays only embedded keyframe data; an asset ID alone is never fetched. The deprecated lowercase `loadAnimation` is the same method. |
| `GetPlayingAnimationTracks()` | Returns the script-created tracks currently playing. Native procedural poses are not included. |
| `AddAccessory(accessory)` | The attachment/weld behaviour of 3.9.5. |
| `GetAccessories()` | The actual `Accessory` instances under the character model, attached or not. |
| `RemoveAccessories()` | Destroys every such `Accessory`. |
| `BuildRigFromAttachments()` | Rebuilds `Motor6D`/`Weld` links from matching `Attachment` names; used after custom rig assembly. |
| `ReplaceBodyPartR15(bodyPart, part)` | Replaces the named R15 body part, rebuilds its joints and returns true. Returns false for an R6 rig or a missing part. |
| `GetBodyPartR15(part)` | Maps a part to its R15 `BodyPartR15` value; `Unknown` for a non-R15 part. |
| `GetLimb(part)` | Maps a part to its `Limb` value by the R6/R15 name tables; `Unknown` when it is not a limb. |
| `ComputeOriginalSizeForPart(part)` | Reads the part's `OriginalSize` `Vector3Value` and returns it; returns the part's current `Size` when no value exists. |
| `ComputeR15BodyBoundingBox()` | Returns the character's `(CFrame, Vector3)` body bounding box in model space; an R6 rig returns its six body parts' bounds. |
| `GetAccessoryHandleScale(instance, partType)` | Returns the scale for an accessory handle attached to the given R15 part; `(1,1,1)` when there is no handle. |
| `GetCanCollideOnDeath(part, fallback)` | Returns the part's death-collision setting, or `fallback` when the part is not a character part. |
| `SetClickToWalkEnabled(enabled)` | Enables the legacy click-to-walk flag; rustblox uses `DevComputerMovementMode = ClickToMove` for the default controller, so this flag alone does not install the controller. |
| `EquipTool(tool)` / `UnequipTools()` | Parent/unparent a `Tool` and update the Humanoid's tool state. Tool grips are out of scope. |
| `CacheDefaults()` | Stores the current `HipHeight`, scale and animation defaults for later reset; no visible effect until a reset. |
| `ApplyAvatarRulesAsync(rules)` | Validates and stores avatar rules; rustblox has no avatar asset pipeline, so it is a no-op after type checking. |

`GetStatuses`, the `*Status` methods and the emote methods are in 3.8.3 and
3.9.5. The deprecated `takeDamage` is the same as `TakeDamage`.

### 3.3 Rig topologies

The Humanoid expects a named part and joint layout. `RigType` selects which
layout is valid. The part names and joint names are interface facts from the
public avatar documentation [S1][S8].

#### 3.3.1 R6 topology

R6 uses seven parts (six visible body parts plus an invisible root) and six
`Motor6D` joints. The six visible body parts are `Head`, `Torso`, `Left Arm`,
`Right Arm`, `Left Leg` and `Right Leg`; the seventh part is
`HumanoidRootPart`. The joints, with the part that parents the joint instance
and the `Motor6D.Part0`/`Part1` relation, are:

| Joint name | Parent instance | `Part0` | `Part1` | Poseable |
|:-----------|:----------------|:--------|:--------|:---------|
| `RootJoint` | `HumanoidRootPart` | `HumanoidRootPart` | `Torso` | no |
| `Neck` | `Torso` | `Torso` | `Head` | yes |
| `Left Shoulder` | `Torso` | `Torso` | `Left Arm` | yes |
| `Right Shoulder` | `Torso` | `Torso` | `Right Arm` | yes |
| `Left Hip` | `Torso` | `Torso` | `Left Leg` | yes |
| `Right Hip` | `Torso` | `Torso` | `Right Leg` | yes |

A joint instance's `Transform` is the animated offset. It applies between
`C0` and `C1`: the settled relation is
`Part0.CFrame * C0 * Transform = Part1.CFrame * C1`. With an identity
`Transform`, the rest pose is the built-in pose. `Motor6D` replication and
solver ownership belong to `physics.md` and `net-replication.md`.

#### 3.3.2 R15 topology

R15 uses fifteen visible body parts plus `HumanoidRootPart`. The body parts
are `Head`, `UpperTorso`, `LowerTorso`, `LeftUpperArm`, `LeftLowerArm`,
`LeftHand`, `RightUpperArm`, `RightLowerArm`, `RightHand`, `LeftUpperLeg`,
`LeftLowerLeg`, `LeftFoot`, `RightUpperLeg`, `RightLowerLeg` and `RightFoot`.
The fifteen joints are:

| Joint name | Parent instance | `Part0` | `Part1` |
|:-----------|:----------------|:--------|:--------|
| `Root` | `LowerTorso` | `HumanoidRootPart` | `LowerTorso` |
| `Waist` | `UpperTorso` | `LowerTorso` | `UpperTorso` |
| `Neck` | `Head` | `UpperTorso` | `Head` |
| `LeftShoulder` | `LeftUpperArm` | `UpperTorso` | `LeftUpperArm` |
| `LeftElbow` | `LeftLowerArm` | `LeftUpperArm` | `LeftLowerArm` |
| `LeftWrist` | `LeftHand` | `LeftLowerArm` | `LeftHand` |
| `RightShoulder` | `RightUpperArm` | `UpperTorso` | `RightUpperArm` |
| `RightElbow` | `RightLowerArm` | `RightUpperArm` | `RightLowerArm` |
| `RightWrist` | `RightHand` | `RightLowerArm` | `RightHand` |
| `LeftHip` | `LeftUpperLeg` | `LowerTorso` | `LeftUpperLeg` |
| `LeftKnee` | `LeftLowerLeg` | `LeftUpperLeg` | `LeftLowerLeg` |
| `LeftAnkle` | `LeftFoot` | `LeftLowerLeg` | `LeftFoot` |
| `RightHip` | `RightUpperLeg` | `LowerTorso` | `RightUpperLeg` |
| `RightKnee` | `RightLowerLeg` | `RightUpperLeg` | `RightLowerLeg` |
| `RightAnkle` | `RightFoot` | `RightLowerLeg` | `RightFoot` |

#### 3.3.3 Rig validation and death

- At spawn, and whenever a part or joint that the topology depends on is
  added, removed or renamed, the Humanoid validates the layout for its
  `RigType`.
- R6 requires a `Torso` and a `HumanoidRootPart`, and a `Head` connected to
  the `Torso` by the `Neck` joint. R15 requires `UpperTorso`, `LowerTorso`,
  `HumanoidRootPart` and a `Head` connected to `UpperTorso` by `Neck`.
- A missing required part or a mismatched `RigType` puts the Humanoid into
  `Dead` immediately. The death is the normal death of 3.7.3 (including
  `BreakJointsOnDeath`), but `Died` still requires the Workspace-descendant
  rule.
- `RequiresNeck = true` (default): losing the `Neck` joint, or a `Head` that
  is no longer connected to the torso, kills the Humanoid. `false` disables
  this death check; the Head remains parented but visually detached.
- The R6 `Head` must be a `BasePart`; a `Model` named `Head` does not count.
  The same applies to every named part.

#### 3.3.4 `RootPart` and `PrimaryPart`

- `Humanoid.RootPart` is the first `BasePart` descendant of the character
  model whose `Name` is exactly `HumanoidRootPart`. If there is none, the
  property is `nil` and the Humanoid cannot move, jump or stand; it still
  evaluates health and rig validity.
- The lookup is refreshed when a `HumanoidRootPart` is added, removed or
  renamed in the model. Script writes to `RootPart` are ignored.
- R6 characters set `Model.PrimaryPart` to `Head`; R15 characters set it to
  `HumanoidRootPart` [S1]. `Model:GetPivot()` therefore follows the Head on an
  R6 character.

### 3.4 The rustblox-original default character

This section defines the character that rustblox builds when a player has no
`StarterCharacter` override and no custom character. It is **not** a copy of
the Roblox avatar: it is a primitive-part rig with our own sizes and colours.
It carries no `MeshPart`, no `Decal`, no face texture, no clothing and no
animation asset.

#### 3.4.1 Construction

The model is named after the player. It contains, at rest with the root at
`(0,3,0)` and facing `-Z`:

| Part | Size | Centre relative to the model origin | Colour | `CanCollide` | `Transparency` | `Material` |
|:-----|:-----|:-------------------------------------|:-------|:-------------|:---------------|:-----------|
| `HumanoidRootPart` | `(2,2,1)` | `(0,3,0)` | n/a | `false` | `1` | `SmoothPlastic` |
| `Torso` | `(2,2,1)` | `(0,3,0)` | `(0.18,0.52,0.48)` | `true` | `0` | `SmoothPlastic` |
| `Head` | `(2,1,1)` | `(0,4.5,0)` | `(0.84,0.68,0.52)` | `true` | `0` | `SmoothPlastic` |
| `Left Arm` | `(1,2,1)` | `(-1.5,3,0)` | `(0.30,0.33,0.38)` | `false` | `0` | `SmoothPlastic` |
| `Right Arm` | `(1,2,1)` | `(1.5,3,0)` | `(0.30,0.33,0.38)` | `false` | `0` | `SmoothPlastic` |
| `Left Leg` | `(1,2,1)` | `(-0.5,1,0)` | `(0.30,0.33,0.38)` | `false` | `0` | `SmoothPlastic` |
| `Right Leg` | `(1,2,1)` | `(0.5,1,0)` | `(0.30,0.33,0.38)` | `false` | `0` | `SmoothPlastic` |

The rig stands 5 studs tall from `y = 0` to the top of the Head. The root's
bottom face is at `y = 2`, the legs occupy `y ∈ [0,2]`, the torso
`y ∈ [2,4]`, and the head `y ∈ [4,5]`. The arms occupy the same vertical
range as the torso, outside the torso's side faces.

A **rustblox choice** gives the otherwise symmetric head a front marker: a
`Part` named `Visor`, size `(0.6,0.2,0.05)`, centre `(0,4.6,-0.525)` in model
space, colour `(0.08,0.10,0.13)`, `CanCollide=false`, `SmoothPlastic`,
connected to `Head` by a `WeldConstraint`. It is parented to `Head` and has no
texture. The marker makes the local `-Z` front observable without using a
Roblox face asset.

#### 3.4.2 Joints and rest offsets

All six `Motor6D`s have an identity `Transform` at rest and identity
rotations in `C0`/`C1`. The offsets are:

| Joint | `C0` | `C1` | Shared world point at rest |
|:------|:-----|:-----|:---------------------------|
| `RootJoint` | `(0,0,0)` | `(0,0,0)` | `(0,3,0)` |
| `Neck` | `(0,1,0)` | `(0,-0.5,0)` | `(0,4,0)` |
| `Left Shoulder` | `(-1,1,0)` | `(0.5,1,0)` | `(-1,4,0)` |
| `Right Shoulder` | `(1,1,0)` | `(-0.5,1,0)` | `(1,4,0)` |
| `Left Hip` | `(-0.5,-1,0)` | `(0,1,0)` | `(-0.5,2,0)` |
| `Right Hip` | `(0.5,-1,0)` | `(0,1,0)` | `(0.5,2,0)` |

The joint *instance* parent is as in 3.3.1: `RootJoint` under
`HumanoidRootPart`, the other five under `Torso`. The model also contains:

- a `Humanoid` named `Humanoid`, with `RigType = R6`;
- an `Animator` named `Animator`, parented to the Humanoid;
- the `Visor` part and its weld;
- no `Shirt`, `Pants`, `Accessory`, `CharacterMesh`, `Animation` or `Script`.

The `Humanoid` resolves `RootPart` to `HumanoidRootPart`, and the model's
`PrimaryPart` is `Head` (3.3.4). The rig is an assembly: the `HumanoidRootPart`
is the assembly root by the `physics.md` root-score rules (a part named
`HumanoidRootPart` receives the multiplier).

#### 3.4.3 Appearance and collision

Only `Torso` and `Head` collide with the world by default, matching the public
statement that the default character collides with torso and head [S1]. The
legs and arms are visual and animation parts; the Humanoid's standing height
is maintained by the controller, not by leg collision. The `HumanoidRootPart`
never collides and is never rendered.

The `Humanoid`'s own collision proxy is not a part. rustblox uses the root
assembly and the floor/step sensor of 3.6.7.

#### 3.4.4 Spawn-time initialisation

A freshly spawned player character has this Humanoid configuration, derived
from `StarterPlayer` and `Player` [S4][S1]:

| Property | Value |
|:---------|:------|
| `AutoJumpEnabled` | `Player.AutoJumpEnabled` (default true) |
| `AutoRotate` | `true` |
| `AutomaticScalingEnabled` | `true` |
| `BreakJointsOnDeath` | `StarterPlayer.CharacterBreakJointsOnDeath` (default true) |
| `CameraOffset` | `(0,0,0)` |
| `DisplayName` | `Player.DisplayName` unless a `StarterHumanoid` supplies a non-empty value |
| `EvaluateStateMachine` | `true` |
| `Health` | `100` |
| `MaxHealth` | `100` |
| `HealthDisplayDistance` | `StarterPlayer.HealthDisplayDistance` (default 100) |
| `HealthDisplayType` | `DisplayWhenDamaged` |
| `HipHeight` | `0` for this R6 rig |
| `Jump` | `false` |
| `JumpHeight` | `StarterPlayer.CharacterJumpHeight` (default 7.2) |
| `JumpPower` | `StarterPlayer.CharacterJumpPower` (default 50) |
| `MaxSlopeAngle` | `StarterPlayer.CharacterMaxSlopeAngle` (default 89) |
| `NameDisplayDistance` | `StarterPlayer.NameDisplayDistance` (default 100) |
| `NameOcclusion` | `OccludeAll` |
| `PlatformStand` | `false` |
| `RequiresNeck` | `true` |
| `RigType` | `R6` |
| `Sit` | `false` |
| `UseJumpPower` | `StarterPlayer.CharacterUseJumpPower` (default true) |
| `WalkSpeed` | `StarterPlayer.CharacterWalkSpeed` (default 16) |
| `WalkToPoint` | `(0,0,0)` |
| `WalkToPart` | `nil` |

`DisplayDistanceType` is `Viewer`, and `FloorMaterial` starts as the spawn
surface's material (or `Air` if the character starts in the air). The initial
state is `Freefall` if the spawn is above its floor, otherwise `Running`.

#### 3.4.5 Overrides

- A `Model` named `StarterCharacter` parented to `StarterPlayer` replaces the
  default rig for every player. It must contain (or acquire) a `Humanoid`; if
  it does not, the spawn fails with a warning and no character is created.
- A `Humanoid` named `StarterHumanoid` parented to `StarterPlayer` supplies
  starting property values for the spawned Humanoid. The copied set is every
  serializable property in 3.2.1 except `Health`, which starts at
  `StarterHumanoid.MaxHealth`, and except `RootPart`/`SeatPart`.
- `StarterPlayerScripts` and `StarterCharacterScripts` cloning is owned by
  `script-host.md`. The default camera, control and animation behaviour below
  is native and does not depend on those folders.

### 3.5 Movement

#### 3.5.1 Movement states and velocity target

For each worldstep, let `grounded` and `walkable_floor` come from 3.6.7. The
Humanoid computes an intended horizontal velocity from `MoveDirection`:

```text
input_magnitude = length of the raw move request, clamped to [0,1]
if MoveDirection is zero: target = (0,0,0)
else: target = MoveDirection * effective_speed
```

`effective_speed` by state:

| State | Effective speed |
|:------|:----------------|
| `Running`, `Landed` | `WalkSpeed · input_magnitude` |
| `Jumping`, `Freefall` | `WalkSpeed · input_magnitude` (full horizontal air control) |
| `Swimming` | `0.875 · WalkSpeed · input_magnitude` |
| `Climbing` | `0.70 · WalkSpeed` along the climb surface; horizontal input is used to leave |
| `Seated`, `PlatformStanding`, `Dead`, `Physics`, `Flying` | `0` |

The target is applied to the root assembly's horizontal velocity before the
worldstep's integration. While grounded and not jumping, the vertical
velocity and position are corrected by 3.5.6. While airborne, gravity and
the solver integration are untouched.

**Decision.** There is no acceleration ramp: a change from zero to
`MoveDirection` reaches the target horizontal speed on the next worldstep.
This is the deterministic reference model. The original's acceleration and
friction response is not public; see open question 3.

`Humanoid:Move(moveDirection, relativeToCamera?)` sets the request:

- the `Y` component of `moveDirection` is ignored for ground movement; while
  `Swimming` it is used and the request may be a 3D vector;
- the XZ vector (the full 3D vector while `Swimming`) becomes the unit
  `MoveDirection`, and its length (clamped to `[0,1]`) becomes
  `input_magnitude`. A zero vector sets `MoveDirection` to zero and stops the
  Humanoid;
- `relativeToCamera = true` rotates the vector by the local camera's yaw
  (the camera's `-Z` forward and `+X` right axes projected onto the `XZ`
  plane). If there is no current camera, the flag is ignored;
- the request persists until the next `Move`, `MoveTo` or character death.
  Calling `Move` cancels an active `MoveTo` (3.5.3).

While `Swimming`, `relativeToCamera=true` uses the camera's full 3D
orientation so that pitch can drive vertical swimming. On the ground and in
the air only yaw is used.

`Humanoid:GetMoveVelocity()` returns
`MoveDirection · effective_speed` in world space, or `(0,0,0)` when there is
no `RootPart` or no movement request. `input_magnitude` is 1 for the default
digital controls and for `MoveTo`.

#### 3.5.2 `Move` versus `MoveTo`

- `Move` is direct steering. It does not pathfind, does not avoid obstacles
  and does not jump. The character walks into an obstacle, may slide along
  it, and keeps its intended velocity.
- `MoveTo` is a goal-seeking autopilot built on the same steering. It sets
  `WalkToPoint`/`WalkToPart` and starts a timer. While active, it computes a
  unit horizontal direction from the root to the effective goal each
  worldstep, calls the same movement law, and does not jump or pathfind.
- A script calling `Move` with any direction, including zero, cancels the
  active `MoveTo`.
- Writing `WalkToPoint` or `WalkToPart` directly cancels the active `MoveTo`.
- A script writing `RootPart.CFrame` (a teleport) cancels the active
  `MoveTo`.
- The character cannot auto-jump with `MoveTo`; `AutoJumpEnabled` is a touch
  control feature, not general pathfinding.

#### 3.5.3 `MoveTo`

Signature: `Humanoid:MoveTo(location: Vector3, part?: Instance)`.

- `WalkToPoint` is set to `location` and `WalkToPart` to `part`.
- If `part` is `nil`, the effective goal is `WalkToPoint` in world space.
- If `part` is a `BasePart`, the effective goal is `part.CFrame` applied to
  the object-space point that `location` had relative to the part at call
  time. When the part moves or rotates, the goal moves with it. If
  `WalkToPoint` is written directly while a part is set, the object-space
  point is recomputed from the new world point.
- The reach threshold is a horizontal distance of `1.0` stud. Vertical
  difference is ignored. On reaching it, the operation stops and fires
  `MoveToFinished(true)`.
- The timeout is `8.0` simulated seconds, reset by every new `MoveTo` call.
  On timeout the Humanoid stops and fires `MoveToFinished(false)`.
- Cancellation by `Move`, by a direct `WalkToPoint`/`WalkToPart` write, by a
  `RootPart.CFrame` write or by death fires `MoveToFinished(false)`.
- `WalkToPoint` and `WalkToPart` are not serialized and survive the end of
  the operation.

#### 3.5.4 Walk speeds and special movement

- `WalkSpeed` is the ground/air speed magnitude in studs/s.
- `Swimming` uses `0.875 · WalkSpeed` [S1].
- `Climbing` uses `0.70 · WalkSpeed` [S1].
- `Seated`, `PlatformStanding`, `Dead`, `Physics` and `Flying` apply no
  movement velocity.
- When the Humanoid is `PlatformStanding`, `Jump` is ignored and no
  horizontal target is applied.
- When the Humanoid is `Seated`, horizontal input is ignored; `Jump` stands
  it up and, if a jump is allowed, applies the jump impulse.
- When `EvaluateStateMachine` is false, `Move` still updates
  `MoveDirection`, but no velocity target is applied and no state changes
  occur (3.6.6).

#### 3.5.5 Jump

`Jump` is a one-shot request [S1][C8]. The engine consumes every `true`
request at the next Humanoid evaluation, resets `Jump` to `false`, and
performs a jump only when all of these hold:

- `Jumping` is enabled;
- the state is `Running`, `Landed`, `Seated` or `Climbing`, or the state is
  `Swimming` at the surface;
- the Humanoid is grounded, or is `Seated`/`Climbing`/surface-`Swimming`;
- `JumpPower`/`JumpHeight` is greater than zero.

The takeoff impulse is an instantaneous vertical velocity on the root
assembly:

```text
if UseJumpPower: v0 = JumpPower
else:            v0 = sqrt(2 · Workspace.Gravity · JumpHeight)
```

If `UseJumpPower` is false and `Workspace.Gravity <= 0`, `v0` is 0 and no
jump is performed. The impulse is applied before the worldstep's gravity
integration. The public description of `JumpPower` as an upward force and the
community observation that it becomes the root's vertical velocity [C1] are
reconciled this way. The free-flight apex, if gravity is constant, is
`h = v0² / (2·Gravity)` [C2]; the discrete 240 Hz result is in 4.4.

After the impulse the state becomes `Jumping` (unless a forced state of
3.6.4 overrides it) and `Sit`/`SeatPart` are cleared. The `Jumping` state ends
at the first worldstep whose post-gravity vertical velocity is `<= 0`, or
after `0.3 s` of state time, whichever comes first; the state then becomes
`Freefall` if still airborne, or `Landed` if the character is grounded.

A jump taken from `Climbing`, or from `Swimming` at the surface, suppresses
the corresponding climb or water sensor for `0.3 s` so that the character can
actually leave the surface. The lockout is per sensor and is cleared early if
the character moves more than `1.0` stud from the surface.

`Jump` set `true` while airborne is consumed and discarded; there is no
double jump unless a script applies another impulse or changes state. Setting
`Jump = true` while `PlatformStanding`, `Dead`, `Physics` or `Flying` is
consumed and discarded. `ChangeState(Jumping)` does not apply an impulse; it
only changes the state.

Holding the jump input keeps setting `Jump = true` while held, so the default
controller jumps again on the first ground contact after the previous jump
(Space-hold behaviour). Releasing the input stops the repeat.

#### 3.5.6 `HipHeight`, standing and the floor sensor

`HipHeight` is the standing offset between the root and the floor [S1]:

- R6: `root_centre_height = leg_length + 0.5 · RootPart.Size.Y + HipHeight`.
  For the default rig `leg_length = 2` and `RootPart.Size.Y = 2`, so the
  default root centre is `3 + HipHeight` studs above the floor.
- R15: `root_centre_height = 0.5 · RootPart.Size.Y + HipHeight`. The leg
  length is already represented by the R15 hip height.

The controller's floor point is found by a downward probe from the root
centre with length `root_centre_height + StepHeight`, excluding the character
itself. The probe uses the root's footprint (a box cast of the root's X/Z
extent is a canonical implementation; a central ray is an acceptable
approximation for flat floors).

- `StepHeight = 0.5` studs is a **rustblox choice**. While grounded, a
  candidate floor whose top is at most 0.5 studs above the current floor
  line is climbed without a jump. A candidate higher than that is rejected
  even when it lies inside the probe length; the character is blocked. While
  airborne or falling, any reachable walkable surface is a landing candidate
  regardless of the previous floor line. This is the observable "half step"
  behaviour reported publicly [C7].
- A surface counts as a floor when its contact normal is within
  `MaxSlopeAngle` degrees of `+Y`. A steeper surface is not a floor; the
  character slides/falls and `FloorMaterial = Air`.
- While grounded and not in `Jumping`/`Freefall`, after each worldstep the
  root centre is placed at `floor_point.Y + root_centre_height` and the
  vertical velocity is set to zero. This holds the character at a constant
  `HipHeight` over a flat floor. Walking up or down a walkable slope follows
  the floor line; a drop greater than `StepHeight` starts `Freefall`.
- `FloorMaterial` is the material of the supporting part, or `Air` when the
  probe misses or the surface is not walkable. With several contacts, the
  support with the highest normal `Y` wins.
- The R6 root centre's rest height is the number in the HipHeight formula,
  not the top of the legs. The legs are visual; the root's vertical position
  is what the floor probe controls.

#### 3.5.7 `AutoRotate`

`AutoRotate` turns the root towards the intended movement direction while
the Humanoid is `Running`, `Landed`, `Swimming` or `Climbing` and the input
is non-zero. The target yaw is the yaw whose local `-Z` axis is the
horizontal move direction:

```text
target_yaw = atan2(-move.X, -move.Z)
```

The root yaw moves toward the target by the shortest angular path at a
maximum rate of `10 rad/s` (**rustblox choice**). A 90° turn therefore takes
`π/2 / 10 = 0.15708 s` (37.7 worldsteps); a 180° turn takes `0.31416 s`.
When `AutoRotate = false`, the yaw is unchanged by movement.

`RotationType` is `MovementRelative` by default. The default camera controller
sets `CameraRelative` while first-person or mouse-locked; then the target yaw
is the camera yaw and the character faces where the camera looks, regardless
of `AutoRotate`.

#### 3.5.8 `GetRelativeVelocityAtFloor`

`Humanoid:GetRelativeVelocityAtFloor()` returns the root assembly's actual
linear velocity minus the supporting floor assembly's velocity at the contact
point (linear plus angular `ω × r`). While airborne it subtracts the last
floor velocity cached at the last grounded worldstep. It returns `(0,0,0)`
when there is no `RootPart`. This is the value the default animator uses for
walk-cycle speed; `GetMoveVelocity` reports intent instead.

### 3.6 The `HumanoidStateType` state machine

#### 3.6.1 States

| State | Value | Meaning and automatic role |
|:------|:------|:---------------------------|
| `FallingDown` | 0 | Tripped; the Humanoid cannot walk. Automatically leaves for `GettingUp` after `3.0 s`. |
| `Ragdoll` | 1 | Deprecated manual ragdoll. Automatically leaves for `GettingUp` after `1.0 s` if `GettingUp` is enabled. |
| `GettingUp` | 2 | Brief recovery state after `FallingDown` or `Ragdoll`. Lasts `0.5 s`, then `Running` or `Freefall`. |
| `Jumping` | 3 | The brief takeoff/notification state. Ends at the first non-positive vertical velocity or after `0.3 s`. |
| `Swimming` | 4 | In water. Speed `0.875 · WalkSpeed`. |
| `Freefall` | 5 | Airborne, whether rising or falling. Horizontal air control at `WalkSpeed`. |
| `Flying` | 6 | Manual flight state. No movement force and no automatic transition. |
| `Landed` | 7 | Brief ground-contact state. Lasts `0.1 s`, then `Running`, unless another jump is requested. |
| `Running` | 8 | On the ground, including when standing still. |
| `RunningNoPhysics` | 10 | Deprecated. Cannot be entered. |
| `StrafingNoPhysics` | 11 | Deprecated. Cannot be entered. |
| `Climbing` | 12 | On a climbable surface. Speed `0.70 · WalkSpeed`. |
| `Seated` | 13 | Sitting in a seat or on the ground. No movement. |
| `PlatformStanding` | 14 | Platform stand; no movement, jump ignored. |
| `Dead` | 15 | Dead. Health locked to 0; no movement. |
| `Physics` | 16 | Manual physics state. No Humanoid force, no automatic transition. |
| `None` | 18 | Placeholder; cannot be entered. |

#### 3.6.2 Enabled states

All states are enabled by default except `None`, `RunningNoPhysics` and
`StrafingNoPhysics`, which are permanently unusable. `GetStateEnabled(state)`
returns the flag; `SetStateEnabled(state, value)` changes it and fires
`StateEnabledChanged(state, value)` on a real change. Setting `None` has no
effect. Disabling a state prevents `ChangeState` and the automatic machine
from entering it; it does not eject the current state.

#### 3.6.3 Per-worldstep evaluation order

Each worldstep that the Humanoid participates in runs this order:

1. **Command intake** (once per scheduler frame, before its worldsteps):
   apply `Move`, `MoveTo`, `Sit`, `PlatformStand` and camera-relative input
   changes. Read `Jump` and mark a pending jump request.
2. **Pre-integration**: apply the pending jump impulse; set the horizontal
   velocity target; when grounded and not jumping, zero the vertical
   velocity and set the standing height correction.
3. **Physics integration**: gravity and contacts run as in `physics.md`.
4. **Post-integration sensors**: refresh `grounded`, `FloorMaterial`, water,
   climbable and seat contacts; refresh the root's height/velocity.
5. **State evaluation**: apply the automatic transitions of 3.6.4 and the
   timers of 3.6.8. `GetState()` reflects the new state immediately.
6. **Event enqueue**: `StateChanged` and the per-state events are enqueued in
   the order of 3.8.1. They are delivered at the next signal drain point, not
   inside the physics step.

A scheduler frame with zero worldsteps performs no movement and no state
evaluation. A frame with several worldsteps may enqueue several state changes;
their order is the worldstep order.

#### 3.6.4 Automatic transitions

When `EvaluateStateMachine` is true and the Humanoid is not `Dead`, `Physics`
or `Flying`, the following rules are applied after each worldstep in this
priority order. The first matching row wins; the table is a priority list,
not a set of independent rules.

| Priority | Condition | New state |
|:---------|:----------|:----------|
| 1 | `Health <= 0` | `Dead` (3.7.3) |
| 2 | `PlatformStand = true` | `PlatformStanding` |
| 3 | `Sit = true` or a valid `SeatPart` | `Seated` |
| 4 | Water sensor is true | `Swimming` |
| 5 | Climb sensor is true and the move direction points into the climbable surface | `Climbing` |
| 6 | Current state is `FallingDown` and its timer elapsed `3.0 s` | `GettingUp` |
| 7 | Current state is `Ragdoll` and its timer elapsed `1.0 s` | `GettingUp` |
| 8 | Current state is `GettingUp` and its timer elapsed `0.5 s` | `Running` if grounded, else `Freefall` |
| 9 | Current state is `FallingDown`, `Ragdoll` or `GettingUp` and its timer has not expired | unchanged |
| 10 | Current state is `Seated` but `Sit` is false and `SeatPart` is nil | `Running` if grounded, else `Freefall` |
| 11 | Grounded | `Running`, except that a current `Landed` state stays `Landed` until its `0.1 s` timer expires and a current `Jumping` state becomes `Landed` |
| 12 | Not grounded and current state is `Jumping` and (vertical velocity `<= 0` or timer `>= 0.3 s`) | `Freefall` |
| 13 | Not grounded and current state is one of `Running`, `Landed`, `GettingUp`, `Seated`, `PlatformStanding`, `Swimming`, `Climbing` | `Freefall` |
| 14 | Current state is `Freefall` or `Jumping` and the rule above does not fire | unchanged |

Additional details:

- `FallingDown`, `Ragdoll` and `GettingUp` ignore the ground/air rule until
  their timers expire.
- `Seated` is re-entered every worldstep while `Sit` is true or a valid seat
  remains; clearing both starts the exit in priority 9.
- `Swimming` is re-entered while the water sensor is true. When it becomes
  false, priority 10 or 12 selects `Running`/`Freefall`.
- `Climbing` is re-entered while the sensor is true and the input points into
  the surface. Releasing the input or leaving the surface starts priority 10
  or 12.
- `Flying`, `Physics` and `Dead` are sticky: no automatic rule leaves them.
- A jump request is handled before this table. It can move a `Running`,
  `Landed`, `Seated` or `Climbing` Humanoid to `Jumping` and apply its
  impulse. `PlatformStanding` consumes the request without jumping.
- `ChangeState` always wins over the automatic table for the worldstep on
  which it is called; the next evaluation can immediately override the state
  if the sensor conditions demand it.

#### 3.6.5 `ChangeState` rules

`Humanoid:ChangeState(state)` applies these rules in order:

| Input | Result |
|:------|:-------|
| `None`, `RunningNoPhysics`, `StrafingNoPhysics` | Ignored; no event, state unchanged. |
| A disabled state | Ignored; no event, state unchanged. |
| `PlatformStanding` | Treated as `Running`; the state becomes `Running` (or the next automatic state) and `PlatformStand` is not modified. |
| `Swimming` while the water sensor is false | The state becomes `GettingUp`; its timer starts. |
| `Climbing` with no climbable contact | The state becomes `Climbing` for one evaluation, then `Freefall` or `Running` by the automatic rules. |
| `Seated` | `Sit = true`; `SeatPart` remains whatever it was. If there is no seat, the character sits on the ground. |
| `Dead` | `Health` is set to 0 and the death sequence of 3.7.3 runs. |
| `Jumping` | Enters `Jumping`; no impulse is applied. The automatic rules end it as in 3.5.5. |
| `FallingDown`, `Ragdoll`, `GettingUp`, `Landed` | Enters the state and starts its timer. |
| Any other enabled state | Enters it and fires the event pair of 3.8.1. |
| The current state | No-op; no event. |

`ChangeState` does not pathfind, does not move the root and does not alter
`Jump`. The server/client permission rule is: on the server any Humanoid may
be changed; on a client only the local player's character with network
ownership may be changed, matching the public note [S1]. Replication policy is
in `net-replication.md`.

#### 3.6.6 `EvaluateStateMachine`

While `EvaluateStateMachine` is false:

- no velocity target, jump impulse, standing correction or autonomous
  rotation is applied;
- no floor, water, climb or seat sensor is consulted for state changes;
- no automatic transition of 3.6.4 runs; `GetState()` stays where it was
  unless a script calls `ChangeState`;
- `MoveDirection` still updates on `Move`, and `ChangeState` still fires the
  normal events and still respects enabled flags [S1];
- `Health` still clamps and a `Health` of 0 still runs the death sequence of
  3.7.3 (**Decision**: death is a health rule, not a locomotion transition;
  the public page's "no state transitions" sentence is read as excluding the
  locomotion machine).

Turning the flag back on does not replay missing transitions; the next
worldstep evaluates the current sensors.

#### 3.6.7 Sensors

The Humanoid consumes four sensor predicates from the physics/host layer.

| Sensor | True when |
|:-------|:----------|
| Floor | A downward probe of 3.5.6 hits a surface whose normal is within `MaxSlopeAngle` of `+Y` and whose top is within `StepHeight` of the floor line. |
| Water | The character's `Head` centre, or the root centre when there is no Head, is inside a Terrain water voxel. `WaterAt(point)` is supplied by the host; the physics spec excludes voxel simulation, so a place without water never enters `Swimming`. |
| Climb | A `TrussPart` or an explicitly climbable part is within `0.5` studs of the torso's front face and the horizontal move direction has a positive component into that face. **rustblox choice:** only `TrussPart` and parts carrying a `Climbable` boolean attribute are treated as ladders; plain-part ladders are an open question. |
| Seat | `SeatPart` is a non-nil `BasePart` that is still a descendant of the Workspace and is a `Seat` or `VehicleSeat`. The seat link is created when a character part touches an unoccupied seat and `Sit` is false, and removed when the Humanoid stands. |

The sensor results are cached per worldstep. `FloorMaterial` is updated from
the floor sensor. Sensor queries exclude the character itself.

#### 3.6.8 Timers

| Timer | Duration | Started | Effect |
|:------|:---------|:--------|:-------|
| `Jumping` | until vertical velocity `<= 0` or `0.3 s` | on the jump impulse or `ChangeState(Jumping)` | `Freefall` if airborne, `Landed` if grounded |
| `Landed` | `0.1 s` | on entering `Landed` | `Running` (or a new jump) |
| `GettingUp` | `0.5 s` | on entering `GettingUp` | `Running`/`Freefall` |
| `FallingDown` | `3.0 s` | on entering `FallingDown` | `GettingUp` |
| `Ragdoll` | `1.0 s` | on entering `Ragdoll` | `GettingUp` if enabled, otherwise stay |
| `MoveTo` | `8.0 s` | on every `MoveTo` call | stops the operation, `MoveToFinished(false)` |
| Spawn forcefield | `SpawnLocation.Duration` | on spawning at the spawn | destroys the ForceField |
| Respawn | `Players.RespawnTime` | on `Died` | removes the old character and loads a new one |

State timers use simulated time, not wall-clock time. A timer that expires
between two worldsteps is evaluated at the next worldstep.

### 3.7 Health, damage and death

#### 3.7.1 `Health` and `MaxHealth`

- `Health` is stored as a float and clamped to `[0, MaxHealth]` after every
  write and every `TakeDamage`.
- `MaxHealth` must be finite and `>= 0`. Writing it clamps the stored value,
  then clamps `Health` to the new ceiling. If the clamp lowers `Health` to 0,
  the death sequence starts.
- While the state is `Dead`, `Health` reads 0 and positive writes are
  ignored. The public page says a dead Humanoid's health is continually reset
  to 0 [S1]; rustblox makes this permanent for that Humanoid instance. A
  dead character is replaced by respawning, not revived by a health write.
- `HealthChanged` is enqueued after a real stored-value change. It is not
  fired when health increases from a value at or above `MaxHealth` to another
  value at or above `MaxHealth`; clamping to the same value is not a change.

#### 3.7.2 `TakeDamage` and `ForceField`

`Humanoid:TakeDamage(amount)` subtracts `amount` from `Health` and clamps.
A negative `amount` heals, up to `MaxHealth`. The call is ignored entirely
while the Humanoid is protected by a `ForceField`:

- a `ForceField` whose `Parent` is the same as the Humanoid's parent (the
  character model);
- a `ForceField` whose `Parent` is the Humanoid's `RootPart`;
- a `ForceField` whose `Parent` is an ancestor of the Humanoid other than the
  Workspace.

The protection applies to both positive and negative amounts. It does not
block a direct `Health` write. `ForceField.Visible` only controls the visual
effect. Explosions and weapons that call `TakeDamage` or check for a
`ForceField` follow the same rule; their own damage rules are out of scope.

#### 3.7.3 Death sequence

A Humanoid dies when `Health` becomes 0, when `ChangeState(Dead)` is called,
or when rig validation fails (3.3.3). The sequence is:

1. `Health` is set to 0 (if it was not already).
2. `HealthChanged(0)` is enqueued if the stored value changed.
3. The state becomes `Dead` if `Dead` is enabled; otherwise the Humanoid
   remains in its current state with health 0 and `Died` is not fired.
4. `Died` is enqueued **only if** the state actually became `Dead`, `Dead`
   is enabled, and the Humanoid is a descendant of the Workspace [S1].
5. If `BreakJointsOnDeath` is true, the character's joints are destroyed as
   in 3.7.4, and the internal server event `ServerBreakJoints` is fired.
6. Any active `MoveTo` is cancelled with `MoveToFinished(false)`.
7. If the character is a player's character, the removal timer of
   `Players.RespawnTime` starts. The old character is removed when it
   expires. If `Players.CharacterAutoLoads` is true, a new character is
   scheduled at the same point (3.10.4).

Death is idempotent: a second `TakeDamage` or health write on a dead
Humanoid does not fire `Died` again.

#### 3.7.4 `BreakJointsOnDeath` and `ClassicDeath`

When `BreakJointsOnDeath` is true, entering `Dead` destroys every joint
instance whose `Part0` and `Part1` are both descendants of the character
model, or whose `Parent` is a descendant of the character model and whose
`Part0`/`Part1` are character parts. The set is: `Motor6D`, `Weld`, `Snap`,
`Glue`, `WeldConstraint`, `HingeConstraint`, `BallSocketConstraint`,
`AnimationConstraint` and the other `JointInstance` subclasses. The
`HumanoidRootPart` remains parented and invisible; the body parts become
separate assemblies and fall under gravity. `RootJoint` is destroyed with the
rest.

When `BreakJointsOnDeath` is false, the joints remain and the character stays
one rigid assembly. The Humanoid stops applying forces, the animation
freezes, and the model falls as a single assembly. This is the rustblox
replacement for the original's ragdoll death; true per-limb ragdoll physics is
out of scope (open question 8).

`StarterPlayer.ClassicDeath` defaults to true. When false, a spawned player
character is forced to `BreakJointsOnDeath = false` and therefore uses the
jointed fall above [S4]. Otherwise `StarterPlayer.CharacterBreakJointsOnDeath`
supplies the default value.

#### 3.7.5 Revival and respawning

- A dead Humanoid instance is not revived by a health write. To revive a
  player, remove the character and load a new one (3.10).
- `Humanoid:ChangeState(non-Dead)` on a dead, still-parented Humanoid is
  allowed if `Dead` is enabled, but the automatic state machine will return
  it to `Dead` on the next worldstep while `Health` is 0. Health stays 0.
- The respawn timer belongs to the Player, not the Humanoid. Removing the
  Humanoid or the character stops it.

### 3.8 Events

#### 3.8.1 Signal ordering

Signals follow the deferred dispatch rules of `script-host.md`. Within the
Humanoid's queue, the enqueue order is:

1. `HealthChanged(health)` after a stored health change;
2. `StateChanged(old, new)` after a state change;
3. the outgoing state's dedicated event (`Jumping(false)`,
   `FreeFalling(false)`, `FallingDown(false)`, `GettingUp(false)`,
   `Ragdoll(false)`, `Seated(false, nil)`, `PlatformStanding(false)`);
4. the incoming state's dedicated event (`Jumping(true)`,
   `FreeFalling(true)`, `FallingDown(true)`, `GettingUp(true)`,
   `Ragdoll(true)`, `Seated(true, seat)`, `PlatformStanding(true)`);
5. `Died()` after the `Dead` state change and `HealthChanged(0)`;
6. `Running(speed)`, `Swimming(speed)` or `Climbing(speed)` when the reported
   speed for that activity changes;
7. `MoveToFinished(reached)` when the operation ends;
8. `StateEnabledChanged(state, enabled)` after a real flag change;
9. `AnimationPlayed(track)` for a script-created AnimationTrack;
10. `ApplyDescriptionFinished(description)` after an apply.

The property value changes at the step or call that causes it; only the
signal delivery is deferred.

#### 3.8.2 Event table

| Event | Parameters | Fires when |
|:------|:-----------|:-----------|
| `AnimationPlayed` | `AnimationTrack` | An `AnimationTrack` loaded from an `Animation` instance starts. The native procedural poses do not create tracks, so they do not fire this event (open question 12). |
| `ApplyDescriptionFinished` | `HumanoidDescription` | An `ApplyDescriptionAsync`/`ApplyDescriptionResetAsync` call finishes. |
| `Climbing` | `speed: float` | The reported climb speed changes. Entry speed is `0.70 · WalkSpeed`; exit reports 0. |
| `CustomStatusAdded` | `status: string` | `AddCustomStatus` created a new status. |
| `CustomStatusRemoved` | `status: string` | `RemoveCustomStatus` removed an existing status. |
| `Died` | none | The Humanoid enters `Dead`, `Dead` is enabled and the Humanoid is a Workspace descendant. |
| `EmoteTriggered` | `success: bool, animationTrack: AnimationTrack?` | A `PlayEmote` attempt finishes; rustblox reports failure for asset-only emotes. |
| `FallingDown` | `active: bool` | Entry/exit of `FallingDown`. |
| `FreeFalling` | `active: bool` | Entry/exit of `Freefall`. |
| `GettingUp` | `active: bool` | Entry/exit of `GettingUp`. |
| `HealthChanged` | `health: float` | A real stored health change. |
| `Jumping` | `active: bool` | Entry/exit of `Jumping`. |
| `MoveToFinished` | `reached: bool` | A `MoveTo` operation ends; `true` only on the 1-stud reach test. |
| `PlatformStanding` | `active: bool` | Entry/exit of `PlatformStanding`. |
| `Ragdoll` | `active: bool` | Entry/exit of `Ragdoll`. |
| `Running` | `speed: float` | The reported ground speed changes; 0 when the Humanoid stops running. |
| `Seated` | `active: bool, currentSeatPart: BasePart?` | Entry reports the seat (or `nil` for ground sitting); exit reports `(false, nil)`. |
| `StateChanged` | `old: HumanoidStateType, new: HumanoidStateType` | Any real state change, including manual `ChangeState`. |
| `StateEnabledChanged` | `state: HumanoidStateType, isEnabled: bool` | A `SetStateEnabled` change. |
| `StatusAdded` | `status: Status` | `AddStatus` added a status. |
| `StatusRemoved` | `status: Status` | `RemoveStatus` removed a status. |
| `Swimming` | `speed: float` | The reported swim speed changes. Entry speed is `0.875 · WalkSpeed`; exit reports 0. |
| `Touched` | `touchingPart: BasePart, humanoidPart: BasePart` | A new contact begins between a character part and a non-character part, respecting `CanTouch`; no self contacts, no `TouchEnded` counterpart. |

The reported speed for `Running` is the actual horizontal speed of the root
assembly (not `GetMoveVelocity`), so pushing against a wall reports 0. A
change smaller than `0.01` studs/s does not fire a new event. `Swimming` and
`Climbing` use their effective speeds; rustblox reports 0 on exit even though
the public page warns that the original does not always do so.

#### 3.8.3 Status bookkeeping

The deprecated status library is observable through a `Folder` named
`Status` under the Humanoid, containing one `BoolValue` per status:

- `AddStatus(status = Poison)` creates `Status/<EnumName>` and returns true;
  an existing entry returns false with no event.
- `HasStatus(status)` and `GetStatuses()` read the folder.
- `RemoveStatus(status)` removes the entry and returns true when present.
- `AddCustomStatus(name)` / `HasCustomStatus(name)` /
  `RemoveCustomStatus(name)` do the same with an arbitrary string and fire
  the custom events.
- `Poison` is 0 and `Confusion` is 1. The statuses have no effect on health,
  movement or damage; they exist only for script compatibility.

#### 3.8.4 Internal and non-scriptable events

`ServerApplyDescription`, `ServerBreakJoints`, `ServerEquipTool`,
`ServerResetCharacter`, `ClusterCompositionFinished` and the
`PlayerCharacterLoaded`-style replication events are server/internal
plumbing. They are not part of the public contract of this spec. The public
`AnimationPlayed` and `ApplyDescriptionFinished` are covered above.

### 3.9 `HumanoidDescription`

#### 3.9.1 Fields

A `HumanoidDescription` stores appearance data. The field set and types are
from `T1`; the meanings are from `S1`/`S3`, re-expressed here.

| Field | Type | New-instance default | Effect when applied |
|:------|:-----|:---------------------|:--------------------|
| `BodyTypeScale` | `float` | `0.3` | Clamped to `[0,1]`. R15 body-shape interpolation; no geometric effect on R6. |
| `DepthScale` | `float` | `1` | R15 depth multiplier; no geometric effect on R6. |
| `HeadScale` | `float` | `1` | Head-size multiplier; on R6 no geometric effect. |
| `HeightScale` | `float` | `1` | R15 height multiplier; no geometric effect on R6. |
| `ProportionScale` | `float` | `1` | Clamped to `[0,1]`; R15 only, and only when `BodyTypeScale > 0`. The dump records `1`; the older mirror lists `0`. |
| `WidthScale` | `float` | `1` | R15 width multiplier; no geometric effect on R6. |
| `Head`, `Torso`, `LeftArm`, `RightArm`, `LeftLeg`, `RightLeg` | `int64` | `0` | Opaque body-part asset IDs. Stored and reported; never fetched. |
| `HeadColor`, `TorsoColor`, `LeftArmColor`, `RightArmColor`, `LeftLegColor`, `RightLegColor` | `Color3` | `(0,0,0)` | Body-part colours. 3.9.3. |
| `Shirt`, `Pants`, `GraphicTShirt` | `int64` | `0` | Opaque clothing asset IDs; stored, not fetched, no visual effect. |
| `Face` | `int64` | `0` | Opaque face asset ID; stored, not fetched, no decal. |
| `HairAccessory`, `HatAccessory`, `BackAccessory`, `FrontAccessory`, `WaistAccessory`, `NeckAccessory`, `ShouldersAccessory`, `FaceAccessory` | `string` | `""` | Comma-separated rigid-accessory asset IDs; stored, not fetched. |
| `AccessoryBlob` | `string` | `""` | JSON array of layered-accessory records; stored, not applied. Not scriptable. |
| `WalkAnimation`, `RunAnimation`, `JumpAnimation`, `FallAnimation`, `ClimbAnimation`, `IdleAnimation`, `SwimAnimation`, `MoodAnimation` | `int64` | `0` | Animation asset IDs; stored, not fetched and not played by the native animator. |
| `EmotesDataInternal`, `EquippedEmotesDataInternal` | `string` | `""` | Serialized emote dictionaries behind the emote methods. Hidden. |
| `StaticFacialAnimation` | `bool` | `false` | Stored; rustblox has no facial animation, so no effect. |
| `UseAvatarSettings` | `bool` | `false` | Stored; rustblox has no platform avatar settings, so no effect. |
| `ResetIncludesBodyParts` | `bool` | `false` | Hidden; exposed for serialization only. |
| `NumberEmotesLoaded` | `int` | `0` | Hidden read-only count of non-empty emote names. |

The default scale values (`0.3, 1, 1, 1, 1, 1` in property order
`BodyTypeScale`, `DepthScale`, `HeightScale`, `ProportionScale`,
`WidthScale`, `HeadScale`) come from the 0.750 dump (`T1`); the reference
mirror `C9` lists `ProportionScale = 0`. They are the canonical values of this
spec, and 3.9.4 and 3.15.3 keep the distinction between stored and applied
scales.

#### 3.9.2 Applying a description

- `Humanoid:ApplyDescription(description, assetTypeVerification?)` and
  `ApplyDescriptionAsync` are the same operation; the async spelling is the
  current one and the non-async spelling is a deprecated alias. Both yield
  until the application completes.
- The argument may not be `nil`; a `nil` argument raises an error.
- The Humanoid caches a **copy** of the description, not the instance.
  `GetAppliedDescription()` returns another copy of that cached data, or
  `nil` before the first apply (**Decision**; the public page does not state
  the pre-apply result).
- `ApplyDescription` is allowed to assume the character has not been edited
  outside the description system. `ApplyDescriptionReset` (and its async
  spelling) first restores the character's parts to the rig's original
  appearance and then applies the description; it always produces the same
  result regardless of earlier edits.
- On success, `ApplyDescriptionFinished(description)` is enqueued. The event
  fires on the server and replicates to clients as an ordinary server event.
- `Humanoid:GetAppliedDescription()` returns a new `HumanoidDescription`
  instance containing the cached fields. Editing it does not change the
  Humanoid.

`Player:LoadCharacterWithHumanoidDescription(description)` (and async)
builds the character, applies the description before the character is
parented at the spawn, and then follows the normal lifecycle of 3.10.3.

#### 3.9.3 Colours and scales

Colours are applied to the named parts:

| Description field | R6 parts | R15 parts |
|:------------------|:---------|:----------|
| `HeadColor` | `Head` | `Head` |
| `TorsoColor` | `Torso` | `UpperTorso`, `LowerTorso` |
| `LeftArmColor` | `Left Arm` | `LeftUpperArm`, `LeftLowerArm`, `LeftHand` |
| `RightArmColor` | `Right Arm` | `RightUpperArm`, `RightLowerArm`, `RightHand` |
| `LeftLegColor` | `Left Leg` | `LeftUpperLeg`, `LeftLowerLeg`, `LeftFoot` |
| `RightLegColor` | `Right Leg` | `RightUpperLeg`, `RightLowerLeg`, `RightFoot` |

Each write sets the part's `Color` (`Color3`) to the given value and its
`BrickColor` to the palette entry nearest that RGB. A part not named by the
description keeps its current colour.

Scales:

- On R6, the six scale fields are stored and returned but do not change any
  part size or joint offset. This matches the public statement that scales do
  not affect R6 body types [S3].
- On R15, while `AutomaticScalingEnabled` is true, `HeightScale`,
  `WidthScale`, `DepthScale` and `HeadScale` multiply the corresponding
  part dimensions and joint offsets. `HeadScale` applies to `Head` and its
  attachments in all three axes. The exact R15 proportion curves for
  `BodyTypeScale` and `ProportionScale` are **rustblox choice:** they are
  stored and reported but do not change geometry in this version; see open
  question 14.
- Applying a description also writes the six scale `NumberValue`s under the
  Humanoid (`BodyDepthScale`, `BodyHeightScale`, `BodyWidthScale`,
  `BodyTypeScale`, `BodyProportionScale`, `HeadScale`). Changing one of
  those values directly has the same geometric effect when
  `AutomaticScalingEnabled` is true.

#### 3.9.4 Asset IDs and avatar content

**Decision (2026-12-12, owner).** `rbx-assets` may fetch public content from
Roblox's asset delivery service at runtime. Fetched content never enters git,
test fixtures or a release bundle; the cache directory is gitignored. See
3.15 for the avatar pipeline that consumes the IDs.

- Body-part, face, clothing, accessory and animation IDs are typed
  (`int64` or comma-separated decimal list) and stored on the description.
- Applying a description resolves the body-part and face IDs through the
  content backend when one is installed and the asset is public. A missing
  backend, a fetch failure or a restricted asset leaves the rig's own
  geometry and the ID fields intact: the operation is best effort.
- The default character is built from the runtime `content-avatar` package
  when available and from the built-in primitive rig otherwise (3.15.2).
- An `Accessory` instance that a place itself supplies can always be attached
  by `AddAccessory`; that is place content and needs no fetch.

#### 3.9.5 Accessories and emotes

Accessory bookkeeping:

- `HumanoidDescription:GetAccessories(includeRigidAccessories)` returns an
  array of tables. Each entry has `AssetId: int64`,
  `AccessoryType: AccessoryType`, `IsLayered: bool`, `Order: int`,
  `Puffiness: float`; rigid entries from the comma-separated properties are
  included only when the flag is true.
- `HumanoidDescription:SetAccessories(accessories, includeRigidAccessories)`
  replaces the stored records. Entries with an `Order` field are layered;
  entries without one are rigid and are written back to the matching
  accessory string property.
- `Humanoid:AddAccessory(accessory)` parents the accessory to the character
  model. It searches the accessory's `Handle` for an `Attachment` whose
  `Name` matches an attachment on a character part, then creates a `Weld`
  that makes the two attachments coincide. If no match exists, the
  accessory stays parented but unattached. `Humanoid:GetAccessories()`
  returns the actual `Accessory` instances under the model, attached or not.
  `Humanoid:RemoveAccessories()` destroys all of them.
  `Humanoid:BuildRigFromAttachments()` rebuilds the welds from the attachment
  names.

Emote bookkeeping:

- `HumanoidDescription:GetEmotes()` returns a dictionary
  `name -> array of asset IDs`. `SetEmotes(dictionary)` replaces it and fires
  `EmotesChanged`. `AddEmote(name, id)` appends an ID, allowing several IDs
  under one name; adding the same ID again fires `EmotesChanged` but does not
  duplicate the stored ID. `RemoveEmote(name)` removes every ID under that
  name and fires `EmotesChanged` only if something existed.
- `HumanoidDescription:GetEquippedEmotes()` returns an array of
  `{Slot: int, Name: string}`, one-based and ordered by slot.
  `SetEquippedEmotes(array)` accepts either an array of names or an array of
  `{Slot, Name}` tables, fills unused slots with `nil`/empty, and fires
  `EquippedEmotesChanged`.
- `Humanoid:PlayEmote(name)` returns false and fires
  `EmoteTriggered(false, nil)` when the emote has only asset IDs. An emote
  backed by a place-supplied playable `Animation` can succeed.
- `Humanoid:PlayEmoteAndGetAnimTrackById(id)` returns the playing track and
  a boolean success, or an empty result when the ID is not resolvable.

#### 3.9.6 Description versus the default rig

A fresh default character does not start with a `HumanoidDescription`. Its
colours and sizes are the constants of 3.4.1. The first
`ApplyDescriptionAsync` replaces the named colours and sets the cached
description; `GetAppliedDescription()` is `nil` before that. A
`HumanoidDescription` with the default black colour fields therefore paints
the character black; this is the literal application of the defaults and is
listed in open question 13.

A player character built from an avatar document starts *with* an applied
description: the joining player's document is converted into the same fields
and applied before the model is parented (3.15.5). `GetAppliedDescription()`
therefore returns those fields, not `nil`.

### 3.15 Real avatar loading

#### 3.15.1 Avatar documents

`Players:GetHumanoidDescriptionFromUserId(userId)` and its `Async` spelling
fetch the public avatar documents and return a new `HumanoidDescription`
instance:

- `v2/avatar/users/{id}/avatar` carries `scales`
  (`bodyType`, `head`, `height`, `proportion`, `depth`, `width`),
  `playerAvatarType` (`"R15"` or `"R6"`), `bodyColor3s` (six `RRGGBB`
  strings), `assets` (`id`, `name`, `assetType.id`/`name`),
  `defaultShirtApplied`, `defaultPantsApplied` and `emotes`
  (`name`, `assetId`, `position`).
- `v1/users/{id}/avatar` carries the `bodyColors` BrickColor ids. It is
  requested after the v2 document; a failure is not fatal.

`assetType.id` maps to the description fields:

| Asset type id | Field |
|:--------------|:------|
| 17 `Head`, 79 `DynamicHead` | `Head` |
| 27 `Torso` | `Torso` |
| 29 `LeftArm`, 28 `RightArm`, 30 `LeftLeg`, 31 `RightLeg` | the matching limb id |
| 18 `Face` | `Face` |
| 11 `Shirt`, 12 `Pants`, 2 `TShirt` | `Shirt`, `Pants`, `GraphicTShirt` |
| 41 `HairAccessory`, 8 `Hat`, 46 `Back`, 45 `Front`, 47 `Waist`, 43 `Neck`, 44 `Shoulder`, 42/57/58/76/77 other accessories | the matching accessory list |
| 55 `WalkAnimation`, 53 `Run`, 52 `Jump`, 50 `Fall`, 48 `Climb`, 51 `Idle`, 54 `Swim`, 78 `Mood` | the matching animation id |

`emotes` fills `EmotesDataInternal` and `EquippedEmotesDataInternal` with the
same records the emote methods return.

`Players:GetCharacterAppearanceInfoAsync(userId)` returns the documented
dictionary built from the same documents: `assets` (array of
`{id, assetType = {name, id}, name}`), `bodyColors` (BrickColor ids),
`bodyColor3s` (hex strings), `defaultShirtApplied`, `defaultPantsApplied`,
`emotes` (`{name, assetId, position}`), `playerAvatarType` and `scales`
(`bodyType`, `head`, `height`, `proportion`, `depth`, `width`).

Both methods yield in the official engine. rustblox performs the request
synchronously and returns the result in the same call; a failure raises an
error, as the public pages require.

#### 3.15.2 Rigs

The R15 rig is `rbxasset://avatar/characterR15.rbxm` and the R6 rig is
`rbxasset://avatar/character.rbxm`, read from the runtime `content-avatar`
package. The R15 template is a 15-part `MeshPart` body with the standard
`*RigAttachment` sockets and fifteen `Motor6D`s; the R6 template is the seven
classic parts with accessory sockets, authored facing `+Z`, and rustblox
rotates the whole model by 180 degrees so the engine's `-Z` facing convention
holds.

With no package (offline, or fetching disabled) the engine builds the same
topology from primitives: 16 R15 parts (including `HumanoidRootPart`), the
fifteen standard joints derived from the recorded rest pose, and the same
attachment names; the R6 fallback is the seven classic parts with the six
`RootJoint`/`Neck`/shoulder/hip joints.

Body-part asset IDs replace the matching rig parts: `MeshId`, `TextureID`,
`Size` and the part's attachments are copied from the asset model, then every
joint is rebuilt from the `*RigAttachment` pairs (`Root`, `Waist`, `Neck`,
the three joints per arm and per leg). A `Head` asset may be a `SpecialMesh`
container (a dynamic head): its mesh, texture and attachment positions are
applied to the head's `SpecialMesh`. A body package that cannot be fetched
leaves the base rig in place.

#### 3.15.3 Scales

Applying a description writes the six scale `NumberValue`s under the
Humanoid. On R15 with `AutomaticScalingEnabled`, `HeightScale`, `WidthScale`
and `DepthScale` multiply the `Y`, `X` and `Z` of every body part except the
root and head, and `HeadScale` multiplies the head uniformly. Attachment
positions and joint `C0`/`C1` translations scale with their part, then the
joint chain is re-laid from the root, so the rig stays connected.

The base values come from the rig's recorded `OriginalSize`/`OriginalPosition`
values, which are created on first use. Re-applying a description is
therefore idempotent. `BodyTypeScale` and `ProportionScale` are stored and
reported but do not change geometry (open question 14). R6 has no geometric
scaling.

#### 3.15.4 Colours, face, clothing and accessories

- `HeadColor`, `TorsoColor`, `LeftArmColor`, `RightArmColor`,
  `LeftLegColor` and `RightLegColor` set `Color` and the nearest
  `BrickColor` on the corresponding R6 part or R15 part group. The original
  colour is recorded once for `ApplyDescriptionReset`.
- The head's `face` `Decal` gets the description's `Face` asset
  (`rbxassetid://…`) or the classic `rbxasset://textures/face.png` when the
  field is zero.
- Each non-zero clothing id creates a `Shirt`, `Pants` or `ShirtGraphic`
  instance under the character. The descriptor's atlas content is loaded from
  the asset model when possible.
- A description apply destroys and re-adds the character's `Accessory`
  instances from the rigid accessory lists. Each accessory is welded to the
  first same-named attachment on a character part and reports its
  `AccessoryType`.

2D clothing is drawn as follows:

- **R15.** The `compositing/R15Composit{Torso,LeftArm,RightArm}Base.mesh`
  unwraps and the shirt/pants atlases are composited on the CPU into a
  texture per part group (torso, left arm, right arm). Legs reuse the arm
  unwrap with the leg strips of the atlas (a 0.494 `u` shift). Unclothed
  pixels keep the part's body colour; a `ShirtGraphic` adds the torso-front
  T-shirt quad. The textures are cached on the model and invalidated by a
  signature of the atlases and group colours.
- **R6.** Each block face draws one overlay per layer from the classic atlas
  rectangles: pants first, the shirt over them and the T-shirt last, with a
  small depth separation. The rectangles are the front, back, top, bottom and
  side regions of the classic templates; the left side of the atlas holds the
  character's right limbs and vice versa.
- The renderer draws decals as thin, alpha-blended surface overlays: the
  texture alpha composites over the part (the classic face is a black
  smiley on a transparent background). `Decal.Transparency`, `Color3`,
  `ZIndex` and the UV transform still apply.

Layered clothing is out of scope: `AccessoryBlob` is stored and returned by
the description methods but never rendered.

#### 3.15.5 Spawning and model creation

- `Players:CreateHumanoidModelFromDescription(description, rigType)` builds a
  detached model with the requested rig and the description applied.
  `CreateHumanoidModelFromUserId(userId)` fetches the user's document and uses
  its `playerAvatarType` for the rig.
- `Player:LoadCharacterWithHumanoidDescription(description)` stores the
  description, then runs the normal load; the character is built from the
  description (its rig defaults to R15 unless the player's document was
  fetched, which supplies the rig type) and the description is applied before
  the model is parented.
- A spawned player character uses the joining player's document when the host
  nominated that player's public user id (`--user-id`, or the id from the
  authenticated session). Every other in-process player is a local stand-in:
  it keeps the built-in default rig, so an offline session never fetches an
  unrelated public user. A `StarterCharacter` replaces the avatar entirely.
- The avatar cache is `<asset-cache-dir>/avatar-api/v1/users/<id>.json`, with
  a 24 hour freshness window. A cached document is used when fetching is
  disabled; the network is only contacted when the document is stale and
  fetching is enabled. Restricted content is a typed failure, never retried.

### 3.10 Character lifecycle

#### 3.10.1 `Players` configuration

| Property | Default | Behaviour |
|:---------|:--------|:----------|
| `CharacterAutoLoads` | `true` | When true, a character is loaded when a player joins and after death. When false, no character is loaded until `LoadCharacterAsync` is called explicitly [S4]. |
| `RespawnTime` | `5.0` | Simulated seconds between death and removal of the old character; with auto-loads, the new character is loaded at the same point [S4][S9]. Negative values clamp to 0. |
| `MaxPlayers` | `12` | Capacity check; joining beyond it is rejected before any character work. Not otherwise relevant. |
| `UseStrafingAnimations` | `false` | Selects strafing locomotion poses for R15 when true. The native R6 animator ignores it. |

Changing `CharacterAutoLoads` to true does not retroactively load characters
for players who are already connected without one; it affects joins and
deaths from that point (**Decision**). Changing it to false does not remove an
existing character.

#### 3.10.2 Initial load

`PlayerAdded` fires first. If `CharacterAutoLoads` is true, the server starts
the load on the same server tick; if false, it does nothing until a script
calls `LoadCharacterAsync`.

The player starts with `Player.Character = nil`. `LoadCharacterAsync` is
server-only, yields until the character is built, and is the current spelling;
`LoadCharacter` is the deprecated alias with the same behaviour. Both remove
the old character, clear the player's `Backpack` and `PlayerGui`, build the
new model, and place it at the spawn.

#### 3.10.3 `LoadCharacter` event order

For a call to `LoadCharacter`/`LoadCharacterAsync`:

1. If an old character exists: `CharacterRemoving(old)` is enqueued.
2. The old character's `Parent` is set to `nil` and `Player.Character` is
   replaced.
3. The new `Model` is built but is not yet parented to the Workspace.
4. `CharacterAdded(new)` is enqueued. Inside its handlers
   `Player.Character == new` and `new.Parent == nil` [S4].
5. `Changed("Character")` is enqueued on the Player.
6. Appearance initialises: the `HumanoidDescription` is applied (if one was
   supplied) and the rig is validated. `CharacterAppearanceLoaded(new)` is
   enqueued.
7. `new.Parent = Workspace` (**Decision:** this is the parent change that
   makes the character visible to the world; it happens after the appearance
   event).
8. The model is placed at the chosen spawn by 3.11.3; the state starts as
   `Freefall` if the placement is above the floor.
9. Scripts cloned from `StarterCharacterScripts` (into the character) and
   `StarterPlayerScripts` (into `Player.PlayerScripts`) run as their host
   rules allow.

If `LoadCharacterAsync` is called again before the previous character's
`CharacterAppearanceLoaded` has been delivered, the previous step is
discarded for the replaced character; the server does not interleave two
characters for one player.

#### 3.10.4 Death and respawn

When a player's Humanoid dies (3.7.3), whether or not `Died` reached a
listener:

- if `Players.CharacterAutoLoads` is true, the server schedules a respawn at
  the current simulated time plus `Players.RespawnTime`;
- if it is false, no new character is scheduled; the old character is still
  removed at the same delay (**Decision**; the public guide says the server
  removes the character after `RespawnTime` [S9]).

At the scheduled time, in one server tick:

1. `CharacterRemoving(old)` is enqueued.
2. `old.Parent = nil`; `Player.Character = nil`.
3. If auto-loading is enabled, `LoadCharacterAsync` runs and follows
   `CharacterAdded`/parent/appearance/spawn.
4. If auto-loading is disabled, the player stays character-less until a
   script calls `LoadCharacterAsync`.

`RespawnTime = 0` schedules the work for the next server tick, not the
current call stack. A dead character's parts can be destroyed by the fall
plane or a script before the timer; if the character model is gone,
`CharacterRemoving` still fires once and the load proceeds.

#### 3.10.5 Removal without death

Setting `Player.Character = nil` removes the current character. (The engine
also has an internal `RemoveCharacter` entry, but it is LocalUserSecurity and
not part of the script API.) The effect is:

1. `CharacterRemoving(old)` is enqueued if a character was assigned.
2. The model's `Parent` is set to `nil`.
3. `Player.Character` becomes `nil`.

No respawn timer is created. A later `LoadCharacterAsync` starts a normal
load. Assigning a new `Player.Character` follows the same order and fires
`CharacterAdded(new)` after the assignment (3.10.3 steps 1-4) without moving
the model to a spawn.

#### 3.10.6 `Player.Character` assignment

- Writing a non-nil `Model` sets the property, removes/`CharacterRemoving`s
  the old character, and fires `CharacterAdded(new)`.
- Writing `nil` removes the old character and clears the property.
- The engine does not require the assigned model to contain a `Humanoid`; a
  model without one simply has no Humanoid behaviour and the camera subject
  remains whatever it was.
- `Player.Character` is not replicated as an ordinary property; the server's
  character model replicates as an instance and the client resolves its
  `Character` reference. Replication is in `net-replication.md`.

#### 3.10.7 `StarterCharacter` and `StarterHumanoid`

- `StarterPlayer.StarterCharacter` is the `Model` child of `StarterPlayer`
  whose `Name` is exactly `StarterCharacter`. If present, every player load
  clones it (with its joints and `Humanoid`) instead of using 3.4. The clone
  is renamed to the player's `Name`.
- If the clone has no `Humanoid`, the load fails with a warning and
  `CharacterAdded` is not fired.
- `StarterPlayer.StarterHumanoid` is a `Humanoid` child of `StarterPlayer`.
  Serializable properties from 3.2.1 are copied to the new Humanoid before
  the spawn placement. `Health` starts at the copied `MaxHealth`; runtime
  fields (`MoveDirection`, `FloorMaterial`, `RootPart`, `SeatPart`,
  `WalkToPoint`, `WalkToPart`) are not copied.
- A `StarterCharacter` model's own `Humanoid` values win over
  `StarterHumanoid` except for properties that `StarterHumanoid` explicitly
  set; the exact merge is an open question (open question 17).

#### 3.10.8 Player leaving

`Players.PlayerRemoving` fires first. The player's character, if any, is
removed with `CharacterRemoving`, its `Parent` is set to `nil`, and
`Player.Character` becomes `nil`. The Player instance is then parented to
`nil`. The server does not create a respawn timer.

### 3.11 Spawning

#### 3.11.1 `SpawnLocation` properties

`SpawnLocation` is a `Part` subclass. Its own properties are:

| Property | Type | Default | Behaviour |
|:---------|:-----|:--------|:----------|
| `AllowTeamChangeOnTouch` | `bool` | `false` | A character touching an enabled spawn changes its player's team colour/neutral flag to the spawn's. 3.11.5. |
| `Duration` | `int` | `10` | Spawn forcefield lifetime in seconds; 0 means no forcefield. Negative clamps to 0. |
| `Enabled` | `bool` | `true` | False excludes the spawn from selection and disables the team-change-on-touch behaviour. |
| `Neutral` | `bool` | `true` | True lets any player use the spawn; false restricts it to players whose `TeamColor` equals the spawn's. |
| `TeamColor` | `BrickColor` | `White` | The team colour of the spawn. Only meaningful when `Neutral` is false or team-change-on-touch is used. |

The default `Part` geometry and material are the ordinary `Part` defaults; a
new `SpawnLocation` has size `(5,1,5)` in the canonical inserted form
(**Decision**; the property pages do not state the default size).

#### 3.11.2 Candidate selection

At respawn/load time:

1. Build the candidate set: every `SpawnLocation` descendant of the
   Workspace with `Enabled = true`.
2. If `Player.RespawnLocation` is non-nil, is in the Workspace, is enabled,
   and is neutral or matches the player's `TeamColor`, use it.
3. Otherwise keep the candidates that are neutral or whose `TeamColor`
   equals `Player.TeamColor`.
4. If at least one candidate remains, choose one uniformly at random. The
   random source is the host RNG; tests can inject a deterministic source.
   For a uniform draw `u ∈ [0,1)` over an ordered candidate array of length
   `n`, the index is `floor(u · n)`.
5. If no candidate remains, place the root directly at `(0,100,0)` with
   identity yaw, with no spawn drop or forcefield (**Decision**; the public
   pages do not define a no-spawn fallback). The character starts in
   `Freefall` and falls from there.

`Player.RespawnLocation` is not cleared when it becomes invalid; the
selection falls back per call. `TeamColor` matching uses the BrickColor
value, not the Team instance. A player whose `TeamColor` matches no spawn is
not automatically neutral; it simply cannot use non-neutral spawns.

#### 3.11.3 Spawn placement

Let the chosen `SpawnLocation` have `CFrame = S`, size `(sx, sy, sz)` and
top-face centre `top = S.Position + S.UpVector · (sy/2)`.

- **Horizontal spread (rustblox choice):** draw `dx` uniformly from
  `[-sx/4, +sx/4]` and `dz` uniformly from `[-sz/4, +sz/4]`, in the spawn's
  local X/Z axes. The spawn point is `top + S.RightVector·dx +
  S.LookVector·dz`. The spread is therefore the central half of the top
  face. A `1×1×1` spawn has no spread; a `5×1×5` spawn spreads over
  `[-1.25,1.25]` on each axis.
- **Height:** the root centre starts at `top.Y + root_centre_height + 0.5`
  studs. The extra 0.5 stud gives the visible spawn drop; the character is
  initially in `Freefall` and lands after 17 worldsteps at 240 Hz (S1 in
  4.5).
- **Orientation:** flatten `S.LookVector` to the `XZ` plane. If its length
  is non-zero, the character's yaw is the yaw whose `-Z` axis equals that
  flattened direction. If the spawn is exactly vertical, use the flattened
  `S.RightVector` instead. The character therefore faces the spawn's front
  [C4]. Pitch and roll of the spawn are not copied.
- The model's `HumanoidRootPart.CFrame` is set to the placement CFrame;
  the other parts follow through the joints. `Model:GetPivot()` follows the
  `Head` on R6 (3.3.4), so the engine must set the root, not the pivot, for
  this placement.

#### 3.11.4 Spawn forcefield

When a character spawns at a `SpawnLocation` with `Duration > 0`, the server
creates a `ForceField` named `ForceField`, parented to the character model,
with `Visible = true`, and assigns it a lifetime of `Duration` simulated
seconds. It is destroyed when the lifetime expires. The damage protection is
3.7.2. With `Duration = 0` no `ForceField` instance is created at all, so
`ChildAdded`/`DescendantAdded` do not see one [S4]. A spawn at the fallback
point has no forcefield.

#### 3.11.5 Team changes on touch

`SpawnLocation.AllowTeamChangeOnTouch` (only when `Enabled` is true) makes a
character part touching the spawn change its player:

- `Player.TeamColor = spawn.TeamColor`;
- `Player.Neutral = spawn.Neutral`;
- `Player.Team` becomes the `Team` whose `TeamColor` equals the spawn's, or
  `nil` if there is none.

The touch is an ordinary `Touched` contact (3.8.2) and does not by itself
respawn the player. Repeated touches while the player is already on that
team do not change anything. The change is server-authoritative.

#### 3.11.6 Teams

- A player joining is assigned to the `Team` with `AutoAssignable = true`
  that has the fewest current players; ties are broken by the order of the
  `Teams` children (**Decision**). If none exists, `Player.Neutral = true`.
- Setting `Player.Team` sets `Player.TeamColor` to the team's colour and
  fires `Team.PlayerAdded`/`PlayerRemoved` on the old/new teams.
- Setting `Player.TeamColor` selects the `Team` with that colour, or leaves
  `Player.Team = nil` when no team matches [S12].
- `Player.Neutral = true` disassociates the player from team membership for
  display purposes but does not change `Team` or `TeamColor` [S12].
- Team-coloured names/health bars are a display rule (3.2.4), not a
  simulation rule.

### 3.12 Default player camera

The default camera is a client-side controller. It is **rustblox choice**:
the formulas, sensitivities and clamps below are ours, built from the public
descriptions of the classic third-person camera [S7][S10] and the
`CameraType.Custom` formula of `rendering.md` §3.3.5. This is the native
controller used by a headless session and by a windowed client whose
`StarterPlayer.CreateDefaultPlayerModule` is `false`. A windowed client with
the default setting runs the Luau `PlayerModule` instead; its script-visible
surface and the parts of this section it mirrors are in
`docs/spec/client-app.md`.

#### 3.12.1 Installation and state

On a client with a `LocalPlayer`:

- ensure `Workspace.CurrentCamera` is a `Camera`;
- set `CameraType = Custom` and `CameraSubject = local Humanoid` when the
  local character spawns;
- leave `FieldOfView = 70`, `FieldOfViewMode = Vertical` and
  `NearPlaneZ = -0.5` at their `rendering.md` defaults; the default
  controller does not change the projection;
- keep controller state:

| State | Initial value | Clamp |
|:------|:--------------|:------|
| `yaw` | the character's yaw at spawn | unbounded radians |
| `pitch` | `0` | `[-80°, +80°]` |
| `distance` | `12.5` [C5] | `[Player.CameraMinZoomDistance, Player.CameraMaxZoomDistance]`, defaults `[0.5, 128]` |
| `mouse_locked` | `false` | toggle |
| `first_person` | `false` | derived from distance/mode |
| `mode` | `Classic` | `Classic` or `LockFirstPerson` from `Player.CameraMode` |

If `Player.CameraMinZoomDistance > Player.CameraMaxZoomDistance`, the min is
clamped down to the max; if a write would make the max below the min, the max
is clamped up to the min, matching the public adjustment rule [S4]. The
controller re-clamps its distance on every write to either bound.

#### 3.12.2 Per-frame update

After the Humanoid phase and before the render step (the host may update in
the render step using the latest Humanoid pose), the controller computes:

```text
S = Humanoid.RootPart.CFrame                         -- subject pivot
head_offset = Head.Position - S.Position             -- (0,1.5,0) on the default rig
camera_offset = head_offset + S:VectorToWorldSpace(Humanoid.CameraOffset)
focus = S.Position + camera_offset
D = ( sin(yaw)·cos(pitch), sin(pitch), cos(yaw)·cos(pitch) )
position = focus + D · distance
Camera.CFrame = CFrame.lookAt(position, focus, +Y)
Camera.Focus = CFrame.new(focus) * Camera.CFrame.Rotation
```

If the model has no `Head`, `head_offset` is `(0,1.5,0)` for the default rig
and `(0, 0.5·RootPart.Size.Y, 0)` otherwise. `+Y` is the up vector for
`lookAt`; when the view direction is exactly vertical (pitch magnitude 90°),
the clamp keeps it below the singularity.
The `focus` is the point named `camera_offset` in
`rendering.md` §3.3.5: the rendering formula `focus = S.Position +
camera_offset` is preserved; this controller supplies the head offset plus
`Humanoid.CameraOffset`. For a Humanoid without a `RootPart`, the controller
leaves the camera where it is. For a `CameraSubject` that is not the local
Humanoid, 3.12.7 applies.

`Humanoid.CameraOffset` is applied in root-part object space: a root yaw of
90° and an offset `(0,0,-2)` move the focus to `S.Position + (-2,0,0) +
head_offset`. This resolves the `CameraOffset` question left open by
`rendering.md` for the default controller.

#### 3.12.3 Zoom

- Mouse wheel: one notch multiplies `distance` by `1.1` when zooming out and
  by `1/1.1` when zooming in. The wheel delta is the number of notches.
- `I` zooms in one notch; `O` zooms out one notch.
- Touch pinch: `distance = start_distance · start_span / current_span`,
  clamped. A span increase zooms in.
- Gamepad: D-pad up/down changes distance by one notch per press, repeated
  at `10 Hz` while held.
- `distance` is clamped to `[min, max]` after every change. If the clamp
  forces a different value, the stored distance becomes the clamped value.
- The zoom state persists across camera-type changes and respawns; a new
  character resets it to `clamp(12.5, min, max)`.

#### 3.12.4 First person

The controller is in first person when:

- `Player.CameraMode = LockFirstPerson`, or
- `distance < 1.0` studs.

In first person:

- the camera position is `focus`; the orientation still uses `yaw`/`pitch`,
  with `look = -(sin(yaw)cos(pitch), sin(pitch), cos(yaw)cos(pitch))`;
- `distance` is stored but the camera is at the focus; zooming out past
  `1.0` restores third person;
- every body part of the local character receives
  `LocalTransparencyModifier = 1`; equipped `Tool` handles and their
  descendants keep their value. On returning to third person, body parts
  return to 0. This matches the public "all parts invisible except Tools"
  rule for `LockFirstPerson` [S7];
- the character's `RotationType` is `CameraRelative`; the root yaw equals
  `yaw`;
- the mouse is locked while the client window has focus, unless a modal GUI
  has taken control (GUI focus rules are in `gui-layout.md`/`input.md`).

`LockFirstPerson` forces first person regardless of distance; `Classic`
allows the distance to cross the threshold in both directions.

#### 3.12.5 Mouse lock

`StarterPlayer.EnableMouseLockOption` defaults to true and is copied to
`Player.DevEnableMouseLock`. While that flag is true, pressing Shift toggles
mouse lock (unless a text field has focus):

- locked: the mouse is hidden and recentred each frame; mouse movement drives
  `yaw`/`pitch`; the character's `RotationType` is `CameraRelative`; movement
  is camera-relative; the current distance is preserved but at least `0.5`;
- unlocked: mouse movement does not rotate the camera unless the right mouse
  button is held; `RotationType` returns to `MovementRelative` unless first
  person forces `CameraRelative`;
- Shift again releases; losing window focus releases the lock.

#### 3.12.6 Collision and occlusion

- **Camera collision:** cast a ray from `focus` toward the desired camera
  position, length `distance`, excluding the local character and parts with
  `CanQuery = false` or `Transparency >= 0.99`. If the first hit is at
  distance `h`, use `effective_distance = clamp(h - 0.25, 0.5, distance)`.
  The camera is placed at `focus + D · effective_distance`.
- **Occlusion mode `Zoom`** (the default [S4]): if the local character's
  `Head` is occluded from the camera by a part with `Transparency < 0.25`,
  clamp the effective distance to at most `2.0` studs so the character is
  visible. The occluding part's `Transparency` is not changed.
- **Occlusion mode `Invisicam`:** do not clamp; instead set the occluding
  part's `LocalTransparencyModifier = 0.75` while it is between the camera
  and the Head, and restore the previous value when it stops occluding.
  Parts with `Transparency >= 0.99` do not occlude.
- The collision result is visual and local; it does not change the stored
  `distance` (zooming out after the obstruction clears returns to the stored
  distance).

#### 3.12.7 `CameraType` interaction and other subjects

- `CameraType.Custom` uses 3.12.2. `Custom` is the default player camera.
- `Scriptable` means the controller does nothing; scripts own `CFrame` and
  `Focus`.
- The other `CameraType` values (`Fixed`, `Attach`, `Watch`, `Track`,
  `Follow`, `Orbital`) use the formulas in `rendering.md` §3.3.5. The
  default controller only supplies yaw input to `Orbital`; for the other
  modes it freezes the captured offset and does not apply zoom.
- `CameraSubject` may be set to another `Humanoid`, a `BasePart`, a `Model`
  or another positioned `Instance`. The controller uses the subject pivot
  rules of `rendering.md` §3.3.5. For a non-Humanoid subject there is no
  `CameraOffset`; for a `Model` the pivot is `Model:GetPivot()`.
- A subject without a position leaves the camera unchanged. Setting
  `CameraSubject = nil` is rejected and the previous value is restored
  [S10].
- `Player.CameraMode = LockFirstPerson` applies only when the subject is the
  local Humanoid; with another subject the controller uses `Classic` third
  person.

#### 3.12.8 Camera input bindings

| Action | Keyboard/mouse | Gamepad | Touch |
|:-------|:---------------|:--------|:------|
| Rotate yaw/pitch | hold right mouse button and move; left/right arrows rotate yaw | right thumbstick | drag on the screen |
| Zoom | wheel; `I` in, `O` out | D-pad up/down | pinch |
| Mouse lock | `Shift` | none | none |
| First person | zoom below 1 stud, or `Player.CameraMode` | same | same |

**rustblox choice:** mouse movement applies `0.005 rad` of yaw or pitch per
pixel; the arrow keys and the right thumbstick at full deflection apply
`2.0 rad/s`; `Shift` is not a sprint. The vertical mouse delta adds to
`pitch` (moving the mouse down raises the camera and looks down). The
gamepad right stick's `X` adds to yaw and its `Y` adds to pitch. Touch drags
use the same `0.005 rad/px` scale.

#### 3.12.9 Death, respawn and subject changes

- On `CharacterRemoving`, the controller keeps the last camera CFrame; it
  does not snap to the origin.
- On `CharacterAdded`, it retargets `CameraSubject` to the new Humanoid,
  resets yaw to the new character's yaw, pitch to 0 and distance to the
  clamped 12.5.
- If the local Humanoid dies, the camera stays on the dead character until
  the new character is added. The camera does not follow `Died` by itself.
- If `Workspace.CurrentCamera` is destroyed or replaced, the controller
  adopts the new camera on the next frame.

### 3.13 Default player controls

The default controls are client-side and **rustblox choice**. The bindings
follow the public default-binding table [S6]; the mapping and rates are ours.
No `PlayerModule` or control `LocalScript` is installed (3.13.8).

#### 3.13.1 Input actions

| Action | Keyboard/mouse | Gamepad | Touch |
|:-------|:---------------|:--------|:------|
| Move forward | `W`, `↑` | left stick up | virtual stick up |
| Move backward | `S`, `↓` | left stick down | virtual stick down |
| Move left | `A` | left stick left | virtual stick left |
| Move right | `D` | left stick right | virtual stick right |
| Jump | `Space` | south face button (`ButtonA` on Xbox layout) | jump button |
| Camera yaw left/right | `←`/`→` | right stick X | drag |
| Camera pitch | right mouse drag | right stick Y | drag |
| Zoom | wheel, `I`/`O` | D-pad up/down | pinch |
| Mouse lock | `Shift` | none | none |
| Click-to-move | left click on a world point | none | tap on a world point |

The keyboard movement vectors are digital: each held key contributes a unit
component. `W` and `↑` are the same action; `S` and `↓` are the same action.
`←`/`→` rotate the camera and do not move the character. The public table
lists `↑`/`↓` both as movement and as camera navigation in UI-only contexts;
the world context above uses them as movement.

#### 3.13.2 Movement mapping

Let `a` be the rightward input (`D` minus `A`) and `b` the forward input
(`W` minus `S`), each in `[-1,1]`. Clamp the vector `(a,b)` to length 1 so a
diagonal is not faster. With camera yaw `θ`:

```text
forward = (-sin θ, 0, -cos θ)
right   = ( cos θ, 0, -sin θ)
world   = right · a + forward · b
```

In `KeyboardMouse` mode the controller calls the equivalent of
`Humanoid:Move(world, false)` every frame, including frames where `world` is
zero. This stops the character on release and, because any `Move` cancels an
active `MoveTo`, it also overwrites a script `MoveTo` on the next frame; a
script that wants `MoveTo` on a player character must reissue it, as the
public note describes [S1]. `ClickToMove` mode (3.13.6) is the exception: it
does not issue `Move`, so its own `MoveTo` survives. On touch and gamepad the
stick vector is passed through unchanged; `Move` stores its length as
`input_magnitude` and its direction as `MoveDirection` (3.5.1).

While `Player.CameraMode = LockFirstPerson`, mouse-locked, or otherwise
`RotationType = CameraRelative`, the movement basis is the camera yaw and the
character faces that yaw; otherwise `AutoRotate` turns the character toward
`world`.

#### 3.13.3 Jump and auto-jump

- A jump press sets `Humanoid.Jump = true` on the frame of the press.
- While the jump action is held, the controller keeps setting
  `Humanoid.Jump = true`; because the Humanoid consumes and clears it, this
  produces a new jump on the first ground contact while held.
- Releasing the action stops the repeats.
- The jump action does nothing while `Jumping` is disabled or the Humanoid is
  `Dead`, `Physics` or `PlatformStanding`.
- **Auto-jump (touch only):** when `AutoJumpEnabled` is true, the character
  is the local player's, the state is `Running`, the input is non-zero and a
  forward obstruction is detected within `0.5` studs of the root footprint
  whose top is between `0.5` and `JumpHeight` above the floor line, the
  controller sets `Jump = true`. The check has a `0.2 s` cooldown. A step up
  to `0.5` studs is climbed by the step rule instead and does not trigger
  auto-jump.
- Auto-jump is not active for keyboard/mouse or gamepad, matching the public
  description [S1].

#### 3.13.4 Mouse lock and first person

- `Shift` toggles mouse lock while `Player.DevEnableMouseLock` is true.
- While locked, mouse movement drives the camera, the character faces the
  camera yaw, and movement is camera-relative.
- First person (3.12.4) also locks the mouse and forces camera-relative
  facing, even without Shift.
- The controller does not change `Player.CameraMode`; a script's
  `LockFirstPerson` value is respected.

#### 3.13.5 Seated, climbing and swimming controls

- **Seated:** movement input is ignored. Jump sets `Sit = false` and, if
  `Jumping` is enabled, applies the jump impulse and leaves the seat.
- **Climbing:** `W`/`S` move up/down along the climb surface at
  `0.70 · WalkSpeed`; `A`/`D` move sideways and, at a surface edge, leave the
  ladder. Jump leaves the surface: the climb sensor is disabled for `0.3 s`
  after a climb jump.
- **Swimming:** movement is camera-relative in 3D; `W` follows the camera's
  forward direction including pitch. Jump applies an upward impulse only at
  the surface; underwater the jump request is consumed and discarded
  (open question 15).
- **PlatformStanding:** movement and jump are ignored. A script must clear
  `PlatformStand` to restore control.

#### 3.13.6 Click-to-move

When `Player.DevComputerMovementMode = ClickToMove`, a left click on a world
point raycasts from the camera, ignores the local character, and calls
`Humanoid:MoveTo(hit.Position)`. Further clicks replace the goal. Keyboard
movement is ignored in this mode. Click-to-move does not pathfind and does
not jump; the Humanoid uses the straight-line `MoveTo` of 3.5.3.

#### 3.13.7 Movement and camera modes

`Player.DevComputerMovementMode` selects the desktop controller:

| Value | Behaviour |
|:------|:----------|
| `UserChoice` (0) | Resolve to `KeyboardMouse` on a desktop. Touch and gamepad devices resolve their own `DevTouchMovementMode` value; a connected gamepad uses the same logical actions. |
| `KeyboardMouse` (1) | 3.13.1-3.13.5. |
| `ClickToMove` (2) | 3.13.6. |
| `Scriptable` (3) | The default controller does not call `Move` or set `Jump`; scripts own movement. |

`Player.DevComputerCameraMovementMode`:

| Value | Behaviour |
|:------|:----------|
| `UserChoice` (0) | Resolve to `Classic`. |
| `Classic` (1) | 3.12.2-3.12.6. |
| `Follow` (2) | `Classic` orbit plus a yaw bias toward the movement direction at `1 rad/s` while moving; see `rendering.md` §3.3.5 for the `Follow` mode. |
| `Orbital` (3) | The `CameraType.Orbital` formula of `rendering.md` §3.3.5; pitch is not applied. |
| `CameraToggle` (4) | `Classic`; a right mouse click toggles a free-look state in which mouse movement rotates the camera without holding the button. |

Touch and gamepad use their own `DevTouchMovementMode` and
`DevTouchCameraMovementMode` values with the same resolution rule.
`StarterPlayer.CreateDefaultPlayerModule = false` disables the native
controller and camera entirely; scripts must supply their own. A place that
replaces `PlayerModule` is not supported by this native controller.

#### 3.13.8 Native implementation, no injected scripts

**Native fallback.** The native camera, controls and procedural animation run
in the host (Rust), not as Roblox `LocalScript`s. This section describes that
native controller, which is what `--playerscripts rustblox`, a client with
`CreateDefaultPlayerModule = false` and an embedding `Session` without a
default-script source run. With `--playerscripts auto` or `roblox` the client
instead installs Roblox's own `PlayerModule` and `PlayerScriptsLoader` (or the
original fallback when no source exists), as `docs/spec/client-app.md`
specifies; the native camera/control mapping is then disabled.

The default character scripts are a separate switch and source:

- with a content `avatar/scripts` tree the client inserts Roblox's `Animate`
  `LocalScript` into every player character and the server inserts the `Health`
  `Script`, unless the place supplies an instance of that name in
  `StarterCharacterScripts`;
- `StarterCharacterScripts` content is cloned into every character on the
  server; its `LocalScript`s are inserted again on each client because a
  `LocalScript` does not replicate;
- without an `Animate` script, the procedural animator remains the fallback,
  so a build with no Roblox content still has a playable character.

Consequently, in the native-only configuration:

- `Player.PlayerScripts` does not contain a `PlayerModule` or `ControlModule`;
- a character does not contain an `Animate` script;
- scripts that require the Roblox `PlayerModule` by name, or that read the
  default `Animate` script's child `StringValue`s, do not find them. This is
  a compatibility gap; see open question 18.

The observable behaviour (movement, camera CFrames, pose selection) is the
contract; the absence of the script instances is a packaging rule.

### 3.14 Default character animation

The original default `Animate` script is a Roblox asset. It is never stored in
this repository; when a content `avatar/scripts` tree is available the host
loads the model at runtime and inserts it into each player character. The
procedural model below is the fallback when no `Animate` script exists, and it
stops writing joints while a script `AnimationTrack` is playing.

#### 3.14.1 Observable behaviour of the original default animation

For a player character, before any custom script replaces the behaviour:

- at rest the character plays an idle animation;
- while moving on the ground it plays a walk clip and, above the default
  speed of 16 studs/s, blends toward a run clip; the playback rate scales with
  the actual ground speed relative to 16 [S1];
- jumping plays a jump clip, falling plays a fall clip, landing plays a short
  land clip, climbing plays a climb clip, swimming plays a swim clip and
  sitting plays a sit clip;
- the transitions are short cross-fades (about `0.1 s` in the common clips);
- the animation is local to each client and does not move the character; the
  Humanoid state machine and physics do;
- a character with no `Animate` script (most NPCs) does not automatically
  animate.

These are behavioural statements; no clip name, asset ID, keyframe or curve
from the Roblox animation is used by the procedural fallback. The runtime
`Animate` model may reference Roblox animation assets through ordinary
`Animation` children; those are fetched through asset delivery like any other
public asset.

#### 3.14.2 Procedural pose model

The rustblox animator runs on the client for every player character in the
Workspace, local and remote, and for any character whose owner opts in. It
writes `Motor6D.Transform` rotations. It reads the Humanoid state, the
`GetRelativeVelocityAtFloor()` magnitude and the `Head` position; it never
plays an `Animation` asset.

Each pose is a set of joint rotations. Poses cross-fade linearly over
`0.1 s`. The pose selector is:

| Humanoid state / condition | Pose |
|:---------------------------|:-----|
| `Landed` and its `0.1 s` timer running | Land crouch, blending to Walk/Run |
| `Running`, `Landed` and speed `< 0.05` | Idle |
| `Running`, `Landed` and speed `>= 0.05` | Walk/Run cycle |
| `Jumping` | Jump |
| `Freefall` | Fall |
| `Climbing` | Climb cycle |
| `Swimming` | Swim cycle |
| `Seated` | Sit |
| `FallingDown`, `Ragdoll`, `GettingUp` | Fall/limp pose; the state's own timer drives the recovery |
| `Dead`, `Physics`, `Flying`, `PlatformStanding` | no new pose; hold the last pose |

The default R6 rig has enough joints for the cycle: `Left Shoulder`,
`Right Shoulder`, `Left Hip`, `Right Hip` and `Neck`. An R15 rig maps the same
motions to `LeftShoulder`/`RightShoulder`, `LeftHip`/`RightHip` and `Neck`,
leaving the elbow/knee/wrist/ankle joints at their rest pose unless the pose
explicitly bends them.

#### 3.14.3 Numeric parameters

Let `s = clamp(speed / 16, 0, 1.5)` and `phase` advance by
`2π · (speed / 4) · dt` per worldstep, where `4` studs is the stride length.
At the default 16 studs/s the cycle is `4 Hz`. `t` is the simulated time in
seconds since the pose was entered (for Idle, since the character spawned).

| Pose | Joint targets |
|:-----|:--------------|
| Idle | `Neck` X: `2° · sin(2π · 0.5 · t)`; shoulders X: `±1.5° · sin(2π · 0.5 · t)`; hips at rest |
| Walk/Run | `Left Shoulder` X: `+30° · min(s,1) · sin(phase)`; `Right Shoulder` X: `-30° · min(s,1) · sin(phase)`; `Left Hip` X: `-30° · min(s,1) · sin(phase)`; `Right Hip` X: `+30° · min(s,1) · sin(phase)`; `Neck` X: `3° · sin(2·phase)` |
| Jump | shoulders X: `-55°`; hips X: `+20°`; `Neck` X: `-5°` |
| Fall | shoulders Z: `±55°` (arms out); hips X: `+10°`; `Neck` X: `+5°` |
| Land crouch | hips X: `+25°` for the `0.1 s` Landed window, then blend to the walk/idle pose |
| Climb | `Left Shoulder` X: `+45° · sin(2π · 1.0 · t)`; `Right Shoulder` X: `-45° · sin(2π · 1.0 · t)`; `Left Hip` X: `-30° · sin(2π · 1.0 · t)`; `Right Hip` X: `+30° · sin(2π · 1.0 · t)` |
| Swim | shoulders X: `±60° · sin(2π · 1.0 · t)`; hips X: `∓20° · sin(2π · 1.0 · t)`; `Neck` X: `-15°` |
| Sit | hips X: `+90°`; `Neck` X: `0°` |

Angles are rotations about the joint's local X or Z axis after the `C0`/`C1`
rest transforms. The sign is the right-handed rotation about the character's
local `+X` for X rotations and local `+Z` for Z rotations. These values are
ours; they are not derived from any Roblox animation.

#### 3.14.4 Events and tracks

- The native poses do not create `AnimationTrack` instances and do not fire
  `AnimationPlayed`. `Humanoid:GetPlayingAnimationTracks()` returns only
  tracks created from place-supplied `Animation` instances.
- `Humanoid:LoadAnimation(animation)` returns a track whose keyframes are
  played only when the `Animation` has embedded keyframe data. An asset ID
  alone is never fetched.
- A place can stop the native animator for one character with an attribute
  `RustbloxDisableDefaultAnimation = true` on the character model; the
  animator then leaves the joints alone.

#### 3.14.5 No asset dependency

The default character, its visor, its colours and the poses above are defined
by numbers in this document. They do not reference a Roblox mesh, texture,
face, shirt, pants, accessory, animation or script. A build that removes every
Roblox asset still produces the same observable default character and the
same pose sequence.

## 4. Test vectors

### 4.1 Harness notation

- `dt = 1/240 s`; `Gravity = 196.2` unless stated; no drag.
- The default rig of 3.4 stands on an anchored, flat, frictionless floor at
  `y = 0`; its root starts at `(0,3,0)` and its yaw is 0 (facing `-Z`).
- `AutoRotate = false` for straight-line movement vectors unless stated.
- `MoveTo` vectors (W9-W11) use a Humanoid with no default player
  controller, such as an NPC, so the controller's per-frame `Move` does not
  overwrite the operation. `ClickToMove` K15 is the player-controller case.
- "After step `n`" means after `n` worldsteps and the post-step state
  evaluation of 3.6.3. Positions are the root centre.
- Tolerances: positions `1e-4` studs, velocities `1e-4` studs/s, angles
  `1e-4 rad`, health `1e-6`.
- The continuous formulas are given for reference; the discrete 240 Hz
  numbers are the canonical test values.

### 4.2 Rig and standing

| ID | Setup | Expected |
|:---|:------|:---------|
| R1 | Build the default R6 rig | Parts, sizes and centres exactly as 3.4.1; `Humanoid.RigType = R6`; `RootPart.Name = HumanoidRootPart`; `Model.PrimaryPart = Head` |
| R2 | Default rig, `HipHeight = 0` | Root centre `y = 3.0`; leg bottoms `y = 0`; Head centre `y = 4.5`; total height 5.0 |
| R3 | `HipHeight = 0.5` | Root centre `y = 3.5`; Head centre `y = 5.0`; no other part moved relative to the root |
| R4 | `HipHeight = 1.0` | Root centre `y = 4.0` |
| R5 | R15 model, `RootPart.Size.Y = 2`, `HipHeight = 2` | Root centre `0.5·2 + 2 = 3.0` above the floor |
| R6 | Rename `HumanoidRootPart` to `Root` | `Humanoid.RootPart = nil`; `Move`, `MoveTo` and jumping apply no velocity |
| R7 | Delete the `Neck` Motor6D, `RequiresNeck = true` | Humanoid enters `Dead` at the next validation |
| R8 | Same with `RequiresNeck = false` | Humanoid stays alive; Head remains parented but detached |
| R9 | Set `RigType = R15` on the default R6 rig | Humanoid enters `Dead` at the next validation |

### 4.3 Walking and `MoveTo`

| ID | Setup | Expected |
|:---|:------|:---------|
| W1 | `WalkSpeed = 16`, `Move((0,0,-1))`, 1 worldstep | `MoveDirection = (0,0,-1)`; root `z = -0.0666667`; root `y = 3.0` |
| W2 | Continue W1 for 59 more steps (60 total, 0.25 s) | root `z = -4.0000`; `GetMoveVelocity() = (0,0,-16)` |
| W3 | Continue W1 for 240 steps (1 s) | root `z = -16.0000` |
| W4 | `WalkSpeed = 8`, `Move((0,0,-1))`, 120 steps (0.5 s) | root `z = -4.0000` |
| W5 | `Move((1,0,-1))`, 240 steps | `MoveDirection = (0.7071068,0,-0.7071068)`; root `(11.3137,3,-11.3137)`; displacement magnitude 16 |
| W6 | `Move((0,0,0))` after W3 | root stays; `MoveDirection = (0,0,0)`; `GetMoveVelocity() = (0,0,0)` |
| W7 | `WalkSpeed = 0`, `Move((0,0,-1))`, 240 steps | root does not move; `GetMoveVelocity() = (0,0,0)` |
| W8 | `Move((0,0,-1), true)` with camera yaw `π/2` | `MoveDirection = (-1,0,0)`; after 240 steps root `x = -16` |
| W9 | `MoveTo((0,0,-10))`, `WalkSpeed = 16`, no obstacles | `MoveToFinished(true)` after 135 steps; root stops at `z ≈ -9.0` (the 1-stud threshold) |
| W10 | `MoveTo((0,0,-1000))`, 1920 steps (8 s) | `MoveToFinished(false)`; root `z ≈ -128`; operation stopped |
| W11 | Start W9, then `Move((0,0,0))` after 10 steps | `MoveToFinished(false)` enqueued at step 10; root stops at `z ≈ -0.6666667` |
| W12 | `WalkSpeed = 16`, `AutoRotate = true`, start yaw 0, `Move((1,0,0))` | target yaw `-π/2`; after 38 steps yaw ≈ `-π/2`; root keeps moving `+X` |
| W13 | Same as W12 with `AutoRotate = false` | yaw stays 0; root keeps moving `+X` |
| W14 | Floor step at `y = 0.5`, `HipHeight = 0` | after 1 worldstep root `y = 3.5`; no jump needed |
| W15 | Floor step at `y = 0.75`, `HipHeight = 0` | no step-up; the character is blocked or walks into it; state remains `Running` if still grounded |
| W16 | 45° slope, `MaxSlopeAngle = 30` | slope is not a floor; `FloorMaterial = Air`; state becomes `Freefall` when no other support exists |
| W17 | 45° slope, `MaxSlopeAngle = 89` | slope is a floor; character can walk up it and `HipHeight` is maintained |
| W18 | `Swimming`, `WalkSpeed = 16` | `GetMoveVelocity()` magnitude 14.0 |
| W19 | `Climbing`, `WalkSpeed = 16` | climb speed 11.2 |
| W20 | `Move((0,0,-1))` for 1 step with a wall directly ahead | root may not move; `Running(0)` fires because actual speed is 0 |

### 4.4 Jumping

The continuous apex is `h = v0² / (2·Gravity)`; the discrete apex uses
semi-implicit Euler with the impulse applied before the first gravity
subtraction.

| ID | Setup | Expected |
|:---|:------|:---------|
| J1 | `JumpPower = 50`, `Gravity = 196.2`, continuous formula | `v0 = 50`; apex `6.371050` studs above the takeoff point; time to apex `0.254842 s` |
| J2 | J1 at 240 Hz, first step | `v_y = 49.1825`; vertical displacement `0.204927` |
| J3 | J1, apex step | after step 61: `v_y = 0.1325`; vertical displacement `6.267115`; root `y = 9.267115`; state `Jumping` |
| J4 | J1, first non-positive velocity | after step 62: `v_y = -0.685`; state `Freefall`; displacement still `6.264260` |
| J5 | J1, landing | after step 122 the unclamped vertical displacement is `-0.140427`; the contact clamps the root to the floor and sets state `Landed`; total airtime `0.508333 s` |
| J6 | J1, landed timer | after step 146 (24 steps later): state `Running` |
| J7 | J1 while walking at 16 studs/s | horizontal displacement over 122 steps `8.133333` studs |
| J8 | `JumpHeight = 7.2`, `UseJumpPower = false`, `Gravity = 196.2` | `v0 = 53.153363`; continuous apex exactly `7.2`; discrete apex after step 65 `7.089296`; root `y = 10.089296` |
| J9 | J8, landing | after step 130: ground contact; airtime `0.541667 s`; horizontal displacement at 16 studs/s `8.666667` |
| J10 | `JumpPower = 0` | the request is consumed but no jump is performed (the takeoff velocity is not greater than zero); state stays `Running`; `Jump` reads `false` |
| J11 | `Gravity = 0`, `JumpPower = 50` | state `Jumping` for 72 steps (0.3 s), then `Freefall`; root `y = 3 + 15 = 18` at step 72; never lands |
| J12 | `JumpPower = 70`, `Gravity = 196.2` | `Jumping` ends at step 72 (0.3 s cap) while still ascending; `v_y` at step 72 `= 70 - 72·0.8175 = 11.14`; state `Freefall` |
| J13 | Hold jump: set `Jump = true` every frame from takeoff | first jump as J5; on the first evaluation after step 122 the request is consumed and a second jump starts at step 123 |
| J14 | `Jump = true` at the apex of J5 | consumed and discarded; no second jump; the state follows the normal `Jumping` → `Freefall` sequence |
| J15 | `SetStateEnabled(Jumping, false)`, then `Jump = true` | request consumed; no state change; no impulse |
| J16 | `ChangeState(Jumping)` while grounded, no velocity change | state `Jumping` at the call; after 1 worldstep `Landed`, then `Running` after the Landed timer; no impulse |
| J17 | Seated, `Sit = true`, then `Jump = true` | `Sit = false`; state `Jumping`; impulse applied; `Seated(false, nil)` |
| J18 | `PlatformStand = true`, then `Jump = true` | request consumed; state stays `PlatformStanding`; no impulse |

### 4.5 State transitions

| ID | Setup | Expected sequence |
|:---|:------|:------------------|
| S1 | Spawn 0.5 studs above the floor, state `Freefall` | `Freefall` for 17 steps; `Landed` at step 17; `Running` at step 41 |
| S2 | Jump from `Running` with J1 | `Running` → `Jumping` (before step 1) → `Freefall` (after step 62) → `Landed` (after step 122) → `Running` (after step 146) |
| S3 | Walk off a ledge with a 3-stud drop, state `Running` | `Freefall` on the first step with no floor; `Landed` 42 steps later; `Running` 24 steps after that |
| S4 | `Health = 0` while `Running` | `Dead` at the call (3.7.3); `Died` if in Workspace and `Dead` enabled; no automatic exit |
| S5 | `ChangeState(FallingDown)` at step 0 | `FallingDown`; `GettingUp` at step 720 (3.0 s); `Running` at step 840 (0.5 s later) |
| S6 | `ChangeState(Ragdoll)` at step 0 | `Ragdoll`; `GettingUp` at step 240 (1.0 s); `Running` at step 360 |
| S7 | `ChangeState(Seated)` with `Sit = true`; then `Sit = false` | `Seated`; on the next evaluation `Running` if grounded |
| S8 | `PlatformStand = true`; then `false` | `PlatformStanding`; on the next evaluation `Running` if grounded, else `Freefall` |
| S9 | Enter water while `Running` | `Swimming`; leave water while grounded → `Running`, while airborne → `Freefall` |
| S10 | Touch a climbable surface with input toward it | `Climbing`; release input → `Freefall`/`Running` |
| S11 | `ChangeState(Swimming)` with no water | `GettingUp`; `Running` 0.5 s later |
| S12 | `ChangeState(PlatformStanding)` | state becomes `Running` (the call is remapped) |
| S13 | `ChangeState(RunningNoPhysics)` | ignored; no event |
| S14 | Disable `Running`, then `ChangeState(Running)` | ignored; current state unchanged |
| S15 | `EvaluateStateMachine = false`, move into a wall and off a ledge | state stays `Running`; no `Freefall`; no movement forces |
| S16 | `EvaluateStateMachine = false` and `Health = 0` in Workspace | `Dead` and `Died` still occur (Decision) |
| S17 | `Dead` state disabled, `Health = 0` | health 0; no `Dead` state; no `Died`; state stays current |
| S18 | `JumpPower = 0`, jump from flat ground | request consumed; no state change; stays `Running`; `Jump` reads `false` |

### 4.6 Health, death and events

| ID | Setup | Expected |
|:---|:------|:---------|
| H1 | `Health = 100`, `TakeDamage(30)` | `Health = 70`; `HealthChanged(70)` |
| H2 | Continue H1, `TakeDamage(-50)` | `Health = 100`; `HealthChanged(100)` |
| H3 | At `Health = 100`, `TakeDamage(0)` | no change; no `HealthChanged` |
| H4 | At `Health = 100`, `TakeDamage(-10)` | health stays 100; no `HealthChanged` (the increase from at/above max rule) |
| H5 | `TakeDamage(150)` from 100 | `HealthChanged(0)`; state `Dead`; `Died`; joints broken if `BreakJointsOnDeath` |
| H6 | `MaxHealth = 200`, `Health = 150`, then `MaxHealth = 100` | `Health = 100`; `HealthChanged(100)` |
| H7 | `MaxHealth = 0` | `Health = 0`; death sequence |
| H8 | Dead Humanoid, `Health = 50` | reads 0; no `HealthChanged`; still `Dead` |
| H9 | ForceField parented to the character model; `TakeDamage(10)` | health unchanged; no event |
| H10 | ForceField parented to `RootPart`; `TakeDamage(-10)` | health unchanged; no event |
| H11 | ForceField in Workspace; `TakeDamage(10)` | damage applies |
| H12 | `BreakJointsOnDeath = false`, death | joints remain; character falls as one assembly; `Died` still fires |
| H13 | `BreakJointsOnDeath = true`, death | all six `Motor6D`s destroyed; body parts separate; `Died` fires before the joint destruction signals |
| H14 | Humanoid in `ServerStorage` with health 0 | state `Dead`; `Died` does not fire |
| H15 | Death at t=0, `RespawnTime = 5`, auto-loads true | `CharacterRemoving` at t=5.0; new `CharacterAdded` at t=5.0 |
| H16 | Same with auto-loads false | `CharacterRemoving` at t=5.0; no new `CharacterAdded` |
| H17 | `RespawnTime = 0` | respawn scheduled for the next server tick |
| H18 | `HealthChanged` ordering on death | enqueue order `HealthChanged(0)`, `StateChanged(prev, Dead)`, `Died` |

### 4.7 Lifecycle and spawning

| ID | Setup | Expected |
|:---|:------|:---------|
| L1 | `CharacterAutoLoads = true`, player joins | `CharacterAdded(new)` fires while `new.Parent == nil`; `Player.Character == new`; after the load `new.Parent == Workspace` |
| L2 | `CharacterAutoLoads = false`, player joins | no character, no `CharacterAdded`; `LoadCharacterAsync` creates one |
| L3 | `LoadCharacterAsync` with an existing character | `CharacterRemoving(old)`, old parent nil, `CharacterAdded(new)`, `Changed("Character")`, appearance, `CharacterAppearanceLoaded`, new parent Workspace, spawn placement |
| L4 | `RespawnTime = 5`, death, auto-loads true | old character remains for 5 s; removal and new character at 5 s |
| L5 | `LoadCharacterAsync` clears `Backpack` and `PlayerGui` | both have no children after the load |
| L6 | No `SpawnLocation` anywhere | character root placed at `(0,100,0)`, yaw 0 |
| L7 | One neutral `SpawnLocation` at `CFrame.new(10,0.5,0)`, size `(1,1,1)` | top face `y = 1.0`; root `(10, 1.0 + 3 + 0.5, 0) = (10,4.5,0)`; yaw 0 |
| L8 | Spawn yaw `π/2` (front faces `-X`) | character yaw `π/2`; `LookVector = (-1,0,0)` |
| L9 | Spawn size `(10,1,10)` | offset `dx,dz ∈ [-2.5,2.5]` in the spawn's local axes |
| L10 | Two eligible spawns A and B, RNG `u=0.1` | index `floor(0.1·2)=0`, spawn A |
| L11 | `Player.RespawnLocation` points to a disabled spawn | property ignored; falls back to the candidate set |
| L12 | `Player.RespawnLocation` team does not match | property ignored; falls back |
| L13 | Spawn `Duration = 10` | a `ForceField` exists at spawn; after 10 simulated seconds it is destroyed |
| L14 | Spawn `Duration = 0` | no `ForceField` instance, no `ChildAdded` for one |
| L15 | Spawn `Enabled = false` | excluded from selection; `AllowTeamChangeOnTouch` does nothing |
| L16 | Neutral spawn, TeamColor red, player on blue | eligible (neutral) |
| L17 | Non-neutral spawn, TeamColor red, player on blue | not eligible |
| L18 | `AllowTeamChangeOnTouch` spawn TeamColor red, Neutral false; blue player touches | `Player.TeamColor = red`; `Player.Neutral = false`; `Player.Team` is the red team or nil |
| L19 | Team auto-assign with teams A(2 players) and B(1), both auto-assignable | the joining player goes to B |

### 4.8 Camera

Use the default rig; root `(0,3,0)`, yaw 0, head centre `(0,4.5,0)`,
`CameraOffset = (0,0,0)`, distance 12.5, pitch 0.

| ID | Setup | Expected |
|:---|:------|:---------|
| C1 | Initial state | `Camera.CFrame.Position = (0,4.5,12.5)`; LookVector `(0,0,-1)`; `Camera.Focus.Position = (0,4.5,0)` |
| C2 | Yaw `π/2` | position `(12.5,4.5,0)`; LookVector `(-1,0,0)` |
| C3 | Pitch `+80°` at yaw 0 | position `(0, 4.5 + 12.5·sin80°, 12.5·cos80°) = (0,16.8101,2.1706)` |
| C4 | Pitch write `+100°` | stored pitch clamps to `+80°`; camera matches C3 |
| C5 | Zoom out one notch | distance `13.75`; position `(0,4.5,13.75)` |
| C6 | Zoom in one notch from 12.5 | distance `11.363636` |
| C7 | Zoom out 100 notches | distance clamps to `128` |
| C8 | Zoom in 100 notches | distance clamps to `0.5` |
| C9 | Distance `0.99` | first person: camera position = focus `(0,4.5,0)`; body parts `LocalTransparencyModifier = 1` |
| C10 | Distance `1.0` | third person; body parts `LocalTransparencyModifier = 0` |
| C11 | `Humanoid.CameraOffset = (0,2,0)` | focus `(0,6.5,0)`; camera `(0,6.5,12.5)` |
| C12 | Root yaw `π/2`, `CameraOffset = (0,0,-2)` | world offset `(-2,0,0)`; focus `(-2,4.5,0)` |
| C13 | Mouse move `+100 px` X at sensitivity 0.005 | yaw `+0.5 rad` |
| C14 | Right arrow held 1 s | yaw `+2.0 rad` |
| C15 | Camera ray from focus hits a wall at 5 studs | effective distance `4.75`; camera at `D·4.75` |
| C16 | Wall hit at 0.4 studs | effective distance clamps to `0.5` |
| C17 | `Player.CameraMode = LockFirstPerson` | first person regardless of distance; mouse locked; `RotationType = CameraRelative` |
| C18 | `CameraType = Scriptable` | controller leaves `Camera.CFrame` and `Focus` untouched |
| C19 | Camera subject is another part at `(20,0,0)` | `Custom` orbit focus at that part's position + no Humanoid offset |
| C20 | `FieldOfView` | stays 70; controller never writes it |

### 4.9 Controls

Camera yaw is the camera's yaw in the formulas; the default rig faces `-Z`
at yaw 0.

| ID | Setup | Expected |
|:---|:------|:---------|
| K1 | `W` held, camera yaw 0 | `MoveDirection = (0,0,-1)`; after 1 s root `z = -16` |
| K2 | `W` held, camera yaw `π/2` | `MoveDirection = (-1,0,0)`; after 1 s root `x = -16` |
| K3 | `W`+`D` held, camera yaw 0 | `MoveDirection = (0.7071068,0,-0.7071068)`; after 1 s displacement magnitude 16 |
| K4 | `W`+`S` held | `MoveDirection = (0,0,0)`; no movement |
| K5 | `A` held, camera yaw 0 | `MoveDirection = (-1,0,0)` |
| K6 | No input after K1 | `MoveDirection = (0,0,0)`; root stops immediately (no deceleration ramp) |
| K7 | Space pressed once at rest | one jump as J1; `Jump` reads `false` after the request is consumed |
| K8 | Space held through landing | a second jump starts on the first evaluation after landing (step 123 for J5) |
| K9 | `Jumping` disabled, Space pressed | no jump; `Jump` reads `false` |
| K10 | `Shift` pressed with `DevEnableMouseLock = true` | `mouse_locked = true`; character yaw follows camera yaw; `Shift` again unlocks |
| K11 | `Player.DevComputerMovementMode = Scriptable` | no default `Move` calls; a script's `Move` is not overwritten |
| K12 | `CreateDefaultPlayerModule = false` | no native camera/control updates; `Camera.CFrame` stays script-controlled |
| K13 | Touch auto-jump: obstacle top 1 stud above floor, `JumpHeight = 7.2` | jump occurs; `Jump = true` is set for one evaluation |
| K14 | Same obstacle with keyboard input | no auto-jump |
| K15 | Click-to-move mode, click at `(0,0,-10)` | `MoveTo` starts toward that point; root stops near `z = -9` |

### 4.10 Animation

| ID | Setup | Expected |
|:---|:------|:---------|
| A1 | `Running` at 16 studs/s | walk phase frequency 4 Hz; at `t = 1/16 s` (15 steps) `Left Shoulder` X ≈ `+30°` |
| A2 | `Running` at 8 studs/s | frequency 2 Hz; amplitude `15°`; at `t = 1/8 s` `Left Shoulder` X ≈ `+15°` |
| A3 | Idle | `Neck` X = `2°·sin(π·t)`; frequency 0.5 Hz |
| A4 | Running → Jumping | pose cross-fade completes in 0.1 s; Jump pose targets shoulders `-55°`, hips `+20°` |
| A5 | Freefall | arms out at `±55°` about Z |
| A6 | Seated | hips `+90°`; no cycle |
| A7 | Dead | pose holds; no new target after the death step |
| A8 | `AnimationPlayed` from the native poses | does not fire; `GetPlayingAnimationTracks()` empty |
| A9 | Apply a description with `WalkAnimation = 12345` | native pose unchanged; no asset fetched |

### 4.11 `HumanoidDescription`

| ID | Setup | Expected |
|:---|:------|:---------|
| D1 | Apply `HeadColor=(1,0,0)`, `TorsoColor=(0,1,0)`, `LeftArmColor=(0,0,1)` | Head red, Torso green, Left Arm blue; other parts unchanged |
| D2 | R15 apply `HeightScale = 2` | R15 torso/limb heights double; R6 apply of the same leaves all sizes unchanged |
| D3 | Apply `Head = 12345` | `GetAppliedDescription().Head == 12345`; no `MeshPart`, `Decal` or `Animation` created |
| D4 | `AddEmote("Salute", 111)` | `GetEmotes()` = `{Salute = [111]}`; `EmotesChanged` fires |
| D5 | Add the same `(Salute, 111)` again | `EmotesChanged` fires; the stored list still contains 111 once |
| D6 | `SetEquippedEmotes({"Salute"})` | `GetEquippedEmotes()` = `{{Slot=1, Name="Salute"}}`; `EquippedEmotesChanged` fires |
| D7 | `ApplyDescriptionAsync(nil)` | error; no state change |
| D8 | `GetAppliedDescription()` before any apply | `nil` |
| D9 | `ApplyDescriptionResetAsync` after external recolouring | the description's colours are restored; the external colour is gone |
| D10 | `PlayEmote("Salute")` with only an asset ID | returns false; `EmoteTriggered(false, nil)` |
| D11 | `SetAccessories` with a layered entry `{Order=1, AssetId=7, ...}`, `includeRigidAccessories=false` | `GetAccessories(false)` returns the layered entry; no rigid property changed |
| D12 | `SetAccessories` with a rigid entry having no `Order`, `includeRigidAccessories=true` | the matching `*Accessory` string contains the ID |

### 4.12 Avatars

| ID | Setup | Expected |
|:---|:------|:---------|
| V1 | `GetHumanoidDescriptionFromUserId(156)` (R6, public) | `playerAvatarType` supplies R6; `TorsoColor` is the document's hex colour; the face decal exists |
| V2 | `GetCharacterAppearanceInfoAsync(1)` | `assets` has one table per equipped asset with `assetType.name`; `scales.head == 1`; `bodyColors` and `bodyColor3s` are present |
| V3 | `CreateHumanoidModelFromDescription(d, R15)` | detached model with `UpperTorso`/`LowerTorso`, 15 `Motor6D`s, `Humanoid.RigType == R15` |
| V4 | `CreateHumanoidModelFromDescription(d, R6)` | seven classic parts and `RootJoint`/`Neck`/shoulder/hip joints |
| V5 | `ApplyDescription` with `HeightScale = 2` on a native R15 rig | every body part's `Size.Y` doubles; joints stay connected; the head keeps its size |
| V6 | Apply the same description twice | second apply changes nothing (the recorded originals are used) |
| V7 | `ApplyDescription` with `HeadColor = (1,0,0)` | `Head.Color` red; `ApplyDescriptionReset` with the default description restores the recorded colour |
| V8 | A native R6 rig with a shirt whose atlas is available | six clothing overlays on the torso, one per face, with the classic atlas rectangles |
| V9 | A native R15 rig with a shirt and the compositing mesh | torso and arm part textures baked from the atlas; a re-apply rebakes only when the atlas or colours change |
| V10 | `--user-id` names a public R15 account | the first in-process player's `UserId` is that id and the spawned character is that avatar; a second local player keeps the default rig |
| V11 | A `StarterCharacter` in `StarterPlayer` | the avatar document is ignored and the starter model is used |
| V12 | Restricted clothing asset | the `Shirt` descriptor is created with the raw id, no fetch is retried, and the character still spawns |

## 5. Open questions

1. **Jump impulse and gravity ordering.** The public material says
   `JumpPower` is an upward force and the community reports that it becomes
   the root's vertical velocity. rustblox applies it as an instantaneous
   velocity before gravity. The original may apply an impulse, a force over
   several steps, or a velocity after gravity; the apex differs by up to one
   worldstep of gravity (`0.8175` studs/s). Not verified.
2. **`Jumping` duration.** rustblox ends `Jumping` at the first non-positive
   vertical velocity or after `0.3 s`. The exact original thresholds and the
   relation to the default jump animation length are not public. The
   `Freefall` boundary may differ by several worldsteps.
3. **Walking acceleration and friction.** rustblox uses an instantaneous
   horizontal velocity target. The original's force curve, acceleration
   distance, slope friction and the effect of `CustomPhysicalProperties` on
   character parts are not specified publicly.
4. **Step height and slope handling.** `StepHeight = 0.5` is a rustblox
   choice from community reports of half stepping. The original's exact
   internal step height, the shape of its floor probe and whether it slides
   on slopes above `MaxSlopeAngle` are unverified.
5. **`HipHeight` defaults.** R6 `0` and R15 `2` are inferred from the public
   height formula and common rig proportions. The original's default R15 hip
   height for a custom rig is not published.
6. **Spawn position.** The 0.5-stud drop, central-half spread `±Size/4`,
   flattened-front orientation and the `(0,100,0)` no-spawn fallback are
   rustblox choices. The original's spread algorithm, vertical clearance and
   fallback are not public.
7. **Character removal with `CharacterAutoLoads = false`.** rustblox removes
   the dead character after `RespawnTime` even when no respawn will follow.
   The public guide says the server removes the character after the delay
   [S9], but does not explicitly tie removal to auto-loading; the original
   may leave the corpse until a script removes it.
8. **Ragdoll death.** With `ClassicDeath = false` and
   `BreakJointsOnDeath = false`, rustblox drops the jointed character as one
   rigid assembly. The original's ragdoll uses per-limb physics; the number
   and kind of joints replaced (or the `AnimationConstraint` conversion) are
   not public.
9. **Dead state disabled and revival.** rustblox locks a dead Humanoid's
   health at 0 and does not revive it through a health write. The public pages
   leave open whether setting `Health` positive on a dead humanoid can revive
   it; the `Dead` disabled case is similarly unspecified.
10. **`Died` with `EvaluateStateMachine = false`.** rustblox still runs the
    health-to-Dead rule. The public page's "no state transitions" wording
    could be read as disabling even death; the original's behaviour is
    unverified.
11. **Auto-rotate rate.** `10 rad/s` is a rustblox choice. The original has no
    rotation-speed property and the public pages only say "gradually"; the
    real turn rate, its speed dependence and its response in first person are
    unknown.
12. **`AnimationPlayed` and procedural animation.** The original's default
    `Animate` script plays real tracks and fires `AnimationPlayed`.
    rustblox's native poses fire no track events. Whether to synthesize
    track objects (with empty asset IDs) is a compatibility decision left
    open.
13. **`HumanoidDescription` defaults.** The scale defaults
    `0.3/1/1/1/0/1` and black colour defaults come from the reference mirror
    `C9`; the narrative pages do not state them. A fresh description applied
    to the default rig therefore paints it black. The original's new-instance
    defaults and its "no change" semantics are not fully documented.
14. **R15 scaling.** `BodyTypeScale` and `ProportionScale` are stored but do
    not alter geometry in this version. The original's R15 proportion curves,
    the interaction with `AutomaticScalingEnabled` and the exact joint-offset
    scaling are not public.
15. **Swimming and climbing sensors.** `WaterAt` is host-defined because
    terrain voxels are out of scope. rustblox treats only `TrussPart` and
    `Climbable`-attributed parts as ladders; the original also climbs ladders
    built from ordinary parts. The entry/exit hysteresis, swim buoyancy and
    surface-jump rule are unverified.
16. **Seats, vehicles and tools.** The seat link, `SeatPart`, vehicle seats
    and tool equip/unequip are specified only as far as the Humanoid state
    transition. Seat welding, `Occupant`, vehicle physics and tool grips are
    owned by other specs or are out of scope.
17. **`StarterCharacter`/`StarterHumanoid` merge.** The exact precedence
    between a custom `StarterCharacter`'s Humanoid values and a
    `StarterHumanoid` instance, and whether `StarterHumanoid` may add parts,
    are not public. rustblox copies the serializable properties and leaves
    the rest of the custom model intact.
18. **Native controller packaging.** The native fallback does not create
    `PlayerModule`, `ControlModule` or `Animate` instances. With
    `--playerscripts roblox|auto` and a content `avatar/scripts` tree the
    instances are installed from the official sources, so a place that
    `require`s the default module or reads the Animate script's child values
    sees them. The native-only path keeps the packaging gap; the observable
    movement/camera contract is identical.
19. **Camera focus, collision and occlusion.** The `0.005 rad/px`,
    `2 rad/s`, `1.1` zoom, `12.5` initial distance, `0.25` collision margin
    and `2.0` occlusion distance are rustblox choices. The original's
    spring, camera push-in, first-person transition and occlusion thresholds
    are not public. `rendering.md`'s `CameraOffset` open question is resolved
    for the default controller by 3.12.2.
20. **Event delivery order.** The exact interleaving of `StateChanged`,
    `Running`, `Touched` and `Died` across deferred drains and replication is
    not public. This spec fixes the enqueue order; the original may deliver
    some of them in a different scheduler phase.
21. **`MoveTo` cancellation event.** rustblox fires `MoveToFinished(false)`
    on every cancellation. The public page only defines the timeout and reach
    results; the cancellation boolean is our choice.
22. **`MaxSlopeAngle` and slide behaviour.** rustblox treats a surface above
    the limit as not a floor and lets the solver slide the character.
    The original may keep `Running` on a steep slope and apply a different
    slide force.
23. **Health/name display distances.** `100` studs for both is taken from
    `StarterPlayer` defaults and the public display guide; the Humanoid's own
    default values are not stated on the class page. The exact fade-out curve
    is out of scope.
24. **Team auto-assignment tie-break.** rustblox uses the `Teams` child
    order. The public page only says "fewest players"; the original's tie
    rule is not published.

## 6. Non-goals and compatibility notes

- **No Roblox assets in the repository.** The real avatar path reads rigs,
  meshes, textures and clothing from the runtime `content-avatar` package and
  asset delivery, and never commits them. A build with no cache and no
  network still has a playable default character (the primitive rig).
- **Roblox scripts are optional runtime content.** The default camera,
  controls and animation are native unless the selected `--playerscripts`
  source provides Roblox's own `PlayerScripts` and character scripts; those
  are loaded from a client install or the git-ignored cache, never committed.
  The runtime `Animate` model's animation IDs are fetched through asset
  delivery under the normal public-asset policy.
- **Best-effort fetching.** Avatar body parts, faces, clothing and
  accessories are fetched only for public assets. A restricted or missing
  asset is skipped; the description keeps its IDs. `HumanoidDescription` IDs
  and `Animation` IDs are stored data; avatar and default animation content is
  requested only when the asset-delivery host is enabled. No fetched bytes are
  committed.
- **Physics boundary.** The Humanoid sets velocities and consumes contacts;
  the solver remains authoritative for collisions, friction and gravity. A
  custom `Workspace.Gravity` changes the jump apex and the fall time exactly
  as the formulas in 4.4/4.5 predict.
- **Script API surface.** The names and signatures in this spec come from
  `T1`. The Luau binding layer, security checks and yielding rules are owned
  by `script-host.md`; this spec fixes the observable results.
- **Numeric determinism.** All timings are in simulated seconds and whole
  worldsteps. Tests must not depend on wall-clock frame times.

## 7. Implementation notes (this repository)

- The character lifecycle, spawn selection, default camera and default
  controls are engine wiring and belong in the `player` crate, which already
  maps the DOM onto subsystems. They must not add a dependency edge between
  `rbx-physics`, `rbx-render`, `rbx-input` and `rbx-gui`.
- The Humanoid controller reads contacts and writes velocity targets through
  `rbx-physics`'s public world API. It must not reach into solver internals.
- The default camera computes a `CFrame` and writes `Camera.CFrame`/`Focus`;
  it does not call renderer internals. Projection remains
  `docs/spec/rendering.md`.
- The default controls consume logical actions from `rbx-input`; raw key,
  touch and gamepad mapping stays in `input.md`.
- The default rig is built from ordinary `Part`, `Motor6D` and
  `WeldConstraint` instances. It must not embed a Roblox mesh or asset ID.
- The procedural animator writes `Motor6D.Transform`. It must not create
  `Animation` instances with Roblox asset IDs.
- The constants in this spec (12.5, 128, 0.5, 16, 50, 7.2, 196.2, 0.1, 0.3,
  0.5, 1.0, 3.0, 8.0, 10, 0.005, 2.0, 1.1, 0.25, 0.5) should live in one
  exported configuration module so tests and the default controller agree.
- `scripts/check.sh` is the gate. This is a documentation change; no Rust
  code is added by this spec.

## 8. rustblox implementation notes

These notes record how the repository wires the behaviour above. They do not
add behaviour; they name the seams a later camera, controls or animation task
consumes.

### 8.1 Modules and ownership

- `player::engine::humanoid` owns `CharacterSystem`: the per-Humanoid runtime,
  the state machine, health and death, `Move`/`MoveTo`, jump intake, the floor
  probe and the player respawn timers. It implements `rbx-script`'s
  `CharacterService` trait and `rbx-script`'s `PhysicsStep` trait.
- `player::engine::character` owns the primitive-part default rig, the joint
  offsets, spawn eligibility and placement, and the numeric constants in
  `CharacterConfig`. `Humanoid` properties remain ordinary reflected
  properties; only writes with rules (`Health`, `MaxHealth`, `JumpPower`,
  `JumpHeight`, `MaxSlopeAngle`, `WalkSpeed`, `HipHeight`, `WalkToPoint`,
  `WalkToPart`) and the engine-owned read-only members are delegated to the
  character service.
- `rbx-script` learns the service through `ScriptContext::set_character_service`;
  the `Humanoid` methods, `Player:LoadCharacter` and `Player:LoadCharacterAsync`
  appear only while a service is installed. `PhysicsStepOutput::signals`
  carries lifecycle and state signals raised inside a physics step; the host
  fires them after the step's tree writes, before `PostSimulation`'s drain.

### 8.2 Frame and replication notes

- The service is the server's physics step. It reconciles the physics mirror,
  runs command intake and the pre-integration velocity target, asks
  `PhysicsWorldProvider` to advance, then probes the post-step floor with four
  downward corner rays of the root footprint. The previous engine state is
  never read from a stale tree: post-step queries use
  `PhysicsWorldProvider::raycast_current`, and corrected poses/velocities are
  queued with `flush_writes`.
- Controller-owned writes use load-mode property writes with the tree's
  script observer suspended. The occurrence remains in the drain queue for
  replication, while the spec's named signals are emitted explicitly. This
  prevents a `Changed` handler from re-entering the controller while its
  borrow is held.
- `CharacterAdded` is enqueued while the model is still unparented; the model
  is attached to `Workspace` by `Engine::advance` after the frame's signal
  drain. Death-joint destruction is deferred the same way so `Died` precedes
  the destruction occurrences.
- `Player.Character` is marked non-replicated in the reflected dump, matching
  section 3.10.6. A server sets the property locally; a client resolves it by
  matching a replicated `Workspace` model with a `Humanoid` to the player by
  name (`ClientCharacterHook`). The link is re-asserted after the character is
  parented so replication can encode the reference once the model has a net
  id.
- The reflection dump stores type-zero defaults for
  `Players.CharacterAutoLoads`, `Players.RespawnTime` and `Players.MaxPlayers`.
  The server controller replaces those placeholders with `true`, `5.0` and
  `12` when the `Players` service appears. A place that serialized the
  placeholder value is indistinguishable; a script write after construction
  always wins.

### 8.3 Choices and known gaps

- A one-stud spawn axis has zero horizontal spread (test vector L7); wider
  axes spread over their central quarter (L9). This is the reading of both
  vectors in 3.11.3.
- The climb sensor accepts a `TrussPart` or a part with a `Climbable` boolean
  attribute; the water sensor is absent because no host `WaterAt` predicate is
  installed yet. `ChangeState(Swimming)` therefore follows the no-water rule
  (3.6.5). Swimming speed and `ChangeState(Climbing)` speed are implemented;
  water entry and ladder entry need the later host sensor.
- The default camera, controls and procedural animation are native engine
  wiring; section 8.5 records their modules, input seam and known gaps. The
  seams they read remain `CharacterSystem::state_of`,
  `Humanoid:GetRelativeVelocityAtFloor`, the ordinary `Motor6D` instances and
  `Humanoid.CameraOffset`.
- `player::engine::avatar` owns the avatar documents, cache and network
  transport, the R15/R6 rig builders, body-part replacement, scales and
  accessory welding. `player::engine::avatar_clothing` owns the 2D clothing
  bake and the R6 atlas rectangles. `rbx-script`'s `humanoid_api` owns the
  `HumanoidDescription`, `Humanoid` appearance and `Players` avatar methods.
- The decal renderer draws overlays as thin, alpha-blended blocks; the scene
  mapper bakes R15 clothing lazily and caches it on the model referent, so a
  replicated client character gets its own correct bake.
- Known gaps: restricted assets cannot load without account authentication
  (typed failures, no retry); layered clothing is never rendered; the R6
  overlay rectangles are an approximation that does not rotate the atlas
  regions for the top and bottom faces; dynamic heads only apply when their
  mesh container is public; the avatar methods are synchronous rather than
  yielding.

### 8.4 Additive physics hooks

`PhysicsWorldProvider` gained `sync_tree`, `part_id`, `raycast_current`,
`blockcast_current`, `part_cframe`, `assembly_linear_velocity`,
`set_part_cframe`, `set_assembly_linear_velocity` and `flush_writes`. They
expose only existing `rbx-physics` operations and the existing private
write-back pass; the solver and its data structures are unchanged.

### 8.5 Native camera, controls and procedural animation

`player::engine` carries the native default player experience described by
sections 3.12-3.14. It is host code, not a `PlayerModule`, `ControlModule` or
`Animate` script. `Engine::player_controller` exposes it for a front end and
for tests. A client with the default `CreateDefaultPlayerModule` and the
Roblox (or original Luau) `PlayerModule` handles its camera and control mapping
through those scripts (`docs/spec/client-app.md`); the native controller then
only reconciles the physics mirror and runs the procedural animator until a
script `AnimationTrack` takes over. A client with the property `false`, or a
`--playerscripts rustblox` build without the fallback modules, keeps the whole
native controller. `engine/character_scripts.rs` loads the default
`Animate`/`Health` models from a content `avatar/scripts` tree, copies
`StarterCharacterScripts` into each character, and inserts the client-only
`Animate` and the place's `LocalScript`s into every player character after
replication.

- `engine/camera.rs` owns the `CameraType.Custom` follow camera. It writes
  `Workspace.CurrentCamera`'s `CFrame` and `Focus` after the frame's physics
  step, and only while the camera type is `Custom` or `Orbital`. `Scriptable`
  leaves both properties untouched. Collision rays and the `Invisicam` and
  `Zoom` occlusion rules use `PhysicsWorldProvider::raycast_current`; the
  numeric choices live in `CameraConfig`. The local character's parts receive
  `LocalTransparencyModifier` 1 in first person and 0 otherwise, except parts
  under an equipped `Tool`'s handle.
- `engine/controls.rs` owns the movement, jump, zoom and mouse-lock bindings
  and the click-to-move ray. `engine/input.rs` captures one
  `ControlSnapshot` per client frame from the `UserInputService` state and its
  ordered `InputEvent` batch. Events whose `gameProcessedEvent` (or
  `processed_by_ui`) is true are dropped before the key, button, stick, touch,
  wheel or pointer state reaches the controller. Camera-relative movement is
  resolved to a world direction in the controller and passed to
  `Humanoid:Move(world, false)`; the root yaw is set to the camera yaw while
  first-person or mouse-locked. The controller also records the frame's move
  vector, jump request, rotation frame and optional root yaw in the character
  system, which a networked client forwards as a `CharacterIntent`.
- `engine/procedural_anim.rs` owns the numeric pose table. It writes
  `Motor6D.Transform` on the five R6/R15 locomotion joints after the frame and
  reads the Humanoid state from `CharacterSystem::state_of`. The authoritative
  host resolves the state from its runtime; a client resolves the replicated
  `NetworkHumanoidState` value and measures the root velocity from replicated
  `CFrame` deltas. Only a Humanoid with neither source (an offline client or a
  replica that predates the property) falls back to inferring a pose from
  `Sit` and `FloorMaterial`. Cycle phases advance by `2*pi*(speed/4)*dt`;
  poses cross-fade over `0.1 s`; the first observed pose for a character is
  applied without a fade. `AnimationConfig` holds the numeric values.
- `Engine::set_local_player` installs the controller on a host that runs an
  offline world (a server tests this path); a client resolves its local player
  from the installed network service. `Player.DevComputerMovementMode =
  Scriptable` suppresses the native `Move`/`Jump` writes, and
  `StarterPlayer.CreateDefaultPlayerModule = false` suppresses the controller
  entirely.

Known gaps and choices in this implementation:

- The reflection dump stores a type-zero default for
  `Player.CameraMinZoomDistance`, `Player.CameraMaxZoomDistance` and
  `Player.DevEnableMouseLock`. The controller treats a non-positive zoom bound
  as the public default (`0.5`/`128`) and also accepts
  `StarterPlayer.EnableMouseLockOption` as the mouse-lock default. A script
  that deliberately writes `false` to `DevEnableMouseLock` in a place whose
  starter option is true therefore keeps mouse lock enabled.
- `Humanoid.RotationType` is hidden and `NotScriptable`. The engine reads it
  through `rbx-dom`'s host-side `Instance::get_property_for_load` path, which
  bypasses the script-access tags without weakening them. The character state
  machine uses the value to choose the facing target only: a
  `Humanoid:Move(direction, true)` call resolves the camera yaw at call time,
  and the native controller passes a world direction, so the direction is
  never rotated twice. Offline, the controller still sets the root yaw
  directly; a networked client instead sends the yaw in its intent and the
  server applies it at the configured auto-rotate rate.
- The camera occlusion member is `DevCameraOcclusionMode`, not
  `Player.OcclusionMode`: the dump has `Player.DevCameraOcclusionMode` and
  `StarterPlayer.DevCameraOcclusionMode` (default `Zoom`). The native camera reads
  the `Player` property and falls back to `Zoom` when it is absent, so the
  `Invisicam` branch is reachable when a place or script sets it to `Invisicam`.
- `CameraType` modes other than `Custom` and `Orbital` (`Fixed`, `Attach`,
  `Watch`, `Track`, `Follow`) are left to their `rendering.md` formulas by a
  later renderer; the default controller does not move the camera for them.
- Mouse lock toggles the controller state but does not write
  `UserInputService.MouseBehavior` or recentre the operating-system cursor;
  those are front-end presentation steps. Mouse-look deltas come from the
  input batch whether or not the service reports a locked pointer.
- Touch has no script-visible virtual stick in `rbx-input`. The native
  controller treats a contact starting in the lower-left region as a virtual
  movement stick, a contact starting in the lower-right region as the jump
  button, and any other single contact drag as camera rotation; two contacts
  pinch-zoom. These regions are rustblox choices recorded in `ControlConfig`.
  The touch auto-jump probe uses the camera's forward direction.
- A script `AnimationTrack` at any priority with a positive current weight
  suppresses the native `Core` pose for that character while it plays. This is
  the coarse reading of
  the priority budget in `tween-animation.md` section 9.4: the native pose is
  the lowest rank, and a higher-priority pose owns the joints. Per-joint track
  weighting needs the animation provider to publish its blended transforms,
  which it does not yet do.
- Networked movement uses `rbx_net`'s `CharacterIntent`, introduced in protocol
  minor `1`. The character system records each controller emission (world move
  vector, jump, rotation frame, root yaw); `Session` forwards the newest
  snapshot on the unreliable lane. `rbx_net` validates rate, sequence,
  magnitude and ownership before the host sees it, and the server applies it
  through the same `Humanoid:Move`/`Jump` runtime path as a script call in the
  receive phase before that frame's physics step. A client's own `Move` and
  `Jump` writes remain local; the authoritative pose returns as ordinary
  `CFrame` replication.
- A client host does not run the character state machine. The server
  publishes `Humanoid.NetworkHumanoidState` on every transition (the property
  is `Hidden` and `NotScriptable` but not `NotReplicated`), and the client's
  character system reads it through the host path. Remote procedural animation
  therefore distinguishes `Jumping`, `Freefall` and the other states from the
  authoritative value, and `CharacterSystem::state_of`/`Humanoid:GetState`
  report that value on a client.
