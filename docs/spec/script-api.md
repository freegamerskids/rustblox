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
- a declared type with no Luau bridge (`UniqueId`, `NetAssetRef`,
  `AssetContentMap`, `Content.Object`, or an `Unsupported` declaration such as
  `TweenInfo` and `QFont`) reads `nil`;
- `Attributes` and `Tags` variants bridge to a fresh table: the attribute map
  is a string-keyed dictionary of converted attribute values and the tag list
  is an array of strings. The pinned `Instance.Attributes` and
  `Instance.Tags` properties are `NotScriptable`, so scripts see their data
  through the attribute and tag methods; the bridge keeps the generic
  property path well-defined for metadata that declares these types.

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

### 6.2 Instance data, tags, players, run context and GUI geometry

**Attributes.** `Instance:SetAttribute`, `GetAttribute`, `GetAttributes` and
`GetAttributeChangedSignal`, plus the `AttributeChanged` event, implement
`dom-instance.md` section 6. `nil` removes an attribute, assigning an equal
value emits nothing, and the general event precedes the per-name signal. An
attribute value round-trips through the same datatype bridge as a property
value; unsupported values and invalid names raise without changing the map.
`GetAttributes` returns a fresh dictionary.

**Tags.** `Instance:AddTag`, `RemoveTag`, `HasTag`, `GetTags` and the
`CollectionService` methods `AddTag`, `RemoveTag`, `GetTags`, `HasTag`,
`GetTagged`, `GetAllTags`, `GetInstanceAddedSignal` and
`GetInstanceRemovedSignal` share the tree's tag set (`dom-instance.md` section
7). Adding an existing tag or removing an absent one is a no-op. `GetTags`
returns insertion order. `GetTagged` and `GetAllTags` are `DataModel`-scoped
snapshots, so a tagged detached instance is stored but not returned until it
enters the tree. The two per-tag instance signals fire on successful tag
changes inside the `DataModel` and when a tagged instance enters or leaves it;
repeated calls for one tag return the same signal object. An embedded NUL is
rejected by the tree.

**Players.** `Players:GetPlayers()` returns the direct `Player` children in
join order, reading the live tree on every call. `GetPlayerFromCharacter`
matches a `Player.Character` reference exactly and returns `nil` for `nil` or
an unmatched model. `GetPlayerByUserId` matches the stored `UserId` and
returns `nil` when no player has it. `PlayerAdded`, `PlayerRemoving` and the
`Players` child signals are the replication events of
`net-replication.md` section 3.14.

**RunService context.** `RunService:IsServer()` is true in a server context,
`IsClient()` in a client context and `IsStudio()` in a plugin context; the
other two are false in each case. `BindToRenderStep(name, priority,
callback)` replaces any binding with the same name and keeps the others in
ascending integer priority, then insertion order for equal priorities.
`UnbindFromRenderStep(name)` removes a binding. The callbacks run at the
render step before `RenderStepped`, then `PreRender`
(`frame-pipeline.md` section 3.5, row 11); a server context raises on
`BindToRenderStep` and never dispatches the render events.

**GUI computed geometry.** `GuiObject.AbsolutePosition`, `AbsoluteSize`,
`AbsoluteRotation`, text objects' `TextBounds` and `ScrollingFrame`'s
`AbsoluteCanvasSize` are read-only stored values written from the GUI layout
(`gui-layout.md` sections 4.2, 7.2 and 10). The windowed client writes them in
`GuiFrame::build`; a headless client `Engine` refreshes them with the
deterministic monospace font at the end of every frame, so a script reads the
previous frame's final geometry. A value equal to the stored one is not
rewritten, so a steady frame emits no change events.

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
| Readable properties | 13463 |
| Access-gated properties | 16470 |
| Host-refused properties (`Source`) | 4 |
| Functions | 44552 |
| Callbacks | 21 |
| Events | 11133 |
| Reflected function/callback members | 44573 |
| Members with dedicated behaviour | 26325 |
| Members with the not-implemented placeholder | 18248 |
| Distinct implemented member names | 2016 |


| Class | Properties | Readable | Gated | Refused | Functions | Callbacks | Events | Implemented |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `Accessory` | 30 | 14 | 16 | 0 | 42 | 0 | 10 | 25 |
| `AccessoryDescription` | 32 | 17 | 15 | 0 | 43 | 0 | 10 | 25 |
| `AccountService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 32 |
| `Accoutrement` | 29 | 13 | 16 | 0 | 42 | 0 | 10 | 25 |
| `AchievementService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `ActivityHistoryEventService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 25 |
| `Actor` | 41 | 13 | 28 | 0 | 68 | 0 | 10 | 33 |
| `AdGui` | 53 | 31 | 22 | 0 | 47 | 1 | 14 | 28 |
| `AdPlacement` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AdPortal` | 26 | 9 | 17 | 0 | 42 | 0 | 10 | 25 |
| `AdService` | 23 | 8 | 15 | 0 | 66 | 4 | 28 | 46 |
| `AdvancedDragger` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AirController` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AlignOrientation` | 41 | 26 | 15 | 0 | 44 | 0 | 10 | 25 |
| `AlignPosition` | 40 | 25 | 15 | 0 | 44 | 0 | 10 | 25 |
| `AnalyticsService` | 24 | 8 | 16 | 0 | 58 | 0 | 10 | 25 |
| `AngularVelocity` | 33 | 18 | 15 | 0 | 44 | 0 | 10 | 25 |
| `AnimatedImageService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Animation` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AnimationClip` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 25 |
| `AnimationClipProvider` | 23 | 8 | 15 | 0 | 61 | 0 | 10 | 33 |
| `AnimationConstraint` | 42 | 26 | 16 | 0 | 44 | 0 | 10 | 25 |
| `AnimationController` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 25 |
| `AnimationFromVideoCreatorService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `AnimationFromVideoCreatorStudioService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `AnimationGraphDefinition` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 25 |
| `AnimationImportData` | 28 | 13 | 15 | 0 | 45 | 0 | 12 | 28 |
| `AnimationNode` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 2 |
| `AnimationNodeDefinition` | 26 | 10 | 16 | 0 | 46 | 0 | 11 | 25 |
| `AnimationPlayer` | 35 | 15 | 20 | 0 | 48 | 0 | 12 | 26 |
| `AnimationRigData` | 30 | 8 | 22 | 0 | 53 | 0 | 10 | 34 |
| `AnimationStreamTrack` | 29 | 14 | 15 | 0 | 48 | 0 | 11 | 31 |
| `AnimationTrack` | 32 | 17 | 15 | 0 | 59 | 0 | 15 | 29 |
| `AnimationValueNodeDefinition` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AnimationValueOutputDefinition` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Animator` | 92 | 12 | 80 | 0 | 55 | 0 | 17 | 34 |
| `Annotation` | 34 | 8 | 26 | 0 | 45 | 0 | 12 | 28 |
| `AnnotationsService` | 29 | 8 | 21 | 0 | 56 | 0 | 17 | 39 |
| `AppAgeSignalsService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `AppHandle` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 2 |
| `AppLifecycleObserverService` | 23 | 8 | 15 | 0 | 48 | 0 | 16 | 31 |
| `AppRatingPromptService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 27 |
| `AppStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 29 |
| `AppUpdateService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 30 |
| `ArcHandles` | 34 | 14 | 20 | 0 | 42 | 0 | 15 | 25 |
| `AssetCounterService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AssetDeliveryProxy` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AssetImportService` | 23 | 8 | 15 | 0 | 61 | 0 | 12 | 44 |
| `AssetImportSession` | 24 | 8 | 16 | 0 | 61 | 0 | 12 | 44 |
| `AssetManagerService` | 23 | 8 | 15 | 0 | 65 | 0 | 13 | 48 |
| `AssetPatchSettings` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AssetQualityService` | 23 | 8 | 15 | 0 | 53 | 0 | 10 | 36 |
| `AssetService` | 24 | 8 | 16 | 0 | 79 | 0 | 14 | 34 |
| `AssetSoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Atmosphere` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AtmosphereSensor` | 26 | 11 | 15 | 0 | 43 | 0 | 11 | 25 |
| `Attachment` | 36 | 21 | 15 | 0 | 47 | 0 | 10 | 25 |
| `AudioAnalyzer` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 28 |
| `AudioChannelMixer` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioChannelSplitter` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioChorus` | 27 | 12 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioCompressor` | 30 | 14 | 16 | 0 | 45 | 0 | 11 | 28 |
| `AudioDeviceInput` | 36 | 13 | 23 | 0 | 47 | 0 | 11 | 28 |
| `AudioDeviceOutput` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioDistortion` | 25 | 10 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioEcho` | 29 | 14 | 15 | 0 | 46 | 0 | 11 | 29 |
| `AudioEmitter` | 35 | 18 | 17 | 0 | 52 | 0 | 11 | 35 |
| `AudioEqualizer` | 29 | 13 | 16 | 0 | 45 | 0 | 11 | 28 |
| `AudioFader` | 25 | 10 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioFilter` | 29 | 13 | 16 | 0 | 46 | 0 | 11 | 28 |
| `AudioFlanger` | 27 | 12 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioFocusService` | 23 | 8 | 15 | 0 | 47 | 0 | 14 | 30 |
| `AudioGate` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 29 |
| `AudioLimiter` | 27 | 11 | 16 | 0 | 45 | 0 | 11 | 28 |
| `AudioListener` | 33 | 16 | 17 | 0 | 53 | 0 | 11 | 35 |
| `AudioPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `AudioPitchShifter` | 26 | 11 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioPlayer` | 38 | 22 | 16 | 0 | 50 | 0 | 13 | 32 |
| `AudioRecorder` | 26 | 11 | 15 | 0 | 51 | 0 | 11 | 28 |
| `AudioReverb` | 36 | 21 | 15 | 0 | 46 | 0 | 11 | 29 |
| `AudioSearchParams` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AudioSpeechToText` | 33 | 11 | 22 | 0 | 45 | 0 | 12 | 28 |
| `AudioStreamReader` | 27 | 12 | 15 | 0 | 47 | 0 | 11 | 25 |
| `AudioStreamWriter` | 27 | 12 | 15 | 0 | 47 | 0 | 11 | 25 |
| `AudioTextToSpeech` | 35 | 20 | 15 | 0 | 51 | 0 | 13 | 30 |
| `AudioTremolo` | 30 | 15 | 15 | 0 | 45 | 0 | 11 | 28 |
| `AudioWindSynthesizer` | 28 | 13 | 15 | 0 | 45 | 0 | 11 | 25 |
| `AuroraScript` | 36 | 12 | 23 | 1 | 47 | 0 | 12 | 26 |
| `AuroraScriptObject` | 29 | 11 | 18 | 0 | 44 | 0 | 10 | 27 |
| `AuroraScriptService` | 23 | 8 | 15 | 0 | 51 | 0 | 10 | 26 |
| `AuroraService` | 32 | 12 | 20 | 0 | 56 | 0 | 12 | 25 |
| `AvatarAbilityRules` | 37 | 8 | 29 | 0 | 42 | 0 | 10 | 25 |
| `AvatarAccessoryRules` | 63 | 23 | 40 | 0 | 43 | 0 | 10 | 26 |
| `AvatarAnimationRules` | 72 | 26 | 46 | 0 | 42 | 0 | 10 | 25 |
| `AvatarBodyRules` | 74 | 23 | 51 | 0 | 42 | 0 | 10 | 25 |
| `AvatarChatService` | 26 | 8 | 18 | 0 | 52 | 0 | 13 | 35 |
| `AvatarClothingRules` | 74 | 22 | 52 | 0 | 43 | 0 | 10 | 26 |
| `AvatarCollisionRules` | 30 | 13 | 17 | 0 | 42 | 0 | 10 | 25 |
| `AvatarCreationService` | 23 | 8 | 15 | 0 | 64 | 0 | 23 | 29 |
| `AvatarEditorService` | 23 | 8 | 15 | 0 | 105 | 0 | 27 | 54 |
| `AvatarEffectDescription` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `AvatarImportService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 30 |
| `AvatarRules` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `AvatarSettings` | 25 | 8 | 17 | 0 | 45 | 0 | 12 | 28 |
| `BackendReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BackendServerScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BackendServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Backpack` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BackpackItem` | 43 | 15 | 28 | 0 | 65 | 0 | 10 | 33 |
| `BadgeService` | 23 | 8 | 15 | 0 | 51 | 0 | 12 | 25 |
| `BallSocketConstraint` | 39 | 22 | 17 | 0 | 44 | 0 | 10 | 25 |
| `BanHistoryPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `BaseCoreGuiConfiguration` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BaseImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 28 |
| `BasePart` | 103 | 77 | 26 | 0 | 77 | 0 | 16 | 41 |
| `BasePlayerGui` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 26 |
| `BaseRemoteEvent` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BaseScript` | 34 | 12 | 22 | 0 | 42 | 0 | 10 | 25 |
| `BaseWrap` | 36 | 14 | 22 | 0 | 48 | 0 | 11 | 31 |
| `Beam` | 44 | 29 | 15 | 0 | 43 | 0 | 10 | 26 |
| `BevelMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 25 |
| `BillboardGui` | 63 | 41 | 22 | 0 | 45 | 0 | 11 | 26 |
| `BinaryStringValue` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `BindableEvent` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 26 |
| `BindableFunction` | 23 | 8 | 15 | 0 | 43 | 1 | 10 | 25 |
| `BlockMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 25 |
| `BloomEffect` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BlurEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BodyAngularVelocity` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BodyColors` | 35 | 20 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BodyForce` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BodyGyro` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BodyMover` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BodyPartDescription` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BodyPosition` | 29 | 14 | 15 | 0 | 44 | 0 | 11 | 25 |
| `BodyThrust` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BodyVelocity` | 28 | 13 | 15 | 0 | 44 | 0 | 10 | 25 |
| `Bone` | 39 | 24 | 15 | 0 | 47 | 0 | 10 | 25 |
| `BoolValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `BoxHandleAdornment` | 37 | 21 | 16 | 0 | 42 | 0 | 14 | 25 |
| `BranchService` | 23 | 8 | 15 | 0 | 56 | 0 | 13 | 39 |
| `Breakpoint` | 34 | 8 | 26 | 0 | 42 | 0 | 10 | 25 |
| `BrickColorValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `BrowserService` | 23 | 8 | 15 | 0 | 51 | 0 | 14 | 34 |
| `BubbleChatConfiguration` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BubbleChatMessageProperties` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 25 |
| `BugReporterService` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 26 |
| `BuoyancySensor` | 26 | 11 | 15 | 0 | 43 | 0 | 11 | 25 |
| `CFrameValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `CSGDictionaryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CacheableContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CallingService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 30 |
| `CalloutService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `Camera` | 44 | 27 | 17 | 0 | 62 | 0 | 12 | 34 |
| `CanvasGroup` | 82 | 51 | 31 | 0 | 48 | 0 | 29 | 28 |
| `Capture` | 8 | 7 | 1 | 0 | 3 | 0 | 1 | 2 |
| `CaptureService` | 23 | 8 | 15 | 0 | 101 | 0 | 24 | 70 |
| `CapturesPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `CapturesViewConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CatalogPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `ChangeHistoryService` | 23 | 8 | 15 | 0 | 52 | 0 | 14 | 35 |
| `ChangeHistoryStreamingService` | 23 | 8 | 15 | 0 | 42 | 0 | 14 | 25 |
| `ChannelSelectorSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ChannelTabsConfiguration` | 35 | 20 | 15 | 0 | 44 | 0 | 10 | 27 |
| `CharacterAppearance` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CharacterMesh` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Chat` | 27 | 10 | 17 | 0 | 55 | 0 | 20 | 29 |
| `ChatInputBarConfiguration` | 42 | 24 | 18 | 0 | 42 | 0 | 10 | 25 |
| `ChatWindowConfiguration` | 40 | 23 | 17 | 0 | 43 | 0 | 10 | 25 |
| `ChatWindowMessageProperties` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ChorusSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ClickDetector` | 26 | 11 | 15 | 0 | 42 | 0 | 16 | 25 |
| `ClientReplicator` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 28 |
| `ClientStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `ClimbController` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Clothing` | 28 | 9 | 19 | 0 | 42 | 0 | 10 | 25 |
| `CloudCRUDService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CloudClientService` | 27 | 8 | 19 | 0 | 50 | 0 | 11 | 33 |
| `CloudExecutionService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CloudLocalizationTable` | 28 | 11 | 17 | 0 | 59 | 0 | 10 | 26 |
| `Clouds` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ClusterPacketCache` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Collaborator` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CollaboratorsService` | 23 | 8 | 15 | 0 | 48 | 0 | 18 | 31 |
| `CollectionService` | 23 | 8 | 15 | 0 | 52 | 0 | 14 | 32 |
| `Color3Value` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `ColorCorrectionEffect` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ColorGradingEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CommerceService` | 23 | 8 | 15 | 0 | 48 | 0 | 16 | 27 |
| `CompositeValueCurve` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `CompressorSoundEffect` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ComputeFunctionEditingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ComputeFunctionService` | 23 | 8 | 15 | 0 | 50 | 0 | 15 | 33 |
| `ConeHandleAdornment` | 39 | 23 | 16 | 0 | 42 | 0 | 14 | 25 |
| `ConfigService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 25 |
| `ConfigSnapshot` | 4 | 4 | 0 | 0 | 6 | 0 | 2 | 2 |
| `Configuration` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ConfigureServerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ConnectivityService` | 24 | 8 | 16 | 0 | 43 | 0 | 10 | 26 |
| `Constraint` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 25 |
| `ContentProvider` | 25 | 10 | 15 | 0 | 57 | 0 | 11 | 33 |
| `ContextActionService` | 23 | 8 | 15 | 0 | 68 | 0 | 18 | 43 |
| `ControlState` | 25 | 9 | 16 | 0 | 56 | 0 | 11 | 25 |
| `Controller` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 25 |
| `ControllerBase` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ControllerManager` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ControllerPartSensor` | 32 | 17 | 15 | 0 | 44 | 0 | 11 | 25 |
| `ControllerSensor` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 25 |
| `ControllerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CookiesService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CoreGui` | 25 | 9 | 16 | 0 | 47 | 0 | 11 | 29 |
| `CoreGuiConfiguration` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CorePackages` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CoreScript` | 34 | 12 | 22 | 0 | 42 | 0 | 10 | 25 |
| `CoreScriptDebuggingManagerHelper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CoreScriptSyncService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `CornerWedgePart` | 103 | 77 | 26 | 0 | 77 | 0 | 16 | 41 |
| `CreationDBService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CreatorStoreService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `CrossDMCommandService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 28 |
| `CrossDMScriptChangeListener` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 27 |
| `CurveAnimation` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 25 |
| `CustomEvent` | 24 | 8 | 16 | 0 | 44 | 0 | 12 | 25 |
| `CustomEventReceiver` | 24 | 9 | 15 | 0 | 43 | 0 | 13 | 25 |
| `CustomFaceControls` | 75 | 58 | 17 | 0 | 46 | 0 | 11 | 29 |
| `CustomLog` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 25 |
| `CustomSoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `CylinderHandleAdornment` | 40 | 24 | 16 | 0 | 42 | 0 | 14 | 25 |
| `CylinderMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 25 |
| `CylindricalConstraint` | 61 | 46 | 15 | 0 | 44 | 0 | 10 | 25 |
| `DataModel` | 48 | 26 | 22 | 0 | 86 | 1 | 25 | 63 |
| `DataModelChangeLogService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DataModelDiff` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 2 |
| `DataModelMesh` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DataModelSession` | 25 | 8 | 17 | 0 | 42 | 0 | 12 | 25 |
| `DataStore` | 23 | 8 | 15 | 0 | 54 | 0 | 10 | 35 |
| `DataStoreGetOptions` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DataStoreIncrementOptions` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `DataStoreInfo` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DataStoreKey` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DataStoreKeyInfo` | 26 | 11 | 15 | 0 | 44 | 0 | 10 | 27 |
| `DataStoreKeyPages` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 27 |
| `DataStoreListingPages` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 27 |
| `DataStoreObjectVersionInfo` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DataStoreOptions` | 24 | 9 | 15 | 0 | 43 | 0 | 10 | 25 |
| `DataStorePages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 27 |
| `DataStoreService` | 25 | 8 | 17 | 0 | 48 | 0 | 10 | 31 |
| `DataStoreSetOptions` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `DataStoreVersionPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 27 |
| `Debris` | 24 | 9 | 15 | 0 | 45 | 0 | 10 | 26 |
| `DebugSettings` | 31 | 8 | 23 | 0 | 42 | 0 | 10 | 25 |
| `DebuggablePluginWatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DebuggerBreakpoint` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DebuggerConnection` | 27 | 8 | 19 | 0 | 60 | 0 | 15 | 43 |
| `DebuggerConnectionManager` | 24 | 8 | 16 | 0 | 46 | 0 | 13 | 29 |
| `DebuggerLuaResponse` | 28 | 8 | 20 | 0 | 43 | 0 | 10 | 26 |
| `DebuggerManager` | 24 | 9 | 15 | 0 | 49 | 0 | 12 | 26 |
| `DebuggerUIService` | 23 | 8 | 15 | 0 | 53 | 0 | 12 | 36 |
| `DebuggerVariable` | 28 | 7 | 21 | 0 | 44 | 0 | 10 | 27 |
| `DebuggerWatch` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Decal` | 52 | 33 | 19 | 0 | 42 | 0 | 10 | 25 |
| `DeferredAssetManagerService` | 26 | 8 | 18 | 0 | 44 | 0 | 11 | 27 |
| `DepthOfFieldEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DesignFoundationsService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `DeviceDisplayService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `DeviceIdService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `Dialog` | 33 | 18 | 15 | 0 | 46 | 0 | 11 | 28 |
| `DialogChoice` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DigitsRigDescription` | 64 | 49 | 15 | 0 | 51 | 0 | 10 | 29 |
| `DisplayWakeLock` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DistortionSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `DockWidgetPluginGui` | 48 | 25 | 23 | 0 | 48 | 0 | 23 | 28 |
| `DoubleConstrainedValue` | 27 | 12 | 15 | 0 | 42 | 0 | 11 | 25 |
| `DraftsService` | 23 | 8 | 15 | 0 | 52 | 0 | 16 | 35 |
| `DragDetector` | 57 | 38 | 19 | 0 | 47 | 0 | 23 | 25 |
| `Dragger` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 25 |
| `DraggerService` | 42 | 23 | 19 | 0 | 42 | 0 | 10 | 25 |
| `DynamicRotate` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 25 |
| `EchoSoundEffect` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 25 |
| `EditableImage` | 6 | 3 | 3 | 0 | 14 | 0 | 1 | 4 |
| `EditableMesh` | 6 | 3 | 3 | 0 | 98 | 0 | 1 | 3 |
| `EditableService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `EditorSourceService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `EncodingService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 25 |
| `EqualizerSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `EulerRotationCurve` | 24 | 9 | 15 | 0 | 47 | 0 | 10 | 25 |
| `EventIngestService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `ExampleV2Service` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 26 |
| `ExecutedRemoteCommand` | 2 | 2 | 0 | 0 | 6 | 0 | 2 | 2 |
| `ExperienceAuthService` | 23 | 8 | 15 | 0 | 43 | 0 | 12 | 26 |
| `ExperienceInviteOptions` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ExperienceNotificationService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 26 |
| `ExperienceService` | 23 | 8 | 15 | 0 | 60 | 0 | 15 | 43 |
| `ExperienceStateCaptureService` | 27 | 8 | 19 | 0 | 45 | 0 | 11 | 28 |
| `ExperienceStateRecordingService` | 24 | 8 | 16 | 0 | 51 | 0 | 12 | 34 |
| `ExplorerFilter` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 33 |
| `ExplorerFilterAutocompleter` | 25 | 8 | 17 | 0 | 43 | 0 | 10 | 26 |
| `ExplorerServiceVisibilityService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `Explosion` | 31 | 16 | 15 | 0 | 42 | 0 | 11 | 25 |
| `ExternalIdentityService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `FaceAnimatorService` | 27 | 8 | 19 | 0 | 48 | 0 | 12 | 31 |
| `FaceControls` | 74 | 58 | 16 | 0 | 43 | 0 | 11 | 26 |
| `FaceInstance` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FacialAgeEstimationService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `FacialAnimationRecordingService` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 27 |
| `FacialAnimationStreamingServiceStats` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `FacialAnimationStreamingServiceV2` | 24 | 8 | 16 | 0 | 48 | 0 | 10 | 31 |
| `FacialAnimationStreamingSubsessionStats` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FacsImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 28 |
| `Feature` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FeatureMatchingService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 25 |
| `FeatureMatchingSession` | 2 | 2 | 0 | 0 | 14 | 0 | 1 | 2 |
| `FeatureMatchingTable` | 25 | 9 | 16 | 0 | 43 | 0 | 10 | 25 |
| `FeatureRestrictionManager` | 23 | 8 | 15 | 0 | 42 | 0 | 17 | 25 |
| `FeatureSearchParams` | 12 | 12 | 0 | 0 | 11 | 0 | 1 | 2 |
| `File` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 27 |
| `FileManagerService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `FileMesh` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FilePickerService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `FileSyncReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 25 |
| `Fire` | 31 | 16 | 15 | 0 | 43 | 0 | 10 | 26 |
| `Flag` | 54 | 26 | 28 | 0 | 67 | 0 | 15 | 33 |
| `FlagStand` | 108 | 81 | 27 | 0 | 77 | 0 | 17 | 41 |
| `FlagStandService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FlangeSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FloatCurve` | 25 | 9 | 16 | 0 | 49 | 0 | 10 | 25 |
| `FloorWire` | 35 | 20 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FluidForceSensor` | 29 | 14 | 15 | 0 | 44 | 0 | 11 | 25 |
| `FlyweightService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Folder` | 26 | 10 | 16 | 0 | 42 | 0 | 10 | 25 |
| `FollowRotationBoneBehavior` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FollowTwistBoneBehavior` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ForceField` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `FormFactorPart` | 106 | 79 | 27 | 0 | 77 | 0 | 16 | 41 |
| `Frame` | 80 | 50 | 30 | 0 | 48 | 0 | 29 | 28 |
| `FriendPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `FriendService` | 23 | 8 | 15 | 0 | 43 | 0 | 14 | 26 |
| `FriendsCallingInstance` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 25 |
| `FriendsCallingParticipant` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 25 |
| `FriendsCallingService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 31 |
| `FunctionalTest` | 29 | 9 | 20 | 0 | 47 | 0 | 10 | 25 |
| `GameDownloaderService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 28 |
| `GamePassService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `GameSettings` | 24 | 8 | 16 | 0 | 42 | 0 | 11 | 25 |
| `GamepadService` | 24 | 9 | 15 | 0 | 47 | 0 | 11 | 28 |
| `GeneratedFolder` | 26 | 10 | 16 | 0 | 43 | 0 | 10 | 25 |
| `GenerationService` | 23 | 8 | 15 | 0 | 66 | 0 | 12 | 31 |
| `GenericChallengeService` | 23 | 8 | 15 | 0 | 47 | 0 | 15 | 30 |
| `GenericSettings` | 23 | 8 | 15 | 0 | 46 | 0 | 14 | 27 |
| `Geometry` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `GeometryService` | 23 | 8 | 15 | 0 | 57 | 0 | 10 | 28 |
| `GetTextBoundsParams` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `GlobalDataStore` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 25 |
| `GlobalSettings` | 23 | 8 | 15 | 0 | 51 | 0 | 14 | 30 |
| `Glue` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 25 |
| `GongService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `GroundController` | 37 | 22 | 15 | 0 | 42 | 0 | 10 | 25 |
| `GroupImportData` | 29 | 14 | 15 | 0 | 45 | 0 | 12 | 28 |
| `GroupService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 26 |
| `GuiBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `GuiBase2d` | 40 | 19 | 21 | 0 | 42 | 0 | 11 | 25 |
| `GuiBase3d` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `GuiButton` | 91 | 55 | 36 | 0 | 48 | 0 | 37 | 28 |
| `GuiLabel` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 28 |
| `GuiMain` | 52 | 28 | 24 | 0 | 44 | 0 | 11 | 25 |
| `GuiObject` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 28 |
| `GuiService` | 48 | 21 | 27 | 0 | 107 | 1 | 32 | 88 |
| `GuidRegistryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `HSRDataContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `HandleAdornment` | 34 | 18 | 16 | 0 | 42 | 0 | 14 | 25 |
| `Handles` | 35 | 15 | 20 | 0 | 42 | 0 | 15 | 25 |
| `HandlesBase` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `HapticEffect` | 28 | 12 | 16 | 0 | 46 | 0 | 11 | 25 |
| `HapticService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 25 |
| `HarmonyService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Hat` | 29 | 13 | 16 | 0 | 42 | 0 | 10 | 25 |
| `HeapProfilerService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 27 |
| `HeatmapQueryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `HeatmapService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `HeightmapImporterService` | 23 | 8 | 15 | 0 | 49 | 0 | 12 | 32 |
| `HiddenPlayerService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `HiddenSurfaceRemovalAsset` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 25 |
| `Highlight` | 32 | 15 | 17 | 0 | 42 | 0 | 10 | 25 |
| `HingeConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 25 |
| `Hint` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Hole` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Hopper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `HopperBin` | 47 | 17 | 30 | 0 | 67 | 0 | 13 | 35 |
| `HttpRbxApiService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 30 |
| `HttpRequest` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `HttpService` | 24 | 9 | 15 | 0 | 59 | 0 | 10 | 39 |
| `Humanoid` | 83 | 46 | 37 | 0 | 88 | 0 | 39 | 43 |
| `HumanoidController` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 25 |
| `HumanoidDescription` | 68 | 48 | 20 | 0 | 50 | 0 | 12 | 25 |
| `HumanoidRigDescription` | 134 | 119 | 15 | 0 | 62 | 0 | 10 | 37 |
| `IKControl` | 34 | 19 | 15 | 0 | 49 | 0 | 10 | 26 |
| `ILegacyStudioBridge` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `IXPService` | 23 | 8 | 15 | 0 | 63 | 0 | 13 | 46 |
| `ImageButton` | 109 | 71 | 38 | 0 | 49 | 0 | 37 | 29 |
| `ImageHandleAdornment` | 38 | 22 | 16 | 0 | 42 | 0 | 14 | 25 |
| `ImageLabel` | 93 | 61 | 32 | 0 | 49 | 0 | 29 | 29 |
| `ImageScreenCaptureService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ImportSession` | 24 | 8 | 16 | 0 | 46 | 0 | 12 | 29 |
| `IncrementalPatchBuilder` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 25 |
| `InputAction` | 33 | 12 | 21 | 0 | 46 | 0 | 14 | 28 |
| `InputActionLabel` | 91 | 61 | 30 | 0 | 48 | 0 | 29 | 28 |
| `InputBinding` | 48 | 31 | 17 | 0 | 44 | 0 | 10 | 26 |
| `InputContext` | 27 | 11 | 16 | 0 | 43 | 0 | 11 | 26 |
| `InputDebugService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `InputObject` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 25 |
| `InputReplayService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `InsertService` | 24 | 9 | 15 | 0 | 64 | 0 | 11 | 34 |
| `Instance` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `InstanceAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `InstanceExtensionsService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `InstanceFileSyncService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 30 |
| `InstanceRegistryService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `IntConstrainedValue` | 27 | 12 | 15 | 0 | 42 | 0 | 11 | 25 |
| `IntValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `IntegrityService` | 23 | 8 | 15 | 0 | 42 | 1 | 10 | 25 |
| `IntentService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `InternalMessagingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `InternalMessagingServiceVerifier` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `InternalSyncItem` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 25 |
| `InternalSyncService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `IntersectOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 41 |
| `InventoryPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `JointImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 28 |
| `JointInstance` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `JointsService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 25 |
| `KeyboardService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Keyframe` | 24 | 9 | 15 | 0 | 48 | 0 | 10 | 25 |
| `KeyframeMarker` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `KeyframeSequence` | 29 | 11 | 18 | 0 | 45 | 0 | 10 | 25 |
| `KeyframeSequenceProvider` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 28 |
| `LanguageService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `LayerCollector` | 45 | 23 | 22 | 0 | 44 | 0 | 11 | 25 |
| `LegacyStudioBridge` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Light` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Lighting` | 47 | 30 | 17 | 0 | 49 | 0 | 11 | 25 |
| `LineForce` | 34 | 19 | 15 | 0 | 44 | 0 | 10 | 25 |
| `LineHandleAdornment` | 36 | 20 | 16 | 0 | 42 | 0 | 14 | 25 |
| `LinearVelocity` | 43 | 28 | 15 | 0 | 44 | 0 | 10 | 25 |
| `LinkedInstanceService` | 23 | 8 | 15 | 0 | 50 | 0 | 12 | 25 |
| `LinkingService` | 23 | 8 | 15 | 0 | 55 | 0 | 11 | 38 |
| `LiveScriptingService` | 24 | 8 | 16 | 0 | 42 | 0 | 22 | 25 |
| `LiveSyncService` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 25 |
| `LoadedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 7 |
| `LoadedFileService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `LocalDebuggerConnection` | 27 | 8 | 19 | 0 | 60 | 0 | 15 | 43 |
| `LocalScript` | 35 | 12 | 22 | 1 | 43 | 0 | 10 | 26 |
| `LocalStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 29 |
| `LocalizationService` | 35 | 10 | 25 | 0 | 57 | 0 | 13 | 35 |
| `LocalizationTable` | 28 | 11 | 17 | 0 | 59 | 0 | 10 | 29 |
| `LodDataEntity` | 36 | 9 | 27 | 0 | 42 | 0 | 10 | 25 |
| `LodDataService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 25 |
| `LogReporterService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `LogService` | 23 | 8 | 15 | 0 | 56 | 0 | 22 | 30 |
| `Logger` | 4 | 4 | 0 | 0 | 9 | 0 | 2 | 2 |
| `LoginService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 27 |
| `LuaSettings` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `LuaSourceContainer` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 25 |
| `LuaWebService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `LuauExpression` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 4 |
| `LuauExpressionService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `LuauScriptAnalyzerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `MLModelDeliveryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `MLService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 25 |
| `MLSession` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `MakeupDescription` | 27 | 12 | 15 | 0 | 43 | 0 | 10 | 25 |
| `ManualGlue` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ManualSurfaceJointInstance` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ManualWeld` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `MarkerCurve` | 25 | 9 | 16 | 0 | 46 | 0 | 10 | 25 |
| `MarketplaceService` | 23 | 8 | 15 | 0 | 117 | 1 | 65 | 80 |
| `MatchmakingService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 25 |
| `MaterialGenerationService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `MaterialImportData` | 37 | 22 | 15 | 0 | 45 | 0 | 12 | 28 |
| `MaterialService` | 65 | 8 | 57 | 0 | 50 | 0 | 12 | 30 |
| `MaterialVariant` | 43 | 15 | 28 | 0 | 42 | 0 | 10 | 25 |
| `MemStorageConnection` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `MemStorageService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 33 |
| `MemoryStoreDistributedCounter` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 25 |
| `MemoryStoreHashMap` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 30 |
| `MemoryStoreHashMapPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 27 |
| `MemoryStoreQueue` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `MemoryStoreService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 28 |
| `MemoryStoreSortedMap` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 31 |
| `MeshContentProvider` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `MeshImportData` | 47 | 32 | 15 | 0 | 45 | 0 | 12 | 28 |
| `MeshPart` | 132 | 90 | 42 | 0 | 79 | 0 | 16 | 41 |
| `Message` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `MessageBusConnection` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `MessageBusService` | 23 | 8 | 15 | 0 | 55 | 0 | 10 | 38 |
| `MessagingService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `MetaBreakpoint` | 33 | 8 | 25 | 0 | 49 | 0 | 10 | 33 |
| `MetaBreakpointContext` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `MetaBreakpointManager` | 23 | 8 | 15 | 0 | 45 | 0 | 14 | 28 |
| `MicroProfilerService` | 24 | 8 | 16 | 0 | 46 | 0 | 11 | 26 |
| `Model` | 41 | 13 | 28 | 0 | 65 | 0 | 10 | 33 |
| `ModelInfoService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `ModerationService` | 23 | 8 | 15 | 0 | 48 | 0 | 11 | 25 |
| `ModuleScript` | 34 | 9 | 24 | 1 | 42 | 0 | 10 | 25 |
| `MomentsService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `Motor` | 34 | 18 | 16 | 0 | 43 | 0 | 10 | 25 |
| `Motor6D` | 40 | 19 | 21 | 0 | 43 | 0 | 10 | 25 |
| `MotorFeature` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Mouse` | 37 | 22 | 15 | 0 | 42 | 0 | 21 | 25 |
| `MouseService` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 25 |
| `MultipleDocumentInterfaceInstance` | 24 | 8 | 16 | 0 | 42 | 0 | 12 | 25 |
| `NavigationGenerator` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `NavigationLink` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `NavigationModifier` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `NavigationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `NegateOperation` | 136 | 85 | 51 | 0 | 78 | 0 | 16 | 41 |
| `NetworkClient` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 27 |
| `NetworkMarker` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 25 |
| `NetworkPeer` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `NetworkReplicator` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `NetworkServer` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 27 |
| `NetworkSettings` | 41 | 17 | 24 | 0 | 42 | 0 | 10 | 25 |
| `NoCollisionConstraint` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Noise` | 25 | 8 | 17 | 0 | 44 | 0 | 10 | 27 |
| `NonReplicatedCSGDictionaryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `NotificationService` | 27 | 8 | 19 | 0 | 52 | 0 | 19 | 35 |
| `NumberPose` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `NumberValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `Object` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 2 |
| `ObjectValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `OmniRecommendationsService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `OpenCloudApiV1` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 25 |
| `OpenCloudService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 28 |
| `OperationGraph` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `OrderedDataStore` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 32 |
| `OutfitPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `OutputLink` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 3 |
| `PVAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PVInstance` | 25 | 8 | 17 | 0 | 44 | 0 | 10 | 27 |
| `PackageLink` | 40 | 13 | 27 | 0 | 42 | 0 | 10 | 25 |
| `PackageService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 30 |
| `PackageUIService` | 23 | 8 | 15 | 0 | 49 | 0 | 12 | 32 |
| `Packages` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 25 |
| `Pages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 27 |
| `Pants` | 30 | 11 | 19 | 0 | 42 | 0 | 10 | 25 |
| `ParabolaAdornment` | 33 | 13 | 20 | 0 | 43 | 0 | 10 | 26 |
| `Part` | 107 | 80 | 27 | 0 | 77 | 0 | 16 | 41 |
| `PartAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PartOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 41 |
| `PartOperationAsset` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 25 |
| `ParticipantHandle` | 2 | 2 | 0 | 0 | 10 | 0 | 1 | 2 |
| `ParticleEmitter` | 81 | 66 | 15 | 0 | 45 | 0 | 12 | 28 |
| `ParticleEmitter2D` | 73 | 58 | 15 | 0 | 45 | 0 | 12 | 26 |
| `PartyEmulatorService` | 23 | 8 | 15 | 0 | 51 | 0 | 11 | 34 |
| `PatchBundlerFileWatch` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PatchMapping` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Path` | 24 | 9 | 15 | 0 | 46 | 0 | 12 | 25 |
| `Path2D` | 32 | 13 | 19 | 0 | 56 | 0 | 11 | 26 |
| `Path3D` | 23 | 8 | 15 | 0 | 55 | 0 | 11 | 38 |
| `PathfindingLink` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PathfindingModifier` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PathfindingService` | 24 | 9 | 15 | 0 | 46 | 0 | 10 | 25 |
| `PausedState` | 26 | 8 | 18 | 0 | 42 | 0 | 10 | 25 |
| `PausedStateBreakpoint` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 25 |
| `PausedStateException` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 25 |
| `PerformanceControlService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `PermissionsService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 32 |
| `PhysicsActivitySensor` | 27 | 12 | 15 | 0 | 43 | 0 | 11 | 25 |
| `PhysicsService` | 23 | 8 | 15 | 0 | 59 | 0 | 11 | 27 |
| `PhysicsSettings` | 79 | 8 | 71 | 0 | 42 | 0 | 10 | 25 |
| `PickedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 7 |
| `PinShortcutService` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 30 |
| `PitchShiftSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PlaceAssetIdsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PlaceSettings` | 23 | 8 | 15 | 0 | 226 | 0 | 10 | 25 |
| `PlaceStatsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PlacesService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `Plane` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 25 |
| `PlaneConstraint` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 25 |
| `Platform` | 107 | 80 | 27 | 0 | 77 | 0 | 18 | 41 |
| `PlatformCloudStorageService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `PlatformFriendsService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 30 |
| `PlatformLibraries` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 25 |
| `Player` | 98 | 47 | 51 | 0 | 134 | 0 | 51 | 65 |
| `PlayerData` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PlayerDataService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PlayerEmulatorService` | 31 | 8 | 23 | 0 | 45 | 0 | 10 | 28 |
| `PlayerGui` | 27 | 11 | 16 | 0 | 46 | 0 | 11 | 26 |
| `PlayerHydrationService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 25 |
| `PlayerListConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PlayerMouse` | 37 | 22 | 15 | 0 | 42 | 0 | 21 | 25 |
| `PlayerScripts` | 23 | 8 | 15 | 0 | 54 | 0 | 14 | 33 |
| `PlayerViewService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 28 |
| `Players` | 39 | 20 | 19 | 0 | 79 | 0 | 29 | 41 |
| `Plugin` | 31 | 10 | 21 | 0 | 92 | 2 | 16 | 77 |
| `PluginAction` | 31 | 12 | 19 | 0 | 42 | 0 | 11 | 25 |
| `PluginCapabilities` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `PluginConnection` | 6 | 2 | 4 | 0 | 5 | 0 | 1 | 4 |
| `PluginConnectionService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 27 |
| `PluginDebugService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PluginDragEvent` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PluginGui` | 47 | 24 | 23 | 0 | 47 | 0 | 23 | 27 |
| `PluginGuiService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PluginManagementService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `PluginManager` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `PluginManagerInterface` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `PluginMenu` | 26 | 10 | 16 | 0 | 48 | 0 | 10 | 31 |
| `PluginMouse` | 37 | 22 | 15 | 0 | 42 | 0 | 22 | 25 |
| `PluginPolicyService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `PluginToolbar` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `PluginToolbarButton` | 27 | 11 | 16 | 0 | 44 | 0 | 12 | 27 |
| `PointLight` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PointsService` | 23 | 8 | 15 | 0 | 46 | 0 | 11 | 25 |
| `PolicyService` | 25 | 8 | 17 | 0 | 45 | 0 | 10 | 26 |
| `PopLatencyService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `Pose` | 28 | 13 | 15 | 0 | 45 | 0 | 10 | 25 |
| `PoseBase` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PostEffect` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Preloaded` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `PrismaticConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 25 |
| `ProceduralBehaviorSchedulerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ProceduralModel` | 45 | 16 | 29 | 0 | 67 | 0 | 10 | 33 |
| `ProcessInstancePhysicsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ProjectService` | 24 | 8 | 16 | 0 | 54 | 0 | 21 | 37 |
| `ProximityPrompt` | 39 | 24 | 15 | 0 | 44 | 0 | 22 | 25 |
| `ProximityPromptService` | 26 | 11 | 15 | 0 | 42 | 0 | 18 | 25 |
| `PublishService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 33 |
| `PyramidHandleAdornment` | 39 | 23 | 16 | 0 | 42 | 0 | 14 | 25 |
| `QWidgetPluginGui` | 48 | 24 | 24 | 0 | 47 | 0 | 23 | 27 |
| `QueueMessage` | 26 | 11 | 15 | 0 | 43 | 0 | 10 | 25 |
| `QueueService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `RTAnimationTracker` | 28 | 13 | 15 | 0 | 43 | 0 | 12 | 26 |
| `RayValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `RbxAnalyticsService` | 23 | 8 | 15 | 0 | 63 | 0 | 10 | 46 |
| `RealtimeMedia` | 27 | 11 | 16 | 0 | 48 | 0 | 14 | 25 |
| `RecommendationPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `RecommendationService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 25 |
| `ReflectionMetadata` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataCallbacks` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataClass` | 44 | 28 | 16 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataClasses` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataEnum` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataEnumItem` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataEnums` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataEvents` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataFunctions` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataItem` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataMember` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataProperties` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionMetadataYieldFunctions` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ReflectionService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 27 |
| `RelativeGui` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 28 |
| `RemoteCommandService` | 23 | 8 | 15 | 0 | 48 | 0 | 18 | 27 |
| `RemoteCursorService` | 23 | 8 | 15 | 0 | 42 | 0 | 16 | 25 |
| `RemoteDebuggerServer` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RemoteEvent` | 23 | 8 | 15 | 0 | 45 | 0 | 13 | 28 |
| `RemoteFunction` | 23 | 8 | 15 | 0 | 44 | 2 | 14 | 27 |
| `RenderSettings` | 38 | 8 | 30 | 0 | 43 | 0 | 10 | 26 |
| `RenderingTest` | 38 | 23 | 15 | 0 | 43 | 0 | 11 | 25 |
| `ReplicatedFirst` | 23 | 8 | 15 | 0 | 46 | 0 | 13 | 28 |
| `ReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RequestOrchestratorService` | 23 | 8 | 15 | 0 | 50 | 0 | 20 | 33 |
| `ReverbSoundEffect` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RibbonNotificationService` | 23 | 8 | 15 | 0 | 43 | 0 | 14 | 26 |
| `RigidConstraint` | 30 | 14 | 16 | 0 | 44 | 0 | 10 | 25 |
| `RobloxPluginGuiService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RobloxReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RobloxSerializableInstance` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `RobloxServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RocketPropulsion` | 35 | 19 | 16 | 0 | 45 | 0 | 11 | 26 |
| `RodConstraint` | 35 | 20 | 15 | 0 | 44 | 0 | 10 | 25 |
| `RolloutValidation` | 40 | 8 | 32 | 0 | 42 | 0 | 10 | 25 |
| `RolloutValidationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RomarkRbxAnalyticsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RomarkService` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 25 |
| `RootImportData` | 52 | 37 | 15 | 0 | 45 | 0 | 12 | 28 |
| `RopeConstraint` | 38 | 23 | 15 | 0 | 44 | 0 | 10 | 25 |
| `Rotate` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RotateP` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RotateV` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RotationCurve` | 25 | 9 | 16 | 0 | 49 | 0 | 10 | 25 |
| `RtMessagingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `RunService` | 26 | 10 | 16 | 0 | 76 | 0 | 20 | 52 |
| `RunningAverageItemDouble` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 27 |
| `RunningAverageItemInt` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 27 |
| `RunningAverageTimeIntervalItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 27 |
| `RuntimeContentService` | 23 | 8 | 15 | 0 | 42 | 0 | 13 | 25 |
| `RuntimeScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SafetyService` | 24 | 8 | 16 | 0 | 56 | 0 | 13 | 39 |
| `SceneAnalysisService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 25 |
| `SceneSnapshot` | 2 | 2 | 0 | 0 | 6 | 0 | 1 | 5 |
| `ScreenGui` | 52 | 28 | 24 | 0 | 44 | 0 | 11 | 25 |
| `ScreenshotCapture` | 8 | 7 | 1 | 0 | 3 | 0 | 1 | 2 |
| `ScreenshotHud` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Script` | 35 | 12 | 22 | 1 | 43 | 0 | 10 | 26 |
| `ScriptBuilder` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ScriptChangeService` | 23 | 8 | 15 | 0 | 42 | 0 | 15 | 25 |
| `ScriptCloneWatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ScriptCloneWatcherHelper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ScriptCommitService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ScriptContext` | 24 | 8 | 16 | 0 | 50 | 0 | 12 | 31 |
| `ScriptDebugger` | 29 | 12 | 17 | 0 | 54 | 0 | 16 | 25 |
| `ScriptDebuggerService` | 23 | 8 | 15 | 0 | 52 | 1 | 11 | 36 |
| `ScriptDiagnosticsService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 29 |
| `ScriptDocument` | 23 | 8 | 15 | 0 | 64 | 0 | 12 | 47 |
| `ScriptEditorService` | 23 | 8 | 15 | 0 | 62 | 0 | 14 | 45 |
| `ScriptProfilerService` | 23 | 8 | 15 | 0 | 50 | 0 | 13 | 33 |
| `ScriptRegistrationService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `ScriptRuntime` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ScriptScannerService` | 23 | 8 | 15 | 0 | 42 | 0 | 14 | 25 |
| `ScriptService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `ScrollingFrame` | 106 | 69 | 37 | 0 | 53 | 0 | 29 | 31 |
| `Seat` | 109 | 82 | 27 | 0 | 78 | 0 | 18 | 41 |
| `Selection` | 29 | 9 | 20 | 0 | 48 | 0 | 12 | 32 |
| `SelectionBox` | 33 | 17 | 16 | 0 | 42 | 0 | 10 | 25 |
| `SelectionHighlightManager` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SelectionLasso` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SelectionPartLasso` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SelectionPointLasso` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SelectionSphere` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SelfViewConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SensorBase` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 25 |
| `SerializationService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 25 |
| `ServerReplicator` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `ServerScriptService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `ServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ServiceProvider` | 23 | 8 | 15 | 0 | 46 | 0 | 14 | 27 |
| `ServiceVisibilityService` | 25 | 8 | 17 | 0 | 43 | 0 | 11 | 26 |
| `SessionCheckService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SessionService` | 23 | 8 | 15 | 0 | 60 | 0 | 11 | 43 |
| `SessionStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SharedTableRegistry` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 25 |
| `Shirt` | 30 | 11 | 19 | 0 | 42 | 0 | 10 | 25 |
| `ShirtGraphic` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SkateboardController` | 25 | 10 | 15 | 0 | 47 | 0 | 12 | 25 |
| `SkateboardPlatform` | 113 | 85 | 28 | 0 | 78 | 0 | 23 | 41 |
| `Skin` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Sky` | 44 | 29 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SlidingBallConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 25 |
| `SlimAnimationDataEntity` | 32 | 8 | 24 | 0 | 42 | 0 | 10 | 25 |
| `SlimAnimationReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SlimContentProvider` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `SlimDebugSettings` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `SlimReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 25 |
| `SlimService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Smoke` | 30 | 15 | 15 | 0 | 43 | 0 | 10 | 26 |
| `SmoothVoxelsUpgraderService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 27 |
| `Snap` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SocialService` | 23 | 8 | 15 | 0 | 67 | 1 | 25 | 34 |
| `SolidModelContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Sound` | 56 | 34 | 22 | 0 | 52 | 0 | 22 | 32 |
| `SoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SoundGroup` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SoundService` | 40 | 22 | 18 | 0 | 69 | 0 | 20 | 50 |
| `SoundShimService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Sparkles` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 26 |
| `SpawnLocation` | 112 | 85 | 27 | 0 | 77 | 0 | 16 | 41 |
| `SpawnerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SpecialMesh` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SphereHandleAdornment` | 37 | 21 | 16 | 0 | 42 | 0 | 14 | 25 |
| `SpotLight` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SpringConstraint` | 40 | 25 | 15 | 0 | 44 | 0 | 10 | 25 |
| `StackFrame` | 32 | 8 | 24 | 0 | 42 | 0 | 10 | 25 |
| `StandalonePluginScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StandardPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 25 |
| `StandardQueue` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 25 |
| `StartPageService` | 23 | 8 | 15 | 0 | 59 | 0 | 13 | 42 |
| `StarterCharacterScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StarterGear` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StarterGui` | 33 | 12 | 21 | 0 | 50 | 0 | 11 | 32 |
| `StarterPack` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StarterPlayer` | 57 | 33 | 24 | 0 | 45 | 0 | 10 | 26 |
| `StarterPlayerScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StartupMessageService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `StateMachineDefinition` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `StateMachineTransitionDefinition` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Stats` | 47 | 32 | 15 | 0 | 53 | 0 | 10 | 27 |
| `StatsItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 27 |
| `Status` | 41 | 13 | 28 | 0 | 65 | 0 | 10 | 33 |
| `StopWatchReporter` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `StringValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `Studio` | 234 | 9 | 225 | 0 | 43 | 0 | 11 | 26 |
| `StudioActionOverride` | 5 | 2 | 3 | 0 | 4 | 0 | 2 | 3 |
| `StudioAssetService` | 23 | 8 | 15 | 0 | 56 | 0 | 15 | 39 |
| `StudioAttachment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StudioCallout` | 29 | 8 | 21 | 0 | 43 | 0 | 10 | 26 |
| `StudioCameraService` | 27 | 8 | 19 | 0 | 45 | 0 | 16 | 28 |
| `StudioCaptureService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 30 |
| `StudioData` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `StudioDeviceEmulatorService` | 23 | 8 | 15 | 0 | 48 | 0 | 12 | 31 |
| `StudioDeviceSimulatorService` | 23 | 8 | 15 | 0 | 60 | 0 | 11 | 41 |
| `StudioObjectBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StudioPublishService` | 24 | 8 | 16 | 0 | 53 | 0 | 15 | 36 |
| `StudioScreenshotCapture` | 29 | 8 | 21 | 0 | 45 | 0 | 10 | 28 |
| `StudioScriptDebugEventListener` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StudioSdkService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `StudioService` | 37 | 16 | 21 | 0 | 68 | 0 | 20 | 51 |
| `StudioTestService` | 24 | 8 | 16 | 0 | 50 | 0 | 10 | 28 |
| `StudioTheme` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `StudioUserService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `StudioWidget` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 28 |
| `StudioWidgetsService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 32 |
| `StyleBase` | 23 | 8 | 15 | 0 | 45 | 0 | 11 | 25 |
| `StyleDerive` | 26 | 10 | 16 | 0 | 42 | 0 | 10 | 25 |
| `StyleLink` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `StyleQuery` | 32 | 9 | 23 | 0 | 46 | 0 | 10 | 25 |
| `StyleRule` | 29 | 11 | 18 | 0 | 56 | 0 | 12 | 30 |
| `StyleSheet` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 25 |
| `StylingService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 30 |
| `SunRaysEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SurfaceAppearance` | 40 | 19 | 21 | 0 | 42 | 0 | 10 | 25 |
| `SurfaceGui` | 60 | 36 | 24 | 0 | 44 | 0 | 11 | 25 |
| `SurfaceGuiBase` | 48 | 26 | 22 | 0 | 44 | 0 | 11 | 25 |
| `SurfaceLight` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SurfaceSelection` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SwimController` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SyncScriptBuilder` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `SystemThemeService` | 23 | 8 | 15 | 0 | 48 | 0 | 11 | 31 |
| `TaskScheduler` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Team` | 28 | 12 | 16 | 0 | 43 | 0 | 12 | 25 |
| `TeamCreateData` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 25 |
| `TeamCreatePublishService` | 23 | 8 | 15 | 0 | 42 | 0 | 13 | 25 |
| `TeamCreateService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 26 |
| `Teams` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 26 |
| `TelemetryService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 30 |
| `TeleportAsyncResult` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TeleportOptions` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 27 |
| `TeleportService` | 24 | 9 | 15 | 0 | 68 | 0 | 18 | 44 |
| `TemporaryCageMeshProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TemporaryScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Terrain` | 124 | 86 | 38 | 0 | 135 | 0 | 17 | 84 |
| `TerrainDetail` | 39 | 13 | 26 | 0 | 42 | 0 | 10 | 25 |
| `TerrainIterateOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 2 |
| `TerrainModifyOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 2 |
| `TerrainReadOperation` | 2 | 2 | 0 | 0 | 3 | 0 | 2 | 2 |
| `TerrainRegion` | 29 | 10 | 19 | 0 | 46 | 0 | 10 | 29 |
| `TerrainWriteOperation` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TestCase` | 6 | 6 | 0 | 0 | 11 | 0 | 1 | 2 |
| `TestCoordinatorService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 25 |
| `TestExecutionContext` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `TestFailure` | 6 | 6 | 0 | 0 | 6 | 0 | 1 | 2 |
| `TestResult` | 11 | 11 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TestRunResult` | 9 | 9 | 0 | 0 | 4 | 0 | 1 | 2 |
| `TestService` | 37 | 22 | 15 | 0 | 83 | 0 | 13 | 32 |
| `TestSuite` | 4 | 4 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TextBox` | 124 | 82 | 42 | 0 | 53 | 0 | 32 | 33 |
| `TextBoxService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TextButton` | 120 | 81 | 39 | 0 | 49 | 0 | 37 | 29 |
| `TextChannel` | 26 | 10 | 16 | 0 | 49 | 2 | 11 | 28 |
| `TextChannelWindow` | 84 | 53 | 31 | 0 | 48 | 0 | 29 | 28 |
| `TextChatCommand` | 29 | 14 | 15 | 0 | 42 | 0 | 11 | 25 |
| `TextChatConfigurations` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TextChatMessage` | 48 | 19 | 29 | 0 | 42 | 0 | 10 | 25 |
| `TextChatMessageProperties` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TextChatService` | 32 | 12 | 20 | 0 | 66 | 3 | 40 | 44 |
| `TextDocument` | 24 | 9 | 15 | 0 | 43 | 0 | 10 | 25 |
| `TextFilterResult` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 25 |
| `TextFilterTranslatedResult` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 25 |
| `TextGenerator` | 27 | 12 | 15 | 0 | 43 | 0 | 10 | 25 |
| `TextLabel` | 108 | 75 | 33 | 0 | 49 | 0 | 29 | 29 |
| `TextService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 29 |
| `TextSource` | 28 | 10 | 18 | 0 | 42 | 0 | 10 | 25 |
| `Texture` | 56 | 37 | 19 | 0 | 42 | 0 | 10 | 25 |
| `TextureGenerationPartGroup` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `TextureGenerationService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 30 |
| `TextureGenerationUnwrappingRequest` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `ThirdPartyUserService` | 26 | 8 | 18 | 0 | 49 | 0 | 11 | 32 |
| `ThreadState` | 27 | 8 | 19 | 0 | 43 | 0 | 10 | 26 |
| `TimerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ToastNotificationService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `Tool` | 53 | 25 | 28 | 0 | 67 | 0 | 15 | 33 |
| `Torque` | 31 | 16 | 15 | 0 | 44 | 0 | 10 | 25 |
| `TorsionSpringConstraint` | 39 | 24 | 15 | 0 | 44 | 0 | 10 | 25 |
| `TotalCountTimeIntervalItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 27 |
| `TouchInputService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TouchTransmitter` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TraceRouteService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TracerService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 27 |
| `TrackerLodController` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 29 |
| `TrackerStreamAnimation` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Trail` | 41 | 26 | 15 | 0 | 43 | 0 | 11 | 26 |
| `Translator` | 24 | 9 | 15 | 0 | 45 | 0 | 10 | 26 |
| `TremoloSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `TriangleMeshPart` | 117 | 81 | 36 | 0 | 77 | 0 | 16 | 41 |
| `TrussPart` | 104 | 78 | 26 | 0 | 77 | 0 | 16 | 41 |
| `TutorialService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 32 |
| `Tween` | 26 | 11 | 15 | 0 | 45 | 0 | 11 | 25 |
| `TweenBase` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 25 |
| `TweenService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 28 |
| `UGCAvatarService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UGCValidationService` | 23 | 8 | 15 | 0 | 109 | 0 | 10 | 92 |
| `UIAspectRatioConstraint` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIBlur` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIComponent` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIConstraint` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UICorner` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIDragDetector` | 46 | 31 | 15 | 0 | 46 | 0 | 13 | 25 |
| `UIDragDetectorService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIFlexItem` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIGradient` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIGridLayout` | 34 | 19 | 15 | 0 | 44 | 0 | 10 | 25 |
| `UIGridStyleLayout` | 28 | 13 | 15 | 0 | 44 | 0 | 10 | 25 |
| `UILayout` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIListLayout` | 35 | 18 | 17 | 0 | 44 | 0 | 10 | 25 |
| `UIPadding` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIPageLayout` | 38 | 23 | 15 | 0 | 48 | 0 | 13 | 25 |
| `UIScale` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIShadow` | 33 | 18 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UISizeConstraint` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UIStroke` | 33 | 18 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UITableLayout` | 32 | 17 | 15 | 0 | 44 | 0 | 10 | 25 |
| `UITextSizeConstraint` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 25 |
| `UnionOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 41 |
| `UniqueIdLookupService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 27 |
| `UniversalConstraint` | 33 | 18 | 15 | 0 | 44 | 0 | 10 | 25 |
| `UnreliableRemoteEvent` | 23 | 8 | 15 | 0 | 45 | 0 | 13 | 28 |
| `UnvalidatedAssetService` | 24 | 8 | 16 | 0 | 45 | 0 | 10 | 28 |
| `UserGameSettings` | 99 | 21 | 78 | 0 | 53 | 0 | 13 | 29 |
| `UserInputService` | 49 | 26 | 23 | 0 | 73 | 0 | 38 | 50 |
| `UserService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 25 |
| `UserSettings` | 23 | 8 | 15 | 0 | 49 | 0 | 14 | 28 |
| `UserStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 29 |
| `VRService` | 41 | 16 | 25 | 0 | 50 | 0 | 15 | 27 |
| `VRStatusService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ValueBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `ValueCurve` | 26 | 10 | 16 | 0 | 50 | 0 | 10 | 25 |
| `Vector3Curve` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 25 |
| `Vector3Value` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 25 |
| `VectorForce` | 32 | 17 | 15 | 0 | 44 | 0 | 10 | 25 |
| `VehicleController` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 25 |
| `VehicleSeat` | 114 | 88 | 26 | 0 | 78 | 0 | 18 | 41 |
| `VelocityMotor` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 25 |
| `VersionControlService` | 25 | 8 | 17 | 0 | 42 | 0 | 20 | 25 |
| `VideoCapture` | 10 | 8 | 2 | 0 | 3 | 0 | 1 | 2 |
| `VideoCaptureService` | 25 | 8 | 17 | 0 | 45 | 0 | 14 | 26 |
| `VideoDeviceInput` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 25 |
| `VideoDisplay` | 86 | 56 | 30 | 0 | 51 | 0 | 30 | 31 |
| `VideoFrame` | 96 | 64 | 32 | 0 | 51 | 0 | 37 | 29 |
| `VideoPlayer` | 38 | 20 | 18 | 0 | 50 | 0 | 14 | 29 |
| `VideoSampler` | 4 | 4 | 0 | 0 | 4 | 0 | 1 | 2 |
| `VideoScreenCaptureService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `VideoService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 26 |
| `ViewportCamera` | 44 | 27 | 17 | 0 | 62 | 0 | 12 | 34 |
| `ViewportFrame` | 88 | 55 | 33 | 0 | 49 | 0 | 29 | 29 |
| `VirtualFileSystem` | 23 | 8 | 15 | 0 | 54 | 0 | 10 | 37 |
| `VirtualInput` | 3 | 3 | 0 | 0 | 10 | 0 | 1 | 2 |
| `VirtualInputManager` | 24 | 8 | 16 | 0 | 67 | 0 | 12 | 50 |
| `VirtualUser` | 23 | 8 | 15 | 0 | 55 | 0 | 10 | 38 |
| `VisibilityCheckDispatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `Visit` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `VisualizationMode` | 26 | 8 | 18 | 0 | 42 | 0 | 10 | 25 |
| `VisualizationModeCategory` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 25 |
| `VisualizationModeService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `VoiceChatInternal` | 24 | 9 | 15 | 0 | 68 | 0 | 15 | 36 |
| `VoiceChatService` | 33 | 11 | 22 | 0 | 60 | 0 | 54 | 41 |
| `VoxelBuffer` | 2 | 2 | 0 | 0 | 11 | 0 | 1 | 10 |
| `WebSocketClient` | 24 | 9 | 15 | 0 | 44 | 0 | 13 | 25 |
| `WebSocketService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 25 |
| `WebStreamClient` | 3 | 3 | 0 | 0 | 5 | 0 | 5 | 2 |
| `WebViewService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 30 |
| `WedgePart` | 106 | 79 | 27 | 0 | 77 | 0 | 16 | 41 |
| `Weld` | 31 | 15 | 16 | 0 | 42 | 0 | 10 | 25 |
| `WeldConstraint` | 32 | 12 | 20 | 0 | 42 | 0 | 10 | 25 |
| `WindowProtocolService` | 23 | 8 | 15 | 0 | 58 | 0 | 11 | 41 |
| `Wire` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 26 |
| `WireframeHandleAdornment` | 36 | 20 | 16 | 0 | 47 | 0 | 14 | 25 |
| `Workspace` | 120 | 40 | 80 | 0 | 119 | 0 | 13 | 63 |
| `WorkspaceAnnotation` | 36 | 8 | 28 | 0 | 47 | 0 | 12 | 30 |
| `WorldModel` | 49 | 14 | 35 | 0 | 103 | 0 | 11 | 51 |
| `WorldRoot` | 48 | 13 | 35 | 0 | 103 | 0 | 11 | 51 |
| `WrapContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 25 |
| `WrapDeformer` | 36 | 14 | 22 | 0 | 51 | 0 | 11 | 31 |
| `WrapLayer` | 56 | 28 | 28 | 0 | 48 | 0 | 11 | 31 |
| `WrapTarget` | 39 | 15 | 24 | 0 | 50 | 0 | 11 | 31 |
| `WrapTextureTransfer` | 26 | 11 | 15 | 0 | 43 | 0 | 10 | 25 |

<!-- END GENERATED COVERAGE -->
