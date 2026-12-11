# Script API parity

Status: implemented. This file is the contract for the reflection-driven script
API in `rbx-script`: how every class member declared by the reflection database
is presented to Luau, which access rules apply, and how coverage is measured.

## 1. Scope

The contract covers:

- property reads and writes for every reflected property of every class,
  including the `ReadOnly`, `WriteOnly`, `NotScriptable` and `Hidden` rules,
  declared-type conversion, defaults, and missing references;
- events: every reflected event name yields an `RBXScriptSignal`, and
  `GetPropertyChangedSignal` exists for every reflected property;
- functions and callbacks: every reflected name resolves to a Luau function;
  a member without dedicated engine behaviour raises
  `<Class>.<Member> is not implemented` when called;
- the Roblox globals beyond Luau: `time`, `tick`, `elapsedTime`, `version`,
  `ypcall`, `getfenv`/`setfenv`, `settings`, `UserSettings`, and the
  simulated `os.time`/`os.date`/`os.clock`;
- instance metatable hooks through `getmetatable`/`setmetatable`;
- the client-side default camera;
- the coverage harness and its generated table (section 10).

It does not define the engine behaviour behind an implemented member; that
belongs to the subsystem specs (`dom-instance.md`, `humanoid-character.md`,
`physics.md`, and the rest). It also does not define security-label
enforcement: the host currently answers every reflected member regardless of
its `Security` label, which is the D6 open point in `reflection.md`. Presence
and access tags are enforced as described here; security gating is a later
project decision.

## 2. Sources

| Key | Source |
|---|---|
| R1 | `docs/spec/reflection.md`: class, property, event, function, callback and enum descriptors, access tags, scriptability and defaults. |
| R2 | `docs/spec/script-host.md`: the Luau host, scheduling, signals, globals and error reporting. |
| R3 | `docs/spec/dom-instance.md`: instance storage, write validation, coercions and the read filter. |
| S1 | Roblox Creator Documentation, engine API reference: <https://create.roblox.com/docs/reference/engine>. Used for the documented `ReadOnly`/`NotScriptable` behaviour and the global environment. |
| S2 | Roblox Creator Documentation, `Instance`, `Enum`/`EnumItem`, `RBXScriptSignal` data types: <https://create.roblox.com/docs/reference/engine/datatypes>. |
| A1 | `crates/rbx-reflection/data/reflection.bin`: the generated database, tracker commit and client version recorded in `NOTICE.md` and `reflection.md`. |

The generated database is the API contract. The harness in
`crates/player/tests/script_api_coverage.rs` reads it directly, so adding a
member to the database automatically adds it to the coverage check and to the
generated table.

## 3. Member resolution

Indexing an instance resolves, in order:

1. a declared property that is readable through script syntax;
2. a host-owned property (`Name`, `Parent`, `ClassName`, `Archivable`,
   `Player.PlayerGui`, `Player.Character`, the audio/input/GUI/Terrain/
   service-backed reads, and the physics-derived read-only properties);
3. a dedicated method implementation;
4. a reflected function or callback without a dedicated implementation, which
   resolves to the not-implemented function;
5. a DOM or reflected event, which resolves to an `RBXScriptSignal`;
6. a stored property value, then the declaration's default, then the declared
   type's fallback;
7. a child of that name.

A name that is none of these raises the standard
`<name> is not a valid member of <Class>`. A declared property that is not
readable raises the same standard error, so `NotScriptable` and `WriteOnly`
members are invisible to property syntax exactly like unknown names.

## 4. Properties

### 4.1 Access rules

| Declaration | Read | Write |
|---|---|---|
| no access tag | value | accepted and converted |
| `ReadOnly` | value | `property <name> is read-only here` |
| `WriteOnly` | `<name> is not a valid member of <Class>` | accepted and converted |
| `NotScriptable` | `<name> is not a valid member of <Class>` | `<name> is not a valid member of <Class>` |
| `Hidden` | normal (no effect on scripts) | normal (no effect on scripts) |
| `NotBrowsable` | normal (no effect on scripts) | normal (no effect on scripts) |

`Hidden` and `NotBrowsable` are presentation and tooling hints; they never
change script access. `Deprecated` and `NotReplicated` have no script-access
effect either.

### 4.2 Reads

The value comes from the instance tree when the property is stored there,
otherwise from the declaration's default override, otherwise from the
declared type:

- `Bool` reads `false`, numeric types read `0`, string-like types read `""`;
- an enum property with no recorded default reads its value-zero item, or its
  lowest declared item when the enum has no zero;
- `Ref` reads `nil` when unset or when the referent is not in the tree;
- `CFrame`, `Vector*`, `Color3`, `UDim*`, `Rect`, `Ray`, `NumberRange`,
  sequences, `BrickColor` and the other value types read the type's zero value;
- the physics-derived `BasePart` reads (`AssemblyMass`, `Mass`,
  `AssemblyCenterOfMass`, `AssemblyRootPart`) return the neutral value when the
  instance is not in the simulated world: zero mass, the zero vector, `nil`;
- `Source` on a `LuaSourceContainer` remains the documented exception: a game
  script read raises `Source is not accessible from a game script` (see
  `script-host.md` section 4.1);
- a declared type with no Luau bridge (`UniqueId`, `Tags`, `Attributes`,
  `NetAssetRef`, `AssetContentMap`, `Content.Object`, or an
  `Unsupported` declaration such as `TweenInfo` and `QFont`) reads `nil`.

Value types are copied into fresh immutable userdata on every read, so a
script cannot mutate the instance's stored value by mutating the returned
object. Enum values read as `Enum.<Enum>.<Item>` items.

### 4.3 Writes

A writable property converts the Luau value to the declared type and stores it
through the instance tree, which re-validates existence, type and enum items:

| Declared type | Accepted |
|---|---|
| `Float32` | number or integer (rounded to single precision) |
| `Float64` | number or integer |
| `Int32` / `Int64` | integer or number (truncated); `Int32` rejects a value outside its range |
| `Bool` | boolean |
| `String` and string-like types | string |
| `Ref` | an instance of the declared class, or `nil` |
| `Enum` | a declared `EnumItem` of the property's enumeration, or its numeric value |
| value types | the matching datatype userdata (`Vector3`, `Color3`, `UDim2`, ...) |

The packed colour pair is bridged: a `Color3` userdata may be written to a
`Color3uint8` property (channels are quantised) and a stored `Color3uint8`
reads back as a `Color3`. A reference to an instance outside the tree, to an
instance of the wrong class, an enum item the enumeration does not declare, or
a value of the wrong type raises a typed error and leaves the stored value
unchanged.

### 4.4 Transform properties

`CFrame` is the authoritative transform. On every `BasePart` subclass
(`Part`, `MeshPart`, `Terrain`, ...), on `Attachment` and its subclass `Bone`,
and on `Camera`, `Position`, `Orientation` and `Rotation` are live views of
the instance's `CFrame` rather than independent stored values:

- `Position` reads `CFrame.Position`; assigning a `Vector3` keeps the current
  rotation and replaces the translation.
- `Orientation` reads the YXZ Euler triple in degrees, the same angles as
  `CFrame:ToOrientation()`; assigning it keeps the position and rebuilds the
  rotation with `CFrame.fromOrientation`.
- `Rotation` reads the XYZ Euler triple in degrees, the `CFrame.Angles` order;
  assigning it keeps the position and rebuilds the rotation with
  `CFrame.fromEulerAnglesXYZ`.
- Assigning `CFrame` is the canonical write: the three alias reads reflect the
  new frame immediately, and a stale stored alias value is ignored.

A transform-alias write materialises only the new `CFrame`, so the render
snapshot and the physics mirror observe one transform change. For a
`BasePart`, writing `Position` moves only that part and leaves the rest of the
assembly where it is, matching `physics.md` §3.5.5; writing `Orientation` or
`Rotation` does the same. `Attachment.Position` and `Attachment.Orientation`
are local to the parent part, like `Attachment.CFrame`.

`Camera` has no `Position`/`Orientation`/`Rotation` rows in the pinned API
dump; rustblox exposes the same three views for hosts that treat a camera as
a transform-bearing instance. It is a rustblox extension beyond the dump,
and `CFrame` remains the camera's only stored transform.

## 5. Events

Every reflected event name resolves to an `RBXScriptSignal` whose `Connect`,
`Once`, `Wait` and `Disconnect` behave as `script-host.md` defines. An event
without dedicated firing behaviour never fires; it still connects and waits.
`GetPropertyChangedSignal(name)` exists and returns a signal for every
reflected property name, including access-gated ones.

## 6. Functions and callbacks

Every reflected function and every reflected callback resolves to a Luau
function, so `type(instance.Name) == "function"`. A name with a dedicated
implementation is served by the host subsystem that owns it. Any other name is
served by one generic function per class and name that raises

```
<Class>.<Member> is not implemented
```

when called. The function is cached per class and member, so repeated lookups
return the same value.

Callbacks (`RemoteFunction.OnServerInvoke`, `BindableFunction.OnInvoke`,
`MarketplaceService.ProcessReceipt`, and the rest) are assignable: a script
may set a function or `nil`, and reading an assigned callback returns that
function. Reading an unassigned callback returns the generic function
placeholder rather than `nil`; this keeps the member present as a function for
every class, matching the coverage contract. Dedicated callback plumbing
(remote invocation, receipt processing) still takes over once a function is
assigned.

### 6.1 Spatial, assembly and ownership members

The following members have dedicated engine behaviour. The model geometry is
computed from the instance tree (`CFrame` and `Size`), so it is available
without a physics world; the assembly, contact, ownership and awake-count
members ask the installed `WorldQueries` provider and raise
`WorldQueryError::NoProvider` when the context has none.

**Pivots.** `PVInstance:GetPivot()` on a `BasePart` returns
`CFrame * PivotOffset`. On a `Model` it returns the `PrimaryPart`'s pivot when
one is set to a `BasePart`, otherwise the stored `WorldPivot`. A model whose
`WorldPivot` has never been set follows the centre of its bounding box with
identity orientation; `PVInstance:PivotTo` and `Model:MoveTo` end that
behaviour by storing a pivot. Reading `Model.WorldPivot` before it is set
returns the computed pivot. Writing `WorldPivot` from a script, including a
value equal to the creation default, marks it explicit.

`PVInstance:PivotTo(target)` moves the instance, and for a `BasePart` every
part rigidly connected to it, by `target * pivot⁻¹`. `PrimaryPart` is only a
pivot reference: it must be a `BasePart`, but this revision keeps a value that
is not a descendant instead of clearing it at the next simulation step.

**Model geometry.** `Model:GetBoundingBox()` and `Model:GetExtentsSize()`
consider every `BasePart` descendant except `Terrain`. The box is the
smallest oriented box around the parts' world boxes whose axes are the model
pivot's axes; the returned `CFrame` has the pivot's rotation and the box
centre as its position. An empty model returns the identity frame and a zero
vector. `Model:MoveTo(position)` places the primary part, or the first
`BasePart` descendant when there is no primary part, at `position` with
identity rotation, then lifts the whole model above any overlapping part
reported by `WorldRoot:GetPartBoundsInBox` (excluding the model itself) until
the model box is clear, with a `0.001`-stud clearance and at most 64 passes.
`Model:TranslateBy(delta)` applies a world-space translation to every part.

**Scale.** `Model:GetScale()` reads the canonical `Scale` (falling back to
`ScaleFactor`), default `1`. `Model:ScaleTo(scale)` requires a finite positive
factor, multiplies every descendant part's `Size` by `scale / current` and
scales its pivot-local position about the model pivot, and transforms stored
`WorldPivot` values the same way. Other scalable properties (attachment
offsets, constraint lengths, emitter sizes and so on) are outside this
revision's contract.

**Assemblies and contacts.** `BasePart:GetRootPart()` returns
`AssemblyRootPart`. `BasePart:GetVelocityAtPosition(position)` returns the
assembly linear velocity at that world position (`v + ω × (p − COM)`), zero
for an anchored assembly or a part outside the simulated world.
`BasePart:GetConnectedParts(recursive?)` returns the parts joined by active
rigid joints; `recursive` defaults to `false` and `true` returns the whole
assembly. `BasePart:GetTouchingParts()` returns parts whose exact shape
intersects the part's shape, whose `CanCollide` is true and that are not
joined to it by an active `NoCollisionConstraint`; it returns nothing when the
part's own `CanCollide` is false, and parts in the same assembly are not
reported. Parts that merely share a face count as intersecting, matching the
`1e-4` contact tolerance; results outside the physics mirror are omitted.

**Network ownership.** The five ownership members are server-only: every call
from a client or plugin context raises `Network Ownership API can only be
called from the Server`. `CanSetNetworkOwnership` returns `false` plus a
reason for a part outside the `Workspace` and for a part in an anchored
assembly; the anchored reason names `Anchored`. `SetNetworkOwner(player?)`
and `SetNetworkOwnershipAuto()` raise the documented
`Network Ownership API cannot be called on Anchored parts or parts welded to
Anchored parts` for an anchored assembly, and the same not-in-`Workspace`
refusal otherwise. Ownership and automatic mode are per assembly: setting an
owner writes every member part and turns automatic mode off; `nil` makes the
server the manual owner; `SetNetworkOwnershipAuto` restores automatic mode and
`GetNetworkOwnershipAuto` reads it. `GetNetworkOwner` returns the owning
`Player`, or `nil` for the server and for an anchored assembly.

**Awake count.** `Workspace:GetNumAwakeParts()` returns the number of
`BasePart`s in awake, unanchored assemblies; anchored parts never count.

## 7. Globals

| Global | Behaviour |
|---|---|
| `time()` | simulated seconds since boot |
| `tick()` | simulated Unix timestamp: fixed epoch plus seconds since boot |
| `elapsedTime()` | simulated seconds since boot |
| `version()` | the reflection database's client version string |
| `ypcall(f, ...)` | `pcall` with every result returned |
| `getfenv` / `setfenv` | Luau's own implementation, including functions the host created |
| `settings()` | minimal settings object; `GetService(name)` returns a stable writable table per service name |
| `UserSettings()` | the same minimal settings shape |
| `os.clock()` | simulated seconds since boot |
| `os.time([table])` | fixed epoch plus the simulated clock; a table is converted with the usual calendar fields |
| `os.date(format, time)` | UTC formatting on the same fixed epoch; `"*t"` returns the fields table |
| `debug.traceback` | Luau's own implementation (also used by the host's error reporting) |

The fixed epoch is `2026-12-11T00:00:00Z` (Unix `1796947200`), the date of the
pinned reflection client. The host never reads a wall clock, so two runs with
the same frame schedule produce the same timestamps.

`getmetatable(instance)` returns a per-instance metatable table (lazily
created) and `setmetatable(instance, table)` replaces it; both fall back to
Luau's own behaviour for every other value. If the table has an `__index`
function or table it is consulted after ordinary member lookup fails; an
`__newindex` function or table handles an unknown member write; `__tostring`
replaces the default `Instance` string. `__type` is `"Instance"` on the
default table.

## 8. Client camera

A client `Engine` ensures `Workspace.CurrentCamera` names a `Camera` before any
client script boots. When the place has no current camera, the engine creates a
default `Camera` with `CameraType = Custom`, parents it to the `Workspace`, and
assigns it, so the first line of a `LocalScript` can read
`workspace.CurrentCamera` and receive a `Camera` instance. The native camera
controller then drives that same instance.

A script write is authoritative in `Scriptable` mode. The default controller
claims a camera's `CameraType` only while it is still the untouched `Fixed`
default; if a `LocalScript` sets `Scriptable` (or another mode) before the
local character spawns, the character install retargets `CameraSubject` but
leaves `CameraType` alone. Setting `Custom` again resumes the follow camera on
the next frame. The render snapshot reads `Camera.CFrame` from the instance
every frame, so it always presents the latest write.

`Camera:WorldToViewportPoint`, `WorldToScreenPoint`, `ViewportPointToRay` and
`ScreenPointToRay` follow `rendering.md` §3.3.6. The integration layer rebuilds
`rbx-render`'s camera description from the stored properties on every call, so
a write to `CFrame`, `FieldOfView` or the projection properties is visible to
the next call. `Camera.ViewportSize` is written by the client host from the
logical client viewport (`Engine::set_client_size`) and is the fullscreen
projection size for a host with no device cutout; the top-left GUI inset comes
from `GuiService:GetGuiInset()`. `Camera:GetRenderCFrame` returns `CFrame`
because no VR head transform is installed. A read-only `Camera.ViewportSize`
write is rejected, and `FieldOfView` writes are clamped to `[1, 120]`.

## 9. Not implemented

The generic member path deliberately does not claim engine behaviour. A method
that resolves to the not-implemented function has no side effect and no return
value; it raises. A property whose declared type has no Luau bridge reads
`nil`; it is not silently given a made-up datatype. Both cases are visible in
the generated table's "Implemented" column and in the transcript below.

## 10. Coverage

The harness materialises one instance of every class in a permissive tree
(services and abstract bases included, with `DataModel` represented by
`game`), boots a client script, and asserts:

- every declared property either reads without error or, when access-gated,
  refuses with the standard member error;
- every declared function and callback reads as a Luau function;
- every declared event connects, and every property has a working
  `GetPropertyChangedSignal`;
- the per-class member counts the script observes equal the reflection
  database's effective counts.

The test fails if any class is missing, or if a total falls below the recorded
minimum. Regenerate the table below with:

```sh
RBX_UPDATE_SCRIPT_API_DOC=1 cargo test -p player --test script_api_coverage
```

The "Implemented" column counts the function and callback members of that
class's effective set that have dedicated host behaviour. A member without
dedicated behaviour still resolves to a function, but to the not-implemented
placeholder. Totals are class-qualified (an inherited implementation counts for
every class that inherits it); the summary's "Distinct implemented member
names" gives the unique-name figure.

<!-- BEGIN GENERATED COVERAGE -->

Generated from `crates/rbx-reflection/data/reflection.bin` (4b5c98b994505976bace94f57b458306d223e7f2, client 0.750.0.7502041). Regenerate with `RBX_UPDATE_SCRIPT_API_DOC=1 cargo test -p player --test script_api_coverage`.

| Measure | Count |
|---|---:|
| Classes walked | 975 |
| Properties | 29937 |
| Readable properties | 18362 |
| Access-gated properties | 11571 |
| Host-refused properties (`Source`) | 4 |
| Functions | 44552 |
| Callbacks | 21 |
| Events | 11133 |
| Reflected function/callback members | 44573 |
| Members with dedicated behaviour | 17682 |
| Members with the not-implemented placeholder | 26891 |
| Distinct implemented member names | 231 |


| Class | Properties | Readable | Gated | Refused | Functions | Callbacks | Events | Implemented |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `Accessory` | 30 | 18 | 12 | 0 | 42 | 0 | 10 | 18 |
| `AccessoryDescription` | 32 | 21 | 11 | 0 | 43 | 0 | 10 | 18 |
| `AccountService` | 23 | 12 | 11 | 0 | 49 | 0 | 11 | 18 |
| `Accoutrement` | 29 | 17 | 12 | 0 | 42 | 0 | 10 | 18 |
| `AchievementService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `ActivityHistoryEventService` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 18 |
| `Actor` | 41 | 17 | 24 | 0 | 68 | 0 | 10 | 26 |
| `AdGui` | 53 | 40 | 13 | 0 | 47 | 1 | 14 | 18 |
| `AdPlacement` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AdPortal` | 26 | 14 | 12 | 0 | 42 | 0 | 10 | 18 |
| `AdService` | 23 | 12 | 11 | 0 | 66 | 4 | 28 | 18 |
| `AdvancedDragger` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AirController` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AlignOrientation` | 41 | 30 | 11 | 0 | 44 | 0 | 10 | 18 |
| `AlignPosition` | 40 | 29 | 11 | 0 | 44 | 0 | 10 | 18 |
| `AnalyticsService` | 24 | 13 | 11 | 0 | 58 | 0 | 10 | 18 |
| `AngularVelocity` | 33 | 22 | 11 | 0 | 44 | 0 | 10 | 18 |
| `AnimatedImageService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Animation` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AnimationClip` | 28 | 16 | 12 | 0 | 42 | 0 | 10 | 18 |
| `AnimationClipProvider` | 23 | 12 | 11 | 0 | 61 | 0 | 10 | 18 |
| `AnimationConstraint` | 42 | 31 | 11 | 0 | 44 | 0 | 10 | 18 |
| `AnimationController` | 23 | 12 | 11 | 0 | 44 | 0 | 11 | 18 |
| `AnimationFromVideoCreatorService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `AnimationFromVideoCreatorStudioService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `AnimationGraphDefinition` | 28 | 16 | 12 | 0 | 42 | 0 | 10 | 18 |
| `AnimationImportData` | 28 | 17 | 11 | 0 | 45 | 0 | 12 | 18 |
| `AnimationNode` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 2 |
| `AnimationNodeDefinition` | 26 | 14 | 12 | 0 | 46 | 0 | 11 | 18 |
| `AnimationPlayer` | 35 | 22 | 13 | 0 | 48 | 0 | 12 | 18 |
| `AnimationRigData` | 30 | 12 | 18 | 0 | 53 | 0 | 10 | 18 |
| `AnimationStreamTrack` | 29 | 18 | 11 | 0 | 48 | 0 | 11 | 18 |
| `AnimationTrack` | 32 | 21 | 11 | 0 | 59 | 0 | 15 | 18 |
| `AnimationValueNodeDefinition` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AnimationValueOutputDefinition` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Animator` | 92 | 16 | 76 | 0 | 55 | 0 | 17 | 20 |
| `Annotation` | 34 | 22 | 12 | 0 | 45 | 0 | 12 | 18 |
| `AnnotationsService` | 29 | 18 | 11 | 0 | 56 | 0 | 17 | 18 |
| `AppAgeSignalsService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `AppHandle` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 2 |
| `AppLifecycleObserverService` | 23 | 12 | 11 | 0 | 48 | 0 | 16 | 18 |
| `AppRatingPromptService` | 23 | 12 | 11 | 0 | 44 | 0 | 11 | 18 |
| `AppStorageService` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 18 |
| `AppUpdateService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 18 |
| `ArcHandles` | 34 | 18 | 16 | 0 | 42 | 0 | 15 | 18 |
| `AssetCounterService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AssetDeliveryProxy` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AssetImportService` | 23 | 12 | 11 | 0 | 61 | 0 | 12 | 18 |
| `AssetImportSession` | 24 | 13 | 11 | 0 | 61 | 0 | 12 | 18 |
| `AssetManagerService` | 23 | 12 | 11 | 0 | 65 | 0 | 13 | 18 |
| `AssetPatchSettings` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AssetQualityService` | 23 | 12 | 11 | 0 | 53 | 0 | 10 | 18 |
| `AssetService` | 24 | 13 | 11 | 0 | 79 | 0 | 14 | 18 |
| `AssetSoundEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Atmosphere` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AtmosphereSensor` | 26 | 15 | 11 | 0 | 43 | 0 | 11 | 18 |
| `Attachment` | 36 | 25 | 11 | 0 | 47 | 0 | 10 | 18 |
| `AudioAnalyzer` | 27 | 16 | 11 | 0 | 46 | 0 | 11 | 21 |
| `AudioChannelMixer` | 24 | 13 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioChannelSplitter` | 24 | 13 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioChorus` | 27 | 16 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioCompressor` | 30 | 19 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioDeviceInput` | 36 | 24 | 12 | 0 | 47 | 0 | 11 | 21 |
| `AudioDeviceOutput` | 24 | 13 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioDistortion` | 25 | 14 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioEcho` | 29 | 18 | 11 | 0 | 46 | 0 | 11 | 21 |
| `AudioEmitter` | 35 | 24 | 11 | 0 | 52 | 0 | 11 | 28 |
| `AudioEqualizer` | 29 | 18 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioFader` | 25 | 14 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioFilter` | 29 | 18 | 11 | 0 | 46 | 0 | 11 | 21 |
| `AudioFlanger` | 27 | 16 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioFocusService` | 23 | 12 | 11 | 0 | 47 | 0 | 14 | 18 |
| `AudioGate` | 27 | 16 | 11 | 0 | 46 | 0 | 11 | 21 |
| `AudioLimiter` | 27 | 16 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioListener` | 33 | 22 | 11 | 0 | 53 | 0 | 11 | 28 |
| `AudioPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `AudioPitchShifter` | 26 | 15 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioPlayer` | 38 | 27 | 11 | 0 | 50 | 0 | 13 | 25 |
| `AudioRecorder` | 26 | 15 | 11 | 0 | 51 | 0 | 11 | 21 |
| `AudioReverb` | 36 | 25 | 11 | 0 | 46 | 0 | 11 | 21 |
| `AudioSearchParams` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AudioSpeechToText` | 33 | 22 | 11 | 0 | 45 | 0 | 12 | 21 |
| `AudioStreamReader` | 27 | 16 | 11 | 0 | 47 | 0 | 11 | 18 |
| `AudioStreamWriter` | 27 | 16 | 11 | 0 | 47 | 0 | 11 | 18 |
| `AudioTextToSpeech` | 35 | 24 | 11 | 0 | 51 | 0 | 13 | 22 |
| `AudioTremolo` | 30 | 19 | 11 | 0 | 45 | 0 | 11 | 21 |
| `AudioWindSynthesizer` | 28 | 17 | 11 | 0 | 45 | 0 | 11 | 18 |
| `AuroraScript` | 36 | 16 | 19 | 1 | 47 | 0 | 12 | 18 |
| `AuroraScriptObject` | 29 | 17 | 12 | 0 | 44 | 0 | 10 | 18 |
| `AuroraScriptService` | 23 | 12 | 11 | 0 | 51 | 0 | 10 | 18 |
| `AuroraService` | 32 | 16 | 16 | 0 | 56 | 0 | 12 | 18 |
| `AvatarAbilityRules` | 37 | 26 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AvatarAccessoryRules` | 63 | 44 | 19 | 0 | 43 | 0 | 10 | 18 |
| `AvatarAnimationRules` | 72 | 51 | 21 | 0 | 42 | 0 | 10 | 18 |
| `AvatarBodyRules` | 74 | 57 | 17 | 0 | 42 | 0 | 10 | 18 |
| `AvatarChatService` | 26 | 15 | 11 | 0 | 52 | 0 | 13 | 18 |
| `AvatarClothingRules` | 74 | 51 | 23 | 0 | 43 | 0 | 10 | 18 |
| `AvatarCollisionRules` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AvatarCreationService` | 23 | 12 | 11 | 0 | 64 | 0 | 23 | 18 |
| `AvatarEditorService` | 23 | 12 | 11 | 0 | 105 | 0 | 27 | 18 |
| `AvatarEffectDescription` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AvatarImportService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 18 |
| `AvatarRules` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `AvatarSettings` | 25 | 14 | 11 | 0 | 45 | 0 | 12 | 18 |
| `BackendReplicatedStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BackendServerScriptService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BackendServerStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Backpack` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BackpackItem` | 43 | 19 | 24 | 0 | 65 | 0 | 10 | 26 |
| `BadgeService` | 23 | 12 | 11 | 0 | 51 | 0 | 12 | 18 |
| `BallSocketConstraint` | 39 | 27 | 12 | 0 | 44 | 0 | 10 | 18 |
| `BanHistoryPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `BaseCoreGuiConfiguration` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BaseImportData` | 26 | 15 | 11 | 0 | 45 | 0 | 12 | 18 |
| `BasePart` | 103 | 81 | 22 | 0 | 77 | 0 | 16 | 33 |
| `BasePlayerGui` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `BaseRemoteEvent` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BaseScript` | 34 | 16 | 18 | 0 | 42 | 0 | 10 | 18 |
| `BaseWrap` | 36 | 20 | 16 | 0 | 48 | 0 | 11 | 18 |
| `Beam` | 44 | 33 | 11 | 0 | 43 | 0 | 10 | 19 |
| `BevelMesh` | 29 | 15 | 14 | 0 | 42 | 0 | 10 | 18 |
| `BillboardGui` | 63 | 50 | 13 | 0 | 45 | 0 | 11 | 18 |
| `BinaryStringValue` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 18 |
| `BindableEvent` | 23 | 12 | 11 | 0 | 43 | 0 | 11 | 19 |
| `BindableFunction` | 23 | 12 | 11 | 0 | 43 | 1 | 10 | 18 |
| `BlockMesh` | 29 | 15 | 14 | 0 | 42 | 0 | 10 | 18 |
| `BloomEffect` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BlurEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BodyAngularVelocity` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BodyColors` | 35 | 24 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BodyForce` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BodyGyro` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BodyMover` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BodyPartDescription` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BodyPosition` | 29 | 18 | 11 | 0 | 44 | 0 | 11 | 18 |
| `BodyThrust` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BodyVelocity` | 28 | 17 | 11 | 0 | 44 | 0 | 10 | 18 |
| `Bone` | 39 | 28 | 11 | 0 | 47 | 0 | 10 | 18 |
| `BoolValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `BoxHandleAdornment` | 37 | 26 | 11 | 0 | 42 | 0 | 14 | 18 |
| `BranchService` | 23 | 12 | 11 | 0 | 56 | 0 | 13 | 18 |
| `Breakpoint` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BrickColorValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `BrowserService` | 23 | 12 | 11 | 0 | 51 | 0 | 14 | 18 |
| `BubbleChatConfiguration` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BubbleChatMessageProperties` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 18 |
| `BugReporterService` | 23 | 12 | 11 | 0 | 43 | 0 | 11 | 18 |
| `BuoyancySensor` | 26 | 15 | 11 | 0 | 43 | 0 | 11 | 18 |
| `CFrameValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `CSGDictionaryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CacheableContentProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CallingService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 18 |
| `CalloutService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `Camera` | 44 | 31 | 13 | 0 | 62 | 0 | 12 | 25 |
| `CanvasGroup` | 82 | 61 | 21 | 0 | 48 | 0 | 29 | 18 |
| `Capture` | 8 | 8 | 0 | 0 | 3 | 0 | 1 | 2 |
| `CaptureService` | 23 | 12 | 11 | 0 | 101 | 0 | 24 | 18 |
| `CapturesPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `CapturesViewConfiguration` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CatalogPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `ChangeHistoryService` | 23 | 12 | 11 | 0 | 52 | 0 | 14 | 18 |
| `ChangeHistoryStreamingService` | 23 | 12 | 11 | 0 | 42 | 0 | 14 | 18 |
| `ChannelSelectorSoundEffect` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ChannelTabsConfiguration` | 35 | 24 | 11 | 0 | 44 | 0 | 10 | 18 |
| `CharacterAppearance` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CharacterMesh` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Chat` | 27 | 16 | 11 | 0 | 55 | 0 | 20 | 18 |
| `ChatInputBarConfiguration` | 42 | 31 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ChatWindowConfiguration` | 40 | 29 | 11 | 0 | 43 | 0 | 10 | 18 |
| `ChatWindowMessageProperties` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ChorusSoundEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ClickDetector` | 26 | 15 | 11 | 0 | 42 | 0 | 16 | 18 |
| `ClientReplicator` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 18 |
| `ClientStorageService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `ClimbController` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Clothing` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 18 |
| `CloudCRUDService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CloudClientService` | 27 | 16 | 11 | 0 | 50 | 0 | 11 | 18 |
| `CloudExecutionService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CloudLocalizationTable` | 28 | 15 | 13 | 0 | 59 | 0 | 10 | 18 |
| `Clouds` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ClusterPacketCache` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Collaborator` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CollaboratorsService` | 23 | 12 | 11 | 0 | 48 | 0 | 18 | 18 |
| `CollectionService` | 23 | 12 | 11 | 0 | 52 | 0 | 14 | 18 |
| `Color3Value` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `ColorCorrectionEffect` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ColorGradingEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CommerceService` | 23 | 12 | 11 | 0 | 48 | 0 | 16 | 18 |
| `CompositeValueCurve` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `CompressorSoundEffect` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ComputeFunctionEditingService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ComputeFunctionService` | 23 | 12 | 11 | 0 | 50 | 0 | 15 | 18 |
| `ConeHandleAdornment` | 39 | 28 | 11 | 0 | 42 | 0 | 14 | 18 |
| `ConfigService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `ConfigSnapshot` | 4 | 4 | 0 | 0 | 6 | 0 | 2 | 2 |
| `Configuration` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ConfigureServerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ConnectivityService` | 24 | 13 | 11 | 0 | 43 | 0 | 10 | 18 |
| `Constraint` | 29 | 18 | 11 | 0 | 44 | 0 | 10 | 18 |
| `ContentProvider` | 25 | 14 | 11 | 0 | 57 | 0 | 11 | 22 |
| `ContextActionService` | 23 | 12 | 11 | 0 | 68 | 0 | 18 | 25 |
| `ControlState` | 25 | 13 | 12 | 0 | 56 | 0 | 11 | 18 |
| `Controller` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 18 |
| `ControllerBase` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ControllerManager` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ControllerPartSensor` | 32 | 21 | 11 | 0 | 44 | 0 | 11 | 18 |
| `ControllerSensor` | 24 | 13 | 11 | 0 | 43 | 0 | 11 | 18 |
| `ControllerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CookiesService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CoreGui` | 25 | 14 | 11 | 0 | 47 | 0 | 11 | 18 |
| `CoreGuiConfiguration` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CorePackages` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CoreScript` | 34 | 16 | 18 | 0 | 42 | 0 | 10 | 18 |
| `CoreScriptDebuggingManagerHelper` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CoreScriptSyncService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `CornerWedgePart` | 103 | 81 | 22 | 0 | 77 | 0 | 16 | 33 |
| `CreationDBService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CreatorStoreService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `CrossDMCommandService` | 23 | 12 | 11 | 0 | 45 | 0 | 12 | 18 |
| `CrossDMScriptChangeListener` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 18 |
| `CurveAnimation` | 28 | 16 | 12 | 0 | 42 | 0 | 10 | 18 |
| `CustomEvent` | 24 | 12 | 12 | 0 | 44 | 0 | 12 | 18 |
| `CustomEventReceiver` | 24 | 13 | 11 | 0 | 43 | 0 | 13 | 18 |
| `CustomFaceControls` | 75 | 63 | 12 | 0 | 46 | 0 | 11 | 18 |
| `CustomLog` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `CustomSoundEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `CylinderHandleAdornment` | 40 | 29 | 11 | 0 | 42 | 0 | 14 | 18 |
| `CylinderMesh` | 29 | 15 | 14 | 0 | 42 | 0 | 10 | 18 |
| `CylindricalConstraint` | 61 | 50 | 11 | 0 | 44 | 0 | 10 | 18 |
| `DataModel` | 48 | 34 | 14 | 0 | 86 | 1 | 25 | 21 |
| `DataModelChangeLogService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DataModelDiff` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 2 |
| `DataModelMesh` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DataModelSession` | 25 | 14 | 11 | 0 | 42 | 0 | 12 | 18 |
| `DataStore` | 23 | 12 | 11 | 0 | 54 | 0 | 10 | 28 |
| `DataStoreGetOptions` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DataStoreIncrementOptions` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 20 |
| `DataStoreInfo` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DataStoreKey` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DataStoreKeyInfo` | 26 | 15 | 11 | 0 | 44 | 0 | 10 | 20 |
| `DataStoreKeyPages` | 25 | 14 | 11 | 0 | 44 | 0 | 10 | 20 |
| `DataStoreListingPages` | 25 | 14 | 11 | 0 | 44 | 0 | 10 | 20 |
| `DataStoreObjectVersionInfo` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DataStoreOptions` | 24 | 13 | 11 | 0 | 43 | 0 | 10 | 18 |
| `DataStorePages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 20 |
| `DataStoreService` | 25 | 14 | 11 | 0 | 48 | 0 | 10 | 24 |
| `DataStoreSetOptions` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 20 |
| `DataStoreVersionPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 20 |
| `Debris` | 24 | 13 | 11 | 0 | 45 | 0 | 10 | 18 |
| `DebugSettings` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DebuggablePluginWatcher` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DebuggerBreakpoint` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DebuggerConnection` | 27 | 16 | 11 | 0 | 60 | 0 | 15 | 18 |
| `DebuggerConnectionManager` | 24 | 13 | 11 | 0 | 46 | 0 | 13 | 18 |
| `DebuggerLuaResponse` | 28 | 17 | 11 | 0 | 43 | 0 | 10 | 18 |
| `DebuggerManager` | 24 | 13 | 11 | 0 | 49 | 0 | 12 | 18 |
| `DebuggerUIService` | 23 | 12 | 11 | 0 | 53 | 0 | 12 | 18 |
| `DebuggerVariable` | 28 | 17 | 11 | 0 | 44 | 0 | 10 | 18 |
| `DebuggerWatch` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Decal` | 52 | 40 | 12 | 0 | 42 | 0 | 10 | 18 |
| `DeferredAssetManagerService` | 26 | 15 | 11 | 0 | 44 | 0 | 11 | 18 |
| `DepthOfFieldEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DesignFoundationsService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `DeviceDisplayService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `DeviceIdService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `Dialog` | 33 | 22 | 11 | 0 | 46 | 0 | 11 | 18 |
| `DialogChoice` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DigitsRigDescription` | 64 | 53 | 11 | 0 | 51 | 0 | 10 | 18 |
| `DisplayWakeLock` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DistortionSoundEffect` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DockWidgetPluginGui` | 48 | 35 | 13 | 0 | 48 | 0 | 23 | 18 |
| `DoubleConstrainedValue` | 27 | 16 | 11 | 0 | 42 | 0 | 11 | 18 |
| `DraftsService` | 23 | 12 | 11 | 0 | 52 | 0 | 16 | 18 |
| `DragDetector` | 57 | 42 | 15 | 0 | 47 | 0 | 23 | 18 |
| `Dragger` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `DraggerService` | 42 | 31 | 11 | 0 | 42 | 0 | 10 | 18 |
| `DynamicRotate` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `EchoSoundEffect` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 18 |
| `EditableImage` | 6 | 3 | 3 | 0 | 14 | 0 | 1 | 3 |
| `EditableMesh` | 6 | 3 | 3 | 0 | 98 | 0 | 1 | 3 |
| `EditableService` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 18 |
| `EditorSourceService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `EncodingService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 18 |
| `EqualizerSoundEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `EulerRotationCurve` | 24 | 13 | 11 | 0 | 47 | 0 | 10 | 18 |
| `EventIngestService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `ExampleV2Service` | 23 | 12 | 11 | 0 | 43 | 0 | 11 | 18 |
| `ExecutedRemoteCommand` | 2 | 2 | 0 | 0 | 6 | 0 | 2 | 2 |
| `ExperienceAuthService` | 23 | 12 | 11 | 0 | 43 | 0 | 12 | 18 |
| `ExperienceInviteOptions` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ExperienceNotificationService` | 23 | 12 | 11 | 0 | 45 | 0 | 12 | 18 |
| `ExperienceService` | 23 | 12 | 11 | 0 | 60 | 0 | 15 | 18 |
| `ExperienceStateCaptureService` | 27 | 16 | 11 | 0 | 45 | 0 | 11 | 18 |
| `ExperienceStateRecordingService` | 24 | 12 | 12 | 0 | 51 | 0 | 12 | 18 |
| `ExplorerFilter` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 18 |
| `ExplorerFilterAutocompleter` | 25 | 14 | 11 | 0 | 43 | 0 | 10 | 18 |
| `ExplorerServiceVisibilityService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `Explosion` | 31 | 20 | 11 | 0 | 42 | 0 | 11 | 18 |
| `ExternalIdentityService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `FaceAnimatorService` | 27 | 16 | 11 | 0 | 48 | 0 | 12 | 18 |
| `FaceControls` | 74 | 62 | 12 | 0 | 43 | 0 | 11 | 18 |
| `FaceInstance` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FacialAgeEstimationService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `FacialAnimationRecordingService` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `FacialAnimationStreamingServiceStats` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `FacialAnimationStreamingServiceV2` | 24 | 13 | 11 | 0 | 48 | 0 | 10 | 18 |
| `FacialAnimationStreamingSubsessionStats` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FacsImportData` | 26 | 15 | 11 | 0 | 45 | 0 | 12 | 18 |
| `Feature` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FeatureMatchingService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `FeatureMatchingSession` | 2 | 2 | 0 | 0 | 14 | 0 | 1 | 2 |
| `FeatureMatchingTable` | 25 | 13 | 12 | 0 | 43 | 0 | 10 | 18 |
| `FeatureRestrictionManager` | 23 | 12 | 11 | 0 | 42 | 0 | 17 | 18 |
| `FeatureSearchParams` | 12 | 12 | 0 | 0 | 11 | 0 | 1 | 2 |
| `File` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `FileManagerService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `FileMesh` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FilePickerService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `FileSyncReplicationService` | 23 | 12 | 11 | 0 | 42 | 0 | 12 | 18 |
| `Fire` | 31 | 20 | 11 | 0 | 43 | 0 | 10 | 18 |
| `Flag` | 54 | 30 | 24 | 0 | 67 | 0 | 15 | 26 |
| `FlagStand` | 108 | 85 | 23 | 0 | 77 | 0 | 17 | 33 |
| `FlagStandService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FlangeSoundEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FloatCurve` | 25 | 13 | 12 | 0 | 49 | 0 | 10 | 18 |
| `FloorWire` | 35 | 24 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FluidForceSensor` | 29 | 18 | 11 | 0 | 44 | 0 | 11 | 18 |
| `FlyweightService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Folder` | 26 | 14 | 12 | 0 | 42 | 0 | 10 | 18 |
| `FollowRotationBoneBehavior` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FollowTwistBoneBehavior` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ForceField` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FormFactorPart` | 106 | 83 | 23 | 0 | 77 | 0 | 16 | 33 |
| `Frame` | 80 | 59 | 21 | 0 | 48 | 0 | 29 | 18 |
| `FriendPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `FriendService` | 23 | 12 | 11 | 0 | 43 | 0 | 14 | 18 |
| `FriendsCallingInstance` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FriendsCallingParticipant` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `FriendsCallingService` | 23 | 12 | 11 | 0 | 48 | 0 | 10 | 18 |
| `FunctionalTest` | 29 | 13 | 16 | 0 | 47 | 0 | 10 | 18 |
| `GameDownloaderService` | 23 | 12 | 11 | 0 | 45 | 0 | 12 | 18 |
| `GamePassService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `GameSettings` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `GamepadService` | 24 | 13 | 11 | 0 | 47 | 0 | 11 | 18 |
| `GeneratedFolder` | 26 | 14 | 12 | 0 | 43 | 0 | 10 | 18 |
| `GenerationService` | 23 | 12 | 11 | 0 | 66 | 0 | 12 | 18 |
| `GenericChallengeService` | 23 | 12 | 11 | 0 | 47 | 0 | 15 | 18 |
| `GenericSettings` | 23 | 12 | 11 | 0 | 46 | 0 | 14 | 20 |
| `Geometry` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `GeometryService` | 23 | 12 | 11 | 0 | 57 | 0 | 10 | 18 |
| `GetTextBoundsParams` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `GlobalDataStore` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 18 |
| `GlobalSettings` | 23 | 12 | 11 | 0 | 51 | 0 | 14 | 20 |
| `Glue` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 18 |
| `GongService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `GroundController` | 37 | 26 | 11 | 0 | 42 | 0 | 10 | 18 |
| `GroupImportData` | 29 | 18 | 11 | 0 | 45 | 0 | 12 | 18 |
| `GroupService` | 23 | 12 | 11 | 0 | 49 | 0 | 11 | 18 |
| `GuiBase` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `GuiBase2d` | 40 | 27 | 13 | 0 | 42 | 0 | 11 | 18 |
| `GuiBase3d` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `GuiButton` | 91 | 64 | 27 | 0 | 48 | 0 | 37 | 18 |
| `GuiLabel` | 79 | 58 | 21 | 0 | 48 | 0 | 29 | 18 |
| `GuiMain` | 52 | 39 | 13 | 0 | 44 | 0 | 11 | 18 |
| `GuiObject` | 79 | 58 | 21 | 0 | 48 | 0 | 29 | 18 |
| `GuiService` | 48 | 30 | 18 | 0 | 107 | 1 | 32 | 21 |
| `GuidRegistryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `HSRDataContentProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `HandleAdornment` | 34 | 23 | 11 | 0 | 42 | 0 | 14 | 18 |
| `Handles` | 35 | 19 | 16 | 0 | 42 | 0 | 15 | 18 |
| `HandlesBase` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `HapticEffect` | 28 | 16 | 12 | 0 | 46 | 0 | 11 | 18 |
| `HapticService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `HarmonyService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Hat` | 29 | 17 | 12 | 0 | 42 | 0 | 10 | 18 |
| `HeapProfilerService` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 18 |
| `HeatmapQueryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `HeatmapService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `HeightmapImporterService` | 23 | 12 | 11 | 0 | 49 | 0 | 12 | 18 |
| `HiddenPlayerService` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 18 |
| `HiddenSurfaceRemovalAsset` | 25 | 12 | 13 | 0 | 42 | 0 | 10 | 18 |
| `Highlight` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 18 |
| `HingeConstraint` | 44 | 33 | 11 | 0 | 44 | 0 | 10 | 18 |
| `Hint` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Hole` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Hopper` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `HopperBin` | 47 | 21 | 26 | 0 | 67 | 0 | 13 | 26 |
| `HttpRbxApiService` | 23 | 12 | 11 | 0 | 48 | 0 | 10 | 18 |
| `HttpRequest` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `HttpService` | 24 | 13 | 11 | 0 | 59 | 0 | 10 | 25 |
| `Humanoid` | 83 | 51 | 32 | 0 | 88 | 0 | 39 | 28 |
| `HumanoidController` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 18 |
| `HumanoidDescription` | 68 | 54 | 14 | 0 | 50 | 0 | 12 | 18 |
| `HumanoidRigDescription` | 134 | 123 | 11 | 0 | 62 | 0 | 10 | 18 |
| `IKControl` | 34 | 23 | 11 | 0 | 49 | 0 | 10 | 18 |
| `ILegacyStudioBridge` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `IXPService` | 23 | 12 | 11 | 0 | 63 | 0 | 13 | 18 |
| `ImageButton` | 109 | 82 | 27 | 0 | 49 | 0 | 37 | 18 |
| `ImageHandleAdornment` | 38 | 27 | 11 | 0 | 42 | 0 | 14 | 18 |
| `ImageLabel` | 93 | 72 | 21 | 0 | 49 | 0 | 29 | 18 |
| `ImageScreenCaptureService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ImportSession` | 24 | 13 | 11 | 0 | 46 | 0 | 12 | 18 |
| `IncrementalPatchBuilder` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 18 |
| `InputAction` | 33 | 16 | 17 | 0 | 46 | 0 | 14 | 19 |
| `InputActionLabel` | 91 | 70 | 21 | 0 | 48 | 0 | 29 | 18 |
| `InputBinding` | 48 | 35 | 13 | 0 | 44 | 0 | 10 | 19 |
| `InputContext` | 27 | 15 | 12 | 0 | 43 | 0 | 11 | 18 |
| `InputDebugService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `InputObject` | 28 | 17 | 11 | 0 | 43 | 0 | 10 | 18 |
| `InputReplayService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `InsertService` | 24 | 13 | 11 | 0 | 64 | 0 | 11 | 22 |
| `Instance` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `InstanceAdornment` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `InstanceExtensionsService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `InstanceFileSyncService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 18 |
| `InstanceRegistryService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `IntConstrainedValue` | 27 | 16 | 11 | 0 | 42 | 0 | 11 | 18 |
| `IntValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `IntegrityService` | 23 | 12 | 11 | 0 | 42 | 1 | 10 | 18 |
| `IntentService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `InternalMessagingService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `InternalMessagingServiceVerifier` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `InternalSyncItem` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `InternalSyncService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `IntersectOperation` | 135 | 93 | 42 | 0 | 78 | 0 | 16 | 33 |
| `InventoryPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `JointImportData` | 26 | 15 | 11 | 0 | 45 | 0 | 12 | 18 |
| `JointInstance` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `JointsService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 18 |
| `KeyboardService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Keyframe` | 24 | 13 | 11 | 0 | 48 | 0 | 10 | 18 |
| `KeyframeMarker` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `KeyframeSequence` | 29 | 17 | 12 | 0 | 45 | 0 | 10 | 18 |
| `KeyframeSequenceProvider` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 18 |
| `LanguageService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `LayerCollector` | 45 | 32 | 13 | 0 | 44 | 0 | 11 | 18 |
| `LegacyStudioBridge` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Light` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Lighting` | 47 | 35 | 12 | 0 | 49 | 0 | 11 | 18 |
| `LineForce` | 34 | 23 | 11 | 0 | 44 | 0 | 10 | 18 |
| `LineHandleAdornment` | 36 | 25 | 11 | 0 | 42 | 0 | 14 | 18 |
| `LinearVelocity` | 43 | 32 | 11 | 0 | 44 | 0 | 10 | 18 |
| `LinkedInstanceService` | 23 | 12 | 11 | 0 | 50 | 0 | 12 | 18 |
| `LinkingService` | 23 | 12 | 11 | 0 | 55 | 0 | 11 | 18 |
| `LiveScriptingService` | 24 | 12 | 12 | 0 | 42 | 0 | 22 | 18 |
| `LiveSyncService` | 24 | 13 | 11 | 0 | 43 | 0 | 11 | 18 |
| `LoadedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 3 |
| `LoadedFileService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `LocalDebuggerConnection` | 27 | 16 | 11 | 0 | 60 | 0 | 15 | 18 |
| `LocalScript` | 35 | 16 | 18 | 1 | 43 | 0 | 10 | 18 |
| `LocalStorageService` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 18 |
| `LocalizationService` | 35 | 19 | 16 | 0 | 57 | 0 | 13 | 18 |
| `LocalizationTable` | 28 | 15 | 13 | 0 | 59 | 0 | 10 | 18 |
| `LodDataEntity` | 36 | 13 | 23 | 0 | 42 | 0 | 10 | 18 |
| `LodDataService` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 18 |
| `LogReporterService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `LogService` | 23 | 12 | 11 | 0 | 56 | 0 | 22 | 18 |
| `Logger` | 4 | 4 | 0 | 0 | 9 | 0 | 2 | 2 |
| `LoginService` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 18 |
| `LuaSettings` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `LuaSourceContainer` | 30 | 12 | 18 | 0 | 42 | 0 | 10 | 18 |
| `LuaWebService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `LuauExpression` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 2 |
| `LuauExpressionService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `LuauScriptAnalyzerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `MLModelDeliveryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `MLService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `MLSession` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `MakeupDescription` | 27 | 16 | 11 | 0 | 43 | 0 | 10 | 18 |
| `ManualGlue` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ManualSurfaceJointInstance` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ManualWeld` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `MarkerCurve` | 25 | 13 | 12 | 0 | 46 | 0 | 10 | 18 |
| `MarketplaceService` | 23 | 12 | 11 | 0 | 117 | 1 | 65 | 30 |
| `MatchmakingService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `MaterialGenerationService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `MaterialImportData` | 37 | 26 | 11 | 0 | 45 | 0 | 12 | 18 |
| `MaterialService` | 65 | 13 | 52 | 0 | 50 | 0 | 12 | 18 |
| `MaterialVariant` | 43 | 28 | 15 | 0 | 42 | 0 | 10 | 18 |
| `MemStorageConnection` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `MemStorageService` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 19 |
| `MemoryStoreDistributedCounter` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `MemoryStoreHashMap` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 23 |
| `MemoryStoreHashMapPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 20 |
| `MemoryStoreQueue` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `MemoryStoreService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 21 |
| `MemoryStoreSortedMap` | 23 | 12 | 11 | 0 | 48 | 0 | 10 | 24 |
| `MeshContentProvider` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `MeshImportData` | 47 | 36 | 11 | 0 | 45 | 0 | 12 | 18 |
| `MeshPart` | 132 | 98 | 34 | 0 | 79 | 0 | 16 | 33 |
| `Message` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `MessageBusConnection` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `MessageBusService` | 23 | 12 | 11 | 0 | 55 | 0 | 10 | 18 |
| `MessagingService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 20 |
| `MetaBreakpoint` | 33 | 22 | 11 | 0 | 49 | 0 | 10 | 18 |
| `MetaBreakpointContext` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 18 |
| `MetaBreakpointManager` | 23 | 12 | 11 | 0 | 45 | 0 | 14 | 18 |
| `MicroProfilerService` | 24 | 13 | 11 | 0 | 46 | 0 | 11 | 18 |
| `Model` | 41 | 17 | 24 | 0 | 65 | 0 | 10 | 26 |
| `ModelInfoService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `ModerationService` | 23 | 12 | 11 | 0 | 48 | 0 | 11 | 18 |
| `ModuleScript` | 34 | 13 | 20 | 1 | 42 | 0 | 10 | 18 |
| `MomentsService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `Motor` | 34 | 22 | 12 | 0 | 43 | 0 | 10 | 18 |
| `Motor6D` | 40 | 24 | 16 | 0 | 43 | 0 | 10 | 18 |
| `MotorFeature` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Mouse` | 37 | 26 | 11 | 0 | 42 | 0 | 21 | 18 |
| `MouseService` | 23 | 12 | 11 | 0 | 42 | 0 | 12 | 18 |
| `MultipleDocumentInterfaceInstance` | 24 | 13 | 11 | 0 | 42 | 0 | 12 | 18 |
| `NavigationGenerator` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `NavigationLink` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `NavigationModifier` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `NavigationService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `NegateOperation` | 136 | 93 | 43 | 0 | 78 | 0 | 16 | 33 |
| `NetworkClient` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 18 |
| `NetworkMarker` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 18 |
| `NetworkPeer` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `NetworkReplicator` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `NetworkServer` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `NetworkSettings` | 41 | 29 | 12 | 0 | 42 | 0 | 10 | 18 |
| `NoCollisionConstraint` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Noise` | 25 | 14 | 11 | 0 | 44 | 0 | 10 | 18 |
| `NonReplicatedCSGDictionaryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `NotificationService` | 27 | 16 | 11 | 0 | 52 | 0 | 19 | 18 |
| `NumberPose` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `NumberValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `Object` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 2 |
| `ObjectValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `OmniRecommendationsService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `OpenCloudApiV1` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `OpenCloudService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 18 |
| `OperationGraph` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `OrderedDataStore` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 25 |
| `OutfitPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `OutputLink` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `PVAdornment` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PVInstance` | 25 | 12 | 13 | 0 | 44 | 0 | 10 | 20 |
| `PackageLink` | 40 | 21 | 19 | 0 | 42 | 0 | 10 | 18 |
| `PackageService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 18 |
| `PackageUIService` | 23 | 12 | 11 | 0 | 49 | 0 | 12 | 18 |
| `Packages` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Pages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 20 |
| `Pants` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 18 |
| `ParabolaAdornment` | 33 | 22 | 11 | 0 | 43 | 0 | 10 | 18 |
| `Part` | 107 | 84 | 23 | 0 | 77 | 0 | 16 | 33 |
| `PartAdornment` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PartOperation` | 135 | 93 | 42 | 0 | 78 | 0 | 16 | 33 |
| `PartOperationAsset` | 25 | 12 | 13 | 0 | 42 | 0 | 10 | 18 |
| `ParticipantHandle` | 2 | 2 | 0 | 0 | 10 | 0 | 1 | 2 |
| `ParticleEmitter` | 81 | 70 | 11 | 0 | 45 | 0 | 12 | 20 |
| `ParticleEmitter2D` | 73 | 62 | 11 | 0 | 45 | 0 | 12 | 18 |
| `PartyEmulatorService` | 23 | 12 | 11 | 0 | 51 | 0 | 11 | 18 |
| `PatchBundlerFileWatch` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PatchMapping` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Path` | 24 | 13 | 11 | 0 | 46 | 0 | 12 | 18 |
| `Path2D` | 32 | 20 | 12 | 0 | 56 | 0 | 11 | 18 |
| `Path3D` | 23 | 12 | 11 | 0 | 55 | 0 | 11 | 18 |
| `PathfindingLink` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PathfindingModifier` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PathfindingService` | 24 | 13 | 11 | 0 | 46 | 0 | 10 | 18 |
| `PausedState` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PausedStateBreakpoint` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PausedStateException` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PerformanceControlService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `PermissionsService` | 23 | 12 | 11 | 0 | 49 | 0 | 11 | 18 |
| `PhysicsActivitySensor` | 27 | 16 | 11 | 0 | 43 | 0 | 11 | 18 |
| `PhysicsService` | 23 | 12 | 11 | 0 | 59 | 0 | 11 | 18 |
| `PhysicsSettings` | 79 | 68 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PickedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 3 |
| `PinShortcutService` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 18 |
| `PitchShiftSoundEffect` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PlaceAssetIdsService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PlaceSettings` | 23 | 12 | 11 | 0 | 226 | 0 | 10 | 18 |
| `PlaceStatsService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PlacesService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `Plane` | 29 | 18 | 11 | 0 | 44 | 0 | 10 | 18 |
| `PlaneConstraint` | 29 | 18 | 11 | 0 | 44 | 0 | 10 | 18 |
| `Platform` | 107 | 84 | 23 | 0 | 77 | 0 | 18 | 33 |
| `PlatformCloudStorageService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `PlatformFriendsService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 18 |
| `PlatformLibraries` | 23 | 12 | 11 | 0 | 42 | 0 | 12 | 18 |
| `Player` | 98 | 68 | 30 | 0 | 134 | 0 | 51 | 20 |
| `PlayerData` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PlayerDataService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PlayerEmulatorService` | 31 | 20 | 11 | 0 | 45 | 0 | 10 | 18 |
| `PlayerGui` | 27 | 15 | 12 | 0 | 46 | 0 | 11 | 18 |
| `PlayerHydrationService` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 18 |
| `PlayerListConfiguration` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PlayerMouse` | 37 | 26 | 11 | 0 | 42 | 0 | 21 | 18 |
| `PlayerScripts` | 23 | 12 | 11 | 0 | 54 | 0 | 14 | 18 |
| `PlayerViewService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `Players` | 39 | 26 | 13 | 0 | 79 | 0 | 29 | 18 |
| `Plugin` | 31 | 20 | 11 | 0 | 92 | 2 | 16 | 18 |
| `PluginAction` | 31 | 20 | 11 | 0 | 42 | 0 | 11 | 18 |
| `PluginCapabilities` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PluginConnection` | 6 | 5 | 1 | 0 | 5 | 0 | 1 | 2 |
| `PluginConnectionService` | 23 | 12 | 11 | 0 | 44 | 0 | 11 | 18 |
| `PluginDebugService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PluginDragEvent` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PluginGui` | 47 | 34 | 13 | 0 | 47 | 0 | 23 | 18 |
| `PluginGuiService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PluginManagementService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `PluginManager` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `PluginManagerInterface` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `PluginMenu` | 26 | 15 | 11 | 0 | 48 | 0 | 10 | 18 |
| `PluginMouse` | 37 | 26 | 11 | 0 | 42 | 0 | 22 | 18 |
| `PluginPolicyService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `PluginToolbar` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `PluginToolbarButton` | 27 | 16 | 11 | 0 | 44 | 0 | 12 | 18 |
| `PointLight` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PointsService` | 23 | 12 | 11 | 0 | 46 | 0 | 11 | 18 |
| `PolicyService` | 25 | 14 | 11 | 0 | 45 | 0 | 10 | 18 |
| `PopLatencyService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `Pose` | 28 | 17 | 11 | 0 | 45 | 0 | 10 | 18 |
| `PoseBase` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PostEffect` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Preloaded` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `PrismaticConstraint` | 44 | 33 | 11 | 0 | 44 | 0 | 10 | 18 |
| `ProceduralBehaviorSchedulerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ProceduralModel` | 45 | 20 | 25 | 0 | 67 | 0 | 10 | 26 |
| `ProcessInstancePhysicsService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ProjectService` | 24 | 12 | 12 | 0 | 54 | 0 | 21 | 18 |
| `ProximityPrompt` | 39 | 28 | 11 | 0 | 44 | 0 | 22 | 18 |
| `ProximityPromptService` | 26 | 15 | 11 | 0 | 42 | 0 | 18 | 18 |
| `PublishService` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 18 |
| `PyramidHandleAdornment` | 39 | 28 | 11 | 0 | 42 | 0 | 14 | 18 |
| `QWidgetPluginGui` | 48 | 35 | 13 | 0 | 47 | 0 | 23 | 18 |
| `QueueMessage` | 26 | 15 | 11 | 0 | 43 | 0 | 10 | 18 |
| `QueueService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `RTAnimationTracker` | 28 | 17 | 11 | 0 | 43 | 0 | 12 | 18 |
| `RayValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `RbxAnalyticsService` | 23 | 12 | 11 | 0 | 63 | 0 | 10 | 18 |
| `RealtimeMedia` | 27 | 16 | 11 | 0 | 48 | 0 | 14 | 18 |
| `RecommendationPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `RecommendationService` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 18 |
| `ReflectionMetadata` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataCallbacks` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataClass` | 44 | 33 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataClasses` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataEnum` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataEnumItem` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataEnums` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataEvents` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataFunctions` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataItem` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataMember` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataProperties` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionMetadataYieldFunctions` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ReflectionService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 18 |
| `RelativeGui` | 79 | 58 | 21 | 0 | 48 | 0 | 29 | 18 |
| `RemoteCommandService` | 23 | 12 | 11 | 0 | 48 | 0 | 18 | 18 |
| `RemoteCursorService` | 23 | 12 | 11 | 0 | 42 | 0 | 16 | 18 |
| `RemoteDebuggerServer` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RemoteEvent` | 23 | 12 | 11 | 0 | 45 | 0 | 13 | 21 |
| `RemoteFunction` | 23 | 12 | 11 | 0 | 44 | 2 | 14 | 20 |
| `RenderSettings` | 38 | 27 | 11 | 0 | 43 | 0 | 10 | 18 |
| `RenderingTest` | 38 | 27 | 11 | 0 | 43 | 0 | 11 | 18 |
| `ReplicatedFirst` | 23 | 12 | 11 | 0 | 46 | 0 | 13 | 18 |
| `ReplicatedStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RequestOrchestratorService` | 23 | 12 | 11 | 0 | 50 | 0 | 20 | 18 |
| `ReverbSoundEffect` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RibbonNotificationService` | 23 | 12 | 11 | 0 | 43 | 0 | 14 | 18 |
| `RigidConstraint` | 30 | 19 | 11 | 0 | 44 | 0 | 10 | 18 |
| `RobloxPluginGuiService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RobloxReplicatedStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RobloxSerializableInstance` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RobloxServerStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RocketPropulsion` | 35 | 23 | 12 | 0 | 45 | 0 | 11 | 19 |
| `RodConstraint` | 35 | 24 | 11 | 0 | 44 | 0 | 10 | 18 |
| `RolloutValidation` | 40 | 12 | 28 | 0 | 42 | 0 | 10 | 18 |
| `RolloutValidationService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RomarkRbxAnalyticsService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RomarkService` | 23 | 12 | 11 | 0 | 43 | 0 | 11 | 18 |
| `RootImportData` | 52 | 41 | 11 | 0 | 45 | 0 | 12 | 18 |
| `RopeConstraint` | 38 | 27 | 11 | 0 | 44 | 0 | 10 | 18 |
| `Rotate` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RotateP` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RotateV` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RotationCurve` | 25 | 13 | 12 | 0 | 49 | 0 | 10 | 18 |
| `RtMessagingService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `RunService` | 26 | 15 | 11 | 0 | 76 | 0 | 20 | 20 |
| `RunningAverageItemDouble` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `RunningAverageItemInt` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `RunningAverageTimeIntervalItem` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `RuntimeContentService` | 23 | 12 | 11 | 0 | 42 | 0 | 13 | 18 |
| `RuntimeScriptService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SafetyService` | 24 | 13 | 11 | 0 | 56 | 0 | 13 | 18 |
| `SceneAnalysisService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 18 |
| `SceneSnapshot` | 2 | 2 | 0 | 0 | 6 | 0 | 1 | 2 |
| `ScreenGui` | 52 | 39 | 13 | 0 | 44 | 0 | 11 | 18 |
| `ScreenshotCapture` | 8 | 8 | 0 | 0 | 3 | 0 | 1 | 2 |
| `ScreenshotHud` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Script` | 35 | 16 | 18 | 1 | 43 | 0 | 10 | 18 |
| `ScriptBuilder` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ScriptChangeService` | 23 | 12 | 11 | 0 | 42 | 0 | 15 | 18 |
| `ScriptCloneWatcher` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ScriptCloneWatcherHelper` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ScriptCommitService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ScriptContext` | 24 | 13 | 11 | 0 | 50 | 0 | 12 | 18 |
| `ScriptDebugger` | 29 | 16 | 13 | 0 | 54 | 0 | 16 | 18 |
| `ScriptDebuggerService` | 23 | 12 | 11 | 0 | 52 | 1 | 11 | 18 |
| `ScriptDiagnosticsService` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 18 |
| `ScriptDocument` | 23 | 12 | 11 | 0 | 64 | 0 | 12 | 18 |
| `ScriptEditorService` | 23 | 12 | 11 | 0 | 62 | 0 | 14 | 18 |
| `ScriptProfilerService` | 23 | 12 | 11 | 0 | 50 | 0 | 13 | 18 |
| `ScriptRegistrationService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `ScriptRuntime` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ScriptScannerService` | 23 | 12 | 11 | 0 | 42 | 0 | 14 | 18 |
| `ScriptService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `ScrollingFrame` | 106 | 85 | 21 | 0 | 53 | 0 | 29 | 18 |
| `Seat` | 109 | 86 | 23 | 0 | 78 | 0 | 18 | 33 |
| `Selection` | 29 | 18 | 11 | 0 | 48 | 0 | 12 | 18 |
| `SelectionBox` | 33 | 22 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SelectionHighlightManager` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SelectionLasso` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SelectionPartLasso` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SelectionPointLasso` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SelectionSphere` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SelfViewConfiguration` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SensorBase` | 24 | 13 | 11 | 0 | 43 | 0 | 11 | 18 |
| `SerializationService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `ServerReplicator` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `ServerScriptService` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 18 |
| `ServerStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ServiceProvider` | 23 | 12 | 11 | 0 | 46 | 0 | 14 | 20 |
| `ServiceVisibilityService` | 25 | 14 | 11 | 0 | 43 | 0 | 11 | 18 |
| `SessionCheckService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SessionService` | 23 | 12 | 11 | 0 | 60 | 0 | 11 | 18 |
| `SessionStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SharedTableRegistry` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `Shirt` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 18 |
| `ShirtGraphic` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SkateboardController` | 25 | 14 | 11 | 0 | 47 | 0 | 12 | 18 |
| `SkateboardPlatform` | 113 | 89 | 24 | 0 | 78 | 0 | 23 | 33 |
| `Skin` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Sky` | 44 | 33 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SlidingBallConstraint` | 44 | 33 | 11 | 0 | 44 | 0 | 10 | 18 |
| `SlimAnimationDataEntity` | 32 | 12 | 20 | 0 | 42 | 0 | 10 | 18 |
| `SlimAnimationReplicationService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SlimContentProvider` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `SlimDebugSettings` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `SlimReplicationService` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 18 |
| `SlimService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Smoke` | 30 | 19 | 11 | 0 | 43 | 0 | 10 | 18 |
| `SmoothVoxelsUpgraderService` | 23 | 12 | 11 | 0 | 44 | 0 | 11 | 18 |
| `Snap` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SocialService` | 23 | 12 | 11 | 0 | 67 | 1 | 25 | 18 |
| `SolidModelContentProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Sound` | 56 | 43 | 13 | 0 | 52 | 0 | 22 | 22 |
| `SoundEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SoundGroup` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SoundService` | 40 | 28 | 12 | 0 | 69 | 0 | 20 | 23 |
| `SoundShimService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Sparkles` | 28 | 17 | 11 | 0 | 43 | 0 | 10 | 18 |
| `SpawnLocation` | 112 | 89 | 23 | 0 | 77 | 0 | 16 | 33 |
| `SpawnerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SpecialMesh` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SphereHandleAdornment` | 37 | 26 | 11 | 0 | 42 | 0 | 14 | 18 |
| `SpotLight` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SpringConstraint` | 40 | 29 | 11 | 0 | 44 | 0 | 10 | 18 |
| `StackFrame` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StandalonePluginScripts` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StandardPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `StandardQueue` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `StartPageService` | 23 | 12 | 11 | 0 | 59 | 0 | 13 | 18 |
| `StarterCharacterScripts` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StarterGear` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StarterGui` | 33 | 19 | 14 | 0 | 50 | 0 | 11 | 22 |
| `StarterPack` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StarterPlayer` | 57 | 41 | 16 | 0 | 45 | 0 | 10 | 18 |
| `StarterPlayerScripts` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StartupMessageService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `StateMachineDefinition` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StateMachineTransitionDefinition` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Stats` | 47 | 36 | 11 | 0 | 53 | 0 | 10 | 18 |
| `StatsItem` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `Status` | 41 | 17 | 24 | 0 | 65 | 0 | 10 | 26 |
| `StopWatchReporter` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `StringValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `Studio` | 234 | 223 | 11 | 0 | 43 | 0 | 11 | 18 |
| `StudioActionOverride` | 5 | 5 | 0 | 0 | 4 | 0 | 2 | 2 |
| `StudioAssetService` | 23 | 12 | 11 | 0 | 56 | 0 | 15 | 18 |
| `StudioAttachment` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StudioCallout` | 29 | 18 | 11 | 0 | 43 | 0 | 10 | 18 |
| `StudioCameraService` | 27 | 16 | 11 | 0 | 45 | 0 | 16 | 18 |
| `StudioCaptureService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 18 |
| `StudioData` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StudioDeviceEmulatorService` | 23 | 12 | 11 | 0 | 48 | 0 | 12 | 18 |
| `StudioDeviceSimulatorService` | 23 | 12 | 11 | 0 | 60 | 0 | 11 | 18 |
| `StudioObjectBase` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StudioPublishService` | 24 | 13 | 11 | 0 | 53 | 0 | 15 | 18 |
| `StudioScreenshotCapture` | 29 | 18 | 11 | 0 | 45 | 0 | 10 | 18 |
| `StudioScriptDebugEventListener` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StudioSdkService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `StudioService` | 37 | 26 | 11 | 0 | 68 | 0 | 20 | 18 |
| `StudioTestService` | 24 | 13 | 11 | 0 | 50 | 0 | 10 | 18 |
| `StudioTheme` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `StudioUserService` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StudioWidget` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `StudioWidgetsService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 18 |
| `StyleBase` | 23 | 12 | 11 | 0 | 45 | 0 | 11 | 18 |
| `StyleDerive` | 26 | 14 | 12 | 0 | 42 | 0 | 10 | 18 |
| `StyleLink` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `StyleQuery` | 32 | 13 | 19 | 0 | 46 | 0 | 10 | 18 |
| `StyleRule` | 29 | 15 | 14 | 0 | 56 | 0 | 12 | 18 |
| `StyleSheet` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 18 |
| `StylingService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 18 |
| `SunRaysEffect` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SurfaceAppearance` | 40 | 29 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SurfaceGui` | 60 | 47 | 13 | 0 | 44 | 0 | 11 | 18 |
| `SurfaceGuiBase` | 48 | 35 | 13 | 0 | 44 | 0 | 11 | 18 |
| `SurfaceLight` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SurfaceSelection` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SwimController` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SyncScriptBuilder` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `SystemThemeService` | 23 | 12 | 11 | 0 | 48 | 0 | 11 | 18 |
| `TaskScheduler` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Team` | 28 | 17 | 11 | 0 | 43 | 0 | 12 | 18 |
| `TeamCreateData` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 18 |
| `TeamCreatePublishService` | 23 | 12 | 11 | 0 | 42 | 0 | 13 | 18 |
| `TeamCreateService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `Teams` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `TelemetryService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 18 |
| `TeleportAsyncResult` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TeleportOptions` | 29 | 18 | 11 | 0 | 44 | 0 | 10 | 20 |
| `TeleportService` | 24 | 13 | 11 | 0 | 68 | 0 | 18 | 27 |
| `TemporaryCageMeshProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TemporaryScriptService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Terrain` | 124 | 93 | 31 | 0 | 135 | 0 | 17 | 54 |
| `TerrainDetail` | 39 | 26 | 13 | 0 | 42 | 0 | 10 | 18 |
| `TerrainIterateOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 2 |
| `TerrainModifyOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 2 |
| `TerrainReadOperation` | 2 | 2 | 0 | 0 | 3 | 0 | 2 | 2 |
| `TerrainRegion` | 29 | 14 | 15 | 0 | 46 | 0 | 10 | 18 |
| `TerrainWriteOperation` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TestCase` | 6 | 6 | 0 | 0 | 11 | 0 | 1 | 2 |
| `TestCoordinatorService` | 23 | 12 | 11 | 0 | 48 | 0 | 10 | 18 |
| `TestExecutionContext` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `TestFailure` | 6 | 6 | 0 | 0 | 6 | 0 | 1 | 2 |
| `TestResult` | 11 | 11 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TestRunResult` | 9 | 9 | 0 | 0 | 4 | 0 | 1 | 2 |
| `TestService` | 37 | 26 | 11 | 0 | 83 | 0 | 13 | 18 |
| `TestSuite` | 4 | 4 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TextBox` | 124 | 100 | 24 | 0 | 53 | 0 | 32 | 21 |
| `TextBoxService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TextButton` | 120 | 92 | 28 | 0 | 49 | 0 | 37 | 18 |
| `TextChannel` | 26 | 15 | 11 | 0 | 49 | 2 | 11 | 18 |
| `TextChannelWindow` | 84 | 63 | 21 | 0 | 48 | 0 | 29 | 18 |
| `TextChatCommand` | 29 | 18 | 11 | 0 | 42 | 0 | 11 | 18 |
| `TextChatConfigurations` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TextChatMessage` | 48 | 36 | 12 | 0 | 42 | 0 | 10 | 18 |
| `TextChatMessageProperties` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TextChatService` | 32 | 21 | 11 | 0 | 66 | 3 | 40 | 18 |
| `TextDocument` | 24 | 13 | 11 | 0 | 43 | 0 | 10 | 18 |
| `TextFilterResult` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `TextFilterTranslatedResult` | 25 | 14 | 11 | 0 | 44 | 0 | 10 | 18 |
| `TextGenerator` | 27 | 16 | 11 | 0 | 43 | 0 | 10 | 18 |
| `TextLabel` | 108 | 86 | 22 | 0 | 49 | 0 | 29 | 18 |
| `TextService` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 18 |
| `TextSource` | 28 | 16 | 12 | 0 | 42 | 0 | 10 | 18 |
| `Texture` | 56 | 44 | 12 | 0 | 42 | 0 | 10 | 18 |
| `TextureGenerationPartGroup` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `TextureGenerationService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 18 |
| `TextureGenerationUnwrappingRequest` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `ThirdPartyUserService` | 26 | 15 | 11 | 0 | 49 | 0 | 11 | 18 |
| `ThreadState` | 27 | 16 | 11 | 0 | 43 | 0 | 10 | 18 |
| `TimerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ToastNotificationService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `Tool` | 53 | 29 | 24 | 0 | 67 | 0 | 15 | 26 |
| `Torque` | 31 | 20 | 11 | 0 | 44 | 0 | 10 | 18 |
| `TorsionSpringConstraint` | 39 | 28 | 11 | 0 | 44 | 0 | 10 | 18 |
| `TotalCountTimeIntervalItem` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 18 |
| `TouchInputService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TouchTransmitter` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TraceRouteService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TracerService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `TrackerLodController` | 27 | 16 | 11 | 0 | 46 | 0 | 11 | 18 |
| `TrackerStreamAnimation` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Trail` | 41 | 30 | 11 | 0 | 43 | 0 | 11 | 19 |
| `Translator` | 24 | 13 | 11 | 0 | 45 | 0 | 10 | 18 |
| `TremoloSoundEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `TriangleMeshPart` | 117 | 89 | 28 | 0 | 77 | 0 | 16 | 33 |
| `TrussPart` | 104 | 82 | 22 | 0 | 77 | 0 | 16 | 33 |
| `TutorialService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 18 |
| `Tween` | 26 | 15 | 11 | 0 | 45 | 0 | 11 | 18 |
| `TweenBase` | 24 | 13 | 11 | 0 | 45 | 0 | 11 | 18 |
| `TweenService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 21 |
| `UGCAvatarService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UGCValidationService` | 23 | 12 | 11 | 0 | 109 | 0 | 10 | 18 |
| `UIAspectRatioConstraint` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIBase` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIBlur` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIComponent` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIConstraint` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UICorner` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIDragDetector` | 46 | 35 | 11 | 0 | 46 | 0 | 13 | 18 |
| `UIDragDetectorService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIFlexItem` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIGradient` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIGridLayout` | 34 | 23 | 11 | 0 | 44 | 0 | 10 | 18 |
| `UIGridStyleLayout` | 28 | 17 | 11 | 0 | 44 | 0 | 10 | 18 |
| `UILayout` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIListLayout` | 35 | 22 | 13 | 0 | 44 | 0 | 10 | 18 |
| `UIPadding` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIPageLayout` | 38 | 27 | 11 | 0 | 48 | 0 | 13 | 18 |
| `UIScale` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIShadow` | 33 | 22 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UISizeConstraint` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UIStroke` | 33 | 22 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UITableLayout` | 32 | 21 | 11 | 0 | 44 | 0 | 10 | 18 |
| `UITextSizeConstraint` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `UnionOperation` | 135 | 93 | 42 | 0 | 78 | 0 | 16 | 33 |
| `UniqueIdLookupService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 18 |
| `UniversalConstraint` | 33 | 22 | 11 | 0 | 44 | 0 | 10 | 18 |
| `UnreliableRemoteEvent` | 23 | 12 | 11 | 0 | 45 | 0 | 13 | 21 |
| `UnvalidatedAssetService` | 24 | 12 | 12 | 0 | 45 | 0 | 10 | 18 |
| `UserGameSettings` | 99 | 79 | 20 | 0 | 53 | 0 | 13 | 18 |
| `UserInputService` | 49 | 38 | 11 | 0 | 73 | 0 | 38 | 36 |
| `UserService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 18 |
| `UserSettings` | 23 | 12 | 11 | 0 | 49 | 0 | 14 | 20 |
| `UserStorageService` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 18 |
| `VRService` | 41 | 30 | 11 | 0 | 50 | 0 | 15 | 18 |
| `VRStatusService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ValueBase` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `ValueCurve` | 26 | 14 | 12 | 0 | 50 | 0 | 10 | 18 |
| `Vector3Curve` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 18 |
| `Vector3Value` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 18 |
| `VectorForce` | 32 | 21 | 11 | 0 | 44 | 0 | 10 | 18 |
| `VehicleController` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 18 |
| `VehicleSeat` | 114 | 92 | 22 | 0 | 78 | 0 | 18 | 33 |
| `VelocityMotor` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 18 |
| `VersionControlService` | 25 | 13 | 12 | 0 | 42 | 0 | 20 | 18 |
| `VideoCapture` | 10 | 10 | 0 | 0 | 3 | 0 | 1 | 2 |
| `VideoCaptureService` | 25 | 14 | 11 | 0 | 45 | 0 | 14 | 18 |
| `VideoDeviceInput` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 18 |
| `VideoDisplay` | 86 | 65 | 21 | 0 | 51 | 0 | 30 | 21 |
| `VideoFrame` | 96 | 73 | 23 | 0 | 51 | 0 | 37 | 18 |
| `VideoPlayer` | 38 | 24 | 14 | 0 | 50 | 0 | 14 | 21 |
| `VideoSampler` | 4 | 4 | 0 | 0 | 4 | 0 | 1 | 2 |
| `VideoScreenCaptureService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `VideoService` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 18 |
| `ViewportCamera` | 44 | 31 | 13 | 0 | 62 | 0 | 12 | 25 |
| `ViewportFrame` | 88 | 65 | 23 | 0 | 49 | 0 | 29 | 18 |
| `VirtualFileSystem` | 23 | 12 | 11 | 0 | 54 | 0 | 10 | 18 |
| `VirtualInput` | 3 | 3 | 0 | 0 | 10 | 0 | 1 | 2 |
| `VirtualInputManager` | 24 | 13 | 11 | 0 | 67 | 0 | 12 | 18 |
| `VirtualUser` | 23 | 12 | 11 | 0 | 55 | 0 | 10 | 18 |
| `VisibilityCheckDispatcher` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `Visit` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `VisualizationMode` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 18 |
| `VisualizationModeCategory` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 18 |
| `VisualizationModeService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `VoiceChatInternal` | 24 | 13 | 11 | 0 | 68 | 0 | 15 | 18 |
| `VoiceChatService` | 33 | 22 | 11 | 0 | 60 | 0 | 54 | 18 |
| `VoxelBuffer` | 2 | 2 | 0 | 0 | 11 | 0 | 1 | 2 |
| `WebSocketClient` | 24 | 13 | 11 | 0 | 44 | 0 | 13 | 18 |
| `WebSocketService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 18 |
| `WebStreamClient` | 3 | 3 | 0 | 0 | 5 | 0 | 5 | 2 |
| `WebViewService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 18 |
| `WedgePart` | 106 | 83 | 23 | 0 | 77 | 0 | 16 | 33 |
| `Weld` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 18 |
| `WeldConstraint` | 32 | 16 | 16 | 0 | 42 | 0 | 10 | 18 |
| `WindowProtocolService` | 23 | 12 | 11 | 0 | 58 | 0 | 11 | 18 |
| `Wire` | 28 | 17 | 11 | 0 | 43 | 0 | 10 | 19 |
| `WireframeHandleAdornment` | 36 | 25 | 11 | 0 | 47 | 0 | 14 | 18 |
| `Workspace` | 120 | 52 | 68 | 0 | 119 | 0 | 13 | 34 |
| `WorkspaceAnnotation` | 36 | 24 | 12 | 0 | 47 | 0 | 12 | 18 |
| `WorldModel` | 49 | 24 | 25 | 0 | 103 | 0 | 11 | 33 |
| `WorldRoot` | 48 | 23 | 25 | 0 | 103 | 0 | 11 | 33 |
| `WrapContentProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 18 |
| `WrapDeformer` | 36 | 20 | 16 | 0 | 51 | 0 | 11 | 18 |
| `WrapLayer` | 56 | 36 | 20 | 0 | 48 | 0 | 11 | 18 |
| `WrapTarget` | 39 | 21 | 18 | 0 | 50 | 0 | 11 | 18 |
| `WrapTextureTransfer` | 26 | 15 | 11 | 0 | 43 | 0 | 10 | 18 |

<!-- END GENERATED COVERAGE -->
