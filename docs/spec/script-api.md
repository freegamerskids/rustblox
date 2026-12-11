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
| Readable properties | 18362 |
| Access-gated properties | 11571 |
| Host-refused properties (`Source`) | 4 |
| Functions | 44552 |
| Callbacks | 21 |
| Events | 11133 |
| Reflected function/callback members | 44573 |
| Members with dedicated behaviour | 21444 |
| Members with the not-implemented placeholder | 23129 |
| Distinct implemented member names | 245 |


| Class | Properties | Readable | Gated | Refused | Functions | Callbacks | Events | Implemented |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `Accessory` | 30 | 18 | 12 | 0 | 42 | 0 | 10 | 22 |
| `AccessoryDescription` | 32 | 21 | 11 | 0 | 43 | 0 | 10 | 22 |
| `AccountService` | 23 | 12 | 11 | 0 | 49 | 0 | 11 | 22 |
| `Accoutrement` | 29 | 17 | 12 | 0 | 42 | 0 | 10 | 22 |
| `AchievementService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `ActivityHistoryEventService` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 22 |
| `Actor` | 41 | 17 | 24 | 0 | 68 | 0 | 10 | 30 |
| `AdGui` | 53 | 40 | 13 | 0 | 47 | 1 | 14 | 22 |
| `AdPlacement` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AdPortal` | 26 | 14 | 12 | 0 | 42 | 0 | 10 | 22 |
| `AdService` | 23 | 12 | 11 | 0 | 66 | 4 | 28 | 22 |
| `AdvancedDragger` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AirController` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AlignOrientation` | 41 | 30 | 11 | 0 | 44 | 0 | 10 | 22 |
| `AlignPosition` | 40 | 29 | 11 | 0 | 44 | 0 | 10 | 22 |
| `AnalyticsService` | 24 | 13 | 11 | 0 | 58 | 0 | 10 | 22 |
| `AngularVelocity` | 33 | 22 | 11 | 0 | 44 | 0 | 10 | 22 |
| `AnimatedImageService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Animation` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AnimationClip` | 28 | 16 | 12 | 0 | 42 | 0 | 10 | 22 |
| `AnimationClipProvider` | 23 | 12 | 11 | 0 | 61 | 0 | 10 | 22 |
| `AnimationConstraint` | 42 | 31 | 11 | 0 | 44 | 0 | 10 | 22 |
| `AnimationController` | 23 | 12 | 11 | 0 | 44 | 0 | 11 | 22 |
| `AnimationFromVideoCreatorService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `AnimationFromVideoCreatorStudioService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `AnimationGraphDefinition` | 28 | 16 | 12 | 0 | 42 | 0 | 10 | 22 |
| `AnimationImportData` | 28 | 17 | 11 | 0 | 45 | 0 | 12 | 22 |
| `AnimationNode` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 2 |
| `AnimationNodeDefinition` | 26 | 14 | 12 | 0 | 46 | 0 | 11 | 22 |
| `AnimationPlayer` | 35 | 22 | 13 | 0 | 48 | 0 | 12 | 22 |
| `AnimationRigData` | 30 | 12 | 18 | 0 | 53 | 0 | 10 | 22 |
| `AnimationStreamTrack` | 29 | 18 | 11 | 0 | 48 | 0 | 11 | 22 |
| `AnimationTrack` | 32 | 21 | 11 | 0 | 59 | 0 | 15 | 22 |
| `AnimationValueNodeDefinition` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AnimationValueOutputDefinition` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Animator` | 92 | 16 | 76 | 0 | 55 | 0 | 17 | 24 |
| `Annotation` | 34 | 22 | 12 | 0 | 45 | 0 | 12 | 22 |
| `AnnotationsService` | 29 | 18 | 11 | 0 | 56 | 0 | 17 | 22 |
| `AppAgeSignalsService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `AppHandle` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 2 |
| `AppLifecycleObserverService` | 23 | 12 | 11 | 0 | 48 | 0 | 16 | 22 |
| `AppRatingPromptService` | 23 | 12 | 11 | 0 | 44 | 0 | 11 | 22 |
| `AppStorageService` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 22 |
| `AppUpdateService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 22 |
| `ArcHandles` | 34 | 18 | 16 | 0 | 42 | 0 | 15 | 22 |
| `AssetCounterService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AssetDeliveryProxy` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AssetImportService` | 23 | 12 | 11 | 0 | 61 | 0 | 12 | 22 |
| `AssetImportSession` | 24 | 13 | 11 | 0 | 61 | 0 | 12 | 22 |
| `AssetManagerService` | 23 | 12 | 11 | 0 | 65 | 0 | 13 | 22 |
| `AssetPatchSettings` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AssetQualityService` | 23 | 12 | 11 | 0 | 53 | 0 | 10 | 22 |
| `AssetService` | 24 | 13 | 11 | 0 | 79 | 0 | 14 | 22 |
| `AssetSoundEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Atmosphere` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AtmosphereSensor` | 26 | 15 | 11 | 0 | 43 | 0 | 11 | 22 |
| `Attachment` | 36 | 25 | 11 | 0 | 47 | 0 | 10 | 22 |
| `AudioAnalyzer` | 27 | 16 | 11 | 0 | 46 | 0 | 11 | 25 |
| `AudioChannelMixer` | 24 | 13 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioChannelSplitter` | 24 | 13 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioChorus` | 27 | 16 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioCompressor` | 30 | 19 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioDeviceInput` | 36 | 24 | 12 | 0 | 47 | 0 | 11 | 25 |
| `AudioDeviceOutput` | 24 | 13 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioDistortion` | 25 | 14 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioEcho` | 29 | 18 | 11 | 0 | 46 | 0 | 11 | 25 |
| `AudioEmitter` | 35 | 24 | 11 | 0 | 52 | 0 | 11 | 32 |
| `AudioEqualizer` | 29 | 18 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioFader` | 25 | 14 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioFilter` | 29 | 18 | 11 | 0 | 46 | 0 | 11 | 25 |
| `AudioFlanger` | 27 | 16 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioFocusService` | 23 | 12 | 11 | 0 | 47 | 0 | 14 | 22 |
| `AudioGate` | 27 | 16 | 11 | 0 | 46 | 0 | 11 | 25 |
| `AudioLimiter` | 27 | 16 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioListener` | 33 | 22 | 11 | 0 | 53 | 0 | 11 | 32 |
| `AudioPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `AudioPitchShifter` | 26 | 15 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioPlayer` | 38 | 27 | 11 | 0 | 50 | 0 | 13 | 29 |
| `AudioRecorder` | 26 | 15 | 11 | 0 | 51 | 0 | 11 | 25 |
| `AudioReverb` | 36 | 25 | 11 | 0 | 46 | 0 | 11 | 25 |
| `AudioSearchParams` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AudioSpeechToText` | 33 | 22 | 11 | 0 | 45 | 0 | 12 | 25 |
| `AudioStreamReader` | 27 | 16 | 11 | 0 | 47 | 0 | 11 | 22 |
| `AudioStreamWriter` | 27 | 16 | 11 | 0 | 47 | 0 | 11 | 22 |
| `AudioTextToSpeech` | 35 | 24 | 11 | 0 | 51 | 0 | 13 | 26 |
| `AudioTremolo` | 30 | 19 | 11 | 0 | 45 | 0 | 11 | 25 |
| `AudioWindSynthesizer` | 28 | 17 | 11 | 0 | 45 | 0 | 11 | 22 |
| `AuroraScript` | 36 | 16 | 19 | 1 | 47 | 0 | 12 | 22 |
| `AuroraScriptObject` | 29 | 17 | 12 | 0 | 44 | 0 | 10 | 22 |
| `AuroraScriptService` | 23 | 12 | 11 | 0 | 51 | 0 | 10 | 22 |
| `AuroraService` | 32 | 16 | 16 | 0 | 56 | 0 | 12 | 22 |
| `AvatarAbilityRules` | 37 | 26 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AvatarAccessoryRules` | 63 | 44 | 19 | 0 | 43 | 0 | 10 | 22 |
| `AvatarAnimationRules` | 72 | 51 | 21 | 0 | 42 | 0 | 10 | 22 |
| `AvatarBodyRules` | 74 | 57 | 17 | 0 | 42 | 0 | 10 | 22 |
| `AvatarChatService` | 26 | 15 | 11 | 0 | 52 | 0 | 13 | 22 |
| `AvatarClothingRules` | 74 | 51 | 23 | 0 | 43 | 0 | 10 | 22 |
| `AvatarCollisionRules` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AvatarCreationService` | 23 | 12 | 11 | 0 | 64 | 0 | 23 | 22 |
| `AvatarEditorService` | 23 | 12 | 11 | 0 | 105 | 0 | 27 | 22 |
| `AvatarEffectDescription` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AvatarImportService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 22 |
| `AvatarRules` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `AvatarSettings` | 25 | 14 | 11 | 0 | 45 | 0 | 12 | 22 |
| `BackendReplicatedStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BackendServerScriptService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BackendServerStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Backpack` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BackpackItem` | 43 | 19 | 24 | 0 | 65 | 0 | 10 | 30 |
| `BadgeService` | 23 | 12 | 11 | 0 | 51 | 0 | 12 | 22 |
| `BallSocketConstraint` | 39 | 27 | 12 | 0 | 44 | 0 | 10 | 22 |
| `BanHistoryPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `BaseCoreGuiConfiguration` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BaseImportData` | 26 | 15 | 11 | 0 | 45 | 0 | 12 | 22 |
| `BasePart` | 103 | 81 | 22 | 0 | 77 | 0 | 16 | 37 |
| `BasePlayerGui` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `BaseRemoteEvent` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BaseScript` | 34 | 16 | 18 | 0 | 42 | 0 | 10 | 22 |
| `BaseWrap` | 36 | 20 | 16 | 0 | 48 | 0 | 11 | 22 |
| `Beam` | 44 | 33 | 11 | 0 | 43 | 0 | 10 | 23 |
| `BevelMesh` | 29 | 15 | 14 | 0 | 42 | 0 | 10 | 22 |
| `BillboardGui` | 63 | 50 | 13 | 0 | 45 | 0 | 11 | 22 |
| `BinaryStringValue` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 22 |
| `BindableEvent` | 23 | 12 | 11 | 0 | 43 | 0 | 11 | 23 |
| `BindableFunction` | 23 | 12 | 11 | 0 | 43 | 1 | 10 | 22 |
| `BlockMesh` | 29 | 15 | 14 | 0 | 42 | 0 | 10 | 22 |
| `BloomEffect` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BlurEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BodyAngularVelocity` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BodyColors` | 35 | 24 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BodyForce` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BodyGyro` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BodyMover` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BodyPartDescription` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BodyPosition` | 29 | 18 | 11 | 0 | 44 | 0 | 11 | 22 |
| `BodyThrust` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BodyVelocity` | 28 | 17 | 11 | 0 | 44 | 0 | 10 | 22 |
| `Bone` | 39 | 28 | 11 | 0 | 47 | 0 | 10 | 22 |
| `BoolValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `BoxHandleAdornment` | 37 | 26 | 11 | 0 | 42 | 0 | 14 | 22 |
| `BranchService` | 23 | 12 | 11 | 0 | 56 | 0 | 13 | 22 |
| `Breakpoint` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BrickColorValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `BrowserService` | 23 | 12 | 11 | 0 | 51 | 0 | 14 | 22 |
| `BubbleChatConfiguration` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BubbleChatMessageProperties` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 22 |
| `BugReporterService` | 23 | 12 | 11 | 0 | 43 | 0 | 11 | 22 |
| `BuoyancySensor` | 26 | 15 | 11 | 0 | 43 | 0 | 11 | 22 |
| `CFrameValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `CSGDictionaryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CacheableContentProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CallingService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 22 |
| `CalloutService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `Camera` | 44 | 31 | 13 | 0 | 62 | 0 | 12 | 29 |
| `CanvasGroup` | 82 | 61 | 21 | 0 | 48 | 0 | 29 | 22 |
| `Capture` | 8 | 8 | 0 | 0 | 3 | 0 | 1 | 2 |
| `CaptureService` | 23 | 12 | 11 | 0 | 101 | 0 | 24 | 22 |
| `CapturesPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `CapturesViewConfiguration` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CatalogPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `ChangeHistoryService` | 23 | 12 | 11 | 0 | 52 | 0 | 14 | 22 |
| `ChangeHistoryStreamingService` | 23 | 12 | 11 | 0 | 42 | 0 | 14 | 22 |
| `ChannelSelectorSoundEffect` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ChannelTabsConfiguration` | 35 | 24 | 11 | 0 | 44 | 0 | 10 | 22 |
| `CharacterAppearance` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CharacterMesh` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Chat` | 27 | 16 | 11 | 0 | 55 | 0 | 20 | 22 |
| `ChatInputBarConfiguration` | 42 | 31 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ChatWindowConfiguration` | 40 | 29 | 11 | 0 | 43 | 0 | 10 | 22 |
| `ChatWindowMessageProperties` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ChorusSoundEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ClickDetector` | 26 | 15 | 11 | 0 | 42 | 0 | 16 | 22 |
| `ClientReplicator` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 22 |
| `ClientStorageService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `ClimbController` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Clothing` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 22 |
| `CloudCRUDService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CloudClientService` | 27 | 16 | 11 | 0 | 50 | 0 | 11 | 22 |
| `CloudExecutionService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CloudLocalizationTable` | 28 | 15 | 13 | 0 | 59 | 0 | 10 | 22 |
| `Clouds` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ClusterPacketCache` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Collaborator` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CollaboratorsService` | 23 | 12 | 11 | 0 | 48 | 0 | 18 | 22 |
| `CollectionService` | 23 | 12 | 11 | 0 | 52 | 0 | 14 | 26 |
| `Color3Value` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `ColorCorrectionEffect` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ColorGradingEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CommerceService` | 23 | 12 | 11 | 0 | 48 | 0 | 16 | 22 |
| `CompositeValueCurve` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `CompressorSoundEffect` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ComputeFunctionEditingService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ComputeFunctionService` | 23 | 12 | 11 | 0 | 50 | 0 | 15 | 22 |
| `ConeHandleAdornment` | 39 | 28 | 11 | 0 | 42 | 0 | 14 | 22 |
| `ConfigService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `ConfigSnapshot` | 4 | 4 | 0 | 0 | 6 | 0 | 2 | 2 |
| `Configuration` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ConfigureServerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ConnectivityService` | 24 | 13 | 11 | 0 | 43 | 0 | 10 | 22 |
| `Constraint` | 29 | 18 | 11 | 0 | 44 | 0 | 10 | 22 |
| `ContentProvider` | 25 | 14 | 11 | 0 | 57 | 0 | 11 | 26 |
| `ContextActionService` | 23 | 12 | 11 | 0 | 68 | 0 | 18 | 29 |
| `ControlState` | 25 | 13 | 12 | 0 | 56 | 0 | 11 | 22 |
| `Controller` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 22 |
| `ControllerBase` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ControllerManager` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ControllerPartSensor` | 32 | 21 | 11 | 0 | 44 | 0 | 11 | 22 |
| `ControllerSensor` | 24 | 13 | 11 | 0 | 43 | 0 | 11 | 22 |
| `ControllerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CookiesService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CoreGui` | 25 | 14 | 11 | 0 | 47 | 0 | 11 | 22 |
| `CoreGuiConfiguration` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CorePackages` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CoreScript` | 34 | 16 | 18 | 0 | 42 | 0 | 10 | 22 |
| `CoreScriptDebuggingManagerHelper` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CoreScriptSyncService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `CornerWedgePart` | 103 | 81 | 22 | 0 | 77 | 0 | 16 | 37 |
| `CreationDBService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CreatorStoreService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `CrossDMCommandService` | 23 | 12 | 11 | 0 | 45 | 0 | 12 | 22 |
| `CrossDMScriptChangeListener` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 22 |
| `CurveAnimation` | 28 | 16 | 12 | 0 | 42 | 0 | 10 | 22 |
| `CustomEvent` | 24 | 12 | 12 | 0 | 44 | 0 | 12 | 22 |
| `CustomEventReceiver` | 24 | 13 | 11 | 0 | 43 | 0 | 13 | 22 |
| `CustomFaceControls` | 75 | 63 | 12 | 0 | 46 | 0 | 11 | 22 |
| `CustomLog` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `CustomSoundEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `CylinderHandleAdornment` | 40 | 29 | 11 | 0 | 42 | 0 | 14 | 22 |
| `CylinderMesh` | 29 | 15 | 14 | 0 | 42 | 0 | 10 | 22 |
| `CylindricalConstraint` | 61 | 50 | 11 | 0 | 44 | 0 | 10 | 22 |
| `DataModel` | 48 | 34 | 14 | 0 | 86 | 1 | 25 | 25 |
| `DataModelChangeLogService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DataModelDiff` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 2 |
| `DataModelMesh` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DataModelSession` | 25 | 14 | 11 | 0 | 42 | 0 | 12 | 22 |
| `DataStore` | 23 | 12 | 11 | 0 | 54 | 0 | 10 | 32 |
| `DataStoreGetOptions` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DataStoreIncrementOptions` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 24 |
| `DataStoreInfo` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DataStoreKey` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DataStoreKeyInfo` | 26 | 15 | 11 | 0 | 44 | 0 | 10 | 24 |
| `DataStoreKeyPages` | 25 | 14 | 11 | 0 | 44 | 0 | 10 | 24 |
| `DataStoreListingPages` | 25 | 14 | 11 | 0 | 44 | 0 | 10 | 24 |
| `DataStoreObjectVersionInfo` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DataStoreOptions` | 24 | 13 | 11 | 0 | 43 | 0 | 10 | 22 |
| `DataStorePages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 24 |
| `DataStoreService` | 25 | 14 | 11 | 0 | 48 | 0 | 10 | 28 |
| `DataStoreSetOptions` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 24 |
| `DataStoreVersionPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 24 |
| `Debris` | 24 | 13 | 11 | 0 | 45 | 0 | 10 | 22 |
| `DebugSettings` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DebuggablePluginWatcher` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DebuggerBreakpoint` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DebuggerConnection` | 27 | 16 | 11 | 0 | 60 | 0 | 15 | 22 |
| `DebuggerConnectionManager` | 24 | 13 | 11 | 0 | 46 | 0 | 13 | 22 |
| `DebuggerLuaResponse` | 28 | 17 | 11 | 0 | 43 | 0 | 10 | 22 |
| `DebuggerManager` | 24 | 13 | 11 | 0 | 49 | 0 | 12 | 22 |
| `DebuggerUIService` | 23 | 12 | 11 | 0 | 53 | 0 | 12 | 22 |
| `DebuggerVariable` | 28 | 17 | 11 | 0 | 44 | 0 | 10 | 22 |
| `DebuggerWatch` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Decal` | 52 | 40 | 12 | 0 | 42 | 0 | 10 | 22 |
| `DeferredAssetManagerService` | 26 | 15 | 11 | 0 | 44 | 0 | 11 | 22 |
| `DepthOfFieldEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DesignFoundationsService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `DeviceDisplayService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `DeviceIdService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `Dialog` | 33 | 22 | 11 | 0 | 46 | 0 | 11 | 22 |
| `DialogChoice` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DigitsRigDescription` | 64 | 53 | 11 | 0 | 51 | 0 | 10 | 22 |
| `DisplayWakeLock` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DistortionSoundEffect` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DockWidgetPluginGui` | 48 | 35 | 13 | 0 | 48 | 0 | 23 | 22 |
| `DoubleConstrainedValue` | 27 | 16 | 11 | 0 | 42 | 0 | 11 | 22 |
| `DraftsService` | 23 | 12 | 11 | 0 | 52 | 0 | 16 | 22 |
| `DragDetector` | 57 | 42 | 15 | 0 | 47 | 0 | 23 | 22 |
| `Dragger` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `DraggerService` | 42 | 31 | 11 | 0 | 42 | 0 | 10 | 22 |
| `DynamicRotate` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `EchoSoundEffect` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 22 |
| `EditableImage` | 6 | 3 | 3 | 0 | 14 | 0 | 1 | 3 |
| `EditableMesh` | 6 | 3 | 3 | 0 | 98 | 0 | 1 | 3 |
| `EditableService` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 22 |
| `EditorSourceService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `EncodingService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 22 |
| `EqualizerSoundEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `EulerRotationCurve` | 24 | 13 | 11 | 0 | 47 | 0 | 10 | 22 |
| `EventIngestService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `ExampleV2Service` | 23 | 12 | 11 | 0 | 43 | 0 | 11 | 22 |
| `ExecutedRemoteCommand` | 2 | 2 | 0 | 0 | 6 | 0 | 2 | 2 |
| `ExperienceAuthService` | 23 | 12 | 11 | 0 | 43 | 0 | 12 | 22 |
| `ExperienceInviteOptions` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ExperienceNotificationService` | 23 | 12 | 11 | 0 | 45 | 0 | 12 | 22 |
| `ExperienceService` | 23 | 12 | 11 | 0 | 60 | 0 | 15 | 22 |
| `ExperienceStateCaptureService` | 27 | 16 | 11 | 0 | 45 | 0 | 11 | 22 |
| `ExperienceStateRecordingService` | 24 | 12 | 12 | 0 | 51 | 0 | 12 | 22 |
| `ExplorerFilter` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 22 |
| `ExplorerFilterAutocompleter` | 25 | 14 | 11 | 0 | 43 | 0 | 10 | 22 |
| `ExplorerServiceVisibilityService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `Explosion` | 31 | 20 | 11 | 0 | 42 | 0 | 11 | 22 |
| `ExternalIdentityService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `FaceAnimatorService` | 27 | 16 | 11 | 0 | 48 | 0 | 12 | 22 |
| `FaceControls` | 74 | 62 | 12 | 0 | 43 | 0 | 11 | 22 |
| `FaceInstance` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FacialAgeEstimationService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `FacialAnimationRecordingService` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `FacialAnimationStreamingServiceStats` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `FacialAnimationStreamingServiceV2` | 24 | 13 | 11 | 0 | 48 | 0 | 10 | 22 |
| `FacialAnimationStreamingSubsessionStats` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FacsImportData` | 26 | 15 | 11 | 0 | 45 | 0 | 12 | 22 |
| `Feature` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FeatureMatchingService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `FeatureMatchingSession` | 2 | 2 | 0 | 0 | 14 | 0 | 1 | 2 |
| `FeatureMatchingTable` | 25 | 13 | 12 | 0 | 43 | 0 | 10 | 22 |
| `FeatureRestrictionManager` | 23 | 12 | 11 | 0 | 42 | 0 | 17 | 22 |
| `FeatureSearchParams` | 12 | 12 | 0 | 0 | 11 | 0 | 1 | 2 |
| `File` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `FileManagerService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `FileMesh` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FilePickerService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `FileSyncReplicationService` | 23 | 12 | 11 | 0 | 42 | 0 | 12 | 22 |
| `Fire` | 31 | 20 | 11 | 0 | 43 | 0 | 10 | 22 |
| `Flag` | 54 | 30 | 24 | 0 | 67 | 0 | 15 | 30 |
| `FlagStand` | 108 | 85 | 23 | 0 | 77 | 0 | 17 | 37 |
| `FlagStandService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FlangeSoundEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FloatCurve` | 25 | 13 | 12 | 0 | 49 | 0 | 10 | 22 |
| `FloorWire` | 35 | 24 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FluidForceSensor` | 29 | 18 | 11 | 0 | 44 | 0 | 11 | 22 |
| `FlyweightService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Folder` | 26 | 14 | 12 | 0 | 42 | 0 | 10 | 22 |
| `FollowRotationBoneBehavior` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FollowTwistBoneBehavior` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ForceField` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FormFactorPart` | 106 | 83 | 23 | 0 | 77 | 0 | 16 | 37 |
| `Frame` | 80 | 59 | 21 | 0 | 48 | 0 | 29 | 22 |
| `FriendPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `FriendService` | 23 | 12 | 11 | 0 | 43 | 0 | 14 | 22 |
| `FriendsCallingInstance` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FriendsCallingParticipant` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `FriendsCallingService` | 23 | 12 | 11 | 0 | 48 | 0 | 10 | 22 |
| `FunctionalTest` | 29 | 13 | 16 | 0 | 47 | 0 | 10 | 22 |
| `GameDownloaderService` | 23 | 12 | 11 | 0 | 45 | 0 | 12 | 22 |
| `GamePassService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `GameSettings` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `GamepadService` | 24 | 13 | 11 | 0 | 47 | 0 | 11 | 22 |
| `GeneratedFolder` | 26 | 14 | 12 | 0 | 43 | 0 | 10 | 22 |
| `GenerationService` | 23 | 12 | 11 | 0 | 66 | 0 | 12 | 22 |
| `GenericChallengeService` | 23 | 12 | 11 | 0 | 47 | 0 | 15 | 22 |
| `GenericSettings` | 23 | 12 | 11 | 0 | 46 | 0 | 14 | 24 |
| `Geometry` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `GeometryService` | 23 | 12 | 11 | 0 | 57 | 0 | 10 | 22 |
| `GetTextBoundsParams` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `GlobalDataStore` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 22 |
| `GlobalSettings` | 23 | 12 | 11 | 0 | 51 | 0 | 14 | 24 |
| `Glue` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 22 |
| `GongService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `GroundController` | 37 | 26 | 11 | 0 | 42 | 0 | 10 | 22 |
| `GroupImportData` | 29 | 18 | 11 | 0 | 45 | 0 | 12 | 22 |
| `GroupService` | 23 | 12 | 11 | 0 | 49 | 0 | 11 | 22 |
| `GuiBase` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `GuiBase2d` | 40 | 27 | 13 | 0 | 42 | 0 | 11 | 22 |
| `GuiBase3d` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `GuiButton` | 91 | 64 | 27 | 0 | 48 | 0 | 37 | 22 |
| `GuiLabel` | 79 | 58 | 21 | 0 | 48 | 0 | 29 | 22 |
| `GuiMain` | 52 | 39 | 13 | 0 | 44 | 0 | 11 | 22 |
| `GuiObject` | 79 | 58 | 21 | 0 | 48 | 0 | 29 | 22 |
| `GuiService` | 48 | 30 | 18 | 0 | 107 | 1 | 32 | 25 |
| `GuidRegistryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `HSRDataContentProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `HandleAdornment` | 34 | 23 | 11 | 0 | 42 | 0 | 14 | 22 |
| `Handles` | 35 | 19 | 16 | 0 | 42 | 0 | 15 | 22 |
| `HandlesBase` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `HapticEffect` | 28 | 16 | 12 | 0 | 46 | 0 | 11 | 22 |
| `HapticService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `HarmonyService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Hat` | 29 | 17 | 12 | 0 | 42 | 0 | 10 | 22 |
| `HeapProfilerService` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 22 |
| `HeatmapQueryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `HeatmapService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `HeightmapImporterService` | 23 | 12 | 11 | 0 | 49 | 0 | 12 | 22 |
| `HiddenPlayerService` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 22 |
| `HiddenSurfaceRemovalAsset` | 25 | 12 | 13 | 0 | 42 | 0 | 10 | 22 |
| `Highlight` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 22 |
| `HingeConstraint` | 44 | 33 | 11 | 0 | 44 | 0 | 10 | 22 |
| `Hint` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Hole` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Hopper` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `HopperBin` | 47 | 21 | 26 | 0 | 67 | 0 | 13 | 30 |
| `HttpRbxApiService` | 23 | 12 | 11 | 0 | 48 | 0 | 10 | 22 |
| `HttpRequest` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `HttpService` | 24 | 13 | 11 | 0 | 59 | 0 | 10 | 29 |
| `Humanoid` | 83 | 51 | 32 | 0 | 88 | 0 | 39 | 32 |
| `HumanoidController` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 22 |
| `HumanoidDescription` | 68 | 54 | 14 | 0 | 50 | 0 | 12 | 22 |
| `HumanoidRigDescription` | 134 | 123 | 11 | 0 | 62 | 0 | 10 | 22 |
| `IKControl` | 34 | 23 | 11 | 0 | 49 | 0 | 10 | 22 |
| `ILegacyStudioBridge` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `IXPService` | 23 | 12 | 11 | 0 | 63 | 0 | 13 | 22 |
| `ImageButton` | 109 | 82 | 27 | 0 | 49 | 0 | 37 | 22 |
| `ImageHandleAdornment` | 38 | 27 | 11 | 0 | 42 | 0 | 14 | 22 |
| `ImageLabel` | 93 | 72 | 21 | 0 | 49 | 0 | 29 | 22 |
| `ImageScreenCaptureService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ImportSession` | 24 | 13 | 11 | 0 | 46 | 0 | 12 | 22 |
| `IncrementalPatchBuilder` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 22 |
| `InputAction` | 33 | 16 | 17 | 0 | 46 | 0 | 14 | 23 |
| `InputActionLabel` | 91 | 70 | 21 | 0 | 48 | 0 | 29 | 22 |
| `InputBinding` | 48 | 35 | 13 | 0 | 44 | 0 | 10 | 23 |
| `InputContext` | 27 | 15 | 12 | 0 | 43 | 0 | 11 | 22 |
| `InputDebugService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `InputObject` | 28 | 17 | 11 | 0 | 43 | 0 | 10 | 22 |
| `InputReplayService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `InsertService` | 24 | 13 | 11 | 0 | 64 | 0 | 11 | 26 |
| `Instance` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `InstanceAdornment` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `InstanceExtensionsService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `InstanceFileSyncService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 22 |
| `InstanceRegistryService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `IntConstrainedValue` | 27 | 16 | 11 | 0 | 42 | 0 | 11 | 22 |
| `IntValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `IntegrityService` | 23 | 12 | 11 | 0 | 42 | 1 | 10 | 22 |
| `IntentService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `InternalMessagingService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `InternalMessagingServiceVerifier` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `InternalSyncItem` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `InternalSyncService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `IntersectOperation` | 135 | 93 | 42 | 0 | 78 | 0 | 16 | 37 |
| `InventoryPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `JointImportData` | 26 | 15 | 11 | 0 | 45 | 0 | 12 | 22 |
| `JointInstance` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `JointsService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 22 |
| `KeyboardService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Keyframe` | 24 | 13 | 11 | 0 | 48 | 0 | 10 | 22 |
| `KeyframeMarker` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `KeyframeSequence` | 29 | 17 | 12 | 0 | 45 | 0 | 10 | 22 |
| `KeyframeSequenceProvider` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 22 |
| `LanguageService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `LayerCollector` | 45 | 32 | 13 | 0 | 44 | 0 | 11 | 22 |
| `LegacyStudioBridge` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Light` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Lighting` | 47 | 35 | 12 | 0 | 49 | 0 | 11 | 22 |
| `LineForce` | 34 | 23 | 11 | 0 | 44 | 0 | 10 | 22 |
| `LineHandleAdornment` | 36 | 25 | 11 | 0 | 42 | 0 | 14 | 22 |
| `LinearVelocity` | 43 | 32 | 11 | 0 | 44 | 0 | 10 | 22 |
| `LinkedInstanceService` | 23 | 12 | 11 | 0 | 50 | 0 | 12 | 22 |
| `LinkingService` | 23 | 12 | 11 | 0 | 55 | 0 | 11 | 22 |
| `LiveScriptingService` | 24 | 12 | 12 | 0 | 42 | 0 | 22 | 22 |
| `LiveSyncService` | 24 | 13 | 11 | 0 | 43 | 0 | 11 | 22 |
| `LoadedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 3 |
| `LoadedFileService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `LocalDebuggerConnection` | 27 | 16 | 11 | 0 | 60 | 0 | 15 | 22 |
| `LocalScript` | 35 | 16 | 18 | 1 | 43 | 0 | 10 | 22 |
| `LocalStorageService` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 22 |
| `LocalizationService` | 35 | 19 | 16 | 0 | 57 | 0 | 13 | 22 |
| `LocalizationTable` | 28 | 15 | 13 | 0 | 59 | 0 | 10 | 22 |
| `LodDataEntity` | 36 | 13 | 23 | 0 | 42 | 0 | 10 | 22 |
| `LodDataService` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 22 |
| `LogReporterService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `LogService` | 23 | 12 | 11 | 0 | 56 | 0 | 22 | 22 |
| `Logger` | 4 | 4 | 0 | 0 | 9 | 0 | 2 | 2 |
| `LoginService` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 22 |
| `LuaSettings` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `LuaSourceContainer` | 30 | 12 | 18 | 0 | 42 | 0 | 10 | 22 |
| `LuaWebService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `LuauExpression` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 2 |
| `LuauExpressionService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `LuauScriptAnalyzerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `MLModelDeliveryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `MLService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `MLSession` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `MakeupDescription` | 27 | 16 | 11 | 0 | 43 | 0 | 10 | 22 |
| `ManualGlue` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ManualSurfaceJointInstance` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ManualWeld` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `MarkerCurve` | 25 | 13 | 12 | 0 | 46 | 0 | 10 | 22 |
| `MarketplaceService` | 23 | 12 | 11 | 0 | 117 | 1 | 65 | 34 |
| `MatchmakingService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `MaterialGenerationService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `MaterialImportData` | 37 | 26 | 11 | 0 | 45 | 0 | 12 | 22 |
| `MaterialService` | 65 | 13 | 52 | 0 | 50 | 0 | 12 | 22 |
| `MaterialVariant` | 43 | 28 | 15 | 0 | 42 | 0 | 10 | 22 |
| `MemStorageConnection` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `MemStorageService` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 23 |
| `MemoryStoreDistributedCounter` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `MemoryStoreHashMap` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 27 |
| `MemoryStoreHashMapPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 24 |
| `MemoryStoreQueue` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 26 |
| `MemoryStoreService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 25 |
| `MemoryStoreSortedMap` | 23 | 12 | 11 | 0 | 48 | 0 | 10 | 28 |
| `MeshContentProvider` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `MeshImportData` | 47 | 36 | 11 | 0 | 45 | 0 | 12 | 22 |
| `MeshPart` | 132 | 98 | 34 | 0 | 79 | 0 | 16 | 37 |
| `Message` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `MessageBusConnection` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `MessageBusService` | 23 | 12 | 11 | 0 | 55 | 0 | 10 | 22 |
| `MessagingService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 24 |
| `MetaBreakpoint` | 33 | 22 | 11 | 0 | 49 | 0 | 10 | 22 |
| `MetaBreakpointContext` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 22 |
| `MetaBreakpointManager` | 23 | 12 | 11 | 0 | 45 | 0 | 14 | 22 |
| `MicroProfilerService` | 24 | 13 | 11 | 0 | 46 | 0 | 11 | 22 |
| `Model` | 41 | 17 | 24 | 0 | 65 | 0 | 10 | 30 |
| `ModelInfoService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `ModerationService` | 23 | 12 | 11 | 0 | 48 | 0 | 11 | 22 |
| `ModuleScript` | 34 | 13 | 20 | 1 | 42 | 0 | 10 | 22 |
| `MomentsService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `Motor` | 34 | 22 | 12 | 0 | 43 | 0 | 10 | 22 |
| `Motor6D` | 40 | 24 | 16 | 0 | 43 | 0 | 10 | 22 |
| `MotorFeature` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Mouse` | 37 | 26 | 11 | 0 | 42 | 0 | 21 | 22 |
| `MouseService` | 23 | 12 | 11 | 0 | 42 | 0 | 12 | 22 |
| `MultipleDocumentInterfaceInstance` | 24 | 13 | 11 | 0 | 42 | 0 | 12 | 22 |
| `NavigationGenerator` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `NavigationLink` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `NavigationModifier` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `NavigationService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `NegateOperation` | 136 | 93 | 43 | 0 | 78 | 0 | 16 | 37 |
| `NetworkClient` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 22 |
| `NetworkMarker` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 22 |
| `NetworkPeer` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `NetworkReplicator` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `NetworkServer` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `NetworkSettings` | 41 | 29 | 12 | 0 | 42 | 0 | 10 | 22 |
| `NoCollisionConstraint` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Noise` | 25 | 14 | 11 | 0 | 44 | 0 | 10 | 22 |
| `NonReplicatedCSGDictionaryService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `NotificationService` | 27 | 16 | 11 | 0 | 52 | 0 | 19 | 22 |
| `NumberPose` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `NumberValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `Object` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 2 |
| `ObjectValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `OmniRecommendationsService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `OpenCloudApiV1` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `OpenCloudService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 22 |
| `OperationGraph` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `OrderedDataStore` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 29 |
| `OutfitPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `OutputLink` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `PVAdornment` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PVInstance` | 25 | 12 | 13 | 0 | 44 | 0 | 10 | 24 |
| `PackageLink` | 40 | 21 | 19 | 0 | 42 | 0 | 10 | 22 |
| `PackageService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 22 |
| `PackageUIService` | 23 | 12 | 11 | 0 | 49 | 0 | 12 | 22 |
| `Packages` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Pages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 24 |
| `Pants` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 22 |
| `ParabolaAdornment` | 33 | 22 | 11 | 0 | 43 | 0 | 10 | 22 |
| `Part` | 107 | 84 | 23 | 0 | 77 | 0 | 16 | 37 |
| `PartAdornment` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PartOperation` | 135 | 93 | 42 | 0 | 78 | 0 | 16 | 37 |
| `PartOperationAsset` | 25 | 12 | 13 | 0 | 42 | 0 | 10 | 22 |
| `ParticipantHandle` | 2 | 2 | 0 | 0 | 10 | 0 | 1 | 2 |
| `ParticleEmitter` | 81 | 70 | 11 | 0 | 45 | 0 | 12 | 24 |
| `ParticleEmitter2D` | 73 | 62 | 11 | 0 | 45 | 0 | 12 | 22 |
| `PartyEmulatorService` | 23 | 12 | 11 | 0 | 51 | 0 | 11 | 22 |
| `PatchBundlerFileWatch` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PatchMapping` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Path` | 24 | 13 | 11 | 0 | 46 | 0 | 12 | 22 |
| `Path2D` | 32 | 20 | 12 | 0 | 56 | 0 | 11 | 22 |
| `Path3D` | 23 | 12 | 11 | 0 | 55 | 0 | 11 | 22 |
| `PathfindingLink` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PathfindingModifier` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PathfindingService` | 24 | 13 | 11 | 0 | 46 | 0 | 10 | 22 |
| `PausedState` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PausedStateBreakpoint` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PausedStateException` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PerformanceControlService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `PermissionsService` | 23 | 12 | 11 | 0 | 49 | 0 | 11 | 22 |
| `PhysicsActivitySensor` | 27 | 16 | 11 | 0 | 43 | 0 | 11 | 22 |
| `PhysicsService` | 23 | 12 | 11 | 0 | 59 | 0 | 11 | 22 |
| `PhysicsSettings` | 79 | 68 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PickedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 3 |
| `PinShortcutService` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 22 |
| `PitchShiftSoundEffect` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PlaceAssetIdsService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PlaceSettings` | 23 | 12 | 11 | 0 | 226 | 0 | 10 | 22 |
| `PlaceStatsService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PlacesService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `Plane` | 29 | 18 | 11 | 0 | 44 | 0 | 10 | 22 |
| `PlaneConstraint` | 29 | 18 | 11 | 0 | 44 | 0 | 10 | 22 |
| `Platform` | 107 | 84 | 23 | 0 | 77 | 0 | 18 | 37 |
| `PlatformCloudStorageService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `PlatformFriendsService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 22 |
| `PlatformLibraries` | 23 | 12 | 11 | 0 | 42 | 0 | 12 | 22 |
| `Player` | 98 | 68 | 30 | 0 | 134 | 0 | 51 | 24 |
| `PlayerData` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PlayerDataService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PlayerEmulatorService` | 31 | 20 | 11 | 0 | 45 | 0 | 10 | 22 |
| `PlayerGui` | 27 | 15 | 12 | 0 | 46 | 0 | 11 | 22 |
| `PlayerHydrationService` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 22 |
| `PlayerListConfiguration` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PlayerMouse` | 37 | 26 | 11 | 0 | 42 | 0 | 21 | 22 |
| `PlayerScripts` | 23 | 12 | 11 | 0 | 54 | 0 | 14 | 22 |
| `PlayerViewService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `Players` | 39 | 26 | 13 | 0 | 79 | 0 | 29 | 25 |
| `Plugin` | 31 | 20 | 11 | 0 | 92 | 2 | 16 | 22 |
| `PluginAction` | 31 | 20 | 11 | 0 | 42 | 0 | 11 | 22 |
| `PluginCapabilities` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PluginConnection` | 6 | 5 | 1 | 0 | 5 | 0 | 1 | 2 |
| `PluginConnectionService` | 23 | 12 | 11 | 0 | 44 | 0 | 11 | 22 |
| `PluginDebugService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PluginDragEvent` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PluginGui` | 47 | 34 | 13 | 0 | 47 | 0 | 23 | 22 |
| `PluginGuiService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PluginManagementService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `PluginManager` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `PluginManagerInterface` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `PluginMenu` | 26 | 15 | 11 | 0 | 48 | 0 | 10 | 22 |
| `PluginMouse` | 37 | 26 | 11 | 0 | 42 | 0 | 22 | 22 |
| `PluginPolicyService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `PluginToolbar` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `PluginToolbarButton` | 27 | 16 | 11 | 0 | 44 | 0 | 12 | 22 |
| `PointLight` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PointsService` | 23 | 12 | 11 | 0 | 46 | 0 | 11 | 22 |
| `PolicyService` | 25 | 14 | 11 | 0 | 45 | 0 | 10 | 22 |
| `PopLatencyService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `Pose` | 28 | 17 | 11 | 0 | 45 | 0 | 10 | 22 |
| `PoseBase` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PostEffect` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Preloaded` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `PrismaticConstraint` | 44 | 33 | 11 | 0 | 44 | 0 | 10 | 22 |
| `ProceduralBehaviorSchedulerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ProceduralModel` | 45 | 20 | 25 | 0 | 67 | 0 | 10 | 30 |
| `ProcessInstancePhysicsService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ProjectService` | 24 | 12 | 12 | 0 | 54 | 0 | 21 | 22 |
| `ProximityPrompt` | 39 | 28 | 11 | 0 | 44 | 0 | 22 | 22 |
| `ProximityPromptService` | 26 | 15 | 11 | 0 | 42 | 0 | 18 | 22 |
| `PublishService` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 22 |
| `PyramidHandleAdornment` | 39 | 28 | 11 | 0 | 42 | 0 | 14 | 22 |
| `QWidgetPluginGui` | 48 | 35 | 13 | 0 | 47 | 0 | 23 | 22 |
| `QueueMessage` | 26 | 15 | 11 | 0 | 43 | 0 | 10 | 22 |
| `QueueService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `RTAnimationTracker` | 28 | 17 | 11 | 0 | 43 | 0 | 12 | 22 |
| `RayValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `RbxAnalyticsService` | 23 | 12 | 11 | 0 | 63 | 0 | 10 | 22 |
| `RealtimeMedia` | 27 | 16 | 11 | 0 | 48 | 0 | 14 | 22 |
| `RecommendationPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `RecommendationService` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 22 |
| `ReflectionMetadata` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataCallbacks` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataClass` | 44 | 33 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataClasses` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataEnum` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataEnumItem` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataEnums` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataEvents` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataFunctions` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataItem` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataMember` | 39 | 28 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataProperties` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionMetadataYieldFunctions` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ReflectionService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 22 |
| `RelativeGui` | 79 | 58 | 21 | 0 | 48 | 0 | 29 | 22 |
| `RemoteCommandService` | 23 | 12 | 11 | 0 | 48 | 0 | 18 | 22 |
| `RemoteCursorService` | 23 | 12 | 11 | 0 | 42 | 0 | 16 | 22 |
| `RemoteDebuggerServer` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RemoteEvent` | 23 | 12 | 11 | 0 | 45 | 0 | 13 | 25 |
| `RemoteFunction` | 23 | 12 | 11 | 0 | 44 | 2 | 14 | 24 |
| `RenderSettings` | 38 | 27 | 11 | 0 | 43 | 0 | 10 | 22 |
| `RenderingTest` | 38 | 27 | 11 | 0 | 43 | 0 | 11 | 22 |
| `ReplicatedFirst` | 23 | 12 | 11 | 0 | 46 | 0 | 13 | 22 |
| `ReplicatedStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RequestOrchestratorService` | 23 | 12 | 11 | 0 | 50 | 0 | 20 | 22 |
| `ReverbSoundEffect` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RibbonNotificationService` | 23 | 12 | 11 | 0 | 43 | 0 | 14 | 22 |
| `RigidConstraint` | 30 | 19 | 11 | 0 | 44 | 0 | 10 | 22 |
| `RobloxPluginGuiService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RobloxReplicatedStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RobloxSerializableInstance` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RobloxServerStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RocketPropulsion` | 35 | 23 | 12 | 0 | 45 | 0 | 11 | 23 |
| `RodConstraint` | 35 | 24 | 11 | 0 | 44 | 0 | 10 | 22 |
| `RolloutValidation` | 40 | 12 | 28 | 0 | 42 | 0 | 10 | 22 |
| `RolloutValidationService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RomarkRbxAnalyticsService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RomarkService` | 23 | 12 | 11 | 0 | 43 | 0 | 11 | 22 |
| `RootImportData` | 52 | 41 | 11 | 0 | 45 | 0 | 12 | 22 |
| `RopeConstraint` | 38 | 27 | 11 | 0 | 44 | 0 | 10 | 22 |
| `Rotate` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RotateP` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RotateV` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RotationCurve` | 25 | 13 | 12 | 0 | 49 | 0 | 10 | 22 |
| `RtMessagingService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `RunService` | 26 | 15 | 11 | 0 | 76 | 0 | 20 | 27 |
| `RunningAverageItemDouble` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `RunningAverageItemInt` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `RunningAverageTimeIntervalItem` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `RuntimeContentService` | 23 | 12 | 11 | 0 | 42 | 0 | 13 | 22 |
| `RuntimeScriptService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SafetyService` | 24 | 13 | 11 | 0 | 56 | 0 | 13 | 22 |
| `SceneAnalysisService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 22 |
| `SceneSnapshot` | 2 | 2 | 0 | 0 | 6 | 0 | 1 | 2 |
| `ScreenGui` | 52 | 39 | 13 | 0 | 44 | 0 | 11 | 22 |
| `ScreenshotCapture` | 8 | 8 | 0 | 0 | 3 | 0 | 1 | 2 |
| `ScreenshotHud` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Script` | 35 | 16 | 18 | 1 | 43 | 0 | 10 | 22 |
| `ScriptBuilder` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ScriptChangeService` | 23 | 12 | 11 | 0 | 42 | 0 | 15 | 22 |
| `ScriptCloneWatcher` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ScriptCloneWatcherHelper` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ScriptCommitService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ScriptContext` | 24 | 13 | 11 | 0 | 50 | 0 | 12 | 22 |
| `ScriptDebugger` | 29 | 16 | 13 | 0 | 54 | 0 | 16 | 22 |
| `ScriptDebuggerService` | 23 | 12 | 11 | 0 | 52 | 1 | 11 | 22 |
| `ScriptDiagnosticsService` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 22 |
| `ScriptDocument` | 23 | 12 | 11 | 0 | 64 | 0 | 12 | 22 |
| `ScriptEditorService` | 23 | 12 | 11 | 0 | 62 | 0 | 14 | 22 |
| `ScriptProfilerService` | 23 | 12 | 11 | 0 | 50 | 0 | 13 | 22 |
| `ScriptRegistrationService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `ScriptRuntime` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ScriptScannerService` | 23 | 12 | 11 | 0 | 42 | 0 | 14 | 22 |
| `ScriptService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `ScrollingFrame` | 106 | 85 | 21 | 0 | 53 | 0 | 29 | 22 |
| `Seat` | 109 | 86 | 23 | 0 | 78 | 0 | 18 | 37 |
| `Selection` | 29 | 18 | 11 | 0 | 48 | 0 | 12 | 22 |
| `SelectionBox` | 33 | 22 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SelectionHighlightManager` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SelectionLasso` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SelectionPartLasso` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SelectionPointLasso` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SelectionSphere` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SelfViewConfiguration` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SensorBase` | 24 | 13 | 11 | 0 | 43 | 0 | 11 | 22 |
| `SerializationService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `ServerReplicator` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `ServerScriptService` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 22 |
| `ServerStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ServiceProvider` | 23 | 12 | 11 | 0 | 46 | 0 | 14 | 24 |
| `ServiceVisibilityService` | 25 | 14 | 11 | 0 | 43 | 0 | 11 | 22 |
| `SessionCheckService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SessionService` | 23 | 12 | 11 | 0 | 60 | 0 | 11 | 22 |
| `SessionStorage` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SharedTableRegistry` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `Shirt` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 22 |
| `ShirtGraphic` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SkateboardController` | 25 | 14 | 11 | 0 | 47 | 0 | 12 | 22 |
| `SkateboardPlatform` | 113 | 89 | 24 | 0 | 78 | 0 | 23 | 37 |
| `Skin` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Sky` | 44 | 33 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SlidingBallConstraint` | 44 | 33 | 11 | 0 | 44 | 0 | 10 | 22 |
| `SlimAnimationDataEntity` | 32 | 12 | 20 | 0 | 42 | 0 | 10 | 22 |
| `SlimAnimationReplicationService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SlimContentProvider` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `SlimDebugSettings` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `SlimReplicationService` | 23 | 12 | 11 | 0 | 42 | 0 | 11 | 22 |
| `SlimService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Smoke` | 30 | 19 | 11 | 0 | 43 | 0 | 10 | 22 |
| `SmoothVoxelsUpgraderService` | 23 | 12 | 11 | 0 | 44 | 0 | 11 | 22 |
| `Snap` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SocialService` | 23 | 12 | 11 | 0 | 67 | 1 | 25 | 22 |
| `SolidModelContentProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Sound` | 56 | 43 | 13 | 0 | 52 | 0 | 22 | 26 |
| `SoundEffect` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SoundGroup` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SoundService` | 40 | 28 | 12 | 0 | 69 | 0 | 20 | 27 |
| `SoundShimService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Sparkles` | 28 | 17 | 11 | 0 | 43 | 0 | 10 | 22 |
| `SpawnLocation` | 112 | 89 | 23 | 0 | 77 | 0 | 16 | 37 |
| `SpawnerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SpecialMesh` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SphereHandleAdornment` | 37 | 26 | 11 | 0 | 42 | 0 | 14 | 22 |
| `SpotLight` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SpringConstraint` | 40 | 29 | 11 | 0 | 44 | 0 | 10 | 22 |
| `StackFrame` | 32 | 21 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StandalonePluginScripts` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StandardPages` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `StandardQueue` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `StartPageService` | 23 | 12 | 11 | 0 | 59 | 0 | 13 | 22 |
| `StarterCharacterScripts` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StarterGear` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StarterGui` | 33 | 19 | 14 | 0 | 50 | 0 | 11 | 26 |
| `StarterPack` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StarterPlayer` | 57 | 41 | 16 | 0 | 45 | 0 | 10 | 22 |
| `StarterPlayerScripts` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StartupMessageService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `StateMachineDefinition` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StateMachineTransitionDefinition` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Stats` | 47 | 36 | 11 | 0 | 53 | 0 | 10 | 22 |
| `StatsItem` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `Status` | 41 | 17 | 24 | 0 | 65 | 0 | 10 | 30 |
| `StopWatchReporter` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `StringValue` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `Studio` | 234 | 223 | 11 | 0 | 43 | 0 | 11 | 22 |
| `StudioActionOverride` | 5 | 5 | 0 | 0 | 4 | 0 | 2 | 2 |
| `StudioAssetService` | 23 | 12 | 11 | 0 | 56 | 0 | 15 | 22 |
| `StudioAttachment` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StudioCallout` | 29 | 18 | 11 | 0 | 43 | 0 | 10 | 22 |
| `StudioCameraService` | 27 | 16 | 11 | 0 | 45 | 0 | 16 | 22 |
| `StudioCaptureService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 22 |
| `StudioData` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StudioDeviceEmulatorService` | 23 | 12 | 11 | 0 | 48 | 0 | 12 | 22 |
| `StudioDeviceSimulatorService` | 23 | 12 | 11 | 0 | 60 | 0 | 11 | 22 |
| `StudioObjectBase` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StudioPublishService` | 24 | 13 | 11 | 0 | 53 | 0 | 15 | 22 |
| `StudioScreenshotCapture` | 29 | 18 | 11 | 0 | 45 | 0 | 10 | 22 |
| `StudioScriptDebugEventListener` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StudioSdkService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `StudioService` | 37 | 26 | 11 | 0 | 68 | 0 | 20 | 22 |
| `StudioTestService` | 24 | 13 | 11 | 0 | 50 | 0 | 10 | 22 |
| `StudioTheme` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `StudioUserService` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StudioWidget` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `StudioWidgetsService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 22 |
| `StyleBase` | 23 | 12 | 11 | 0 | 45 | 0 | 11 | 22 |
| `StyleDerive` | 26 | 14 | 12 | 0 | 42 | 0 | 10 | 22 |
| `StyleLink` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `StyleQuery` | 32 | 13 | 19 | 0 | 46 | 0 | 10 | 22 |
| `StyleRule` | 29 | 15 | 14 | 0 | 56 | 0 | 12 | 22 |
| `StyleSheet` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 22 |
| `StylingService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 22 |
| `SunRaysEffect` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SurfaceAppearance` | 40 | 29 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SurfaceGui` | 60 | 47 | 13 | 0 | 44 | 0 | 11 | 22 |
| `SurfaceGuiBase` | 48 | 35 | 13 | 0 | 44 | 0 | 11 | 22 |
| `SurfaceLight` | 30 | 19 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SurfaceSelection` | 29 | 18 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SwimController` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SyncScriptBuilder` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `SystemThemeService` | 23 | 12 | 11 | 0 | 48 | 0 | 11 | 22 |
| `TaskScheduler` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Team` | 28 | 17 | 11 | 0 | 43 | 0 | 12 | 22 |
| `TeamCreateData` | 24 | 12 | 12 | 0 | 42 | 0 | 10 | 22 |
| `TeamCreatePublishService` | 23 | 12 | 11 | 0 | 42 | 0 | 13 | 22 |
| `TeamCreateService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `Teams` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `TelemetryService` | 23 | 12 | 11 | 0 | 47 | 0 | 10 | 22 |
| `TeleportAsyncResult` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TeleportOptions` | 29 | 18 | 11 | 0 | 44 | 0 | 10 | 24 |
| `TeleportService` | 24 | 13 | 11 | 0 | 68 | 0 | 18 | 31 |
| `TemporaryCageMeshProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TemporaryScriptService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Terrain` | 124 | 93 | 31 | 0 | 135 | 0 | 17 | 58 |
| `TerrainDetail` | 39 | 26 | 13 | 0 | 42 | 0 | 10 | 22 |
| `TerrainIterateOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 2 |
| `TerrainModifyOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 2 |
| `TerrainReadOperation` | 2 | 2 | 0 | 0 | 3 | 0 | 2 | 2 |
| `TerrainRegion` | 29 | 14 | 15 | 0 | 46 | 0 | 10 | 22 |
| `TerrainWriteOperation` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TestCase` | 6 | 6 | 0 | 0 | 11 | 0 | 1 | 2 |
| `TestCoordinatorService` | 23 | 12 | 11 | 0 | 48 | 0 | 10 | 22 |
| `TestExecutionContext` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `TestFailure` | 6 | 6 | 0 | 0 | 6 | 0 | 1 | 2 |
| `TestResult` | 11 | 11 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TestRunResult` | 9 | 9 | 0 | 0 | 4 | 0 | 1 | 2 |
| `TestService` | 37 | 26 | 11 | 0 | 83 | 0 | 13 | 22 |
| `TestSuite` | 4 | 4 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TextBox` | 124 | 100 | 24 | 0 | 53 | 0 | 32 | 25 |
| `TextBoxService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TextButton` | 120 | 92 | 28 | 0 | 49 | 0 | 37 | 22 |
| `TextChannel` | 26 | 15 | 11 | 0 | 49 | 2 | 11 | 22 |
| `TextChannelWindow` | 84 | 63 | 21 | 0 | 48 | 0 | 29 | 22 |
| `TextChatCommand` | 29 | 18 | 11 | 0 | 42 | 0 | 11 | 22 |
| `TextChatConfigurations` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TextChatMessage` | 48 | 36 | 12 | 0 | 42 | 0 | 10 | 22 |
| `TextChatMessageProperties` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TextChatService` | 32 | 21 | 11 | 0 | 66 | 3 | 40 | 22 |
| `TextDocument` | 24 | 13 | 11 | 0 | 43 | 0 | 10 | 22 |
| `TextFilterResult` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `TextFilterTranslatedResult` | 25 | 14 | 11 | 0 | 44 | 0 | 10 | 22 |
| `TextGenerator` | 27 | 16 | 11 | 0 | 43 | 0 | 10 | 22 |
| `TextLabel` | 108 | 86 | 22 | 0 | 49 | 0 | 29 | 22 |
| `TextService` | 23 | 12 | 11 | 0 | 50 | 0 | 10 | 22 |
| `TextSource` | 28 | 16 | 12 | 0 | 42 | 0 | 10 | 22 |
| `Texture` | 56 | 44 | 12 | 0 | 42 | 0 | 10 | 22 |
| `TextureGenerationPartGroup` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `TextureGenerationService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 22 |
| `TextureGenerationUnwrappingRequest` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `ThirdPartyUserService` | 26 | 15 | 11 | 0 | 49 | 0 | 11 | 22 |
| `ThreadState` | 27 | 16 | 11 | 0 | 43 | 0 | 10 | 22 |
| `TimerService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ToastNotificationService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `Tool` | 53 | 29 | 24 | 0 | 67 | 0 | 15 | 30 |
| `Torque` | 31 | 20 | 11 | 0 | 44 | 0 | 10 | 22 |
| `TorsionSpringConstraint` | 39 | 28 | 11 | 0 | 44 | 0 | 10 | 22 |
| `TotalCountTimeIntervalItem` | 24 | 13 | 11 | 0 | 44 | 0 | 10 | 22 |
| `TouchInputService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TouchTransmitter` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TraceRouteService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TracerService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `TrackerLodController` | 27 | 16 | 11 | 0 | 46 | 0 | 11 | 22 |
| `TrackerStreamAnimation` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Trail` | 41 | 30 | 11 | 0 | 43 | 0 | 11 | 23 |
| `Translator` | 24 | 13 | 11 | 0 | 45 | 0 | 10 | 22 |
| `TremoloSoundEffect` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `TriangleMeshPart` | 117 | 89 | 28 | 0 | 77 | 0 | 16 | 37 |
| `TrussPart` | 104 | 82 | 22 | 0 | 77 | 0 | 16 | 37 |
| `TutorialService` | 23 | 12 | 11 | 0 | 49 | 0 | 10 | 22 |
| `Tween` | 26 | 15 | 11 | 0 | 45 | 0 | 11 | 22 |
| `TweenBase` | 24 | 13 | 11 | 0 | 45 | 0 | 11 | 22 |
| `TweenService` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 25 |
| `UGCAvatarService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UGCValidationService` | 23 | 12 | 11 | 0 | 109 | 0 | 10 | 22 |
| `UIAspectRatioConstraint` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIBase` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIBlur` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIComponent` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIConstraint` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UICorner` | 28 | 17 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIDragDetector` | 46 | 35 | 11 | 0 | 46 | 0 | 13 | 22 |
| `UIDragDetectorService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIFlexItem` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIGradient` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIGridLayout` | 34 | 23 | 11 | 0 | 44 | 0 | 10 | 22 |
| `UIGridStyleLayout` | 28 | 17 | 11 | 0 | 44 | 0 | 10 | 22 |
| `UILayout` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIListLayout` | 35 | 22 | 13 | 0 | 44 | 0 | 10 | 22 |
| `UIPadding` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIPageLayout` | 38 | 27 | 11 | 0 | 48 | 0 | 13 | 22 |
| `UIScale` | 24 | 13 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIShadow` | 33 | 22 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UISizeConstraint` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UIStroke` | 33 | 22 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UITableLayout` | 32 | 21 | 11 | 0 | 44 | 0 | 10 | 22 |
| `UITextSizeConstraint` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `UnionOperation` | 135 | 93 | 42 | 0 | 78 | 0 | 16 | 37 |
| `UniqueIdLookupService` | 23 | 12 | 11 | 0 | 45 | 0 | 10 | 22 |
| `UniversalConstraint` | 33 | 22 | 11 | 0 | 44 | 0 | 10 | 22 |
| `UnreliableRemoteEvent` | 23 | 12 | 11 | 0 | 45 | 0 | 13 | 25 |
| `UnvalidatedAssetService` | 24 | 12 | 12 | 0 | 45 | 0 | 10 | 22 |
| `UserGameSettings` | 99 | 79 | 20 | 0 | 53 | 0 | 13 | 22 |
| `UserInputService` | 49 | 38 | 11 | 0 | 73 | 0 | 38 | 40 |
| `UserService` | 23 | 12 | 11 | 0 | 44 | 0 | 10 | 22 |
| `UserSettings` | 23 | 12 | 11 | 0 | 49 | 0 | 14 | 24 |
| `UserStorageService` | 23 | 12 | 11 | 0 | 46 | 0 | 12 | 22 |
| `VRService` | 41 | 30 | 11 | 0 | 50 | 0 | 15 | 22 |
| `VRStatusService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ValueBase` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `ValueCurve` | 26 | 14 | 12 | 0 | 50 | 0 | 10 | 22 |
| `Vector3Curve` | 23 | 12 | 11 | 0 | 46 | 0 | 10 | 22 |
| `Vector3Value` | 24 | 13 | 11 | 0 | 42 | 0 | 11 | 22 |
| `VectorForce` | 32 | 21 | 11 | 0 | 44 | 0 | 10 | 22 |
| `VehicleController` | 23 | 12 | 11 | 0 | 47 | 0 | 11 | 22 |
| `VehicleSeat` | 114 | 92 | 22 | 0 | 78 | 0 | 18 | 37 |
| `VelocityMotor` | 34 | 23 | 11 | 0 | 42 | 0 | 10 | 22 |
| `VersionControlService` | 25 | 13 | 12 | 0 | 42 | 0 | 20 | 22 |
| `VideoCapture` | 10 | 10 | 0 | 0 | 3 | 0 | 1 | 2 |
| `VideoCaptureService` | 25 | 14 | 11 | 0 | 45 | 0 | 14 | 22 |
| `VideoDeviceInput` | 27 | 16 | 11 | 0 | 42 | 0 | 10 | 22 |
| `VideoDisplay` | 86 | 65 | 21 | 0 | 51 | 0 | 30 | 25 |
| `VideoFrame` | 96 | 73 | 23 | 0 | 51 | 0 | 37 | 22 |
| `VideoPlayer` | 38 | 24 | 14 | 0 | 50 | 0 | 14 | 25 |
| `VideoSampler` | 4 | 4 | 0 | 0 | 4 | 0 | 1 | 2 |
| `VideoScreenCaptureService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `VideoService` | 23 | 12 | 11 | 0 | 44 | 0 | 12 | 22 |
| `ViewportCamera` | 44 | 31 | 13 | 0 | 62 | 0 | 12 | 29 |
| `ViewportFrame` | 88 | 65 | 23 | 0 | 49 | 0 | 29 | 22 |
| `VirtualFileSystem` | 23 | 12 | 11 | 0 | 54 | 0 | 10 | 22 |
| `VirtualInput` | 3 | 3 | 0 | 0 | 10 | 0 | 1 | 2 |
| `VirtualInputManager` | 24 | 13 | 11 | 0 | 67 | 0 | 12 | 22 |
| `VirtualUser` | 23 | 12 | 11 | 0 | 55 | 0 | 10 | 22 |
| `VisibilityCheckDispatcher` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `Visit` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `VisualizationMode` | 26 | 15 | 11 | 0 | 42 | 0 | 10 | 22 |
| `VisualizationModeCategory` | 25 | 14 | 11 | 0 | 42 | 0 | 10 | 22 |
| `VisualizationModeService` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `VoiceChatInternal` | 24 | 13 | 11 | 0 | 68 | 0 | 15 | 22 |
| `VoiceChatService` | 33 | 22 | 11 | 0 | 60 | 0 | 54 | 22 |
| `VoxelBuffer` | 2 | 2 | 0 | 0 | 11 | 0 | 1 | 2 |
| `WebSocketClient` | 24 | 13 | 11 | 0 | 44 | 0 | 13 | 22 |
| `WebSocketService` | 23 | 12 | 11 | 0 | 43 | 0 | 10 | 22 |
| `WebStreamClient` | 3 | 3 | 0 | 0 | 5 | 0 | 5 | 2 |
| `WebViewService` | 23 | 12 | 11 | 0 | 47 | 0 | 12 | 22 |
| `WedgePart` | 106 | 83 | 23 | 0 | 77 | 0 | 16 | 37 |
| `Weld` | 31 | 20 | 11 | 0 | 42 | 0 | 10 | 22 |
| `WeldConstraint` | 32 | 16 | 16 | 0 | 42 | 0 | 10 | 22 |
| `WindowProtocolService` | 23 | 12 | 11 | 0 | 58 | 0 | 11 | 22 |
| `Wire` | 28 | 17 | 11 | 0 | 43 | 0 | 10 | 23 |
| `WireframeHandleAdornment` | 36 | 25 | 11 | 0 | 47 | 0 | 14 | 22 |
| `Workspace` | 120 | 52 | 68 | 0 | 119 | 0 | 13 | 38 |
| `WorkspaceAnnotation` | 36 | 24 | 12 | 0 | 47 | 0 | 12 | 22 |
| `WorldModel` | 49 | 24 | 25 | 0 | 103 | 0 | 11 | 37 |
| `WorldRoot` | 48 | 23 | 25 | 0 | 103 | 0 | 11 | 37 |
| `WrapContentProvider` | 23 | 12 | 11 | 0 | 42 | 0 | 10 | 22 |
| `WrapDeformer` | 36 | 20 | 16 | 0 | 51 | 0 | 11 | 22 |
| `WrapLayer` | 56 | 36 | 20 | 0 | 48 | 0 | 11 | 22 |
| `WrapTarget` | 39 | 21 | 18 | 0 | 50 | 0 | 11 | 22 |
| `WrapTextureTransfer` | 26 | 15 | 11 | 0 | 43 | 0 | 10 | 22 |

<!-- END GENERATED COVERAGE -->
