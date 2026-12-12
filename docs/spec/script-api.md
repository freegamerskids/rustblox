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
reflected property name, including access-gated ones. `Instance.Changed` passes
the changed property name, except for `ValueBase` classes (`IntValue`,
`StringValue`, `ObjectValue` and so on): those fire only for `Value` and pass
the new value.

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
`AbsoluteRotation` and `ScrollingFrame`'s `AbsoluteCanvasSize` are read-only
stored values written from the GUI layout (`gui-layout.md` sections 4.2 and
10). The windowed client writes them in `GuiFrame::build`; a headless client
`Engine` refreshes them with the deterministic monospace font at the end of
every frame, so a script reads the previous frame's final geometry. A value
equal to the stored one is not rewritten, so a steady frame emits no change
events. `TextBounds` is different: it is computed on read with the current
text and width constraint (`gui-layout.md` section 7.2), so a script that
creates a label and reads `TextBounds` in the same execution sees the complete
extent rather than the previous frame's stored value.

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
| `os.clock()` | monotonic simulated seconds since boot; every read advances by a deterministic microsecond so events in one frame have distinct versions |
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
| Members with dedicated behaviour | 30165 |
| Members with the not-implemented placeholder | 14408 |
| Distinct implemented member names | 2093 |


| Class | Properties | Readable | Gated | Refused | Functions | Callbacks | Events | Implemented |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `Accessory` | 30 | 14 | 16 | 0 | 42 | 0 | 10 | 29 |
| `AccessoryDescription` | 32 | 17 | 15 | 0 | 43 | 0 | 10 | 29 |
| `AccountService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 36 |
| `Accoutrement` | 29 | 13 | 16 | 0 | 42 | 0 | 10 | 29 |
| `AchievementService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 33 |
| `ActivityHistoryEventService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 29 |
| `Actor` | 41 | 13 | 28 | 0 | 68 | 0 | 10 | 37 |
| `AdGui` | 53 | 31 | 22 | 0 | 47 | 1 | 14 | 32 |
| `AdPlacement` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AdPortal` | 26 | 9 | 17 | 0 | 42 | 0 | 10 | 29 |
| `AdService` | 23 | 8 | 15 | 0 | 66 | 4 | 28 | 50 |
| `AdvancedDragger` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AirController` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AlignOrientation` | 41 | 26 | 15 | 0 | 44 | 0 | 10 | 29 |
| `AlignPosition` | 40 | 25 | 15 | 0 | 44 | 0 | 10 | 29 |
| `AnalyticsService` | 24 | 8 | 16 | 0 | 58 | 0 | 10 | 29 |
| `AngularVelocity` | 33 | 18 | 15 | 0 | 44 | 0 | 10 | 29 |
| `AnimatedImageService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Animation` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AnimationClip` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 29 |
| `AnimationClipProvider` | 23 | 8 | 15 | 0 | 61 | 0 | 10 | 37 |
| `AnimationConstraint` | 42 | 26 | 16 | 0 | 44 | 0 | 10 | 29 |
| `AnimationController` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 29 |
| `AnimationFromVideoCreatorService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 33 |
| `AnimationFromVideoCreatorStudioService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `AnimationGraphDefinition` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 29 |
| `AnimationImportData` | 28 | 13 | 15 | 0 | 45 | 0 | 12 | 32 |
| `AnimationNode` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 2 |
| `AnimationNodeDefinition` | 26 | 10 | 16 | 0 | 46 | 0 | 11 | 29 |
| `AnimationPlayer` | 35 | 15 | 20 | 0 | 48 | 0 | 12 | 30 |
| `AnimationRigData` | 30 | 8 | 22 | 0 | 53 | 0 | 10 | 38 |
| `AnimationStreamTrack` | 29 | 14 | 15 | 0 | 48 | 0 | 11 | 35 |
| `AnimationTrack` | 32 | 17 | 15 | 0 | 59 | 0 | 15 | 33 |
| `AnimationValueNodeDefinition` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AnimationValueOutputDefinition` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Animator` | 92 | 12 | 80 | 0 | 55 | 0 | 17 | 38 |
| `Annotation` | 34 | 8 | 26 | 0 | 45 | 0 | 12 | 32 |
| `AnnotationsService` | 29 | 8 | 21 | 0 | 56 | 0 | 17 | 43 |
| `AppAgeSignalsService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `AppHandle` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 2 |
| `AppLifecycleObserverService` | 23 | 8 | 15 | 0 | 48 | 0 | 16 | 35 |
| `AppRatingPromptService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 31 |
| `AppStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 33 |
| `AppUpdateService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 34 |
| `ArcHandles` | 34 | 14 | 20 | 0 | 42 | 0 | 15 | 29 |
| `AssetCounterService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AssetDeliveryProxy` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AssetImportService` | 23 | 8 | 15 | 0 | 61 | 0 | 12 | 48 |
| `AssetImportSession` | 24 | 8 | 16 | 0 | 61 | 0 | 12 | 48 |
| `AssetManagerService` | 23 | 8 | 15 | 0 | 65 | 0 | 13 | 52 |
| `AssetPatchSettings` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AssetQualityService` | 23 | 8 | 15 | 0 | 53 | 0 | 10 | 40 |
| `AssetService` | 24 | 8 | 16 | 0 | 79 | 0 | 14 | 38 |
| `AssetSoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Atmosphere` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AtmosphereSensor` | 26 | 11 | 15 | 0 | 43 | 0 | 11 | 29 |
| `Attachment` | 36 | 21 | 15 | 0 | 47 | 0 | 10 | 29 |
| `AudioAnalyzer` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 32 |
| `AudioChannelMixer` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioChannelSplitter` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioChorus` | 27 | 12 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioCompressor` | 30 | 14 | 16 | 0 | 45 | 0 | 11 | 32 |
| `AudioDeviceInput` | 36 | 13 | 23 | 0 | 47 | 0 | 11 | 32 |
| `AudioDeviceOutput` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioDistortion` | 25 | 10 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioEcho` | 29 | 14 | 15 | 0 | 46 | 0 | 11 | 33 |
| `AudioEmitter` | 35 | 18 | 17 | 0 | 52 | 0 | 11 | 39 |
| `AudioEqualizer` | 29 | 13 | 16 | 0 | 45 | 0 | 11 | 32 |
| `AudioFader` | 25 | 10 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioFilter` | 29 | 13 | 16 | 0 | 46 | 0 | 11 | 32 |
| `AudioFlanger` | 27 | 12 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioFocusService` | 23 | 8 | 15 | 0 | 47 | 0 | 14 | 34 |
| `AudioGate` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 33 |
| `AudioLimiter` | 27 | 11 | 16 | 0 | 45 | 0 | 11 | 32 |
| `AudioListener` | 33 | 16 | 17 | 0 | 53 | 0 | 11 | 39 |
| `AudioPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `AudioPitchShifter` | 26 | 11 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioPlayer` | 38 | 22 | 16 | 0 | 50 | 0 | 13 | 36 |
| `AudioRecorder` | 26 | 11 | 15 | 0 | 51 | 0 | 11 | 32 |
| `AudioReverb` | 36 | 21 | 15 | 0 | 46 | 0 | 11 | 33 |
| `AudioSearchParams` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AudioSpeechToText` | 33 | 11 | 22 | 0 | 45 | 0 | 12 | 32 |
| `AudioStreamReader` | 27 | 12 | 15 | 0 | 47 | 0 | 11 | 29 |
| `AudioStreamWriter` | 27 | 12 | 15 | 0 | 47 | 0 | 11 | 29 |
| `AudioTextToSpeech` | 35 | 20 | 15 | 0 | 51 | 0 | 13 | 34 |
| `AudioTremolo` | 30 | 15 | 15 | 0 | 45 | 0 | 11 | 32 |
| `AudioWindSynthesizer` | 28 | 13 | 15 | 0 | 45 | 0 | 11 | 29 |
| `AuroraScript` | 36 | 12 | 23 | 1 | 47 | 0 | 12 | 30 |
| `AuroraScriptObject` | 29 | 11 | 18 | 0 | 44 | 0 | 10 | 31 |
| `AuroraScriptService` | 23 | 8 | 15 | 0 | 51 | 0 | 10 | 30 |
| `AuroraService` | 32 | 12 | 20 | 0 | 56 | 0 | 12 | 29 |
| `AvatarAbilityRules` | 37 | 8 | 29 | 0 | 42 | 0 | 10 | 29 |
| `AvatarAccessoryRules` | 63 | 23 | 40 | 0 | 43 | 0 | 10 | 30 |
| `AvatarAnimationRules` | 72 | 26 | 46 | 0 | 42 | 0 | 10 | 29 |
| `AvatarBodyRules` | 74 | 23 | 51 | 0 | 42 | 0 | 10 | 29 |
| `AvatarChatService` | 26 | 8 | 18 | 0 | 52 | 0 | 13 | 39 |
| `AvatarClothingRules` | 74 | 22 | 52 | 0 | 43 | 0 | 10 | 30 |
| `AvatarCollisionRules` | 30 | 13 | 17 | 0 | 42 | 0 | 10 | 29 |
| `AvatarCreationService` | 23 | 8 | 15 | 0 | 64 | 0 | 23 | 33 |
| `AvatarEditorService` | 23 | 8 | 15 | 0 | 105 | 0 | 27 | 58 |
| `AvatarEffectDescription` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `AvatarImportService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 34 |
| `AvatarRules` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `AvatarSettings` | 25 | 8 | 17 | 0 | 45 | 0 | 12 | 32 |
| `BackendReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BackendServerScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BackendServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Backpack` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BackpackItem` | 43 | 15 | 28 | 0 | 65 | 0 | 10 | 37 |
| `BadgeService` | 23 | 8 | 15 | 0 | 51 | 0 | 12 | 29 |
| `BallSocketConstraint` | 39 | 22 | 17 | 0 | 44 | 0 | 10 | 29 |
| `BanHistoryPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `BaseCoreGuiConfiguration` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BaseImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 32 |
| `BasePart` | 103 | 77 | 26 | 0 | 77 | 0 | 16 | 45 |
| `BasePlayerGui` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 30 |
| `BaseRemoteEvent` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BaseScript` | 34 | 12 | 22 | 0 | 42 | 0 | 10 | 29 |
| `BaseWrap` | 36 | 14 | 22 | 0 | 48 | 0 | 11 | 35 |
| `Beam` | 44 | 29 | 15 | 0 | 43 | 0 | 10 | 30 |
| `BevelMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 29 |
| `BillboardGui` | 63 | 41 | 22 | 0 | 45 | 0 | 11 | 30 |
| `BinaryStringValue` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `BindableEvent` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 30 |
| `BindableFunction` | 23 | 8 | 15 | 0 | 43 | 1 | 10 | 29 |
| `BlockMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 29 |
| `BloomEffect` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BlurEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BodyAngularVelocity` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BodyColors` | 35 | 20 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BodyForce` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BodyGyro` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BodyMover` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BodyPartDescription` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BodyPosition` | 29 | 14 | 15 | 0 | 44 | 0 | 11 | 29 |
| `BodyThrust` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BodyVelocity` | 28 | 13 | 15 | 0 | 44 | 0 | 10 | 29 |
| `Bone` | 39 | 24 | 15 | 0 | 47 | 0 | 10 | 29 |
| `BoolValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `BoxHandleAdornment` | 37 | 21 | 16 | 0 | 42 | 0 | 14 | 29 |
| `BranchService` | 23 | 8 | 15 | 0 | 56 | 0 | 13 | 43 |
| `Breakpoint` | 34 | 8 | 26 | 0 | 42 | 0 | 10 | 29 |
| `BrickColorValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `BrowserService` | 23 | 8 | 15 | 0 | 51 | 0 | 14 | 38 |
| `BubbleChatConfiguration` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BubbleChatMessageProperties` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 29 |
| `BugReporterService` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 30 |
| `BuoyancySensor` | 26 | 11 | 15 | 0 | 43 | 0 | 11 | 29 |
| `CFrameValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `CSGDictionaryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CacheableContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CallingService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 34 |
| `CalloutService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `Camera` | 44 | 27 | 17 | 0 | 62 | 0 | 12 | 38 |
| `CanvasGroup` | 82 | 51 | 31 | 0 | 48 | 0 | 29 | 32 |
| `Capture` | 8 | 7 | 1 | 0 | 3 | 0 | 1 | 2 |
| `CaptureService` | 23 | 8 | 15 | 0 | 101 | 0 | 24 | 74 |
| `CapturesPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `CapturesViewConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CatalogPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `ChangeHistoryService` | 23 | 8 | 15 | 0 | 52 | 0 | 14 | 39 |
| `ChangeHistoryStreamingService` | 23 | 8 | 15 | 0 | 42 | 0 | 14 | 29 |
| `ChannelSelectorSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ChannelTabsConfiguration` | 35 | 20 | 15 | 0 | 44 | 0 | 10 | 31 |
| `CharacterAppearance` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CharacterMesh` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Chat` | 27 | 10 | 17 | 0 | 55 | 0 | 20 | 33 |
| `ChatInputBarConfiguration` | 42 | 24 | 18 | 0 | 42 | 0 | 10 | 29 |
| `ChatWindowConfiguration` | 40 | 23 | 17 | 0 | 43 | 0 | 10 | 30 |
| `ChatWindowMessageProperties` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ChorusSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ClickDetector` | 26 | 11 | 15 | 0 | 42 | 0 | 16 | 29 |
| `ClientReplicator` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 32 |
| `ClientStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 33 |
| `ClimbController` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Clothing` | 28 | 9 | 19 | 0 | 42 | 0 | 10 | 29 |
| `CloudCRUDService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CloudClientService` | 27 | 8 | 19 | 0 | 50 | 0 | 11 | 37 |
| `CloudExecutionService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CloudLocalizationTable` | 28 | 11 | 17 | 0 | 59 | 0 | 10 | 30 |
| `Clouds` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ClusterPacketCache` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Collaborator` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CollaboratorsService` | 23 | 8 | 15 | 0 | 48 | 0 | 18 | 35 |
| `CollectionService` | 23 | 8 | 15 | 0 | 52 | 0 | 14 | 36 |
| `Color3Value` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `ColorCorrectionEffect` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ColorGradingEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CommerceService` | 23 | 8 | 15 | 0 | 48 | 0 | 16 | 31 |
| `CompositeValueCurve` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `CompressorSoundEffect` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ComputeFunctionEditingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ComputeFunctionService` | 23 | 8 | 15 | 0 | 50 | 0 | 15 | 37 |
| `ConeHandleAdornment` | 39 | 23 | 16 | 0 | 42 | 0 | 14 | 29 |
| `ConfigService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `ConfigSnapshot` | 4 | 4 | 0 | 0 | 6 | 0 | 2 | 2 |
| `Configuration` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ConfigureServerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ConnectivityService` | 24 | 8 | 16 | 0 | 43 | 0 | 10 | 30 |
| `Constraint` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 29 |
| `ContentProvider` | 25 | 10 | 15 | 0 | 57 | 0 | 11 | 37 |
| `ContextActionService` | 23 | 8 | 15 | 0 | 68 | 0 | 18 | 47 |
| `ControlState` | 25 | 9 | 16 | 0 | 56 | 0 | 11 | 29 |
| `Controller` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 29 |
| `ControllerBase` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ControllerManager` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ControllerPartSensor` | 32 | 17 | 15 | 0 | 44 | 0 | 11 | 29 |
| `ControllerSensor` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 29 |
| `ControllerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CookiesService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CoreGui` | 25 | 9 | 16 | 0 | 47 | 0 | 11 | 33 |
| `CoreGuiConfiguration` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CorePackages` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CoreScript` | 34 | 12 | 22 | 0 | 42 | 0 | 10 | 29 |
| `CoreScriptDebuggingManagerHelper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CoreScriptSyncService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `CornerWedgePart` | 103 | 77 | 26 | 0 | 77 | 0 | 16 | 45 |
| `CreationDBService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CreatorStoreService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `CrossDMCommandService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 32 |
| `CrossDMScriptChangeListener` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 31 |
| `CurveAnimation` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 29 |
| `CustomEvent` | 24 | 8 | 16 | 0 | 44 | 0 | 12 | 29 |
| `CustomEventReceiver` | 24 | 9 | 15 | 0 | 43 | 0 | 13 | 29 |
| `CustomFaceControls` | 75 | 58 | 17 | 0 | 46 | 0 | 11 | 33 |
| `CustomLog` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `CustomSoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `CylinderHandleAdornment` | 40 | 24 | 16 | 0 | 42 | 0 | 14 | 29 |
| `CylinderMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 29 |
| `CylindricalConstraint` | 61 | 46 | 15 | 0 | 44 | 0 | 10 | 29 |
| `DataModel` | 48 | 26 | 22 | 0 | 86 | 1 | 25 | 67 |
| `DataModelChangeLogService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DataModelDiff` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 2 |
| `DataModelMesh` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DataModelSession` | 25 | 8 | 17 | 0 | 42 | 0 | 12 | 29 |
| `DataStore` | 23 | 8 | 15 | 0 | 54 | 0 | 10 | 39 |
| `DataStoreGetOptions` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DataStoreIncrementOptions` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `DataStoreInfo` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DataStoreKey` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DataStoreKeyInfo` | 26 | 11 | 15 | 0 | 44 | 0 | 10 | 31 |
| `DataStoreKeyPages` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 31 |
| `DataStoreListingPages` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 31 |
| `DataStoreObjectVersionInfo` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DataStoreOptions` | 24 | 9 | 15 | 0 | 43 | 0 | 10 | 29 |
| `DataStorePages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 31 |
| `DataStoreService` | 25 | 8 | 17 | 0 | 48 | 0 | 10 | 35 |
| `DataStoreSetOptions` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `DataStoreVersionPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 31 |
| `Debris` | 24 | 9 | 15 | 0 | 45 | 0 | 10 | 30 |
| `DebugSettings` | 31 | 8 | 23 | 0 | 42 | 0 | 10 | 29 |
| `DebuggablePluginWatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DebuggerBreakpoint` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DebuggerConnection` | 27 | 8 | 19 | 0 | 60 | 0 | 15 | 47 |
| `DebuggerConnectionManager` | 24 | 8 | 16 | 0 | 46 | 0 | 13 | 33 |
| `DebuggerLuaResponse` | 28 | 8 | 20 | 0 | 43 | 0 | 10 | 30 |
| `DebuggerManager` | 24 | 9 | 15 | 0 | 49 | 0 | 12 | 30 |
| `DebuggerUIService` | 23 | 8 | 15 | 0 | 53 | 0 | 12 | 40 |
| `DebuggerVariable` | 28 | 7 | 21 | 0 | 44 | 0 | 10 | 31 |
| `DebuggerWatch` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Decal` | 52 | 33 | 19 | 0 | 42 | 0 | 10 | 29 |
| `DeferredAssetManagerService` | 26 | 8 | 18 | 0 | 44 | 0 | 11 | 31 |
| `DepthOfFieldEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DesignFoundationsService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `DeviceDisplayService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `DeviceIdService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `Dialog` | 33 | 18 | 15 | 0 | 46 | 0 | 11 | 32 |
| `DialogChoice` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DigitsRigDescription` | 64 | 49 | 15 | 0 | 51 | 0 | 10 | 33 |
| `DisplayWakeLock` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DistortionSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `DockWidgetPluginGui` | 48 | 25 | 23 | 0 | 48 | 0 | 23 | 32 |
| `DoubleConstrainedValue` | 27 | 12 | 15 | 0 | 42 | 0 | 11 | 29 |
| `DraftsService` | 23 | 8 | 15 | 0 | 52 | 0 | 16 | 39 |
| `DragDetector` | 57 | 38 | 19 | 0 | 47 | 0 | 23 | 29 |
| `Dragger` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `DraggerService` | 42 | 23 | 19 | 0 | 42 | 0 | 10 | 29 |
| `DynamicRotate` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 29 |
| `EchoSoundEffect` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 29 |
| `EditableImage` | 6 | 3 | 3 | 0 | 14 | 0 | 1 | 4 |
| `EditableMesh` | 6 | 3 | 3 | 0 | 98 | 0 | 1 | 3 |
| `EditableService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `EditorSourceService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `EncodingService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 29 |
| `EqualizerSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `EulerRotationCurve` | 24 | 9 | 15 | 0 | 47 | 0 | 10 | 29 |
| `EventIngestService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 33 |
| `ExampleV2Service` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 30 |
| `ExecutedRemoteCommand` | 2 | 2 | 0 | 0 | 6 | 0 | 2 | 2 |
| `ExperienceAuthService` | 23 | 8 | 15 | 0 | 43 | 0 | 12 | 30 |
| `ExperienceInviteOptions` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ExperienceNotificationService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 30 |
| `ExperienceService` | 23 | 8 | 15 | 0 | 60 | 0 | 15 | 47 |
| `ExperienceStateCaptureService` | 27 | 8 | 19 | 0 | 45 | 0 | 11 | 32 |
| `ExperienceStateRecordingService` | 24 | 8 | 16 | 0 | 51 | 0 | 12 | 38 |
| `ExplorerFilter` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 37 |
| `ExplorerFilterAutocompleter` | 25 | 8 | 17 | 0 | 43 | 0 | 10 | 30 |
| `ExplorerServiceVisibilityService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `Explosion` | 31 | 16 | 15 | 0 | 42 | 0 | 11 | 29 |
| `ExternalIdentityService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `FaceAnimatorService` | 27 | 8 | 19 | 0 | 48 | 0 | 12 | 35 |
| `FaceControls` | 74 | 58 | 16 | 0 | 43 | 0 | 11 | 30 |
| `FaceInstance` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FacialAgeEstimationService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `FacialAnimationRecordingService` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 31 |
| `FacialAnimationStreamingServiceStats` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `FacialAnimationStreamingServiceV2` | 24 | 8 | 16 | 0 | 48 | 0 | 10 | 35 |
| `FacialAnimationStreamingSubsessionStats` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FacsImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 32 |
| `Feature` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FeatureMatchingService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `FeatureMatchingSession` | 2 | 2 | 0 | 0 | 14 | 0 | 1 | 2 |
| `FeatureMatchingTable` | 25 | 9 | 16 | 0 | 43 | 0 | 10 | 29 |
| `FeatureRestrictionManager` | 23 | 8 | 15 | 0 | 42 | 0 | 17 | 29 |
| `FeatureSearchParams` | 12 | 12 | 0 | 0 | 11 | 0 | 1 | 2 |
| `File` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 31 |
| `FileManagerService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 33 |
| `FileMesh` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FilePickerService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `FileSyncReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 29 |
| `Fire` | 31 | 16 | 15 | 0 | 43 | 0 | 10 | 30 |
| `Flag` | 54 | 26 | 28 | 0 | 67 | 0 | 15 | 37 |
| `FlagStand` | 108 | 81 | 27 | 0 | 77 | 0 | 17 | 45 |
| `FlagStandService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FlangeSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FloatCurve` | 25 | 9 | 16 | 0 | 49 | 0 | 10 | 29 |
| `FloorWire` | 35 | 20 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FluidForceSensor` | 29 | 14 | 15 | 0 | 44 | 0 | 11 | 29 |
| `FlyweightService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Folder` | 26 | 10 | 16 | 0 | 42 | 0 | 10 | 29 |
| `FollowRotationBoneBehavior` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FollowTwistBoneBehavior` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ForceField` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `FormFactorPart` | 106 | 79 | 27 | 0 | 77 | 0 | 16 | 45 |
| `Frame` | 80 | 50 | 30 | 0 | 48 | 0 | 29 | 32 |
| `FriendPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `FriendService` | 23 | 8 | 15 | 0 | 43 | 0 | 14 | 30 |
| `FriendsCallingInstance` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 29 |
| `FriendsCallingParticipant` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 29 |
| `FriendsCallingService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 35 |
| `FunctionalTest` | 29 | 9 | 20 | 0 | 47 | 0 | 10 | 29 |
| `GameDownloaderService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 32 |
| `GamePassService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `GameSettings` | 24 | 8 | 16 | 0 | 42 | 0 | 11 | 29 |
| `GamepadService` | 24 | 9 | 15 | 0 | 47 | 0 | 11 | 32 |
| `GeneratedFolder` | 26 | 10 | 16 | 0 | 43 | 0 | 10 | 29 |
| `GenerationService` | 23 | 8 | 15 | 0 | 66 | 0 | 12 | 35 |
| `GenericChallengeService` | 23 | 8 | 15 | 0 | 47 | 0 | 15 | 34 |
| `GenericSettings` | 23 | 8 | 15 | 0 | 46 | 0 | 14 | 31 |
| `Geometry` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `GeometryService` | 23 | 8 | 15 | 0 | 57 | 0 | 10 | 32 |
| `GetTextBoundsParams` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `GlobalDataStore` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 29 |
| `GlobalSettings` | 23 | 8 | 15 | 0 | 51 | 0 | 14 | 34 |
| `Glue` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 29 |
| `GongService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `GroundController` | 37 | 22 | 15 | 0 | 42 | 0 | 10 | 29 |
| `GroupImportData` | 29 | 14 | 15 | 0 | 45 | 0 | 12 | 32 |
| `GroupService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 30 |
| `GuiBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `GuiBase2d` | 40 | 19 | 21 | 0 | 42 | 0 | 11 | 29 |
| `GuiBase3d` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `GuiButton` | 91 | 55 | 36 | 0 | 48 | 0 | 37 | 32 |
| `GuiLabel` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 32 |
| `GuiMain` | 52 | 28 | 24 | 0 | 44 | 0 | 11 | 29 |
| `GuiObject` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 32 |
| `GuiService` | 48 | 21 | 27 | 0 | 107 | 1 | 32 | 92 |
| `GuidRegistryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `HSRDataContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `HandleAdornment` | 34 | 18 | 16 | 0 | 42 | 0 | 14 | 29 |
| `Handles` | 35 | 15 | 20 | 0 | 42 | 0 | 15 | 29 |
| `HandlesBase` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `HapticEffect` | 28 | 12 | 16 | 0 | 46 | 0 | 11 | 29 |
| `HapticService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `HarmonyService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Hat` | 29 | 13 | 16 | 0 | 42 | 0 | 10 | 29 |
| `HeapProfilerService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 31 |
| `HeatmapQueryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `HeatmapService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `HeightmapImporterService` | 23 | 8 | 15 | 0 | 49 | 0 | 12 | 36 |
| `HiddenPlayerService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `HiddenSurfaceRemovalAsset` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 29 |
| `Highlight` | 32 | 15 | 17 | 0 | 42 | 0 | 10 | 29 |
| `HingeConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 29 |
| `Hint` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Hole` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Hopper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `HopperBin` | 47 | 17 | 30 | 0 | 67 | 0 | 13 | 39 |
| `HttpRbxApiService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 34 |
| `HttpRequest` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `HttpService` | 24 | 9 | 15 | 0 | 59 | 0 | 10 | 43 |
| `Humanoid` | 83 | 46 | 37 | 0 | 88 | 0 | 39 | 61 |
| `HumanoidController` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 29 |
| `HumanoidDescription` | 68 | 48 | 20 | 0 | 50 | 0 | 12 | 37 |
| `HumanoidRigDescription` | 134 | 119 | 15 | 0 | 62 | 0 | 10 | 41 |
| `IKControl` | 34 | 19 | 15 | 0 | 49 | 0 | 10 | 30 |
| `ILegacyStudioBridge` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `IXPService` | 23 | 8 | 15 | 0 | 63 | 0 | 13 | 50 |
| `ImageButton` | 109 | 71 | 38 | 0 | 49 | 0 | 37 | 33 |
| `ImageHandleAdornment` | 38 | 22 | 16 | 0 | 42 | 0 | 14 | 29 |
| `ImageLabel` | 93 | 61 | 32 | 0 | 49 | 0 | 29 | 33 |
| `ImageScreenCaptureService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ImportSession` | 24 | 8 | 16 | 0 | 46 | 0 | 12 | 33 |
| `IncrementalPatchBuilder` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 29 |
| `InputAction` | 33 | 12 | 21 | 0 | 46 | 0 | 14 | 32 |
| `InputActionLabel` | 91 | 61 | 30 | 0 | 48 | 0 | 29 | 32 |
| `InputBinding` | 48 | 31 | 17 | 0 | 44 | 0 | 10 | 30 |
| `InputContext` | 27 | 11 | 16 | 0 | 43 | 0 | 11 | 30 |
| `InputDebugService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `InputObject` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 29 |
| `InputReplayService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `InsertService` | 24 | 9 | 15 | 0 | 64 | 0 | 11 | 38 |
| `Instance` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `InstanceAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `InstanceExtensionsService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `InstanceFileSyncService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 34 |
| `InstanceRegistryService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `IntConstrainedValue` | 27 | 12 | 15 | 0 | 42 | 0 | 11 | 29 |
| `IntValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `IntegrityService` | 23 | 8 | 15 | 0 | 42 | 1 | 10 | 29 |
| `IntentService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `InternalMessagingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `InternalMessagingServiceVerifier` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `InternalSyncItem` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 29 |
| `InternalSyncService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `IntersectOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 45 |
| `InventoryPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `JointImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 32 |
| `JointInstance` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `JointsService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 29 |
| `KeyboardService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Keyframe` | 24 | 9 | 15 | 0 | 48 | 0 | 10 | 29 |
| `KeyframeMarker` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `KeyframeSequence` | 29 | 11 | 18 | 0 | 45 | 0 | 10 | 29 |
| `KeyframeSequenceProvider` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 32 |
| `LanguageService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `LayerCollector` | 45 | 23 | 22 | 0 | 44 | 0 | 11 | 29 |
| `LegacyStudioBridge` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Light` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Lighting` | 47 | 30 | 17 | 0 | 49 | 0 | 11 | 29 |
| `LineForce` | 34 | 19 | 15 | 0 | 44 | 0 | 10 | 29 |
| `LineHandleAdornment` | 36 | 20 | 16 | 0 | 42 | 0 | 14 | 29 |
| `LinearVelocity` | 43 | 28 | 15 | 0 | 44 | 0 | 10 | 29 |
| `LinkedInstanceService` | 23 | 8 | 15 | 0 | 50 | 0 | 12 | 29 |
| `LinkingService` | 23 | 8 | 15 | 0 | 55 | 0 | 11 | 42 |
| `LiveScriptingService` | 24 | 8 | 16 | 0 | 42 | 0 | 22 | 29 |
| `LiveSyncService` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 29 |
| `LoadedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 7 |
| `LoadedFileService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `LocalDebuggerConnection` | 27 | 8 | 19 | 0 | 60 | 0 | 15 | 47 |
| `LocalScript` | 35 | 12 | 22 | 1 | 43 | 0 | 10 | 30 |
| `LocalStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 33 |
| `LocalizationService` | 35 | 10 | 25 | 0 | 57 | 0 | 13 | 44 |
| `LocalizationTable` | 28 | 11 | 17 | 0 | 59 | 0 | 10 | 38 |
| `LodDataEntity` | 36 | 9 | 27 | 0 | 42 | 0 | 10 | 29 |
| `LodDataService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 29 |
| `LogReporterService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `LogService` | 23 | 8 | 15 | 0 | 56 | 0 | 22 | 34 |
| `Logger` | 4 | 4 | 0 | 0 | 9 | 0 | 2 | 2 |
| `LoginService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 31 |
| `LuaSettings` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `LuaSourceContainer` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 29 |
| `LuaWebService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `LuauExpression` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 4 |
| `LuauExpressionService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `LuauScriptAnalyzerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `MLModelDeliveryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `MLService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `MLSession` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `MakeupDescription` | 27 | 12 | 15 | 0 | 43 | 0 | 10 | 29 |
| `ManualGlue` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ManualSurfaceJointInstance` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ManualWeld` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `MarkerCurve` | 25 | 9 | 16 | 0 | 46 | 0 | 10 | 29 |
| `MarketplaceService` | 23 | 8 | 15 | 0 | 117 | 1 | 65 | 84 |
| `MatchmakingService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 29 |
| `MaterialGenerationService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `MaterialImportData` | 37 | 22 | 15 | 0 | 45 | 0 | 12 | 32 |
| `MaterialService` | 65 | 8 | 57 | 0 | 50 | 0 | 12 | 34 |
| `MaterialVariant` | 43 | 15 | 28 | 0 | 42 | 0 | 10 | 29 |
| `MemStorageConnection` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `MemStorageService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 37 |
| `MemoryStoreDistributedCounter` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 29 |
| `MemoryStoreHashMap` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 34 |
| `MemoryStoreHashMapPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 31 |
| `MemoryStoreQueue` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 33 |
| `MemoryStoreService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 32 |
| `MemoryStoreSortedMap` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 35 |
| `MeshContentProvider` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `MeshImportData` | 47 | 32 | 15 | 0 | 45 | 0 | 12 | 32 |
| `MeshPart` | 132 | 90 | 42 | 0 | 79 | 0 | 16 | 45 |
| `Message` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `MessageBusConnection` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `MessageBusService` | 23 | 8 | 15 | 0 | 55 | 0 | 10 | 42 |
| `MessagingService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `MetaBreakpoint` | 33 | 8 | 25 | 0 | 49 | 0 | 10 | 37 |
| `MetaBreakpointContext` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `MetaBreakpointManager` | 23 | 8 | 15 | 0 | 45 | 0 | 14 | 32 |
| `MicroProfilerService` | 24 | 8 | 16 | 0 | 46 | 0 | 11 | 30 |
| `Model` | 41 | 13 | 28 | 0 | 65 | 0 | 10 | 37 |
| `ModelInfoService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `ModerationService` | 23 | 8 | 15 | 0 | 48 | 0 | 11 | 29 |
| `ModuleScript` | 34 | 9 | 24 | 1 | 42 | 0 | 10 | 29 |
| `MomentsService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 33 |
| `Motor` | 34 | 18 | 16 | 0 | 43 | 0 | 10 | 29 |
| `Motor6D` | 40 | 19 | 21 | 0 | 43 | 0 | 10 | 29 |
| `MotorFeature` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Mouse` | 37 | 22 | 15 | 0 | 42 | 0 | 21 | 29 |
| `MouseService` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 29 |
| `MultipleDocumentInterfaceInstance` | 24 | 8 | 16 | 0 | 42 | 0 | 12 | 29 |
| `NavigationGenerator` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `NavigationLink` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `NavigationModifier` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `NavigationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `NegateOperation` | 136 | 85 | 51 | 0 | 78 | 0 | 16 | 45 |
| `NetworkClient` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 31 |
| `NetworkMarker` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 29 |
| `NetworkPeer` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `NetworkReplicator` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `NetworkServer` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 31 |
| `NetworkSettings` | 41 | 17 | 24 | 0 | 42 | 0 | 10 | 29 |
| `NoCollisionConstraint` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Noise` | 25 | 8 | 17 | 0 | 44 | 0 | 10 | 31 |
| `NonReplicatedCSGDictionaryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `NotificationService` | 27 | 8 | 19 | 0 | 52 | 0 | 19 | 39 |
| `NumberPose` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `NumberValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `Object` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 2 |
| `ObjectValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `OmniRecommendationsService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `OpenCloudApiV1` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 29 |
| `OpenCloudService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 32 |
| `OperationGraph` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `OrderedDataStore` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 36 |
| `OutfitPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `OutputLink` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 3 |
| `PVAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PVInstance` | 25 | 8 | 17 | 0 | 44 | 0 | 10 | 31 |
| `PackageLink` | 40 | 13 | 27 | 0 | 42 | 0 | 10 | 29 |
| `PackageService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 34 |
| `PackageUIService` | 23 | 8 | 15 | 0 | 49 | 0 | 12 | 36 |
| `Packages` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 29 |
| `Pages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 31 |
| `Pants` | 30 | 11 | 19 | 0 | 42 | 0 | 10 | 29 |
| `ParabolaAdornment` | 33 | 13 | 20 | 0 | 43 | 0 | 10 | 30 |
| `Part` | 107 | 80 | 27 | 0 | 77 | 0 | 16 | 45 |
| `PartAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PartOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 45 |
| `PartOperationAsset` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 29 |
| `ParticipantHandle` | 2 | 2 | 0 | 0 | 10 | 0 | 1 | 2 |
| `ParticleEmitter` | 81 | 66 | 15 | 0 | 45 | 0 | 12 | 32 |
| `ParticleEmitter2D` | 73 | 58 | 15 | 0 | 45 | 0 | 12 | 30 |
| `PartyEmulatorService` | 23 | 8 | 15 | 0 | 51 | 0 | 11 | 38 |
| `PatchBundlerFileWatch` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PatchMapping` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Path` | 24 | 9 | 15 | 0 | 46 | 0 | 12 | 29 |
| `Path2D` | 32 | 13 | 19 | 0 | 56 | 0 | 11 | 30 |
| `Path3D` | 23 | 8 | 15 | 0 | 55 | 0 | 11 | 42 |
| `PathfindingLink` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PathfindingModifier` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PathfindingService` | 24 | 9 | 15 | 0 | 46 | 0 | 10 | 31 |
| `PausedState` | 26 | 8 | 18 | 0 | 42 | 0 | 10 | 29 |
| `PausedStateBreakpoint` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 29 |
| `PausedStateException` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 29 |
| `PerformanceControlService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `PermissionsService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 36 |
| `PhysicsActivitySensor` | 27 | 12 | 15 | 0 | 43 | 0 | 11 | 29 |
| `PhysicsService` | 23 | 8 | 15 | 0 | 59 | 0 | 11 | 31 |
| `PhysicsSettings` | 79 | 8 | 71 | 0 | 42 | 0 | 10 | 29 |
| `PickedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 7 |
| `PinShortcutService` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 34 |
| `PitchShiftSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PlaceAssetIdsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PlaceSettings` | 23 | 8 | 15 | 0 | 226 | 0 | 10 | 29 |
| `PlaceStatsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PlacesService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `Plane` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 29 |
| `PlaneConstraint` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 29 |
| `Platform` | 107 | 80 | 27 | 0 | 77 | 0 | 18 | 45 |
| `PlatformCloudStorageService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `PlatformFriendsService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 34 |
| `PlatformLibraries` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 29 |
| `Player` | 98 | 47 | 51 | 0 | 134 | 0 | 51 | 73 |
| `PlayerData` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PlayerDataService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PlayerEmulatorService` | 31 | 8 | 23 | 0 | 45 | 0 | 10 | 32 |
| `PlayerGui` | 27 | 11 | 16 | 0 | 46 | 0 | 11 | 30 |
| `PlayerHydrationService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 29 |
| `PlayerListConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PlayerMouse` | 37 | 22 | 15 | 0 | 42 | 0 | 21 | 29 |
| `PlayerScripts` | 23 | 8 | 15 | 0 | 54 | 0 | 14 | 37 |
| `PlayerViewService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 32 |
| `Players` | 39 | 20 | 19 | 0 | 79 | 0 | 29 | 53 |
| `Plugin` | 31 | 10 | 21 | 0 | 92 | 2 | 16 | 81 |
| `PluginAction` | 31 | 12 | 19 | 0 | 42 | 0 | 11 | 29 |
| `PluginCapabilities` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `PluginConnection` | 6 | 2 | 4 | 0 | 5 | 0 | 1 | 4 |
| `PluginConnectionService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 31 |
| `PluginDebugService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PluginDragEvent` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PluginGui` | 47 | 24 | 23 | 0 | 47 | 0 | 23 | 31 |
| `PluginGuiService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PluginManagementService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `PluginManager` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `PluginManagerInterface` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `PluginMenu` | 26 | 10 | 16 | 0 | 48 | 0 | 10 | 35 |
| `PluginMouse` | 37 | 22 | 15 | 0 | 42 | 0 | 22 | 29 |
| `PluginPolicyService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `PluginToolbar` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `PluginToolbarButton` | 27 | 11 | 16 | 0 | 44 | 0 | 12 | 31 |
| `PointLight` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PointsService` | 23 | 8 | 15 | 0 | 46 | 0 | 11 | 29 |
| `PolicyService` | 25 | 8 | 17 | 0 | 45 | 0 | 10 | 32 |
| `PopLatencyService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 33 |
| `Pose` | 28 | 13 | 15 | 0 | 45 | 0 | 10 | 29 |
| `PoseBase` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PostEffect` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Preloaded` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `PrismaticConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 29 |
| `ProceduralBehaviorSchedulerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ProceduralModel` | 45 | 16 | 29 | 0 | 67 | 0 | 10 | 37 |
| `ProcessInstancePhysicsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ProjectService` | 24 | 8 | 16 | 0 | 54 | 0 | 21 | 41 |
| `ProximityPrompt` | 39 | 24 | 15 | 0 | 44 | 0 | 22 | 29 |
| `ProximityPromptService` | 26 | 11 | 15 | 0 | 42 | 0 | 18 | 29 |
| `PublishService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 37 |
| `PyramidHandleAdornment` | 39 | 23 | 16 | 0 | 42 | 0 | 14 | 29 |
| `QWidgetPluginGui` | 48 | 24 | 24 | 0 | 47 | 0 | 23 | 31 |
| `QueueMessage` | 26 | 11 | 15 | 0 | 43 | 0 | 10 | 29 |
| `QueueService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `RTAnimationTracker` | 28 | 13 | 15 | 0 | 43 | 0 | 12 | 30 |
| `RayValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `RbxAnalyticsService` | 23 | 8 | 15 | 0 | 63 | 0 | 10 | 50 |
| `RealtimeMedia` | 27 | 11 | 16 | 0 | 48 | 0 | 14 | 29 |
| `RecommendationPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `RecommendationService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 29 |
| `ReflectionMetadata` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataCallbacks` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataClass` | 44 | 28 | 16 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataClasses` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataEnum` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataEnumItem` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataEnums` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataEvents` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataFunctions` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataItem` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataMember` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataProperties` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionMetadataYieldFunctions` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ReflectionService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 31 |
| `RelativeGui` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 32 |
| `RemoteCommandService` | 23 | 8 | 15 | 0 | 48 | 0 | 18 | 31 |
| `RemoteCursorService` | 23 | 8 | 15 | 0 | 42 | 0 | 16 | 29 |
| `RemoteDebuggerServer` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RemoteEvent` | 23 | 8 | 15 | 0 | 45 | 0 | 13 | 32 |
| `RemoteFunction` | 23 | 8 | 15 | 0 | 44 | 2 | 14 | 31 |
| `RenderSettings` | 38 | 8 | 30 | 0 | 43 | 0 | 10 | 30 |
| `RenderingTest` | 38 | 23 | 15 | 0 | 43 | 0 | 11 | 29 |
| `ReplicatedFirst` | 23 | 8 | 15 | 0 | 46 | 0 | 13 | 32 |
| `ReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RequestOrchestratorService` | 23 | 8 | 15 | 0 | 50 | 0 | 20 | 37 |
| `ReverbSoundEffect` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RibbonNotificationService` | 23 | 8 | 15 | 0 | 43 | 0 | 14 | 30 |
| `RigidConstraint` | 30 | 14 | 16 | 0 | 44 | 0 | 10 | 29 |
| `RobloxPluginGuiService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RobloxReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RobloxSerializableInstance` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `RobloxServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RocketPropulsion` | 35 | 19 | 16 | 0 | 45 | 0 | 11 | 30 |
| `RodConstraint` | 35 | 20 | 15 | 0 | 44 | 0 | 10 | 29 |
| `RolloutValidation` | 40 | 8 | 32 | 0 | 42 | 0 | 10 | 29 |
| `RolloutValidationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RomarkRbxAnalyticsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RomarkService` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 29 |
| `RootImportData` | 52 | 37 | 15 | 0 | 45 | 0 | 12 | 32 |
| `RopeConstraint` | 38 | 23 | 15 | 0 | 44 | 0 | 10 | 29 |
| `Rotate` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RotateP` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RotateV` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RotationCurve` | 25 | 9 | 16 | 0 | 49 | 0 | 10 | 29 |
| `RtMessagingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `RunService` | 26 | 10 | 16 | 0 | 76 | 0 | 20 | 56 |
| `RunningAverageItemDouble` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 31 |
| `RunningAverageItemInt` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 31 |
| `RunningAverageTimeIntervalItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 31 |
| `RuntimeContentService` | 23 | 8 | 15 | 0 | 42 | 0 | 13 | 29 |
| `RuntimeScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SafetyService` | 24 | 8 | 16 | 0 | 56 | 0 | 13 | 43 |
| `SceneAnalysisService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 29 |
| `SceneSnapshot` | 2 | 2 | 0 | 0 | 6 | 0 | 1 | 5 |
| `ScreenGui` | 52 | 28 | 24 | 0 | 44 | 0 | 11 | 29 |
| `ScreenshotCapture` | 8 | 7 | 1 | 0 | 3 | 0 | 1 | 2 |
| `ScreenshotHud` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Script` | 35 | 12 | 22 | 1 | 43 | 0 | 10 | 30 |
| `ScriptBuilder` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ScriptChangeService` | 23 | 8 | 15 | 0 | 42 | 0 | 15 | 29 |
| `ScriptCloneWatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ScriptCloneWatcherHelper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ScriptCommitService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ScriptContext` | 24 | 8 | 16 | 0 | 50 | 0 | 12 | 35 |
| `ScriptDebugger` | 29 | 12 | 17 | 0 | 54 | 0 | 16 | 29 |
| `ScriptDebuggerService` | 23 | 8 | 15 | 0 | 52 | 1 | 11 | 40 |
| `ScriptDiagnosticsService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 33 |
| `ScriptDocument` | 23 | 8 | 15 | 0 | 64 | 0 | 12 | 51 |
| `ScriptEditorService` | 23 | 8 | 15 | 0 | 62 | 0 | 14 | 49 |
| `ScriptProfilerService` | 23 | 8 | 15 | 0 | 50 | 0 | 13 | 37 |
| `ScriptRegistrationService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `ScriptRuntime` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ScriptScannerService` | 23 | 8 | 15 | 0 | 42 | 0 | 14 | 29 |
| `ScriptService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `ScrollingFrame` | 106 | 69 | 37 | 0 | 53 | 0 | 29 | 35 |
| `Seat` | 109 | 82 | 27 | 0 | 78 | 0 | 18 | 45 |
| `Selection` | 29 | 9 | 20 | 0 | 48 | 0 | 12 | 36 |
| `SelectionBox` | 33 | 17 | 16 | 0 | 42 | 0 | 10 | 29 |
| `SelectionHighlightManager` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SelectionLasso` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SelectionPartLasso` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SelectionPointLasso` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SelectionSphere` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SelfViewConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SensorBase` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 29 |
| `SerializationService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `ServerReplicator` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `ServerScriptService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `ServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ServiceProvider` | 23 | 8 | 15 | 0 | 46 | 0 | 14 | 31 |
| `ServiceVisibilityService` | 25 | 8 | 17 | 0 | 43 | 0 | 11 | 30 |
| `SessionCheckService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SessionService` | 23 | 8 | 15 | 0 | 60 | 0 | 11 | 47 |
| `SessionStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SharedTableRegistry` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 29 |
| `Shirt` | 30 | 11 | 19 | 0 | 42 | 0 | 10 | 29 |
| `ShirtGraphic` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SkateboardController` | 25 | 10 | 15 | 0 | 47 | 0 | 12 | 29 |
| `SkateboardPlatform` | 113 | 85 | 28 | 0 | 78 | 0 | 23 | 45 |
| `Skin` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Sky` | 44 | 29 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SlidingBallConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 29 |
| `SlimAnimationDataEntity` | 32 | 8 | 24 | 0 | 42 | 0 | 10 | 29 |
| `SlimAnimationReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SlimContentProvider` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `SlimDebugSettings` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `SlimReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 29 |
| `SlimService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Smoke` | 30 | 15 | 15 | 0 | 43 | 0 | 10 | 30 |
| `SmoothVoxelsUpgraderService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 31 |
| `Snap` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SocialService` | 23 | 8 | 15 | 0 | 67 | 1 | 25 | 38 |
| `SolidModelContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Sound` | 56 | 34 | 22 | 0 | 52 | 0 | 22 | 36 |
| `SoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SoundGroup` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SoundService` | 40 | 22 | 18 | 0 | 69 | 0 | 20 | 54 |
| `SoundShimService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Sparkles` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 30 |
| `SpawnLocation` | 112 | 85 | 27 | 0 | 77 | 0 | 16 | 45 |
| `SpawnerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SpecialMesh` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SphereHandleAdornment` | 37 | 21 | 16 | 0 | 42 | 0 | 14 | 29 |
| `SpotLight` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SpringConstraint` | 40 | 25 | 15 | 0 | 44 | 0 | 10 | 29 |
| `StackFrame` | 32 | 8 | 24 | 0 | 42 | 0 | 10 | 29 |
| `StandalonePluginScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StandardPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 29 |
| `StandardQueue` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 29 |
| `StartPageService` | 23 | 8 | 15 | 0 | 59 | 0 | 13 | 46 |
| `StarterCharacterScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StarterGear` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StarterGui` | 33 | 12 | 21 | 0 | 50 | 0 | 11 | 36 |
| `StarterPack` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StarterPlayer` | 57 | 33 | 24 | 0 | 45 | 0 | 10 | 30 |
| `StarterPlayerScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StartupMessageService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `StateMachineDefinition` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `StateMachineTransitionDefinition` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Stats` | 47 | 32 | 15 | 0 | 53 | 0 | 10 | 31 |
| `StatsItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 31 |
| `Status` | 41 | 13 | 28 | 0 | 65 | 0 | 10 | 37 |
| `StopWatchReporter` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `StringValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `Studio` | 234 | 9 | 225 | 0 | 43 | 0 | 11 | 30 |
| `StudioActionOverride` | 5 | 2 | 3 | 0 | 4 | 0 | 2 | 3 |
| `StudioAssetService` | 23 | 8 | 15 | 0 | 56 | 0 | 15 | 43 |
| `StudioAttachment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StudioCallout` | 29 | 8 | 21 | 0 | 43 | 0 | 10 | 30 |
| `StudioCameraService` | 27 | 8 | 19 | 0 | 45 | 0 | 16 | 32 |
| `StudioCaptureService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 34 |
| `StudioData` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `StudioDeviceEmulatorService` | 23 | 8 | 15 | 0 | 48 | 0 | 12 | 35 |
| `StudioDeviceSimulatorService` | 23 | 8 | 15 | 0 | 60 | 0 | 11 | 45 |
| `StudioObjectBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StudioPublishService` | 24 | 8 | 16 | 0 | 53 | 0 | 15 | 40 |
| `StudioScreenshotCapture` | 29 | 8 | 21 | 0 | 45 | 0 | 10 | 32 |
| `StudioScriptDebugEventListener` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StudioSdkService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `StudioService` | 37 | 16 | 21 | 0 | 68 | 0 | 20 | 55 |
| `StudioTestService` | 24 | 8 | 16 | 0 | 50 | 0 | 10 | 32 |
| `StudioTheme` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `StudioUserService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `StudioWidget` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 32 |
| `StudioWidgetsService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 36 |
| `StyleBase` | 23 | 8 | 15 | 0 | 45 | 0 | 11 | 29 |
| `StyleDerive` | 26 | 10 | 16 | 0 | 42 | 0 | 10 | 29 |
| `StyleLink` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `StyleQuery` | 32 | 9 | 23 | 0 | 46 | 0 | 10 | 33 |
| `StyleRule` | 29 | 11 | 18 | 0 | 56 | 0 | 12 | 38 |
| `StyleSheet` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 34 |
| `StylingService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 34 |
| `SunRaysEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SurfaceAppearance` | 40 | 19 | 21 | 0 | 42 | 0 | 10 | 29 |
| `SurfaceGui` | 60 | 36 | 24 | 0 | 44 | 0 | 11 | 29 |
| `SurfaceGuiBase` | 48 | 26 | 22 | 0 | 44 | 0 | 11 | 29 |
| `SurfaceLight` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SurfaceSelection` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SwimController` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SyncScriptBuilder` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `SystemThemeService` | 23 | 8 | 15 | 0 | 48 | 0 | 11 | 35 |
| `TaskScheduler` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Team` | 28 | 12 | 16 | 0 | 43 | 0 | 12 | 29 |
| `TeamCreateData` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 29 |
| `TeamCreatePublishService` | 23 | 8 | 15 | 0 | 42 | 0 | 13 | 29 |
| `TeamCreateService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 30 |
| `Teams` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 30 |
| `TelemetryService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 34 |
| `TeleportAsyncResult` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TeleportOptions` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 31 |
| `TeleportService` | 24 | 9 | 15 | 0 | 68 | 0 | 18 | 48 |
| `TemporaryCageMeshProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TemporaryScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Terrain` | 124 | 86 | 38 | 0 | 135 | 0 | 17 | 88 |
| `TerrainDetail` | 39 | 13 | 26 | 0 | 42 | 0 | 10 | 29 |
| `TerrainIterateOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 2 |
| `TerrainModifyOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 2 |
| `TerrainReadOperation` | 2 | 2 | 0 | 0 | 3 | 0 | 2 | 2 |
| `TerrainRegion` | 29 | 10 | 19 | 0 | 46 | 0 | 10 | 33 |
| `TerrainWriteOperation` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TestCase` | 6 | 6 | 0 | 0 | 11 | 0 | 1 | 2 |
| `TestCoordinatorService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 29 |
| `TestExecutionContext` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 2 |
| `TestFailure` | 6 | 6 | 0 | 0 | 6 | 0 | 1 | 2 |
| `TestResult` | 11 | 11 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TestRunResult` | 9 | 9 | 0 | 0 | 4 | 0 | 1 | 2 |
| `TestService` | 37 | 22 | 15 | 0 | 83 | 0 | 13 | 36 |
| `TestSuite` | 4 | 4 | 0 | 0 | 5 | 0 | 1 | 2 |
| `TextBox` | 124 | 82 | 42 | 0 | 53 | 0 | 32 | 37 |
| `TextBoxService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TextButton` | 120 | 81 | 39 | 0 | 49 | 0 | 37 | 33 |
| `TextChannel` | 26 | 10 | 16 | 0 | 49 | 2 | 11 | 36 |
| `TextChannelWindow` | 84 | 53 | 31 | 0 | 48 | 0 | 29 | 32 |
| `TextChatCommand` | 29 | 14 | 15 | 0 | 42 | 0 | 11 | 29 |
| `TextChatConfigurations` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TextChatMessage` | 48 | 19 | 29 | 0 | 42 | 0 | 10 | 29 |
| `TextChatMessageProperties` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TextChatService` | 32 | 12 | 20 | 0 | 66 | 3 | 40 | 53 |
| `TextDocument` | 24 | 9 | 15 | 0 | 43 | 0 | 10 | 29 |
| `TextFilterResult` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 29 |
| `TextFilterTranslatedResult` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 29 |
| `TextGenerator` | 27 | 12 | 15 | 0 | 43 | 0 | 10 | 29 |
| `TextLabel` | 108 | 75 | 33 | 0 | 49 | 0 | 29 | 33 |
| `TextService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 34 |
| `TextSource` | 28 | 10 | 18 | 0 | 42 | 0 | 10 | 29 |
| `Texture` | 56 | 37 | 19 | 0 | 42 | 0 | 10 | 29 |
| `TextureGenerationPartGroup` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `TextureGenerationService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 34 |
| `TextureGenerationUnwrappingRequest` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `ThirdPartyUserService` | 26 | 8 | 18 | 0 | 49 | 0 | 11 | 36 |
| `ThreadState` | 27 | 8 | 19 | 0 | 43 | 0 | 10 | 30 |
| `TimerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ToastNotificationService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `Tool` | 53 | 25 | 28 | 0 | 67 | 0 | 15 | 39 |
| `Torque` | 31 | 16 | 15 | 0 | 44 | 0 | 10 | 29 |
| `TorsionSpringConstraint` | 39 | 24 | 15 | 0 | 44 | 0 | 10 | 29 |
| `TotalCountTimeIntervalItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 31 |
| `TouchInputService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TouchTransmitter` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TraceRouteService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TracerService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 31 |
| `TrackerLodController` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 33 |
| `TrackerStreamAnimation` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Trail` | 41 | 26 | 15 | 0 | 43 | 0 | 11 | 30 |
| `Translator` | 24 | 9 | 15 | 0 | 45 | 0 | 10 | 30 |
| `TremoloSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `TriangleMeshPart` | 117 | 81 | 36 | 0 | 77 | 0 | 16 | 45 |
| `TrussPart` | 104 | 78 | 26 | 0 | 77 | 0 | 16 | 45 |
| `TutorialService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 36 |
| `Tween` | 26 | 11 | 15 | 0 | 45 | 0 | 11 | 29 |
| `TweenBase` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 29 |
| `TweenService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 32 |
| `UGCAvatarService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UGCValidationService` | 23 | 8 | 15 | 0 | 109 | 0 | 10 | 96 |
| `UIAspectRatioConstraint` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIBlur` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIComponent` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIConstraint` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UICorner` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIDragDetector` | 46 | 31 | 15 | 0 | 46 | 0 | 13 | 29 |
| `UIDragDetectorService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIFlexItem` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIGradient` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIGridLayout` | 34 | 19 | 15 | 0 | 44 | 0 | 10 | 29 |
| `UIGridStyleLayout` | 28 | 13 | 15 | 0 | 44 | 0 | 10 | 29 |
| `UILayout` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIListLayout` | 35 | 18 | 17 | 0 | 44 | 0 | 10 | 29 |
| `UIPadding` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIPageLayout` | 38 | 23 | 15 | 0 | 48 | 0 | 13 | 29 |
| `UIScale` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIShadow` | 33 | 18 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UISizeConstraint` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UIStroke` | 33 | 18 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UITableLayout` | 32 | 17 | 15 | 0 | 44 | 0 | 10 | 29 |
| `UITextSizeConstraint` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 29 |
| `UnionOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 45 |
| `UniqueIdLookupService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 31 |
| `UniversalConstraint` | 33 | 18 | 15 | 0 | 44 | 0 | 10 | 29 |
| `UnreliableRemoteEvent` | 23 | 8 | 15 | 0 | 45 | 0 | 13 | 32 |
| `UnvalidatedAssetService` | 24 | 8 | 16 | 0 | 45 | 0 | 10 | 32 |
| `UserGameSettings` | 99 | 21 | 78 | 0 | 53 | 0 | 13 | 33 |
| `UserInputService` | 49 | 26 | 23 | 0 | 73 | 0 | 38 | 54 |
| `UserService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 30 |
| `UserSettings` | 23 | 8 | 15 | 0 | 49 | 0 | 14 | 32 |
| `UserStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 33 |
| `VRService` | 41 | 16 | 25 | 0 | 50 | 0 | 15 | 32 |
| `VRStatusService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ValueBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `ValueCurve` | 26 | 10 | 16 | 0 | 50 | 0 | 10 | 29 |
| `Vector3Curve` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 29 |
| `Vector3Value` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 29 |
| `VectorForce` | 32 | 17 | 15 | 0 | 44 | 0 | 10 | 29 |
| `VehicleController` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 29 |
| `VehicleSeat` | 114 | 88 | 26 | 0 | 78 | 0 | 18 | 45 |
| `VelocityMotor` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 29 |
| `VersionControlService` | 25 | 8 | 17 | 0 | 42 | 0 | 20 | 29 |
| `VideoCapture` | 10 | 8 | 2 | 0 | 3 | 0 | 1 | 2 |
| `VideoCaptureService` | 25 | 8 | 17 | 0 | 45 | 0 | 14 | 31 |
| `VideoDeviceInput` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 29 |
| `VideoDisplay` | 86 | 56 | 30 | 0 | 51 | 0 | 30 | 35 |
| `VideoFrame` | 96 | 64 | 32 | 0 | 51 | 0 | 37 | 33 |
| `VideoPlayer` | 38 | 20 | 18 | 0 | 50 | 0 | 14 | 33 |
| `VideoSampler` | 4 | 4 | 0 | 0 | 4 | 0 | 1 | 2 |
| `VideoScreenCaptureService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `VideoService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 30 |
| `ViewportCamera` | 44 | 27 | 17 | 0 | 62 | 0 | 12 | 38 |
| `ViewportFrame` | 88 | 55 | 33 | 0 | 49 | 0 | 29 | 33 |
| `VirtualFileSystem` | 23 | 8 | 15 | 0 | 54 | 0 | 10 | 41 |
| `VirtualInput` | 3 | 3 | 0 | 0 | 10 | 0 | 1 | 2 |
| `VirtualInputManager` | 24 | 8 | 16 | 0 | 67 | 0 | 12 | 54 |
| `VirtualUser` | 23 | 8 | 15 | 0 | 55 | 0 | 10 | 42 |
| `VisibilityCheckDispatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `Visit` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `VisualizationMode` | 26 | 8 | 18 | 0 | 42 | 0 | 10 | 29 |
| `VisualizationModeCategory` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 29 |
| `VisualizationModeService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `VoiceChatInternal` | 24 | 9 | 15 | 0 | 68 | 0 | 15 | 40 |
| `VoiceChatService` | 33 | 11 | 22 | 0 | 60 | 0 | 54 | 46 |
| `VoxelBuffer` | 2 | 2 | 0 | 0 | 11 | 0 | 1 | 10 |
| `WebSocketClient` | 24 | 9 | 15 | 0 | 44 | 0 | 13 | 29 |
| `WebSocketService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 29 |
| `WebStreamClient` | 3 | 3 | 0 | 0 | 5 | 0 | 5 | 2 |
| `WebViewService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 34 |
| `WedgePart` | 106 | 79 | 27 | 0 | 77 | 0 | 16 | 45 |
| `Weld` | 31 | 15 | 16 | 0 | 42 | 0 | 10 | 29 |
| `WeldConstraint` | 32 | 12 | 20 | 0 | 42 | 0 | 10 | 29 |
| `WindowProtocolService` | 23 | 8 | 15 | 0 | 58 | 0 | 11 | 45 |
| `Wire` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 30 |
| `WireframeHandleAdornment` | 36 | 20 | 16 | 0 | 47 | 0 | 14 | 29 |
| `Workspace` | 120 | 40 | 80 | 0 | 119 | 0 | 13 | 71 |
| `WorkspaceAnnotation` | 36 | 8 | 28 | 0 | 47 | 0 | 12 | 34 |
| `WorldModel` | 49 | 14 | 35 | 0 | 103 | 0 | 11 | 58 |
| `WorldRoot` | 48 | 13 | 35 | 0 | 103 | 0 | 11 | 58 |
| `WrapContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 29 |
| `WrapDeformer` | 36 | 14 | 22 | 0 | 51 | 0 | 11 | 35 |
| `WrapLayer` | 56 | 28 | 28 | 0 | 48 | 0 | 11 | 35 |
| `WrapTarget` | 39 | 15 | 24 | 0 | 50 | 0 | 11 | 35 |
| `WrapTextureTransfer` | 26 | 11 | 15 | 0 | 43 | 0 | 10 | 29 |

<!-- END GENERATED COVERAGE -->
