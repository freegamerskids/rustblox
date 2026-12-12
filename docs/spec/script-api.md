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

A declared legacy spelling resolves to the canonical member it names. The
pinned dump declares `findFirstChild` beside `FindFirstChild`, and `children`,
`move`, `lastForce`, `players`, `playerFromCharacter` and `service` are its
documented deprecations of `GetChildren`, `MoveTo`, `GetLastForce`,
`GetPlayers`, `GetPlayerFromCharacter` and `GetService`. The metadata
precomputes the mapping when the database loads, the canonical member serves
the lookup and owns the access rules, and only a declared spelling can
resolve: an invented casing such as `Findfirstchild` still raises. Two
spellings that differ beyond the first letter's case are distinct members and
are never merged.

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

Three lowercase-only service groups answer from local state rather than a
remote service: `TestService:isFeatureEnabled` reports the engine feature
table, `TestService:getTestSessionProviderStats` returns an empty dictionary
because a player session registers no test session provider, and
`AuroraScriptService:getBehaviors`, `:getBehaviorsForInstance` and
`:getInstancesForBehavior` return empty lists because this engine implements
no Aurora runtime.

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
| Members with dedicated behaviour | 37891 |
| Members with the not-implemented placeholder | 6682 |
| Distinct implemented member names | 2153 |


| Class | Properties | Readable | Gated | Refused | Functions | Callbacks | Events | Implemented |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `Accessory` | 30 | 14 | 16 | 0 | 42 | 0 | 10 | 37 |
| `AccessoryDescription` | 32 | 17 | 15 | 0 | 43 | 0 | 10 | 37 |
| `AccountService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 44 |
| `Accoutrement` | 29 | 13 | 16 | 0 | 42 | 0 | 10 | 37 |
| `AchievementService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 41 |
| `ActivityHistoryEventService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 37 |
| `Actor` | 41 | 13 | 28 | 0 | 68 | 0 | 10 | 49 |
| `AdGui` | 53 | 31 | 22 | 0 | 47 | 1 | 14 | 40 |
| `AdPlacement` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AdPortal` | 26 | 9 | 17 | 0 | 42 | 0 | 10 | 37 |
| `AdService` | 23 | 8 | 15 | 0 | 66 | 4 | 28 | 58 |
| `AdvancedDragger` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AirController` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AlignOrientation` | 41 | 26 | 15 | 0 | 44 | 0 | 10 | 37 |
| `AlignPosition` | 40 | 25 | 15 | 0 | 44 | 0 | 10 | 37 |
| `AnalyticsService` | 24 | 8 | 16 | 0 | 58 | 0 | 10 | 37 |
| `AngularVelocity` | 33 | 18 | 15 | 0 | 44 | 0 | 10 | 37 |
| `AnimatedImageService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Animation` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AnimationClip` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 37 |
| `AnimationClipProvider` | 23 | 8 | 15 | 0 | 61 | 0 | 10 | 45 |
| `AnimationConstraint` | 42 | 26 | 16 | 0 | 44 | 0 | 10 | 37 |
| `AnimationController` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 37 |
| `AnimationFromVideoCreatorService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 41 |
| `AnimationFromVideoCreatorStudioService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `AnimationGraphDefinition` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 37 |
| `AnimationImportData` | 28 | 13 | 15 | 0 | 45 | 0 | 12 | 40 |
| `AnimationNode` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 3 |
| `AnimationNodeDefinition` | 26 | 10 | 16 | 0 | 46 | 0 | 11 | 37 |
| `AnimationPlayer` | 35 | 15 | 20 | 0 | 48 | 0 | 12 | 38 |
| `AnimationRigData` | 30 | 8 | 22 | 0 | 53 | 0 | 10 | 46 |
| `AnimationStreamTrack` | 29 | 14 | 15 | 0 | 48 | 0 | 11 | 43 |
| `AnimationTrack` | 32 | 17 | 15 | 0 | 59 | 0 | 15 | 41 |
| `AnimationValueNodeDefinition` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AnimationValueOutputDefinition` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Animator` | 92 | 12 | 80 | 0 | 55 | 0 | 17 | 46 |
| `Annotation` | 34 | 8 | 26 | 0 | 45 | 0 | 12 | 40 |
| `AnnotationsService` | 29 | 8 | 21 | 0 | 56 | 0 | 17 | 51 |
| `AppAgeSignalsService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `AppHandle` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 3 |
| `AppLifecycleObserverService` | 23 | 8 | 15 | 0 | 48 | 0 | 16 | 43 |
| `AppRatingPromptService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 39 |
| `AppStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 41 |
| `AppUpdateService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 42 |
| `ArcHandles` | 34 | 14 | 20 | 0 | 42 | 0 | 15 | 37 |
| `AssetCounterService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AssetDeliveryProxy` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AssetImportService` | 23 | 8 | 15 | 0 | 61 | 0 | 12 | 56 |
| `AssetImportSession` | 24 | 8 | 16 | 0 | 61 | 0 | 12 | 56 |
| `AssetManagerService` | 23 | 8 | 15 | 0 | 65 | 0 | 13 | 60 |
| `AssetPatchSettings` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AssetQualityService` | 23 | 8 | 15 | 0 | 53 | 0 | 10 | 48 |
| `AssetService` | 24 | 8 | 16 | 0 | 79 | 0 | 14 | 46 |
| `AssetSoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Atmosphere` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AtmosphereSensor` | 26 | 11 | 15 | 0 | 43 | 0 | 11 | 37 |
| `Attachment` | 36 | 21 | 15 | 0 | 47 | 0 | 10 | 37 |
| `AudioAnalyzer` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 40 |
| `AudioChannelMixer` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioChannelSplitter` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioChorus` | 27 | 12 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioCompressor` | 30 | 14 | 16 | 0 | 45 | 0 | 11 | 40 |
| `AudioDeviceInput` | 36 | 13 | 23 | 0 | 47 | 0 | 11 | 40 |
| `AudioDeviceOutput` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioDistortion` | 25 | 10 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioEcho` | 29 | 14 | 15 | 0 | 46 | 0 | 11 | 41 |
| `AudioEmitter` | 35 | 18 | 17 | 0 | 52 | 0 | 11 | 47 |
| `AudioEqualizer` | 29 | 13 | 16 | 0 | 45 | 0 | 11 | 40 |
| `AudioFader` | 25 | 10 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioFilter` | 29 | 13 | 16 | 0 | 46 | 0 | 11 | 40 |
| `AudioFlanger` | 27 | 12 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioFocusService` | 23 | 8 | 15 | 0 | 47 | 0 | 14 | 42 |
| `AudioGate` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 41 |
| `AudioLimiter` | 27 | 11 | 16 | 0 | 45 | 0 | 11 | 40 |
| `AudioListener` | 33 | 16 | 17 | 0 | 53 | 0 | 11 | 47 |
| `AudioPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `AudioPitchShifter` | 26 | 11 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioPlayer` | 38 | 22 | 16 | 0 | 50 | 0 | 13 | 44 |
| `AudioRecorder` | 26 | 11 | 15 | 0 | 51 | 0 | 11 | 40 |
| `AudioReverb` | 36 | 21 | 15 | 0 | 46 | 0 | 11 | 41 |
| `AudioSearchParams` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AudioSpeechToText` | 33 | 11 | 22 | 0 | 45 | 0 | 12 | 40 |
| `AudioStreamReader` | 27 | 12 | 15 | 0 | 47 | 0 | 11 | 37 |
| `AudioStreamWriter` | 27 | 12 | 15 | 0 | 47 | 0 | 11 | 37 |
| `AudioTextToSpeech` | 35 | 20 | 15 | 0 | 51 | 0 | 13 | 42 |
| `AudioTremolo` | 30 | 15 | 15 | 0 | 45 | 0 | 11 | 40 |
| `AudioWindSynthesizer` | 28 | 13 | 15 | 0 | 45 | 0 | 11 | 37 |
| `AuroraScript` | 36 | 12 | 23 | 1 | 47 | 0 | 12 | 38 |
| `AuroraScriptObject` | 29 | 11 | 18 | 0 | 44 | 0 | 10 | 39 |
| `AuroraScriptService` | 23 | 8 | 15 | 0 | 51 | 0 | 10 | 41 |
| `AuroraService` | 32 | 12 | 20 | 0 | 56 | 0 | 12 | 37 |
| `AvatarAbilityRules` | 37 | 8 | 29 | 0 | 42 | 0 | 10 | 37 |
| `AvatarAccessoryRules` | 63 | 23 | 40 | 0 | 43 | 0 | 10 | 38 |
| `AvatarAnimationRules` | 72 | 26 | 46 | 0 | 42 | 0 | 10 | 37 |
| `AvatarBodyRules` | 74 | 23 | 51 | 0 | 42 | 0 | 10 | 37 |
| `AvatarChatService` | 26 | 8 | 18 | 0 | 52 | 0 | 13 | 47 |
| `AvatarClothingRules` | 74 | 22 | 52 | 0 | 43 | 0 | 10 | 38 |
| `AvatarCollisionRules` | 30 | 13 | 17 | 0 | 42 | 0 | 10 | 37 |
| `AvatarCreationService` | 23 | 8 | 15 | 0 | 64 | 0 | 23 | 41 |
| `AvatarEditorService` | 23 | 8 | 15 | 0 | 105 | 0 | 27 | 66 |
| `AvatarEffectDescription` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `AvatarImportService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 42 |
| `AvatarRules` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `AvatarSettings` | 25 | 8 | 17 | 0 | 45 | 0 | 12 | 40 |
| `BackendReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BackendServerScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BackendServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Backpack` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BackpackItem` | 43 | 15 | 28 | 0 | 65 | 0 | 10 | 49 |
| `BadgeService` | 23 | 8 | 15 | 0 | 51 | 0 | 12 | 39 |
| `BallSocketConstraint` | 39 | 22 | 17 | 0 | 44 | 0 | 10 | 37 |
| `BanHistoryPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `BaseCoreGuiConfiguration` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BaseImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 40 |
| `BasePart` | 103 | 77 | 26 | 0 | 77 | 0 | 16 | 57 |
| `BasePlayerGui` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 38 |
| `BaseRemoteEvent` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BaseScript` | 34 | 12 | 22 | 0 | 42 | 0 | 10 | 37 |
| `BaseWrap` | 36 | 14 | 22 | 0 | 48 | 0 | 11 | 43 |
| `Beam` | 44 | 29 | 15 | 0 | 43 | 0 | 10 | 38 |
| `BevelMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 37 |
| `BillboardGui` | 63 | 41 | 22 | 0 | 45 | 0 | 11 | 38 |
| `BinaryStringValue` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `BindableEvent` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 38 |
| `BindableFunction` | 23 | 8 | 15 | 0 | 43 | 1 | 10 | 37 |
| `BlockMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 37 |
| `BloomEffect` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BlurEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BodyAngularVelocity` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BodyColors` | 35 | 20 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BodyForce` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BodyGyro` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BodyMover` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BodyPartDescription` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BodyPosition` | 29 | 14 | 15 | 0 | 44 | 0 | 11 | 38 |
| `BodyThrust` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BodyVelocity` | 28 | 13 | 15 | 0 | 44 | 0 | 10 | 38 |
| `Bone` | 39 | 24 | 15 | 0 | 47 | 0 | 10 | 37 |
| `BoolValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `BoxHandleAdornment` | 37 | 21 | 16 | 0 | 42 | 0 | 14 | 37 |
| `BranchService` | 23 | 8 | 15 | 0 | 56 | 0 | 13 | 51 |
| `Breakpoint` | 34 | 8 | 26 | 0 | 42 | 0 | 10 | 37 |
| `BrickColorValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `BrowserService` | 23 | 8 | 15 | 0 | 51 | 0 | 14 | 46 |
| `BubbleChatConfiguration` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BubbleChatMessageProperties` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 37 |
| `BugReporterService` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 38 |
| `BuoyancySensor` | 26 | 11 | 15 | 0 | 43 | 0 | 11 | 37 |
| `CFrameValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `CSGDictionaryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CacheableContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CallingService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 42 |
| `CalloutService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `Camera` | 44 | 27 | 17 | 0 | 62 | 0 | 12 | 46 |
| `CanvasGroup` | 82 | 51 | 31 | 0 | 48 | 0 | 29 | 40 |
| `Capture` | 8 | 7 | 1 | 0 | 3 | 0 | 1 | 3 |
| `CaptureService` | 23 | 8 | 15 | 0 | 101 | 0 | 24 | 82 |
| `CapturesPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `CapturesViewConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CatalogPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `ChangeHistoryService` | 23 | 8 | 15 | 0 | 52 | 0 | 14 | 47 |
| `ChangeHistoryStreamingService` | 23 | 8 | 15 | 0 | 42 | 0 | 14 | 37 |
| `ChannelSelectorSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ChannelTabsConfiguration` | 35 | 20 | 15 | 0 | 44 | 0 | 10 | 39 |
| `CharacterAppearance` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CharacterMesh` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Chat` | 27 | 10 | 17 | 0 | 55 | 0 | 20 | 41 |
| `ChatInputBarConfiguration` | 42 | 24 | 18 | 0 | 42 | 0 | 10 | 37 |
| `ChatWindowConfiguration` | 40 | 23 | 17 | 0 | 43 | 0 | 10 | 38 |
| `ChatWindowMessageProperties` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ChorusSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ClickDetector` | 26 | 11 | 15 | 0 | 42 | 0 | 16 | 37 |
| `ClientReplicator` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 40 |
| `ClientStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 41 |
| `ClimbController` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Clothing` | 28 | 9 | 19 | 0 | 42 | 0 | 10 | 37 |
| `CloudCRUDService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CloudClientService` | 27 | 8 | 19 | 0 | 50 | 0 | 11 | 45 |
| `CloudExecutionService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CloudLocalizationTable` | 28 | 11 | 17 | 0 | 59 | 0 | 10 | 38 |
| `Clouds` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ClusterPacketCache` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Collaborator` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CollaboratorsService` | 23 | 8 | 15 | 0 | 48 | 0 | 18 | 43 |
| `CollectionService` | 23 | 8 | 15 | 0 | 52 | 0 | 14 | 44 |
| `Color3Value` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `ColorCorrectionEffect` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ColorGradingEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CommerceService` | 23 | 8 | 15 | 0 | 48 | 0 | 16 | 39 |
| `CompositeValueCurve` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `CompressorSoundEffect` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ComputeFunctionEditingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ComputeFunctionService` | 23 | 8 | 15 | 0 | 50 | 0 | 15 | 45 |
| `ConeHandleAdornment` | 39 | 23 | 16 | 0 | 42 | 0 | 14 | 37 |
| `ConfigService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 37 |
| `ConfigSnapshot` | 4 | 4 | 0 | 0 | 6 | 0 | 2 | 3 |
| `Configuration` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ConfigureServerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ConnectivityService` | 24 | 8 | 16 | 0 | 43 | 0 | 10 | 38 |
| `Constraint` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 37 |
| `ContentProvider` | 25 | 10 | 15 | 0 | 57 | 0 | 11 | 45 |
| `ContextActionService` | 23 | 8 | 15 | 0 | 68 | 0 | 18 | 55 |
| `ControlState` | 25 | 9 | 16 | 0 | 56 | 0 | 11 | 37 |
| `Controller` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 39 |
| `ControllerBase` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ControllerManager` | 32 | 17 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ControllerPartSensor` | 32 | 17 | 15 | 0 | 44 | 0 | 11 | 37 |
| `ControllerSensor` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 37 |
| `ControllerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CookiesService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CoreGui` | 25 | 9 | 16 | 0 | 47 | 0 | 11 | 41 |
| `CoreGuiConfiguration` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CorePackages` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CoreScript` | 34 | 12 | 22 | 0 | 42 | 0 | 10 | 37 |
| `CoreScriptDebuggingManagerHelper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CoreScriptSyncService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `CornerWedgePart` | 103 | 77 | 26 | 0 | 77 | 0 | 16 | 57 |
| `CreationDBService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CreatorStoreService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `CrossDMCommandService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 40 |
| `CrossDMScriptChangeListener` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 39 |
| `CurveAnimation` | 28 | 11 | 17 | 0 | 42 | 0 | 10 | 37 |
| `CustomEvent` | 24 | 8 | 16 | 0 | 44 | 0 | 12 | 37 |
| `CustomEventReceiver` | 24 | 9 | 15 | 0 | 43 | 0 | 13 | 37 |
| `CustomFaceControls` | 75 | 58 | 17 | 0 | 46 | 0 | 11 | 41 |
| `CustomLog` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 37 |
| `CustomSoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `CylinderHandleAdornment` | 40 | 24 | 16 | 0 | 42 | 0 | 14 | 37 |
| `CylinderMesh` | 29 | 11 | 18 | 0 | 42 | 0 | 10 | 37 |
| `CylindricalConstraint` | 61 | 46 | 15 | 0 | 44 | 0 | 10 | 37 |
| `DataModel` | 48 | 26 | 22 | 0 | 86 | 1 | 25 | 77 |
| `DataModelChangeLogService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DataModelDiff` | 2 | 2 | 0 | 0 | 7 | 0 | 1 | 3 |
| `DataModelMesh` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DataModelSession` | 25 | 8 | 17 | 0 | 42 | 0 | 12 | 37 |
| `DataStore` | 23 | 8 | 15 | 0 | 54 | 0 | 10 | 47 |
| `DataStoreGetOptions` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DataStoreIncrementOptions` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `DataStoreInfo` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DataStoreKey` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DataStoreKeyInfo` | 26 | 11 | 15 | 0 | 44 | 0 | 10 | 39 |
| `DataStoreKeyPages` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 39 |
| `DataStoreListingPages` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 39 |
| `DataStoreObjectVersionInfo` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DataStoreOptions` | 24 | 9 | 15 | 0 | 43 | 0 | 10 | 37 |
| `DataStorePages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 39 |
| `DataStoreService` | 25 | 8 | 17 | 0 | 48 | 0 | 10 | 43 |
| `DataStoreSetOptions` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `DataStoreVersionPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 39 |
| `Debris` | 24 | 9 | 15 | 0 | 45 | 0 | 10 | 39 |
| `DebugSettings` | 31 | 8 | 23 | 0 | 42 | 0 | 10 | 37 |
| `DebuggablePluginWatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DebuggerBreakpoint` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DebuggerConnection` | 27 | 8 | 19 | 0 | 60 | 0 | 15 | 55 |
| `DebuggerConnectionManager` | 24 | 8 | 16 | 0 | 46 | 0 | 13 | 41 |
| `DebuggerLuaResponse` | 28 | 8 | 20 | 0 | 43 | 0 | 10 | 38 |
| `DebuggerManager` | 24 | 9 | 15 | 0 | 49 | 0 | 12 | 38 |
| `DebuggerUIService` | 23 | 8 | 15 | 0 | 53 | 0 | 12 | 48 |
| `DebuggerVariable` | 28 | 7 | 21 | 0 | 44 | 0 | 10 | 39 |
| `DebuggerWatch` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Decal` | 52 | 33 | 19 | 0 | 42 | 0 | 10 | 37 |
| `DeferredAssetManagerService` | 26 | 8 | 18 | 0 | 44 | 0 | 11 | 39 |
| `DepthOfFieldEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DesignFoundationsService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `DeviceDisplayService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `DeviceIdService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `Dialog` | 33 | 18 | 15 | 0 | 46 | 0 | 11 | 40 |
| `DialogChoice` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DigitsRigDescription` | 64 | 49 | 15 | 0 | 51 | 0 | 10 | 41 |
| `DisplayWakeLock` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DistortionSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `DockWidgetPluginGui` | 48 | 25 | 23 | 0 | 48 | 0 | 23 | 40 |
| `DoubleConstrainedValue` | 27 | 12 | 15 | 0 | 42 | 0 | 11 | 37 |
| `DraftsService` | 23 | 8 | 15 | 0 | 52 | 0 | 16 | 47 |
| `DragDetector` | 57 | 38 | 19 | 0 | 47 | 0 | 23 | 37 |
| `Dragger` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 37 |
| `DraggerService` | 42 | 23 | 19 | 0 | 42 | 0 | 10 | 37 |
| `DynamicRotate` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 37 |
| `EchoSoundEffect` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 37 |
| `EditableImage` | 6 | 3 | 3 | 0 | 14 | 0 | 1 | 5 |
| `EditableMesh` | 6 | 3 | 3 | 0 | 98 | 0 | 1 | 4 |
| `EditableService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `EditorSourceService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `EncodingService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 37 |
| `EqualizerSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `EulerRotationCurve` | 24 | 9 | 15 | 0 | 47 | 0 | 10 | 37 |
| `EventIngestService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 41 |
| `ExampleV2Service` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 38 |
| `ExecutedRemoteCommand` | 2 | 2 | 0 | 0 | 6 | 0 | 2 | 3 |
| `ExperienceAuthService` | 23 | 8 | 15 | 0 | 43 | 0 | 12 | 38 |
| `ExperienceInviteOptions` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ExperienceNotificationService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 38 |
| `ExperienceService` | 23 | 8 | 15 | 0 | 60 | 0 | 15 | 55 |
| `ExperienceStateCaptureService` | 27 | 8 | 19 | 0 | 45 | 0 | 11 | 40 |
| `ExperienceStateRecordingService` | 24 | 8 | 16 | 0 | 51 | 0 | 12 | 46 |
| `ExplorerFilter` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 45 |
| `ExplorerFilterAutocompleter` | 25 | 8 | 17 | 0 | 43 | 0 | 10 | 38 |
| `ExplorerServiceVisibilityService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `Explosion` | 31 | 16 | 15 | 0 | 42 | 0 | 11 | 37 |
| `ExternalIdentityService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `FaceAnimatorService` | 27 | 8 | 19 | 0 | 48 | 0 | 12 | 43 |
| `FaceControls` | 74 | 58 | 16 | 0 | 43 | 0 | 11 | 38 |
| `FaceInstance` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FacialAgeEstimationService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `FacialAnimationRecordingService` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 39 |
| `FacialAnimationStreamingServiceStats` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `FacialAnimationStreamingServiceV2` | 24 | 8 | 16 | 0 | 48 | 0 | 10 | 43 |
| `FacialAnimationStreamingSubsessionStats` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FacsImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 40 |
| `Feature` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FeatureMatchingService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 37 |
| `FeatureMatchingSession` | 2 | 2 | 0 | 0 | 14 | 0 | 1 | 3 |
| `FeatureMatchingTable` | 25 | 9 | 16 | 0 | 43 | 0 | 10 | 37 |
| `FeatureRestrictionManager` | 23 | 8 | 15 | 0 | 42 | 0 | 17 | 37 |
| `FeatureSearchParams` | 12 | 12 | 0 | 0 | 11 | 0 | 1 | 3 |
| `File` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 39 |
| `FileManagerService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 41 |
| `FileMesh` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FilePickerService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `FileSyncReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 37 |
| `Fire` | 31 | 16 | 15 | 0 | 43 | 0 | 10 | 38 |
| `Flag` | 54 | 26 | 28 | 0 | 67 | 0 | 15 | 49 |
| `FlagStand` | 108 | 81 | 27 | 0 | 77 | 0 | 17 | 57 |
| `FlagStandService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FlangeSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FloatCurve` | 25 | 9 | 16 | 0 | 49 | 0 | 10 | 37 |
| `FloorWire` | 35 | 20 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FluidForceSensor` | 29 | 14 | 15 | 0 | 44 | 0 | 11 | 37 |
| `FlyweightService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Folder` | 26 | 10 | 16 | 0 | 42 | 0 | 10 | 37 |
| `FollowRotationBoneBehavior` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FollowTwistBoneBehavior` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ForceField` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `FormFactorPart` | 106 | 79 | 27 | 0 | 77 | 0 | 16 | 57 |
| `Frame` | 80 | 50 | 30 | 0 | 48 | 0 | 29 | 40 |
| `FriendPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `FriendService` | 23 | 8 | 15 | 0 | 43 | 0 | 14 | 38 |
| `FriendsCallingInstance` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 37 |
| `FriendsCallingParticipant` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 37 |
| `FriendsCallingService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 43 |
| `FunctionalTest` | 29 | 9 | 20 | 0 | 47 | 0 | 10 | 37 |
| `GameDownloaderService` | 23 | 8 | 15 | 0 | 45 | 0 | 12 | 40 |
| `GamePassService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `GameSettings` | 24 | 8 | 16 | 0 | 42 | 0 | 11 | 37 |
| `GamepadService` | 24 | 9 | 15 | 0 | 47 | 0 | 11 | 40 |
| `GeneratedFolder` | 26 | 10 | 16 | 0 | 43 | 0 | 10 | 37 |
| `GenerationService` | 23 | 8 | 15 | 0 | 66 | 0 | 12 | 43 |
| `GenericChallengeService` | 23 | 8 | 15 | 0 | 47 | 0 | 15 | 42 |
| `GenericSettings` | 23 | 8 | 15 | 0 | 46 | 0 | 14 | 41 |
| `Geometry` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `GeometryService` | 23 | 8 | 15 | 0 | 57 | 0 | 10 | 40 |
| `GetTextBoundsParams` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `GlobalDataStore` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 37 |
| `GlobalSettings` | 23 | 8 | 15 | 0 | 51 | 0 | 14 | 44 |
| `Glue` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 37 |
| `GongService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `GroundController` | 37 | 22 | 15 | 0 | 42 | 0 | 10 | 37 |
| `GroupImportData` | 29 | 14 | 15 | 0 | 45 | 0 | 12 | 40 |
| `GroupService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 38 |
| `GuiBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `GuiBase2d` | 40 | 19 | 21 | 0 | 42 | 0 | 11 | 37 |
| `GuiBase3d` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `GuiButton` | 91 | 55 | 36 | 0 | 48 | 0 | 37 | 40 |
| `GuiLabel` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 40 |
| `GuiMain` | 52 | 28 | 24 | 0 | 44 | 0 | 11 | 37 |
| `GuiObject` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 40 |
| `GuiService` | 48 | 21 | 27 | 0 | 107 | 1 | 32 | 102 |
| `GuidRegistryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `HSRDataContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `HandleAdornment` | 34 | 18 | 16 | 0 | 42 | 0 | 14 | 37 |
| `Handles` | 35 | 15 | 20 | 0 | 42 | 0 | 15 | 37 |
| `HandlesBase` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `HapticEffect` | 28 | 12 | 16 | 0 | 46 | 0 | 11 | 37 |
| `HapticService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 37 |
| `HarmonyService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Hat` | 29 | 13 | 16 | 0 | 42 | 0 | 10 | 37 |
| `HeapProfilerService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 39 |
| `HeatmapQueryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `HeatmapService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `HeightmapImporterService` | 23 | 8 | 15 | 0 | 49 | 0 | 12 | 44 |
| `HiddenPlayerService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `HiddenSurfaceRemovalAsset` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 37 |
| `Highlight` | 32 | 15 | 17 | 0 | 42 | 0 | 10 | 37 |
| `HingeConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 37 |
| `Hint` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Hole` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Hopper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `HopperBin` | 47 | 17 | 30 | 0 | 67 | 0 | 13 | 51 |
| `HttpRbxApiService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 42 |
| `HttpRequest` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `HttpService` | 24 | 9 | 15 | 0 | 59 | 0 | 10 | 51 |
| `Humanoid` | 83 | 46 | 37 | 0 | 88 | 0 | 39 | 70 |
| `HumanoidController` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 39 |
| `HumanoidDescription` | 68 | 48 | 20 | 0 | 50 | 0 | 12 | 45 |
| `HumanoidRigDescription` | 134 | 119 | 15 | 0 | 62 | 0 | 10 | 49 |
| `IKControl` | 34 | 19 | 15 | 0 | 49 | 0 | 10 | 38 |
| `ILegacyStudioBridge` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `IXPService` | 23 | 8 | 15 | 0 | 63 | 0 | 13 | 58 |
| `ImageButton` | 109 | 71 | 38 | 0 | 49 | 0 | 37 | 41 |
| `ImageHandleAdornment` | 38 | 22 | 16 | 0 | 42 | 0 | 14 | 37 |
| `ImageLabel` | 93 | 61 | 32 | 0 | 49 | 0 | 29 | 41 |
| `ImageScreenCaptureService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ImportSession` | 24 | 8 | 16 | 0 | 46 | 0 | 12 | 41 |
| `IncrementalPatchBuilder` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 37 |
| `InputAction` | 33 | 12 | 21 | 0 | 46 | 0 | 14 | 40 |
| `InputActionLabel` | 91 | 61 | 30 | 0 | 48 | 0 | 29 | 40 |
| `InputBinding` | 48 | 31 | 17 | 0 | 44 | 0 | 10 | 38 |
| `InputContext` | 27 | 11 | 16 | 0 | 43 | 0 | 11 | 38 |
| `InputDebugService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `InputObject` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 37 |
| `InputReplayService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `InsertService` | 24 | 9 | 15 | 0 | 64 | 0 | 11 | 46 |
| `Instance` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `InstanceAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `InstanceExtensionsService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `InstanceFileSyncService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 42 |
| `InstanceRegistryService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `IntConstrainedValue` | 27 | 12 | 15 | 0 | 42 | 0 | 11 | 37 |
| `IntValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `IntegrityService` | 23 | 8 | 15 | 0 | 42 | 1 | 10 | 37 |
| `IntentService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `InternalMessagingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `InternalMessagingServiceVerifier` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `InternalSyncItem` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 37 |
| `InternalSyncService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `IntersectOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 57 |
| `InventoryPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `JointImportData` | 26 | 11 | 15 | 0 | 45 | 0 | 12 | 40 |
| `JointInstance` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `JointsService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 37 |
| `KeyboardService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Keyframe` | 24 | 9 | 15 | 0 | 48 | 0 | 10 | 37 |
| `KeyframeMarker` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `KeyframeSequence` | 29 | 11 | 18 | 0 | 45 | 0 | 10 | 37 |
| `KeyframeSequenceProvider` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 40 |
| `LanguageService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `LayerCollector` | 45 | 23 | 22 | 0 | 44 | 0 | 11 | 37 |
| `LegacyStudioBridge` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Light` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Lighting` | 47 | 30 | 17 | 0 | 49 | 0 | 11 | 39 |
| `LineForce` | 34 | 19 | 15 | 0 | 44 | 0 | 10 | 37 |
| `LineHandleAdornment` | 36 | 20 | 16 | 0 | 42 | 0 | 14 | 37 |
| `LinearVelocity` | 43 | 28 | 15 | 0 | 44 | 0 | 10 | 37 |
| `LinkedInstanceService` | 23 | 8 | 15 | 0 | 50 | 0 | 12 | 37 |
| `LinkingService` | 23 | 8 | 15 | 0 | 55 | 0 | 11 | 50 |
| `LiveScriptingService` | 24 | 8 | 16 | 0 | 42 | 0 | 22 | 37 |
| `LiveSyncService` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 37 |
| `LoadedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 8 |
| `LoadedFileService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `LocalDebuggerConnection` | 27 | 8 | 19 | 0 | 60 | 0 | 15 | 55 |
| `LocalScript` | 35 | 12 | 22 | 1 | 43 | 0 | 10 | 38 |
| `LocalStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 41 |
| `LocalizationService` | 35 | 10 | 25 | 0 | 57 | 0 | 13 | 52 |
| `LocalizationTable` | 28 | 11 | 17 | 0 | 59 | 0 | 10 | 46 |
| `LodDataEntity` | 36 | 9 | 27 | 0 | 42 | 0 | 10 | 37 |
| `LodDataService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 37 |
| `LogReporterService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `LogService` | 23 | 8 | 15 | 0 | 56 | 0 | 22 | 42 |
| `Logger` | 4 | 4 | 0 | 0 | 9 | 0 | 2 | 3 |
| `LoginService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 39 |
| `LuaSettings` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `LuaSourceContainer` | 30 | 8 | 22 | 0 | 42 | 0 | 10 | 37 |
| `LuaWebService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `LuauExpression` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 5 |
| `LuauExpressionService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `LuauScriptAnalyzerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `MLModelDeliveryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `MLService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 37 |
| `MLSession` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 3 |
| `MakeupDescription` | 27 | 12 | 15 | 0 | 43 | 0 | 10 | 37 |
| `ManualGlue` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ManualSurfaceJointInstance` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ManualWeld` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `MarkerCurve` | 25 | 9 | 16 | 0 | 46 | 0 | 10 | 37 |
| `MarketplaceService` | 23 | 8 | 15 | 0 | 117 | 1 | 65 | 92 |
| `MatchmakingService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 37 |
| `MaterialGenerationService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `MaterialImportData` | 37 | 22 | 15 | 0 | 45 | 0 | 12 | 40 |
| `MaterialService` | 65 | 8 | 57 | 0 | 50 | 0 | 12 | 42 |
| `MaterialVariant` | 43 | 15 | 28 | 0 | 42 | 0 | 10 | 37 |
| `MemStorageConnection` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `MemStorageService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 45 |
| `MemoryStoreDistributedCounter` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 37 |
| `MemoryStoreHashMap` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 42 |
| `MemoryStoreHashMapPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 39 |
| `MemoryStoreQueue` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 41 |
| `MemoryStoreService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 40 |
| `MemoryStoreSortedMap` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 43 |
| `MeshContentProvider` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `MeshImportData` | 47 | 32 | 15 | 0 | 45 | 0 | 12 | 40 |
| `MeshPart` | 132 | 90 | 42 | 0 | 79 | 0 | 16 | 57 |
| `Message` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `MessageBusConnection` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `MessageBusService` | 23 | 8 | 15 | 0 | 55 | 0 | 10 | 50 |
| `MessagingService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `MetaBreakpoint` | 33 | 8 | 25 | 0 | 49 | 0 | 10 | 45 |
| `MetaBreakpointContext` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `MetaBreakpointManager` | 23 | 8 | 15 | 0 | 45 | 0 | 14 | 40 |
| `MicroProfilerService` | 24 | 8 | 16 | 0 | 46 | 0 | 11 | 38 |
| `Model` | 41 | 13 | 28 | 0 | 65 | 0 | 10 | 49 |
| `ModelInfoService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `ModerationService` | 23 | 8 | 15 | 0 | 48 | 0 | 11 | 37 |
| `ModuleScript` | 34 | 9 | 24 | 1 | 42 | 0 | 10 | 37 |
| `MomentsService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 41 |
| `Motor` | 34 | 18 | 16 | 0 | 43 | 0 | 10 | 37 |
| `Motor6D` | 40 | 19 | 21 | 0 | 43 | 0 | 10 | 37 |
| `MotorFeature` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Mouse` | 37 | 22 | 15 | 0 | 42 | 0 | 21 | 37 |
| `MouseService` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 37 |
| `MultipleDocumentInterfaceInstance` | 24 | 8 | 16 | 0 | 42 | 0 | 12 | 37 |
| `NavigationGenerator` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `NavigationLink` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `NavigationModifier` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `NavigationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `NegateOperation` | 136 | 85 | 51 | 0 | 78 | 0 | 16 | 57 |
| `NetworkClient` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 39 |
| `NetworkMarker` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 37 |
| `NetworkPeer` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `NetworkReplicator` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `NetworkServer` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 39 |
| `NetworkSettings` | 41 | 17 | 24 | 0 | 42 | 0 | 10 | 37 |
| `NoCollisionConstraint` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Noise` | 25 | 8 | 17 | 0 | 44 | 0 | 10 | 39 |
| `NonReplicatedCSGDictionaryService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `NotificationService` | 27 | 8 | 19 | 0 | 52 | 0 | 19 | 47 |
| `NumberPose` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `NumberValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `Object` | 2 | 2 | 0 | 0 | 3 | 0 | 1 | 3 |
| `ObjectValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `OmniRecommendationsService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `OpenCloudApiV1` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 37 |
| `OpenCloudService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 40 |
| `OperationGraph` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `OrderedDataStore` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 44 |
| `OutfitPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `OutputLink` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 4 |
| `PVAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PVInstance` | 25 | 8 | 17 | 0 | 44 | 0 | 10 | 39 |
| `PackageLink` | 40 | 13 | 27 | 0 | 42 | 0 | 10 | 37 |
| `PackageService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 42 |
| `PackageUIService` | 23 | 8 | 15 | 0 | 49 | 0 | 12 | 44 |
| `Packages` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 37 |
| `Pages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 39 |
| `Pants` | 30 | 11 | 19 | 0 | 42 | 0 | 10 | 37 |
| `ParabolaAdornment` | 33 | 13 | 20 | 0 | 43 | 0 | 10 | 38 |
| `Part` | 107 | 80 | 27 | 0 | 77 | 0 | 16 | 57 |
| `PartAdornment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PartOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 57 |
| `PartOperationAsset` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 37 |
| `ParticipantHandle` | 2 | 2 | 0 | 0 | 10 | 0 | 1 | 3 |
| `ParticleEmitter` | 81 | 66 | 15 | 0 | 45 | 0 | 12 | 40 |
| `ParticleEmitter2D` | 73 | 58 | 15 | 0 | 45 | 0 | 12 | 38 |
| `PartyEmulatorService` | 23 | 8 | 15 | 0 | 51 | 0 | 11 | 46 |
| `PatchBundlerFileWatch` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PatchMapping` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Path` | 24 | 9 | 15 | 0 | 46 | 0 | 12 | 37 |
| `Path2D` | 32 | 13 | 19 | 0 | 56 | 0 | 11 | 38 |
| `Path3D` | 23 | 8 | 15 | 0 | 55 | 0 | 11 | 50 |
| `PathfindingLink` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PathfindingModifier` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PathfindingService` | 24 | 9 | 15 | 0 | 46 | 0 | 10 | 39 |
| `PausedState` | 26 | 8 | 18 | 0 | 42 | 0 | 10 | 37 |
| `PausedStateBreakpoint` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 37 |
| `PausedStateException` | 27 | 8 | 19 | 0 | 42 | 0 | 10 | 37 |
| `PerformanceControlService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `PermissionsService` | 23 | 8 | 15 | 0 | 49 | 0 | 11 | 44 |
| `PhysicsActivitySensor` | 27 | 12 | 15 | 0 | 43 | 0 | 11 | 37 |
| `PhysicsService` | 23 | 8 | 15 | 0 | 59 | 0 | 11 | 39 |
| `PhysicsSettings` | 79 | 8 | 71 | 0 | 42 | 0 | 10 | 37 |
| `PickedFile` | 2 | 2 | 0 | 0 | 8 | 0 | 1 | 8 |
| `PinShortcutService` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 42 |
| `PitchShiftSoundEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PlaceAssetIdsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PlaceSettings` | 23 | 8 | 15 | 0 | 226 | 0 | 10 | 37 |
| `PlaceStatsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PlacesService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `Plane` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 37 |
| `PlaneConstraint` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 37 |
| `Platform` | 107 | 80 | 27 | 0 | 77 | 0 | 18 | 57 |
| `PlatformCloudStorageService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `PlatformFriendsService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 42 |
| `PlatformLibraries` | 23 | 8 | 15 | 0 | 42 | 0 | 12 | 37 |
| `Player` | 98 | 47 | 51 | 0 | 134 | 0 | 51 | 91 |
| `PlayerData` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PlayerDataService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PlayerEmulatorService` | 31 | 8 | 23 | 0 | 45 | 0 | 10 | 40 |
| `PlayerGui` | 27 | 11 | 16 | 0 | 46 | 0 | 11 | 38 |
| `PlayerHydrationService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 37 |
| `PlayerListConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PlayerMouse` | 37 | 22 | 15 | 0 | 42 | 0 | 21 | 37 |
| `PlayerScripts` | 23 | 8 | 15 | 0 | 54 | 0 | 14 | 45 |
| `PlayerViewService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 40 |
| `Players` | 39 | 20 | 19 | 0 | 79 | 0 | 29 | 64 |
| `Plugin` | 31 | 10 | 21 | 0 | 92 | 2 | 16 | 89 |
| `PluginAction` | 31 | 12 | 19 | 0 | 42 | 0 | 11 | 37 |
| `PluginCapabilities` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `PluginConnection` | 6 | 2 | 4 | 0 | 5 | 0 | 1 | 5 |
| `PluginConnectionService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 39 |
| `PluginDebugService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PluginDragEvent` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PluginGui` | 47 | 24 | 23 | 0 | 47 | 0 | 23 | 39 |
| `PluginGuiService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PluginManagementService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `PluginManager` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `PluginManagerInterface` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `PluginMenu` | 26 | 10 | 16 | 0 | 48 | 0 | 10 | 43 |
| `PluginMouse` | 37 | 22 | 15 | 0 | 42 | 0 | 22 | 37 |
| `PluginPolicyService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `PluginToolbar` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `PluginToolbarButton` | 27 | 11 | 16 | 0 | 44 | 0 | 12 | 39 |
| `PointLight` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PointsService` | 23 | 8 | 15 | 0 | 46 | 0 | 11 | 37 |
| `PolicyService` | 25 | 8 | 17 | 0 | 45 | 0 | 10 | 40 |
| `PopLatencyService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 41 |
| `Pose` | 28 | 13 | 15 | 0 | 45 | 0 | 10 | 37 |
| `PoseBase` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PostEffect` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Preloaded` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `PrismaticConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 37 |
| `ProceduralBehaviorSchedulerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ProceduralModel` | 45 | 16 | 29 | 0 | 67 | 0 | 10 | 49 |
| `ProcessInstancePhysicsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ProjectService` | 24 | 8 | 16 | 0 | 54 | 0 | 21 | 49 |
| `ProximityPrompt` | 39 | 24 | 15 | 0 | 44 | 0 | 22 | 37 |
| `ProximityPromptService` | 26 | 11 | 15 | 0 | 42 | 0 | 18 | 37 |
| `PublishService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 45 |
| `PyramidHandleAdornment` | 39 | 23 | 16 | 0 | 42 | 0 | 14 | 37 |
| `QWidgetPluginGui` | 48 | 24 | 24 | 0 | 47 | 0 | 23 | 39 |
| `QueueMessage` | 26 | 11 | 15 | 0 | 43 | 0 | 10 | 37 |
| `QueueService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `RTAnimationTracker` | 28 | 13 | 15 | 0 | 43 | 0 | 12 | 38 |
| `RayValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `RbxAnalyticsService` | 23 | 8 | 15 | 0 | 63 | 0 | 10 | 58 |
| `RealtimeMedia` | 27 | 11 | 16 | 0 | 48 | 0 | 14 | 37 |
| `RecommendationPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `RecommendationService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 37 |
| `ReflectionMetadata` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataCallbacks` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataClass` | 44 | 28 | 16 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataClasses` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataEnum` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataEnumItem` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataEnums` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataEvents` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataFunctions` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataItem` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataMember` | 39 | 24 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataProperties` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionMetadataYieldFunctions` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ReflectionService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 39 |
| `RelativeGui` | 79 | 49 | 30 | 0 | 48 | 0 | 29 | 40 |
| `RemoteCommandService` | 23 | 8 | 15 | 0 | 48 | 0 | 18 | 39 |
| `RemoteCursorService` | 23 | 8 | 15 | 0 | 42 | 0 | 16 | 37 |
| `RemoteDebuggerServer` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RemoteEvent` | 23 | 8 | 15 | 0 | 45 | 0 | 13 | 40 |
| `RemoteFunction` | 23 | 8 | 15 | 0 | 44 | 2 | 14 | 39 |
| `RenderSettings` | 38 | 8 | 30 | 0 | 43 | 0 | 10 | 38 |
| `RenderingTest` | 38 | 23 | 15 | 0 | 43 | 0 | 11 | 37 |
| `ReplicatedFirst` | 23 | 8 | 15 | 0 | 46 | 0 | 13 | 40 |
| `ReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RequestOrchestratorService` | 23 | 8 | 15 | 0 | 50 | 0 | 20 | 45 |
| `ReverbSoundEffect` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RibbonNotificationService` | 23 | 8 | 15 | 0 | 43 | 0 | 14 | 38 |
| `RigidConstraint` | 30 | 14 | 16 | 0 | 44 | 0 | 10 | 37 |
| `RobloxPluginGuiService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RobloxReplicatedStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RobloxSerializableInstance` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `RobloxServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RocketPropulsion` | 35 | 19 | 16 | 0 | 45 | 0 | 11 | 39 |
| `RodConstraint` | 35 | 20 | 15 | 0 | 44 | 0 | 10 | 37 |
| `RolloutValidation` | 40 | 8 | 32 | 0 | 42 | 0 | 10 | 37 |
| `RolloutValidationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RomarkRbxAnalyticsService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RomarkService` | 23 | 8 | 15 | 0 | 43 | 0 | 11 | 37 |
| `RootImportData` | 52 | 37 | 15 | 0 | 45 | 0 | 12 | 40 |
| `RopeConstraint` | 38 | 23 | 15 | 0 | 44 | 0 | 10 | 37 |
| `Rotate` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RotateP` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RotateV` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RotationCurve` | 25 | 9 | 16 | 0 | 49 | 0 | 10 | 37 |
| `RtMessagingService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `RunService` | 26 | 10 | 16 | 0 | 76 | 0 | 20 | 64 |
| `RunningAverageItemDouble` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 39 |
| `RunningAverageItemInt` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 39 |
| `RunningAverageTimeIntervalItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 39 |
| `RuntimeContentService` | 23 | 8 | 15 | 0 | 42 | 0 | 13 | 37 |
| `RuntimeScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SafetyService` | 24 | 8 | 16 | 0 | 56 | 0 | 13 | 51 |
| `SceneAnalysisService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 37 |
| `SceneSnapshot` | 2 | 2 | 0 | 0 | 6 | 0 | 1 | 6 |
| `ScreenGui` | 52 | 28 | 24 | 0 | 44 | 0 | 11 | 37 |
| `ScreenshotCapture` | 8 | 7 | 1 | 0 | 3 | 0 | 1 | 3 |
| `ScreenshotHud` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Script` | 35 | 12 | 22 | 1 | 43 | 0 | 10 | 38 |
| `ScriptBuilder` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ScriptChangeService` | 23 | 8 | 15 | 0 | 42 | 0 | 15 | 37 |
| `ScriptCloneWatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ScriptCloneWatcherHelper` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ScriptCommitService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ScriptContext` | 24 | 8 | 16 | 0 | 50 | 0 | 12 | 43 |
| `ScriptDebugger` | 29 | 12 | 17 | 0 | 54 | 0 | 16 | 37 |
| `ScriptDebuggerService` | 23 | 8 | 15 | 0 | 52 | 1 | 11 | 48 |
| `ScriptDiagnosticsService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 41 |
| `ScriptDocument` | 23 | 8 | 15 | 0 | 64 | 0 | 12 | 59 |
| `ScriptEditorService` | 23 | 8 | 15 | 0 | 62 | 0 | 14 | 57 |
| `ScriptProfilerService` | 23 | 8 | 15 | 0 | 50 | 0 | 13 | 45 |
| `ScriptRegistrationService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `ScriptRuntime` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ScriptScannerService` | 23 | 8 | 15 | 0 | 42 | 0 | 14 | 37 |
| `ScriptService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `ScrollingFrame` | 106 | 69 | 37 | 0 | 53 | 0 | 29 | 43 |
| `Seat` | 109 | 82 | 27 | 0 | 78 | 0 | 18 | 57 |
| `Selection` | 29 | 9 | 20 | 0 | 48 | 0 | 12 | 44 |
| `SelectionBox` | 33 | 17 | 16 | 0 | 42 | 0 | 10 | 37 |
| `SelectionHighlightManager` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SelectionLasso` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SelectionPartLasso` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SelectionPointLasso` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SelectionSphere` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SelfViewConfiguration` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SensorBase` | 24 | 9 | 15 | 0 | 43 | 0 | 11 | 37 |
| `SerializationService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 37 |
| `ServerReplicator` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `ServerScriptService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `ServerStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ServiceProvider` | 23 | 8 | 15 | 0 | 46 | 0 | 14 | 41 |
| `ServiceVisibilityService` | 25 | 8 | 17 | 0 | 43 | 0 | 11 | 38 |
| `SessionCheckService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SessionService` | 23 | 8 | 15 | 0 | 60 | 0 | 11 | 55 |
| `SessionStorage` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SharedTableRegistry` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 37 |
| `Shirt` | 30 | 11 | 19 | 0 | 42 | 0 | 10 | 37 |
| `ShirtGraphic` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SkateboardController` | 25 | 10 | 15 | 0 | 47 | 0 | 12 | 39 |
| `SkateboardPlatform` | 113 | 85 | 28 | 0 | 78 | 0 | 23 | 57 |
| `Skin` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Sky` | 44 | 29 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SlidingBallConstraint` | 44 | 29 | 15 | 0 | 44 | 0 | 10 | 37 |
| `SlimAnimationDataEntity` | 32 | 8 | 24 | 0 | 42 | 0 | 10 | 37 |
| `SlimAnimationReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SlimContentProvider` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `SlimDebugSettings` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `SlimReplicationService` | 23 | 8 | 15 | 0 | 42 | 0 | 11 | 37 |
| `SlimService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Smoke` | 30 | 15 | 15 | 0 | 43 | 0 | 10 | 38 |
| `SmoothVoxelsUpgraderService` | 23 | 8 | 15 | 0 | 44 | 0 | 11 | 39 |
| `Snap` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SocialService` | 23 | 8 | 15 | 0 | 67 | 1 | 25 | 46 |
| `SolidModelContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Sound` | 56 | 34 | 22 | 0 | 52 | 0 | 22 | 47 |
| `SoundEffect` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SoundGroup` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SoundService` | 40 | 22 | 18 | 0 | 69 | 0 | 20 | 62 |
| `SoundShimService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Sparkles` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 38 |
| `SpawnLocation` | 112 | 85 | 27 | 0 | 77 | 0 | 16 | 57 |
| `SpawnerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SpecialMesh` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SphereHandleAdornment` | 37 | 21 | 16 | 0 | 42 | 0 | 14 | 37 |
| `SpotLight` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SpringConstraint` | 40 | 25 | 15 | 0 | 44 | 0 | 10 | 37 |
| `StackFrame` | 32 | 8 | 24 | 0 | 42 | 0 | 10 | 37 |
| `StandalonePluginScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StandardPages` | 24 | 9 | 15 | 0 | 44 | 0 | 10 | 37 |
| `StandardQueue` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 37 |
| `StartPageService` | 23 | 8 | 15 | 0 | 59 | 0 | 13 | 54 |
| `StarterCharacterScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StarterGear` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StarterGui` | 33 | 12 | 21 | 0 | 50 | 0 | 11 | 44 |
| `StarterPack` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StarterPlayer` | 57 | 33 | 24 | 0 | 45 | 0 | 10 | 38 |
| `StarterPlayerScripts` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StartupMessageService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `StateMachineDefinition` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `StateMachineTransitionDefinition` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Stats` | 47 | 32 | 15 | 0 | 53 | 0 | 10 | 48 |
| `StatsItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 39 |
| `Status` | 41 | 13 | 28 | 0 | 65 | 0 | 10 | 49 |
| `StopWatchReporter` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `StringValue` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `Studio` | 234 | 9 | 225 | 0 | 43 | 0 | 11 | 38 |
| `StudioActionOverride` | 5 | 2 | 3 | 0 | 4 | 0 | 2 | 4 |
| `StudioAssetService` | 23 | 8 | 15 | 0 | 56 | 0 | 15 | 51 |
| `StudioAttachment` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StudioCallout` | 29 | 8 | 21 | 0 | 43 | 0 | 10 | 38 |
| `StudioCameraService` | 27 | 8 | 19 | 0 | 45 | 0 | 16 | 40 |
| `StudioCaptureService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 42 |
| `StudioData` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `StudioDeviceEmulatorService` | 23 | 8 | 15 | 0 | 48 | 0 | 12 | 43 |
| `StudioDeviceSimulatorService` | 23 | 8 | 15 | 0 | 60 | 0 | 11 | 53 |
| `StudioObjectBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StudioPublishService` | 24 | 8 | 16 | 0 | 53 | 0 | 15 | 48 |
| `StudioScreenshotCapture` | 29 | 8 | 21 | 0 | 45 | 0 | 10 | 40 |
| `StudioScriptDebugEventListener` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StudioSdkService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `StudioService` | 37 | 16 | 21 | 0 | 68 | 0 | 20 | 63 |
| `StudioTestService` | 24 | 8 | 16 | 0 | 50 | 0 | 10 | 40 |
| `StudioTheme` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `StudioUserService` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `StudioWidget` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 40 |
| `StudioWidgetsService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 44 |
| `StyleBase` | 23 | 8 | 15 | 0 | 45 | 0 | 11 | 37 |
| `StyleDerive` | 26 | 10 | 16 | 0 | 42 | 0 | 10 | 37 |
| `StyleLink` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `StyleQuery` | 32 | 9 | 23 | 0 | 46 | 0 | 10 | 41 |
| `StyleRule` | 29 | 11 | 18 | 0 | 56 | 0 | 12 | 46 |
| `StyleSheet` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 42 |
| `StylingService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 42 |
| `SunRaysEffect` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SurfaceAppearance` | 40 | 19 | 21 | 0 | 42 | 0 | 10 | 37 |
| `SurfaceGui` | 60 | 36 | 24 | 0 | 44 | 0 | 11 | 37 |
| `SurfaceGuiBase` | 48 | 26 | 22 | 0 | 44 | 0 | 11 | 37 |
| `SurfaceLight` | 30 | 15 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SurfaceSelection` | 29 | 14 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SwimController` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SyncScriptBuilder` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `SystemThemeService` | 23 | 8 | 15 | 0 | 48 | 0 | 11 | 43 |
| `TaskScheduler` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Team` | 28 | 12 | 16 | 0 | 43 | 0 | 12 | 37 |
| `TeamCreateData` | 24 | 8 | 16 | 0 | 42 | 0 | 10 | 37 |
| `TeamCreatePublishService` | 23 | 8 | 15 | 0 | 42 | 0 | 13 | 37 |
| `TeamCreateService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 38 |
| `Teams` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 38 |
| `TelemetryService` | 23 | 8 | 15 | 0 | 47 | 0 | 10 | 42 |
| `TeleportAsyncResult` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TeleportOptions` | 29 | 14 | 15 | 0 | 44 | 0 | 10 | 39 |
| `TeleportService` | 24 | 9 | 15 | 0 | 68 | 0 | 18 | 56 |
| `TemporaryCageMeshProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TemporaryScriptService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Terrain` | 124 | 86 | 38 | 0 | 135 | 0 | 17 | 100 |
| `TerrainDetail` | 39 | 13 | 26 | 0 | 42 | 0 | 10 | 37 |
| `TerrainIterateOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 3 |
| `TerrainModifyOperation` | 2 | 2 | 0 | 0 | 4 | 0 | 2 | 3 |
| `TerrainReadOperation` | 2 | 2 | 0 | 0 | 3 | 0 | 2 | 3 |
| `TerrainRegion` | 29 | 10 | 19 | 0 | 46 | 0 | 10 | 41 |
| `TerrainWriteOperation` | 2 | 2 | 0 | 0 | 5 | 0 | 1 | 3 |
| `TestCase` | 6 | 6 | 0 | 0 | 11 | 0 | 1 | 3 |
| `TestCoordinatorService` | 23 | 8 | 15 | 0 | 48 | 0 | 10 | 37 |
| `TestExecutionContext` | 2 | 2 | 0 | 0 | 4 | 0 | 1 | 3 |
| `TestFailure` | 6 | 6 | 0 | 0 | 6 | 0 | 1 | 3 |
| `TestResult` | 11 | 11 | 0 | 0 | 5 | 0 | 1 | 3 |
| `TestRunResult` | 9 | 9 | 0 | 0 | 4 | 0 | 1 | 3 |
| `TestService` | 37 | 22 | 15 | 0 | 83 | 0 | 13 | 46 |
| `TestSuite` | 4 | 4 | 0 | 0 | 5 | 0 | 1 | 3 |
| `TextBox` | 124 | 82 | 42 | 0 | 53 | 0 | 32 | 45 |
| `TextBoxService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TextButton` | 120 | 81 | 39 | 0 | 49 | 0 | 37 | 41 |
| `TextChannel` | 26 | 10 | 16 | 0 | 49 | 2 | 11 | 44 |
| `TextChannelWindow` | 84 | 53 | 31 | 0 | 48 | 0 | 29 | 40 |
| `TextChatCommand` | 29 | 14 | 15 | 0 | 42 | 0 | 11 | 37 |
| `TextChatConfigurations` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TextChatMessage` | 48 | 19 | 29 | 0 | 42 | 0 | 10 | 37 |
| `TextChatMessageProperties` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TextChatService` | 32 | 12 | 20 | 0 | 66 | 3 | 40 | 61 |
| `TextDocument` | 24 | 9 | 15 | 0 | 43 | 0 | 10 | 37 |
| `TextFilterResult` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 37 |
| `TextFilterTranslatedResult` | 25 | 10 | 15 | 0 | 44 | 0 | 10 | 37 |
| `TextGenerator` | 27 | 12 | 15 | 0 | 43 | 0 | 10 | 37 |
| `TextLabel` | 108 | 75 | 33 | 0 | 49 | 0 | 29 | 41 |
| `TextService` | 23 | 8 | 15 | 0 | 50 | 0 | 10 | 42 |
| `TextSource` | 28 | 10 | 18 | 0 | 42 | 0 | 10 | 37 |
| `Texture` | 56 | 37 | 19 | 0 | 42 | 0 | 10 | 37 |
| `TextureGenerationPartGroup` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `TextureGenerationService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 42 |
| `TextureGenerationUnwrappingRequest` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `ThirdPartyUserService` | 26 | 8 | 18 | 0 | 49 | 0 | 11 | 44 |
| `ThreadState` | 27 | 8 | 19 | 0 | 43 | 0 | 10 | 38 |
| `TimerService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ToastNotificationService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `Tool` | 53 | 25 | 28 | 0 | 67 | 0 | 15 | 51 |
| `Torque` | 31 | 16 | 15 | 0 | 44 | 0 | 10 | 37 |
| `TorsionSpringConstraint` | 39 | 24 | 15 | 0 | 44 | 0 | 10 | 37 |
| `TotalCountTimeIntervalItem` | 24 | 8 | 16 | 0 | 44 | 0 | 10 | 39 |
| `TouchInputService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TouchTransmitter` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TraceRouteService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TracerService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 39 |
| `TrackerLodController` | 27 | 12 | 15 | 0 | 46 | 0 | 11 | 41 |
| `TrackerStreamAnimation` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Trail` | 41 | 26 | 15 | 0 | 43 | 0 | 11 | 38 |
| `Translator` | 24 | 9 | 15 | 0 | 45 | 0 | 10 | 38 |
| `TremoloSoundEffect` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `TriangleMeshPart` | 117 | 81 | 36 | 0 | 77 | 0 | 16 | 57 |
| `TrussPart` | 104 | 78 | 26 | 0 | 77 | 0 | 16 | 57 |
| `TutorialService` | 23 | 8 | 15 | 0 | 49 | 0 | 10 | 44 |
| `Tween` | 26 | 11 | 15 | 0 | 45 | 0 | 11 | 37 |
| `TweenBase` | 24 | 9 | 15 | 0 | 45 | 0 | 11 | 37 |
| `TweenService` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 40 |
| `UGCAvatarService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UGCValidationService` | 23 | 8 | 15 | 0 | 109 | 0 | 10 | 104 |
| `UIAspectRatioConstraint` | 26 | 11 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIBlur` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIComponent` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIConstraint` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UICorner` | 28 | 13 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIDragDetector` | 46 | 31 | 15 | 0 | 46 | 0 | 13 | 37 |
| `UIDragDetectorService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIFlexItem` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIGradient` | 31 | 16 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIGridLayout` | 34 | 19 | 15 | 0 | 44 | 0 | 10 | 37 |
| `UIGridStyleLayout` | 28 | 13 | 15 | 0 | 44 | 0 | 10 | 37 |
| `UILayout` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIListLayout` | 35 | 18 | 17 | 0 | 44 | 0 | 10 | 37 |
| `UIPadding` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIPageLayout` | 38 | 23 | 15 | 0 | 48 | 0 | 13 | 37 |
| `UIScale` | 24 | 9 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIShadow` | 33 | 18 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UISizeConstraint` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UIStroke` | 33 | 18 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UITableLayout` | 32 | 17 | 15 | 0 | 44 | 0 | 10 | 37 |
| `UITextSizeConstraint` | 25 | 10 | 15 | 0 | 42 | 0 | 10 | 37 |
| `UnionOperation` | 135 | 85 | 50 | 0 | 78 | 0 | 16 | 57 |
| `UniqueIdLookupService` | 23 | 8 | 15 | 0 | 45 | 0 | 10 | 39 |
| `UniversalConstraint` | 33 | 18 | 15 | 0 | 44 | 0 | 10 | 37 |
| `UnreliableRemoteEvent` | 23 | 8 | 15 | 0 | 45 | 0 | 13 | 40 |
| `UnvalidatedAssetService` | 24 | 8 | 16 | 0 | 45 | 0 | 10 | 40 |
| `UserGameSettings` | 99 | 21 | 78 | 0 | 53 | 0 | 13 | 41 |
| `UserInputService` | 49 | 26 | 23 | 0 | 73 | 0 | 38 | 62 |
| `UserService` | 23 | 8 | 15 | 0 | 44 | 0 | 10 | 38 |
| `UserSettings` | 23 | 8 | 15 | 0 | 49 | 0 | 14 | 42 |
| `UserStorageService` | 23 | 8 | 15 | 0 | 46 | 0 | 12 | 41 |
| `VRService` | 41 | 16 | 25 | 0 | 50 | 0 | 15 | 40 |
| `VRStatusService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ValueBase` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `ValueCurve` | 26 | 10 | 16 | 0 | 50 | 0 | 10 | 37 |
| `Vector3Curve` | 23 | 8 | 15 | 0 | 46 | 0 | 10 | 37 |
| `Vector3Value` | 24 | 9 | 15 | 0 | 42 | 0 | 11 | 37 |
| `VectorForce` | 32 | 17 | 15 | 0 | 44 | 0 | 10 | 37 |
| `VehicleController` | 23 | 8 | 15 | 0 | 47 | 0 | 11 | 39 |
| `VehicleSeat` | 114 | 88 | 26 | 0 | 78 | 0 | 18 | 57 |
| `VelocityMotor` | 34 | 19 | 15 | 0 | 42 | 0 | 10 | 37 |
| `VersionControlService` | 25 | 8 | 17 | 0 | 42 | 0 | 20 | 37 |
| `VideoCapture` | 10 | 8 | 2 | 0 | 3 | 0 | 1 | 3 |
| `VideoCaptureService` | 25 | 8 | 17 | 0 | 45 | 0 | 14 | 39 |
| `VideoDeviceInput` | 27 | 12 | 15 | 0 | 42 | 0 | 10 | 37 |
| `VideoDisplay` | 86 | 56 | 30 | 0 | 51 | 0 | 30 | 43 |
| `VideoFrame` | 96 | 64 | 32 | 0 | 51 | 0 | 37 | 41 |
| `VideoPlayer` | 38 | 20 | 18 | 0 | 50 | 0 | 14 | 41 |
| `VideoSampler` | 4 | 4 | 0 | 0 | 4 | 0 | 1 | 3 |
| `VideoScreenCaptureService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `VideoService` | 23 | 8 | 15 | 0 | 44 | 0 | 12 | 38 |
| `ViewportCamera` | 44 | 27 | 17 | 0 | 62 | 0 | 12 | 46 |
| `ViewportFrame` | 88 | 55 | 33 | 0 | 49 | 0 | 29 | 41 |
| `VirtualFileSystem` | 23 | 8 | 15 | 0 | 54 | 0 | 10 | 49 |
| `VirtualInput` | 3 | 3 | 0 | 0 | 10 | 0 | 1 | 3 |
| `VirtualInputManager` | 24 | 8 | 16 | 0 | 67 | 0 | 12 | 62 |
| `VirtualUser` | 23 | 8 | 15 | 0 | 55 | 0 | 10 | 50 |
| `VisibilityCheckDispatcher` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `Visit` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `VisualizationMode` | 26 | 8 | 18 | 0 | 42 | 0 | 10 | 37 |
| `VisualizationModeCategory` | 25 | 8 | 17 | 0 | 42 | 0 | 10 | 37 |
| `VisualizationModeService` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `VoiceChatInternal` | 24 | 9 | 15 | 0 | 68 | 0 | 15 | 48 |
| `VoiceChatService` | 33 | 11 | 22 | 0 | 60 | 0 | 54 | 54 |
| `VoxelBuffer` | 2 | 2 | 0 | 0 | 11 | 0 | 1 | 11 |
| `WebSocketClient` | 24 | 9 | 15 | 0 | 44 | 0 | 13 | 37 |
| `WebSocketService` | 23 | 8 | 15 | 0 | 43 | 0 | 10 | 37 |
| `WebStreamClient` | 3 | 3 | 0 | 0 | 5 | 0 | 5 | 3 |
| `WebViewService` | 23 | 8 | 15 | 0 | 47 | 0 | 12 | 42 |
| `WedgePart` | 106 | 79 | 27 | 0 | 77 | 0 | 16 | 57 |
| `Weld` | 31 | 15 | 16 | 0 | 42 | 0 | 10 | 37 |
| `WeldConstraint` | 32 | 12 | 20 | 0 | 42 | 0 | 10 | 37 |
| `WindowProtocolService` | 23 | 8 | 15 | 0 | 58 | 0 | 11 | 53 |
| `Wire` | 28 | 13 | 15 | 0 | 43 | 0 | 10 | 38 |
| `WireframeHandleAdornment` | 36 | 20 | 16 | 0 | 47 | 0 | 14 | 37 |
| `Workspace` | 120 | 40 | 80 | 0 | 119 | 0 | 13 | 85 |
| `WorkspaceAnnotation` | 36 | 8 | 28 | 0 | 47 | 0 | 12 | 42 |
| `WorldModel` | 49 | 14 | 35 | 0 | 103 | 0 | 11 | 72 |
| `WorldRoot` | 48 | 13 | 35 | 0 | 103 | 0 | 11 | 72 |
| `WrapContentProvider` | 23 | 8 | 15 | 0 | 42 | 0 | 10 | 37 |
| `WrapDeformer` | 36 | 14 | 22 | 0 | 51 | 0 | 11 | 43 |
| `WrapLayer` | 56 | 28 | 28 | 0 | 48 | 0 | 11 | 43 |
| `WrapTarget` | 39 | 15 | 24 | 0 | 50 | 0 | 11 | 43 |
| `WrapTextureTransfer` | 26 | 11 | 15 | 0 | 43 | 0 | 10 | 37 |

<!-- END GENERATED COVERAGE -->
