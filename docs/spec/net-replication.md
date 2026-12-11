# Client/server replication

Behavioural specification for replication as scripts observe it: what crosses the
client-server boundary, in which direction, in what order, and what the remote
event, remote function, streaming and network-ownership APIs promise. It
describes only observable behaviour and the contract between `rbx-net`, the DOM
and the script host. The wire format is deliberately not described here.

## 1. Scope

This spec covers:

- the replication model: server authority, the always-on filtering rule, one
  replica per server instance per client, and the meaning of "replicated scope";
- what moves server to client and client to server, including client-only
  instances, local overrides, and the hidden `Workspace.FilteringEnabled`
  property;
- instance creation, parenting, removal, destruction and re-entry, and the
  ordering and atomicity guarantees for those operations;
- property, attribute and tag replication, including `NotReplicated` and the
  difference between the ordinary property path and specialised channels;
- `RemoteEvent` and `UnreliableRemoteEvent`: method direction rules, delivery
  and ordering promises, missing-handler queues, throttling and size limits;
- `RemoteFunction`: invocation direction rules, callback assignment, yield
  semantics, error propagation, disconnect behaviour, queues and ordering;
- the argument serialisation rules scripts can observe: which values cross,
  which become `nil`, table copying and key conversion, cycles, and size limits;
- physics network ownership of `BasePart` assemblies and how owned physics state
  reaches other peers;
- `StreamingEnabled` basics: what streams, stream-out and re-stream, model
  streaming modes, replication foci, and `PersistentLoaded`;
- the `Player` join and leave lifecycle on the server and on each client,
  including `PlayerAdded`, `CharacterAdded`, `PlayerRemoving` and
  `CharacterRemoving`;
- what `ReplicatedStorage`, `ReplicatedFirst`, `ServerStorage`,
  `ServerScriptService` and the player containers imply for scripts;
- the observable place of the server-authority prediction model in the
  replication direction table.

Out of scope:

- the wire protocol, packet layout, encoding, compression, delta encoding,
  reliability implementation and transport congestion control; a later spec owns
  those;
- exact bandwidth accounting and the internal scheduler of the network layer
  beyond the receive and send points defined in `docs/spec/frame-pipeline.md`;
- chat, asset/content delivery, animation replication, audio replication and
  `ContentProvider` preloading;
- the physics solver, character movement, input handling, and the mathematics
  of prediction, rollback and resimulation under server authority;
- cross-server messaging (`MessagingService`), `DataStore`, teleporting and
  matchmaking;
- Studio-only playtest networking and the Network Simulation settings;
- anti-cheat policy beyond the authority rules in this document;
- plugin, command-bar and Studio-editing replication.

## 2. Sources

The specification was written from public documentation, the open-source Luau
project and public observations. No decompiled or disassembled output was used.

### 2.1 Documentation

Snapshot: creator-docs pages fetched on 2026-12-10, the same date used by the
other specs in this directory. `last_updated` on the pages below is 2026-12-10.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, *Client-server runtime*: <https://create.roblox.com/docs/projects/client-server> | Server authority, replication of data and physics, network ownership overview |
| S2 | Roblox Creator Hub, *Data model*: <https://create.roblox.com/docs/projects/data-model> | Containers, `ReplicatedFirst`, `ReplicatedStorage`, server-only containers, player containers and loading order |
| S3 | Roblox Creator Hub, *Properties and attributes*, "Replication order": <https://create.roblox.com/docs/scripting/attributes> | Join loading order, the lack of a global replication order, same-type ordering, `DataModel.Loaded` position |
| S4 | Roblox Creator Hub, *Remote events and callbacks*: <https://create.roblox.com/docs/scripting/events/remote> | Remote method direction, delivery guarantees, ordering, missing-handler queues, argument limitations, table copying, metatables, non-replicated instances, throttling |
| S5 | Roblox Creator Hub, `RemoteEvent` class reference: <https://create.roblox.com/docs/reference/engine/classes/RemoteEvent> | Method/event signatures, side restrictions, ~500 requests-per-second throttle, parameter limitations, invocation-discarded log |
| S6 | Roblox Creator Hub, `UnreliableRemoteEvent` class reference: <https://create.roblox.com/docs/reference/engine/classes/UnreliableRemoteEvent> | No delivery or ordering guarantee, 1000-byte payload drop, throttling, missing-handler behaviour |
| S7 | Roblox Creator Hub, `RemoteFunction` class reference: <https://create.roblox.com/docs/reference/engine/classes/RemoteFunction> | `InvokeServer`/`InvokeClient`, callbacks, yielding, error and disconnect risks, streaming caveat |
| S8 | Roblox Creator Hub, `Instance.Parent`: <https://create.roblox.com/docs/reference/engine/classes/Instance#Parent> | Server objects replicate only after being parented to something replicated; recommendation to set `Parent` last |
| S9 | Roblox Creator Hub, `Players` class reference: <https://create.roblox.com/docs/reference/engine/classes/Players> | `LocalPlayer`, `CharacterAutoLoads`, `PlayerAdded`, `PlayerRemoving` signatures and ordering relative to `ChildRemoved` |
| S10 | Roblox Creator Hub, `Player` class reference: <https://create.roblox.com/docs/reference/engine/classes/Player> | `Character`, `CharacterAdded`, `CharacterAppearanceLoaded`, `CharacterRemoving`, `ReplicationFocus`, `GameplayPaused`, `LoadCharacterAsync` |
| S11 | Roblox Creator Hub, `Workspace` class reference: <https://create.roblox.com/docs/reference/engine/classes/Workspace> | Streaming properties and defaults, `PersistentLoaded`, discontinued `FilteringEnabled` |
| S12 | Roblox Creator Hub, *Instance streaming*: <https://create.roblox.com/docs/workspace/streaming> | Scope, stream in/out, model streaming modes, replication focus, predictive streaming, physics and streaming |
| S13 | Roblox Creator Hub, *Network ownership*: <https://create.roblox.com/docs/physics/network-ownership> | Automatic and manual ownership, assemblies and mechanisms, anchored parts, character ownership, `Touched` security |
| S14 | Roblox Creator Hub, `BasePart` class reference: <https://create.roblox.com/docs/reference/engine/classes/BasePart> | Anchored ownership rule, `CanSetNetworkOwnership`, `GetNetworkOwner`, `GetNetworkOwnershipAuto`, `SetNetworkOwner`, `SetNetworkOwnershipAuto` |
| S15 | Roblox Creator Hub, `ReplicatedFirst`: <https://create.roblox.com/docs/reference/engine/classes/ReplicatedFirst> | Earliest replication, `RemoveDefaultLoadingScreen`, `WaitForChild` in early scripts |
| S16 | Roblox Creator Hub, `ReplicatedStorage`: <https://create.roblox.com/docs/reference/engine/classes/ReplicatedStorage> | Shared container behaviour, local-only client changes, scripts not running there by default |
| S17 | Roblox Creator Hub, `ServerStorage`: <https://create.roblox.com/docs/reference/engine/classes/ServerStorage> | Never replicated, scripts do not run inside, server-only templates |
| S18 | Roblox Creator Hub, `ServerScriptService`: <https://create.roblox.com/docs/reference/engine/classes/ServerScriptService> | Server scripts run here, never replicated, secure server logic |
| S19 | Roblox Creator Hub, `DataModel`: <https://create.roblox.com/docs/reference/engine/classes/DataModel> | `Loaded` and `IsLoaded` are client-only and wait for initial instances |
| S20 | Roblox Creator Hub, `RunService`: <https://create.roblox.com/docs/reference/engine/classes/RunService> | `IsClient`/`IsServer` context rules |
| S21 | Roblox Creator Hub, *Server authority model*: <https://create.roblox.com/docs/projects/server-authority> | Server-authority setup, prediction, rollback, input actions, attribute limits, remote/property ordering warning, no client network ownership |
| S22 | Roblox Creator Hub, *Assemblies*: <https://create.roblox.com/docs/physics/assemblies> | Assembly and mechanism definitions, root part, anchored-assembly behaviour |

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041` (2026-12-08) | Member names and signatures of the remote classes, `Player`/`Players` lifecycle members, `BasePart` network-ownership methods, `Workspace` streaming properties, `ModelStreamingMode`, `ModelStreamingBehavior`, `StreamingIntegrityMode`, `StreamOutBehavior`, `PlayerExitReason` and `PredictionMode` enum values, and the `NotReplicated`/`NotScriptable`/`Hidden` tags quoted below |

Only the allowed tracker files were consulted. No tracker assets, scripts or
other directories were used. The tag tables are functional facts; no description
text was copied.

### 2.3 Public observations

Used only where the official reference is silent, ambiguous, inconsistent, or
known to describe older engine behaviour. They are not treated as guarantees
beyond the decisions recorded in this document.

| Key | Observation |
|:---:|:------------|
| C1 | 2019 report that a `LocalScript` starts after the local `Player` is created, so `PlayerAdded` does not reliably fire for the local player in ordinary client scripts: <https://devforum.roblox.com/t/playeradded-event-not-firing-from-the-client/243683> |
| C2 | 2025 discussion of whether `Players.LocalPlayer` is guaranteed before `ReplicatedFirst` scripts run, quoting an old warning and conflicting staff statements; no current public guarantee: <https://devforum.roblox.com/t/still-need-to-wait-for-localplayer-in-replicatedfirst/3750399> |
| C3 | Community reports that the whole Network Ownership API is server-only and that `GetNetworkOwner() == nil` means the server: <https://devforum.roblox.com/t/question-regarding-setnetworkowner/2909901>, <https://devforum.roblox.com/t/network-ownership-api-can-only-be-called-from-the-server-error-in-localscript/784941> |
| C4 | Community reports of the anchored and welded-to-anchored network ownership error: <https://devforum.roblox.com/t/network-ownership-api-cannot-be-called-on-anchored-parts-or-parts-welded-to-anchored-parts/2269379> |
| C5 | Community reports that cyclic tables raise "tables cannot be cyclic" on remote traffic in live games, while Studio has historically been more permissive: <https://devforum.roblox.com/t/cyclic-tables-permitted-in-studio-but-not-online/291373>, <https://devforum.roblox.com/t/tables-cannot-be-cyclic-error/1324803> |
| C6 | 2025 report that a server-created instance sent through a remote can arrive as `nil` when it has not replicated to that client yet, even after the `RemoteEvent` message arrives: <https://devforum.roblox.com/t/problem-of-instance-not-replicated-to-client-yet-due-to-racing-conditions/3538381> |
| C7 | 2022 staff announcement of `Destroy()` replication: destroy sets replicate as a set, `Destroying` fires on the client, client-local children are not destroyed, and the destroy reaches every client the instance was ever replicated to: <https://devforum.roblox.com/t/destroy-can-now-replicate-to-clients/1694890> |
| C8 | 2023 staff announcement that a leaving player's `Player` and a despawning character are destroyed on the server after `PlayerRemoving`/`CharacterRemoving` handlers have run, and that the destroy is deferred: <https://devforum.roblox.com/t/new-player-and-character-destroy-behavior/2711317> |
| C9 | Community reports that `PlayerRemoving` can fire before `CharacterRemoving` when a player leaves: <https://devforum.roblox.com/t/playerremoving-executes-before-characterremoving/650149>, <https://devforum.roblox.com/t/what-fires-first-characterremoving-or-playerremoving/946326> |
| C10 | 2021 deprecation discussion confirming that pre-filtering mode replicated client property and instance changes to the server, and that modern filtering never does: <https://devforum.roblox.com/t/filteringenabled-property-is-being-deprecated/1203582> |
| C11 | 2023 staff announcement of the streaming model modes and `PersistentLoaded`: `PersistentLoaded` fires on server and client (normally before the player's character loads), `ModelStreamingMode` and the persistent-player methods are server-side only, and persistent models are sent after experience loading: <https://devforum.roblox.com/t/new-improvements-to-streaming-enabled/2185535> |

### 2.4 Cross-references inside this repository

| Key | File |
|:---:|------|
| R1 | `docs/spec/frame-pipeline.md`: the receive point before `PreAnimation`, the send point after `Heartbeat`, and signal resumption points |
| R2 | `docs/spec/dom-instance.md`: identity, parenting, `Destroy`, `ChildAdded`/`ChildRemoved`/`Destroying` order, attributes, tags and `NotReplicated` semantics |
| R3 | `docs/spec/script-host.md`: client and server script contexts, signal dispatch, the deferred queue and `task` scheduling |
| R4 | `docs/spec/reflection.md`: class and property metadata, `NotReplicated`, `NotScriptable` and class tags |
| R5 | `docs/spec/formats-binary.md`, `docs/spec/formats-xml.md`: the saved form of `Parent`, attributes, tags and script properties |

Where this document says **Decision**, the public sources do not define the
behaviour, contradict themselves, or describe only the original engine's
current implementation. The decision is the canonical rustblox behaviour.
Section 5 lists the alternatives and the unresolved questions.

## 3. Behaviour

### 3.1 Terms

- **Server** and **client**: the two runtime roles. One place run has exactly one
  server context and one client context per connected player [R3].
- **Peer**: either the server or one client.
- **Authoritative instance**: an instance in the server's data model.
- **Replica**: the object in a client's data model that represents one
  authoritative instance. A client has at most one replica per authoritative
  instance for the lifetime of that instance.
- **Client-only instance**: an instance created by a client, or an instance
  under a client-only container, that has no authoritative counterpart. It is
  never visible to the server or to other clients.
- **Replicated scope**: the set of authoritative instances a given client is
  allowed to know about. It is defined in 3.3.
- **Receive phase** and **send phase**: the scheduler points defined in R1. The
  receive phase runs at the start of a frame before `PreAnimation`; the send
  phase runs after `Heartbeat`. Received replication is applied in the receive
  phase; outbound changes are offered to the transport in the send phase.
- **Remote stream**: the ordered sequence of reliable remote event and remote
  function messages in one direction on one connection. It is separate from the
  instance/property replication stream (3.7.4).
- **Instance/property stream**: the ordered sequence of creation, parenting,
  property, attribute, tag, removal and destruction records for one client.

### 3.2 Authority and directions

The server is the sole authority for the game state. A client's data model is a
replica plus client-only objects; a client never creates, parents, renames or
destroys anything that the server is obliged to accept [S1][S2].

**Decision.** There is no non-filtering mode. `Workspace.FilteringEnabled` is
deprecated, hidden, `NotReplicated`, read-only to scripts, and reports `true`;
assigning it raises an error because the write security is plugin-only
[T1][S11]. A place file whose stored `FilteringEnabled` is `false` loads and
behaves as `true`; the pre-filtering model is not implemented. [C10]

The direction table is normative:

| Data | Server → client | Client → server |
|:-----|:----------------|:----------------|
| Instance existence and `Parent` | Yes, for instances in the client's replicated scope | No |
| Ordinary properties | Yes, when not `NotReplicated` | No |
| Specialised property channels (`BasePart` transform/visual state, script start state) | Yes, through that subsystem's path | Only physics state for assemblies the client owns |
| `Name` | Yes | No |
| Attributes | Yes | Only on predicted instances in the server-authority model, through the simulation channel |
| Tags | Yes, as a complete set per instance | No |
| `Instance:Destroy()` | Yes, to every client the instance was ever replicated to | No |
| Remote event/function messages | Yes | Yes |
| Player list and `Player` lifecycle | Yes | The client's own connection state only |
| Character movement | Yes, from the client that owns the character | Yes |
| Physics transforms of a client-owned assembly | Yes, relayed by the server | Yes, from the owner |
| Player input | No | Yes (the input subsystem and server-authority input actions) |
| `Player.GameplayPaused` | No | Yes, when streaming pauses the player |
| Private server-side containers and services | Never | Never |

A client may modify its local replica freely. Those writes are local: they are
not sent to the server and not seen by other clients. They persist until the
server replicates a new value for the same property, attribute or tag, or until
the replica is removed or destroyed. The server does not "merge" values; its
next replicated write wins [S2][S16].

A client may also create instances, including under `Workspace`. They are
client-only, render and simulate locally, and are not visible to the server or
other clients. They are exempt from streaming out unless parented under a
server-created instance [S12].

Under the server-authority prediction model, the server remains authoritative
and clients still do not gain general write access. Clients predict simulation
locally, send inputs, and reconcile predicted state with authoritative state by
rollback and resimulation; the prediction channel is not a script-writable
replication path [S21]. Section 3.15 covers the observable rules.

### 3.3 Replicated scope and eligibility

An authoritative instance is replicated to a client when all of these hold:

1. its class is not tagged `NotReplicated` [R4][T1];
2. its ancestor chain reaches a replicated root and does not pass through a
   non-replicated instance or container;
3. for a player-scoped container, the client is that container's player;
4. for a streamed `Workspace` subtree, the instance is currently streamed in
   (3.13).

Replicated roots include `Workspace`, `Lighting`, `SoundService`, the replicated
services generally, `ReplicatedStorage`, `ReplicatedFirst`, `Players`, and a
player's own `PlayerGui` and `Backpack`. `ServerStorage` and
`ServerScriptService` are server-only services: they do not exist in a client's
data model at all, so `GetService` on a client raises an error and
`FindService` returns `nil` [S2][S17][S18][T1].

**Decision.** Server-created descendants of a player's `PlayerGui` or `Backpack`
replicate only to that player. The same containers on other clients do not
contain those instances. `PlayerScripts` is `NotReplicated` and client-only; the
server cannot access its contents [S2][T1].

An authoritative instance outside replicated scope is invisible to the client
even if it exists on the server. This includes a newly created instance whose
`Parent` is still `nil`, an instance under `ServerStorage` or
`ServerScriptService`, and an instance whose parent chain is detached. When it
enters scope, it replicates with its current state [S8].

`Instance.Archivable` does not affect replication; it gates saving, `Clone` and
Studio copy operations only [R2].

### 3.4 Containers and what they imply

| Container | Client sees it | Replication rule | Script implications |
|:----------|:---------------|:-----------------|:--------------------|
| `Workspace` | Yes | Replicated; `StreamingEnabled` filters spatial content | World content; server-owned by default, client may own assemblies |
| `ReplicatedStorage` | Yes | Replicated to every client; never streamed | Shared modules, remotes and templates; client writes are local; `LocalScript`s do not run there by default, and server `Script`s need a non-legacy `RunContext` [S16] |
| `ReplicatedFirst` | Yes | Replicated before every other container on join; never streams; never replicates client to server | Loading screens and client bootstrap; its `LocalScript`s run as soon as the container arrives, before `DataModel.Loaded` [S2][S15] |
| `ServerStorage` | No | Never replicated | Server-only templates and large assets; scripts do not run while parented there; clone into `Workspace` when needed [S17] |
| `ServerScriptService` | No | Never replicated | Runs server `Script`s and server `ModuleScript`s; secure server logic [S18] |
| `Players` | Yes | Player objects replicate to every client | Lifecycle in 3.14 |
| `Player.PlayerGui` | Only the owner's | Player-scoped; contents are populated from `StarterGui` | Client GUI; server can add per-player objects; contents reset on respawn [S2] |
| `Player.Backpack` | Only the owner's | Player-scoped; populated from `StarterPack` | Per-player tools |
| `Player.PlayerScripts` | Only the owner's | `NotReplicated`; populated from `StarterPlayerScripts` | Client-only scripts copied after `DataModel.Loaded` [S2][T1] |
| `StarterGui`, `StarterPack`, `StarterPlayerScripts`, `StarterCharacterScripts` | Templates | Not replicated as a tree; the engine copies them into each player's containers at the documented points | Edits after a copy do not retroactively change existing copies |

**Decision.** `ReplicatedFirst` receives its initial pre-pass exactly once when
a client joins. Changes made to `ReplicatedFirst` later in the session follow
ordinary incremental replication, like `ReplicatedStorage`, and still never
flow back to the server. The phrase "replicated only once" in the data-model
reference is read as describing the pre-pass, not a freeze.

`ReplicatedFirst:RemoveDefaultLoadingScreen()` removes the default loading
screen immediately. If any object is placed in `ReplicatedFirst`, the default
screen is removed after a few seconds even without the call. Scripts that run
there and need objects from other services must `WaitForChild`, because those
services have not necessarily replicated yet [S15].

`ReplicatedStorage` and `ReplicatedFirst` are not streamed even when
`StreamingEnabled` is on; model streaming modes inside them have no effect
[S12].

A `RemoteEvent` or `RemoteFunction` is usable across the boundary only if both
peers have an instance for it. Parenting it to `ServerStorage`, or to a
container that the other side cannot see, does not create a receiver; messages
to it are discarded (3.8.5).

### 3.5 Instance replication

#### 3.5.1 Creation

When an authoritative instance enters a client's replicated scope, the server
sends a creation record carrying:

- the class name and a network identity;
- the replicable initial properties, attributes and tags;
- the parent placement (an existing in-scope instance, or a container root).

The client creates the replica, applies the initial state, and only then parents
it to the indicated parent. Consequently, a `ChildAdded` handler on the parent
observes the instance already parented and with its initial replicated state
already applied.

The server reads the instance's state when it serialises the creation record. A
property changed between that instant and delivery may be coalesced into the
record or delivered afterwards; the final server value is what the client ends
up with.

**Decision.** Creating and configuring a subtree before parenting it produces a
single creation record for the subtree. Creating an instance, parenting it, and
then setting properties produces a creation record followed by property records;
a client may observe the intermediate values. The public recommendation to set
`Parent` last is the efficient form, not a correctness requirement [S8]. This
is pinned by V1.

#### 3.5.2 Parenting and removal

A server-side change of `Parent` is replicated as a reparent operation. The
client applies the same reparent algorithm as a local `Parent` assignment, so
`ChildRemoved`, `ChildAdded`, `DescendantRemoving`, `DescendantAdded`,
`AncestryChanged`, `Changed("Parent")` and `GetPropertyChangedSignal("Parent")`
fire in the canonical order of R2.

When an instance leaves replicated scope because its parent is set to `nil` or
to a container the client cannot see, the client detaches the replica and its
whole subtree. The replicas are **not** destroyed: the replica object, its
connections and any client-local descendants remain alive, and the instance can
re-enter scope later.

**Decision.** Re-entry reuses the same replica object. The server re-sends the
instance's properties, attributes and tags on re-entry, overwriting any local
changes made while the instance was detached; the client does not create a new
object. A Luau reference to the replica remains valid across detach/re-entry,
which is also the documented streaming behaviour [S12]. V19 pins this.

When an authoritative instance is destroyed with `Destroy()`, the server
replicates a destroy record. On the client, every instance in the destroy set
first receives `Destroying`, then has its `Parent` locked and set to `nil`, and
its connections are disconnected, exactly as R2 describes for a local
`Destroy()`. The destroy set is the set of instances the server's `Destroy()`
recursively reached. Client-local children of a destroyed instance are **not**
destroyed; they end up with a `nil` parent and may be reparented [C7]. The
destroy record is sent to every client to which the instance was ever
replicated, even if the instance is currently streamed out or locally detached;
a client that never received the instance sees nothing [C7].

A client's own `Destroy()` of a replica is local. It does not affect the server
or other clients. The server continues to treat its instance as existing. See
5.1 for what later replication records for that identity do.

#### 3.5.3 Identity and cloning

Each client has one replica per authoritative instance. A replica is not a
clone: it has no independent server-side existence, and a server-side property
change to the authoritative instance updates the same replica.

`Clone()` on the server creates a new authoritative instance with a new network
identity; that clone replicates normally. `Clone()` on a client creates a
client-only instance with no network identity; it never becomes a server
instance and never appears on another client.

Client-created instances and authoritative replicas are never merged, even if
their names and classes match. A remote argument that refers to a client-only
instance resolves to `nil` on every other peer (3.10.6).

#### 3.5.4 Creation and destruction atomicity

- A single creation record is applied atomically: a script cannot observe the
  replica before its initial replicated state has been applied.
- A single `Destroy()` set is applied within one receive phase. With immediate
  signals, handlers run during the application and may observe some instances
  already destroyed while others are not; with deferred signals, the handlers
  run after the whole set has been applied. V18 pins the immediate order.
- A reparent operation is atomic for the moved root and its subtree: the new
  parent and child list are visible together.
- Separate creation records, separate property records and different instances
  are not atomic with each other. A script can observe one instance updated and
  another not.

### 3.6 Property, attribute and tag replication

#### 3.6.1 Properties

The ordinary property path carries every property whose descriptor does not
have the `NotReplicated` tag [R4]. `ReadOnly`, `NotScriptable`, `Hidden` and
write-security restrictions do not by themselves stop replication; they affect
script access, not the network path. `NotReplicated` only removes the property
from the ordinary path. Some properties tagged `NotReplicated` are still
observable through a specialised channel:

- `BasePart.Position`, `CFrame`, `Size`, `Color` and the physical assembly state
  replicate through the transform/visual/physics channels. A server-side change
  to them is visible on clients even though the ordinary property tag says
  `NotReplicated` [T1][S22].
- `BaseScript.Enabled` is an inverse view of `Disabled`; `Disabled` replicates,
  so the effective start state crosses the boundary even though `Enabled`
  itself is tagged `NotReplicated` [R3][T1].
- `Instance.UniqueId` is `NotReplicated` and has no specialised channel; it
  never crosses.

A replicated property write behaves exactly like a local assignment on the
client for signal purposes: `Changed` and `GetPropertyChangedSignal` fire only
when the value actually differs, using the value equality rules of R2. A
server-side write of the value the server already holds is a no-op and sends
nothing; it does not repair a client-local divergence caused by a different
local write. V3 pins this.

If a replicated property value is an `Instance` reference and the referenced
instance is outside the receiving client's replicated scope, the client stores
`nil` for that property value. Resolution is against the receiver's current
state; see 5.1 item 3 for retry when the target later appears.

#### 3.6.2 Attributes

Attributes replicate subject to the type and name rules of R2. Attribute values
must be one of the attribute types; unsupported values are rejected by
`SetAttribute` on the writing side and never enter the replication stream.

An attribute change is replicated as an individual `(name, value)` update;
removing an attribute replicates as removal. On the client the update behaves
like `SetAttribute`/removal on the replica, including `AttributeChanged` and
`GetAttributeChangedSignal` only firing for a real change [R2].

Under the server-authority model, attributes on a predicted instance are
synchronised through the simulation channel and must satisfy: among the first
64 attributes on the instance, name at most 50 characters, and string value at
most 50 characters [S21]. Whether those limits also apply to ordinary
non-predicted attribute replication is an open question (5.3).

#### 3.6.3 Tags

Tags replicate as a complete set per instance, as required by R2: when the
server changes any tag, the client replaces the whole tag set for that replica.
`CollectionService` membership signals then fire for the differences. A tag
added locally on the client therefore survives only until the server next
changes that instance's tags; then the complete server set overwrites it [R2].

#### 3.6.4 Re-synchronisation on re-entry

When a replica re-enters replicated scope after a detach or a stream-out, the
server re-sends its properties, attributes and tags. Values that changed while
the replica was away are applied; local-only changes are overwritten. The
client's DOM signals fire for the differences, using the same rules as a local
write [R2][S12].

### 3.7 Ordering and atomicity

#### 3.7.1 Guarantees scripts may rely on

1. **Ancestors before descendants.** A replica's parent exists before the
   replica is parented, and an entire subtree enters scope parent-first.
2. **State before attachment.** A creation record's initial properties,
   attributes and tags are applied before `ChildAdded` runs.
3. **Per-instance, per-property order.** For one instance and one property, the
   client applies server writes in the order the server made them. The server
   may coalesce intermediate values, but it never delivers them out of order.
4. **Per-instance structural order.** Reparent, detach and reattach operations
   for one instance apply in server order.
5. **Destroy-set atomicity.** A `Destroy()` set is applied within one receive
   phase, as described in 3.5.4.
6. **Tag-set atomicity.** A tag update replaces the instance's tag set as one
   unit.
7. **Receive and send points.** Replication is applied in the receive phase and
   offered to the transport in the send phase [R1].
8. **No global order.** Across different instances, properties, containers and
   remote messages there is no global ordering guarantee. In particular, a
   property change and a remote event fired after it may be observed in either
   order on the receiver. A script must use `WaitForChild`, signals or its own
   sequencing rather than assuming arrival order [S3][S4]. V27 pins the
   property-versus-remote case.

The public reference states the lack of a global order explicitly and notes
that changes of the same type generally do arrive in order [S3]. This document
turns "generally" into the per-instance rules above; a script must not rely on
anything stronger.

#### 3.7.2 Coalescing

The server may coalesce any number of changes to the same property into one
delivery carrying the latest value, and may split changes to different
properties or instances across deliveries. `Changed` therefore fires zero or
more times for a burst of server writes, but every `Changed` value is one the
server actually held, in server order. The final server value is always the last
one observed. V2 pins the "no out-of-order, final value correct" part without
requiring a particular coalescing count.

#### 3.7.3 Join snapshot

At join, the client receives an initial snapshot in this order [S2][S3]:

1. `ReplicatedFirst` contents;
2. `LocalScript`s and client `Script`s (with `RunContext = Client`) in
   `ReplicatedFirst` start as soon as their instances are present;
3. the rest of the initial replicated data: services, `ReplicatedStorage`,
   `Players` and their `Player` objects, and the non-streamed part of
   `Workspace`;
4. `DataModel.Loaded` fires and `IsLoaded()` becomes true;
5. `LocalScript`s in `Player.PlayerScripts` (copied from `StarterPlayerScripts`)
   and client `Script`s in `ReplicatedStorage` start;
6. the player's character arrives and `Player.Character` is set;
7. `LocalScript`s copied from `StarterCharacterScripts` into the character
   start.

With streaming, step 3 contains only the streamed-in subset of `Workspace`;
streamed parts may arrive before or after `DataModel.Loaded` (5.5). Persistent
models are not part of this snapshot and arrive before
`Workspace.PersistentLoaded` (3.13.6). `DataModel.Loaded` fires once per client
[S19].

#### 3.7.4 Remote messages versus replication

The reliable remote stream and the instance/property stream are ordered
independently. Neither stream is a barrier for the other. Consequences:

- an instance created on the server may not exist on a client when a remote
  that references it is handled; the argument is then `nil` [S4][C6];
- a property change made before `FireClient`/`FireAllClients` may be applied
  before or after the handler starts [S3][S4][S21];
- a remote function that creates an instance on the server cannot assume the
  instance exists on the client when it returns [S7];
- reliable remote events are still ordered relative to **each other** across all
  `RemoteEvent` instances in one direction (3.8.3).

### 3.8 RemoteEvent and UnreliableRemoteEvent

#### 3.8.1 Methods and direction

| Method | Valid context | Observable effect |
|:-------|:--------------|:------------------|
| `RemoteEvent:FireServer(...)` | Client | Sends the argument tuple to the server; `OnServerEvent` fires with the connection's `Player` prepended |
| `RemoteEvent:FireClient(player, ...)` | Server | Sends to that player; `OnClientEvent` fires with the arguments |
| `RemoteEvent:FireAllClients(...)` | Server | Sends one message per currently connected player; `OnClientEvent` fires on each |
| `RemoteEvent.OnServerEvent(player, ...)` | Server | Signal; first argument is the engine-supplied `Player` |
| `RemoteEvent.OnClientEvent(...)` | Client | Signal |

`UnreliableRemoteEvent` has the identical method and event surface [S6][T1].

Calling a method in the wrong context raises a script error on the calling
thread and sends nothing. The canonical messages are:

- `FireServer can only be called from the client`
- `FireClient can only be called from the server`
- `FireAllClients can only be called from the server`

These texts are community-observed engine messages; the contract is the error,
not the exact wording [S5][T1].

`FireClient` requires a currently connected `Player`; a non-`Player` or `nil`
first argument raises a script error. If the player has already disconnected,
the message is discarded without an error. `FireAllClients` with no connected
players is a no-op.

A client cannot send to another client directly. The server relays by handling
`OnServerEvent` and calling `FireClient`/`FireAllClients` [S4].

#### 3.8.2 Handler dispatch

Handlers are signal connections. They are invoked subject to the
`SignalBehavior` rules of R3: under `Immediate`, a received event's handlers run
during the receive phase; under `Deferred`, the invocations are queued and run
at the next resumption point. Receive itself does not drain the deferred queue;
under the default pipeline that point is `PreAnimation` [R1].

Handlers start in message order. A handler that yields does **not** delay the
next message: each message starts its own thread, and the next message's
handlers start while the earlier handler is suspended. Ordering applies to when
each handler starts, not when it finishes [S4]. V9 pins this.

An error in one handler is reported to the script context and does not abort the
remaining handlers, the connection or the frame [R3].

#### 3.8.3 Reliable RemoteEvent delivery and ordering

A `RemoteEvent` is reliable and ordered per connection and direction:

- a message is retransmitted until it arrives, while the recipient stays
  connected;
- messages arrive and start their handlers in the order they were fired, across
  **all** `RemoteEvent` instances on that connection, not merely within one
  instance. `FireAllClients` contributes one message to each client's stream in
  the same fire order [S4];
- messages from different clients to the server have no mutual order; each
  client's own messages keep their order;
- a message that is lost because the recipient disconnects is not delivered;
- a message is delivered at most once: retransmission does not duplicate a
  message that already arrived.

If the receiving peer has no connection for the event when the message arrives,
the message is queued and delivered in order when a handler connects. The queue
is bounded in both count and payload bytes. When it is full, further arrivals
are discarded and a `Remote event invocation discarded` error is logged; earlier
queued messages are not evicted [S4][S5]. Section 3.11 gives the canonical
capacity.

**Decision.** The bounded queue is per `(remote instance, direction, sender)` for
client-to-server traffic and per `(remote instance, direction)` for
server-to-client traffic, with FIFO delivery per queue. Queued messages for
different remote instances do not establish a relative order when their
handlers connect at different times; V8 only pins one instance. See 5.4.

#### 3.8.4 UnreliableRemoteEvent delivery and ordering

An `UnreliableRemoteEvent` promises neither delivery nor order:

- a message may be dropped in transit, while queued for congestion, or because
  its payload exceeds 1000 bytes [S6];
- messages may arrive in a different order than they were fired, or not at all;
- there is no ordering relationship with reliable remote events, remote
  functions or the instance/property stream [S4][S6];
- if no handler is connected when a message arrives, it is discarded; the
  engine does not build the large reliable-style queue. It may log an
  invocation-discarded error [S5][S6].

An oversized unreliable message is dropped without a script error on the sender.
In Studio the engine logs how many bytes over the limit the message was [S6].
The canonical payload accounting is given in 3.11, and V10 pins the drop.

#### 3.8.5 Missing instance or disconnected peer

Delivery is by network identity. A message is delivered only if the receiving
peer currently has a `RemoteEvent`/`UnreliableRemoteEvent` instance with that
identity:

- a remote created on the server and parented only to `ServerStorage` has no
  client replica; its messages are discarded and logged, not queued;
- a remote created on the client has no server replica; `FireServer` on it has
  no recipient and sends nothing;
- a remote that was replicated and later destroyed is gone on the client; later
  messages are discarded;
- a remote that was replicated and later detached from scope still has a client
  replica (3.5.2); messages continue to be delivered to it while the peer
  retains the replica. A client that joins later never received it and discards
  its messages.

### 3.9 RemoteFunction

#### 3.9.1 Methods, callbacks and direction

| Member | Valid context | Observable effect |
|:-------|:--------------|:------------------|
| `RemoteFunction:InvokeServer(...)` | Client | Sends the arguments, yields the calling thread, returns the callback's return values |
| `RemoteFunction:InvokeClient(player, ...)` | Server | Sends the arguments to that client, yields, returns the callback's return values |
| `RemoteFunction.OnServerInvoke(player, ...)` | Server callback | Handles `InvokeServer`; the first parameter is the engine-supplied `Player` |
| `RemoteFunction.OnClientInvoke(...)` | Client callback | Handles `InvokeClient` |

Calling `InvokeServer` from the server or `InvokeClient` from a client raises a
script error and sends nothing. The canonical errors are:

- `InvokeServer can only be called from the client`
- `InvokeClient can only be called from the server`

`InvokeClient` on a non-`Player`/`nil` argument raises a script error.

`OnServerInvoke` and `OnClientInvoke` are callback properties, not signals.
Assigning a function replaces the previous value; only the last assignment is
used [S4]. Assigning `nil` removes the callback. The server consults only
`OnServerInvoke` and a client only `OnClientInvoke`; assigning the other side's
callback locally has no remote effect.

#### 3.9.2 Invocation semantics

`InvokeServer` and `InvokeClient` are synchronous from the caller's perspective:
the calling thread yields until a response arrives. Each invocation runs the
callback on a separate thread on the responder, so:

- a yielding callback does not block other invocations; separate invocations
  run concurrently on separate threads;
- one thread can have at most one invocation in flight because it is suspended;
- separate threads may invoke concurrently, and responses can return in a
  different order than the invocations started if callbacks yield [S4];
- the callback's return values are serialised and returned as a tuple; zero
  return values are a valid empty tuple response (5.4 discusses the reference's
  "yields forever" wording).

Arguments and return values use the serialisation rules of 3.10.

#### 3.9.3 Missing callback, errors and disconnects

If the responder has no callback assigned when an invocation arrives, the
invocation is queued until a callback is assigned; assignments drain pending
invocations in arrival order. The queue has the same count and payload bounds as
the reliable remote event queue; overflow discards further invocations and logs
an error. If no callback is ever assigned, the caller remains suspended [S4].

If the callback raises an error, the error is reported on the responder and the
caller's thread raises an error whose message contains the responder's error
text. A yielding callback that never returns leaves the caller suspended
indefinitely.

`InvokeClient` has three documented hazards [S7]:

- if the client callback errors, the server's `InvokeClient` raises;
- if the client disconnects while the call is outstanding, the server's
  `InvokeClient` raises;
- if the client never responds, the server yields indefinitely.

The server callback for an `InvokeServer` whose client disconnected continues to
run if it had already started; its response is discarded.

#### 3.9.4 Ordering

Invocations and responses are reliable while both peers stay connected. They are
ordered relative to each other in the reliable remote stream, and responses
follow their own invocation. They are **not** ordered relative to `RemoteEvent`
messages, even on the same connection: the two families are queued separately
[S4]. A script that needs a strict relationship must use one remote family or
its own sequence numbers.

### 3.10 Argument serialisation

Arguments are serialised when the method is called, not when the message is
delivered. Mutating a table or instance after a `FireServer`/`FireClient` call
does not change the message. A `RemoteFunction` call also takes its snapshot
before yielding.

#### 3.10.1 Values that cross

| Value | Result on the receiver |
|:------|:-----------------------|
| `nil` | `nil`; tuple position is preserved, including trailing nils |
| boolean | boolean |
| number | the same double-precision value; Luau has one number type, so integral values remain integral-valued numbers |
| string | a byte-for-byte copy; no UTF-8 validation |
| table | a new table, deep-copied under the table rules below |
| `buffer` | a new buffer with the same bytes |
| `EnumItem` | the receiver's corresponding `EnumItem` for the same enum and value |
| Roblox datatype | a value copy of the datatype (vectors, CFrame, colours, UDim/UDim2, Rect, ranges, sequences, Ray, Region3, Font, PhysicalProperties and the other public datatypes constructible in Luau) |
| `Instance` | the receiver's instance with the same network identity, or `nil` |
| `Player` | an `Instance` under the same rule; the server resolves it to its own `Player` |

`typeof` is preserved for every value that crosses. A `Vector3` remains a
`Vector3`; an `EnumItem` remains an `EnumItem`; an `Instance` remains an
`Instance`.

#### 3.10.2 Values that become `nil`

The following argument values are converted to `nil`; they do not raise unless
the whole message exceeds a size limit:

- functions [S4];
- threads;
- userdata that is not a Roblox `Instance` and not a supported datatype
  (`RBXScriptSignal`, `RBXScriptConnection`, `newproxy()` values, and similar);
- instances that have no counterpart on the receiver: client-created instances
  sent to the server, server instances that were never replicated to that
  client, instances under `ServerStorage`/`ServerScriptService`, and destroyed
  instances whose replica no longer exists [S4][C6];
- native Luau `vector` values, until a datatype mapping is defined (5.6).

The conversion is per value. A table containing a function as a value keeps the
other entries; the function entry becomes `nil`. A table containing an
unreplicated instance as a value keeps the other entries; that entry becomes
`nil`.

#### 3.10.3 Tables

Tables are copied, never shared across the boundary [S4]. Within one message:

- a table may be an array, a dictionary or a mix of numeric and string keys;
- numeric keys are preserved as numbers; string keys are preserved as strings;
- any other key type (`Instance`, `EnumItem`, boolean, table, function, thread,
  userdata, `buffer`) is converted to a string. The canonical conversion is Luau
  `tostring(key)`; scripts must not rely on the exact text, and two distinct keys
  that stringify identically collide, with an unspecified winner (5.6). V16
  only pins that the key becomes a string;
- a `nil` value is not stored; an array entry whose value is `nil` is absent on
  the receiver, and a dictionary entry with a `nil` value is absent. The public
  reference advises against `nil` values in tables for this reason [S4];
- metatables are not transferred; the receiver's copy has no metatable [S4];
- two references to the same table within one message resolve to the same
  receiver table (`rawequal` is true);
- cyclic tables are rejected: the call raises a script error on the sender whose
  message contains "cyclic", and nothing is sent [C5]. This is the canonical
  behaviour in every mode, including Studio;
- the receiver may mutate its copy freely; the sender's table is unaffected.

Table identity across messages is never preserved: two calls carrying the same
sender table produce two receiver tables [S4].

#### 3.10.4 Tuples and return values

A remote call carries a tuple. `nil` arguments are significant positions: 
`FireServer(1, nil)` delivers two arguments after the player, and `FireServer()`
delivers none. The receiver can distinguish them with `select("#", ...)`.

A callback may return any number of values. They are serialised as a tuple with
the same rules. A callback that returns no values produces an empty tuple; the
caller receives no values.

#### 3.10.5 Instance resolution

Instance arguments are references by network identity, not copies. The receiver
resolves the identity against its own runtime:

1. if the receiver has a replica for that identity — whether it is in the data
   model, detached, or streamed out — the argument is that replica;
2. otherwise the argument is `nil`.

This resolution is evaluated when the message is handled. It is why a
server-created part can arrive as `nil` when the remote message overtakes the
instance creation [C6], and why the same part resolves correctly in a later
message after the creation record has been applied. V5 pins both outcomes.

#### 3.10.6 Size accounting

Limits are stated in bytes of the encoded payload. The exact byte layout is the
wire format's business (out of scope); tests use messages that are clearly over
or clearly under a limit. For the unreliable limit, the engine's encoding may
compress some values (buffers in particular), so the limit applies after
encoding, not to a script-computed estimate [S6].

### 3.11 Limits, throttling and queues

| Limit | Canonical value | Applies to | Behaviour on excess |
|:------|:----------------|:-----------|:--------------------|
| Unreliable payload | 1000 bytes | Each `UnreliableRemoteEvent` message | Drop without a sender error; log in Studio [S6] |
| Reliable payload | 65,536 bytes (`Decision`) | Each `RemoteEvent` message, `RemoteFunction` invocation and return tuple | Raise a script error on the sender before sending; the receiver's handler is not invoked |
| Client-to-server message rate | approximately 500 messages per second, per client, per remote type | One bucket for all `RemoteEvent` instances, one for all `UnreliableRemoteEvent` instances, and one for all `RemoteFunction` invocations [S5][S6] | Reliable: delay and process later, preserving order. Unreliable: drop. Remote functions: delay |
| Missing-handler reliable queue | 256 messages or 1 MiB per queue, whichever comes first (`Decision`) | `RemoteEvent` and `RemoteFunction` on one receiver | Drop the newest message (or invocation), log `Remote event invocation discarded` |
| Missing-handler unreliable buffer | None (`Decision`) | `UnreliableRemoteEvent` | Drop immediately and log |

Notes:

- The 500-per-second figure is documented as approximate and shared among all
  remote events of the same type. `RemoteEvent` and `UnreliableRemoteEvent` are
  different types and therefore have separate buckets [S5][S6].
- The rate limit is documented for client-to-server sends. Server-to-client
  traffic has no documented fixed message-rate cap; the transport may delay
  reliable messages under congestion but does not drop them while the client is
  connected. `Decision`.
- The reliable 65,536-byte ceiling is a rustblox policy. The public reference
  gives no reliable payload ceiling; the only documented per-message ceiling is
  1000 bytes for unreliable messages. See 5.4.
- The queue capacities are rustblox policy. The public reference says the queue
  is limited in count and memory and discards further messages once full [S4];
  it does not publish the numbers.
- A reliable message that is larger than the limit raises on the caller even if
  it contains no handler on the receiver. An oversized `RemoteFunction` return
  tuple raises on the caller and does not affect the callback's completion.
- The limits are engine policy, not a script-visible property. Tests use the
  canonical values.

### 3.12 Physics network ownership

#### 3.12.1 Model

Physics is distributed. Each physically simulated assembly (a rigid body of one
or more parts connected by welds or movable joints) has exactly one **network
owner**: the server or one client [S1][S13][S22]. The owner simulates that
assembly; the server relays the results to the other peers. The owner does not
gain authority over non-physics properties.

The server owns every anchored part and cannot be overridden. Ownership is
automatic by default: the server considers an unanchored part's proximity to
each player's character and the client's hardware capacity, and may assign the
assembly to a client. Parts close to a player's character are more likely to
become that player's [S13].

A player's character is owned by that player's client in the default model, so
character movement is simulated locally and replicated to the server and other
clients [S13].

#### 3.12.2 API

| Member | Context | Behaviour |
|:-------|:--------|:----------|
| `BasePart:SetNetworkOwner(player?)` | Server only | Makes `player` the owner of the part's assembly; `nil` makes the server the owner. Setting it on one assembly in a mechanism with no anchored parts sets the same owner for every assembly in the mechanism [S13][S14] |
| `BasePart:SetNetworkOwnershipAuto()` | Server only | Returns the part to automatic ownership |
| `BasePart:GetNetworkOwner()` | Server only in practice | The owning `Player`, or `nil` when the server owns it [S14][C3] |
| `BasePart:GetNetworkOwnershipAuto()` | Server only in practice | `true` when the engine chooses the owner automatically |
| `BasePart:CanSetNetworkOwnership()` | Server only in practice | `(true)` if ownership can be read or set, otherwise `(false, reason)`; anchored parts and parts welded to anchored assemblies report `false` with a reason mentioning `Anchored` [S14][C4] |

The Network Ownership API is server-only in the original engine; calling any of
these methods from a client raises `Network Ownership API can only be called from
the Server` [C3]. `Decision`: rustblox follows that rule for the getters as well
as the setters, because ownership state is simulated on the server. This is an
open question in 5.7.

`SetNetworkOwner` on an anchored part or an assembly containing one raises
`Network Ownership API cannot be called on Anchored parts or parts welded to
anchored parts` [S14][C4]. A part that is not in the `Workspace` cannot be
assigned an owner; `CanSetNetworkOwnership` reports `false` (5.7).

#### 3.12.3 Ownership changes

- Anchoring an assembly gives ownership to the server. Unanchoring it reverts a
  lone assembly to automatic authority, losing any previous manual assignment;
  in a broader mechanism, anchoring one assembly moves only that assembly to the
  server, and unanchoring restores its previous ownership state [S13].
- Anchoring one part of an assembly anchors the whole assembly for physics
  purposes; ownership follows the anchored part to the server [S22].
- A player leaving releases that player's owned assemblies to automatic
  ownership; the server reassigns or keeps them (5.7).
- Ownership changes are not a scripted property. The hidden `NetworkOwnerV3`
  property is not scriptable [T1].
- Ownership transfers are atomic per assembly. A client either owns the whole
  assembly or not; parts of an assembly never have different owners [S13][S22].

#### 3.12.4 Observable consequences

- An assembly's owner simulates it. The owner's transform changes (including
  `CFrame` writes and physics results) replicate to the server and then to other
  clients; non-owners see the replicated motion and do not simulate it [S1].
- `Touched` events on a client-owned part are reported by that client and can
  fire on the server even when the server's own simulation does not see the
  touch. `Touched` on a server-owned part is not client-authoritative. A server
  must validate gameplay effects of client-owned touches [S13].
- Ownership changes can be visible as a discontinuity in the replicated
  transform; there is no interpolation guarantee across an owner change.
- In streaming-enabled places, client-side physics simulation occurs only in
  streamed areas, even for client-created and persistent instances; distant
  physics needs an additional replication focus (3.13.5) [S12].
- Under the server-authority model, client network ownership is disabled. Parts
  remain server-owned, and clients predict rather than simulate authoritatively
  [S21]. See 3.15.

### 3.13 StreamingEnabled

#### 3.13.1 Configuration

`Workspace.StreamingEnabled` selects spatial streaming for `Workspace`
descendants [S11][S12]. The streaming controls are place configuration and are
not scriptable at runtime; assigning them from a script raises an error:

| Property | Default | Meaning |
|:---------|:--------|:--------|
| `StreamingEnabled` | `true` for new places; the stored value for a loaded place (`Decision`) | Master switch |
| `StreamingMinRadius` | 64 studs | Radius around each replication focus within which content is highest priority and never streams out |
| `StreamingTargetRadius` | 1024 studs | Maximum distance at which content is streamed in; the client may retain content beyond it |
| `StreamOutBehavior` | `LowMemory` | `LowMemory`: stream out beyond the minimum only under memory pressure. `Opportunistic`: stream out beyond the target without memory pressure, never within the target except under pressure |
| `StreamingIntegrityMode` | `Default` | `Disabled`, `MinimumRadiusPause`, or `PauseOutsideLoadedArea`; the last pauses gameplay outside loaded regions |
| `ModelStreamingBehavior` | `Default` (`Legacy`) | How `Nonatomic` models stream (3.13.4) |
| `PredictiveStreamingMode` | `Default` | Predictive prefetching; additive and out of scope beyond not breaking the contracts below |

`Decision`: the properties above are edit-time/place-load settings. The API dump
does not carry `NotScriptable` on several of them, but the streaming guide says
they cannot be set in a script and the runtime has no defined behaviour for a
mid-session change [S12][T1]. A host that loads a place file applies the stored
values; a script write raises. See 5.5.

#### 3.13.2 Scope

Streaming applies only to descendants of `Workspace`. `ReplicatedStorage`,
`ReplicatedFirst`, `ServerStorage`, `ServerScriptService` and the player
containers are never streamed. Model streaming controls inside
`ReplicatedStorage` have no effect [S12].

Non-`BasePart` instances — `Folder`, `Model` containers, `Script`s, `RemoteEvent`s
and similar — that are not descendants of a `BasePart` are part of the initial
non-spatial snapshot under `Legacy` and are not themselves streamed out (a
part-less model is exempt unless it is a descendant of a `BasePart`). Instances
under a `BasePart` follow that part: they stream out with it and come back with
it [S12].

#### 3.13.3 Stream in and stream out

At join, the client receives the `Workspace` structure excluding the spatially
streamed `BasePart`s and the model categories listed in 3.13.4. Parts stream in
as the player's replication focus moves, as the server deems appropriate, and
under memory pressure. Streamed-in assemblies arrive complete: all parts of an
unanchored assembly, plus its constraints and attachments, arrive together. An
anchored assembly streams only the parts within the radius, with their
constraints and attachments [S12].

The client may stream content out from regions furthest from the focus inward.
Content inside `StreamingMinRadius` never streams out. Streaming out sets the
instance's `Parent` to `nil`; it does not destroy it. `ChildRemoved` and
`DescendantRemoving` fire on the old parent/ancestors, connections and Luau
references survive, and local-only property changes may be lost when the
instance streams back in and is re-synchronised from the server [S12].

An assembly does not stream out until all of its parts are eligible. A
client-created instance is exempt from streaming out unless it is parented under
a server-created instance [S12].

#### 3.13.4 Model streaming modes

`Model.ModelStreamingMode` selects per-model behaviour [S12][T1]:

| Mode | Value | Behaviour |
|:-----|:------|:----------|
| `Default` | 0 | Resolves to `Nonatomic` (`Decision`) |
| `Atomic` | 1 | All initial descendants stream in together when one `BasePart` descendant is eligible; all stream out together when every part is eligible |
| `Persistent` | 2 | Sent as a complete atomic unit soon after join and before `PersistentLoaded`; never streams out |
| `PersistentPerPlayer` | 3 | Persistent for players added with `Model:AddPersistentPlayer()`; `Atomic` for everyone else; `RemovePersistentPlayer` reverts |
| `Nonatomic` | 4 | Streams by part; the model's non-part descendants follow `Workspace.ModelStreamingBehavior` |

`ModelStreamingMode`, `Model:AddPersistentPlayer()` and
`Model:RemovePersistentPlayer()` are server-side. Changing the streaming mode on
a client is not supported, and the client's copy is informative only [C11].

`Workspace.ModelStreamingBehavior`:

- `Default` resolves to `Legacy` (`Decision`).
- `Legacy`: the model container and its non-`BasePart` descendants replicate
  at join; the parts stream in and out by eligibility.
- `Improved`: a model with `BasePart` descendants exists only while at least one
  part is streamed in; it arrives with that part and the model's non-part
  descendants, and leaves when the last part streams out. A part-less model
  replicates soon after join and is exempt from stream-out unless it is a
  descendant of a `BasePart`.

#### 3.13.5 Replication focus

Streaming is centred on the local player's **replication focus**. By default it
is the character's `PrimaryPart`; setting `Player.ReplicationFocus` on the
server to a part replaces the default. `Player:AddReplicationFocus(part)` and
`Player:RemoveReplicationFocus(part)` add and remove extra foci; each extra focus
increases server streaming work [S10][S12].

`Player:RequestStreamAroundAsync(position, timeOut)` yields until the area around
`position` has been streamed or the timeout elapses. It is used before
teleporting the character or showing distant content [S10].

The focus does not change network ownership; it changes which content is
streamed and the rate at which nearby physics and replication updates are sent
[S10][S12].

#### 3.13.6 PersistentLoaded and Loaded

`Workspace.PersistentLoaded(player)` fires on both the server and the client
once that player has been sent all current persistent models and part-less
atomic models [S11][C11]. It happens after experience loading:
`DataModel.Loaded` firing does not imply persistent models are present
[S11][S19]. On a client it normally fires before the player's character is
loaded, and a script that connects after it has fired does not observe it, so
early scripts connect in `ReplicatedFirst` or poll for the models [C11]. V23
pins the delivery order with an early listener.

`DataModel.Loaded` is client-only and fires when the initial non-streamed
instances have finished replicating; it does not wait for streamed-out parts or
for persistent models [S3][S19].

#### 3.13.7 Streaming integrity

With `StreamingIntegrityMode = PauseOutsideLoadedArea`, a player who moves
outside the loaded area is paused. `Player.GameplayPaused` is set on the client
and replicated to the server; it is read-only to scripts and hidden [S10][T1].
`GuiService:SetGameplayPausedNotificationEnabled(false)` suppresses the default
modal for a custom UI [S12].

### 3.14 Player join and leave

#### 3.14.1 Server join

1. A connection is accepted. The server creates a `Player` instance with the
   user's `Name`, `DisplayName` and `UserId`, and parents it to `Players`.
2. `Players.PlayerAdded(player)` fires. At this point `player.Character` is
   `nil` and `player.Parent` is `Players`. The event is not replayed for players
   who joined earlier; a late script must iterate `Players:GetPlayers()` [S9].
3. The player's server-visible containers are created: `PlayerGui`, `Backpack`
   and the other per-player services. `PlayerScripts` is a client-side
   container populated from `StarterPlayerScripts` after `DataModel.Loaded`
   (3.4, 3.14.3).
4. If `Players.CharacterAutoLoads` is `true` (the default), the server spawns a
   character. `Player.Character` is set, `CharacterAdded(character)` fires
   before the character is parented to `Workspace`, and the model then appears
   in the workspace. `CharacterAppearanceLoaded(character)` fires on the server
   only, after appearance objects have been inserted. If `CharacterAutoLoads` is
   `false`, no character is created until `Player:LoadCharacterAsync()` [S9][S10].
5. `StarterGui`/`StarterPack`/`StarterPlayerScripts`/`StarterCharacterScripts`
   are copied to their runtime destinations under the rules of 3.4.

#### 3.14.2 Client join

The client ordering is the one in 3.7.3. Specific rules:

- `Players.LocalPlayer` is set before any client script runs, including
  `ReplicatedFirst` scripts (`Decision`). The old warning that `LocalPlayer`
  might not be valid in `ReplicatedFirst` is not part of this contract [C2].
- `Players.PlayerAdded` is not guaranteed to fire for the local player after a
  user script connects: the local `Player` was added before the script started.
  A `ReplicatedFirst` script that connects later may also miss it. Scripts use
  `Players.LocalPlayer` and iterate `Players:GetPlayers()` for the existing
  players [S9][C1]. V20 pins this.
- Other players' `Player` objects replicate during the session; `PlayerAdded`
  fires on the client for each one as it enters `Players`.
- `Player.Character` is initially `nil` on the server and is set when a
  character is assigned. On the client, `CharacterAdded` fires when the
  character assignment has been received; the model may not yet be parented to
  `Workspace` and its descendants may still be replicating. Scripts use
  `CharacterAdded`, `WaitForChild` or a `Parent` check [S10]. V20 pins the
  ordering the engine provides.
- `CharacterAppearanceLoaded` is server-only and never fires on a client [S10].

#### 3.14.3 Player containers

The player containers are part of the join lifecycle:

| Container | Populated by | Scope |
|:----------|:-------------|:------|
| `PlayerGui` | `StarterGui` at spawn; server-added children | Only that player's client |
| `Backpack` | `StarterPack` at spawn; server-added tools | Only that player's client |
| `PlayerScripts` | `StarterPlayerScripts` after `DataModel.Loaded` | Client-only; `NotReplicated` |
| Character descendants | `StarterCharacterScripts` copied into each character | That character's peers, through the character's replication |

When a player respawns, `PlayerGui` is emptied and repopulated from `StarterGui`
unless `ResetPlayerGuiOnSpawn` is disabled; `Backpack` follows the tool rules;
`StarterCharacterScripts` contents are copied into the new character [S2].

#### 3.14.4 Leave

On the server:

1. The disconnect or exit is detected.
2. `Players.PlayerRemoving(player, reason)` fires before the player is removed
   and before `ChildRemoved` fires on `Players` [S9]. `reason` is a
   `PlayerExitReason`: `Unknown`, `PlatformKick` or `CreatorKick` [T1].
3. The player's character, if any, is removed: `Player.CharacterRemoving`
   fires before the model leaves the tree. The canonical order is
   `PlayerRemoving`, then `CharacterRemoving`, then removal from `Players`
   (`Decision`; `PlayerRemoving` is documented before `ChildRemoved`, and
   community reports place it before `CharacterRemoving` [C9]).
4. The `Player` object and the character are removed from the data model; the
   server destroys them after their event handlers have run, as a deferred
   automatic `Destroy()` [C8].
5. Messages addressed to the departed player are discarded. An outstanding
   `InvokeClient` for that player raises. A server callback for an
   `InvokeServer` that was already running continues; its response is discarded.

On every other client:

1. The departing player's `PlayerRemoving` fires before the object is removed.
2. The character removal, if the character had replicated, produces
   `CharacterRemoving` on that client.
3. The `Player` object is removed from `Players`; `ChildRemoved` fires.
4. The replica of the `Player` and its character are destroyed by the
   replicated automatic destroy.

The departing client's own session ends; its local events are not part of the
contract. The canonical client order is the same as the server order (V21).

### 3.15 Server-authority model

The server is authoritative in every mode. The **server authority model** is the
opt-in netcode rollout that adds client prediction to hide input latency while
keeping the server authoritative [S21]. Its setup requires
`Workspace.AuthorityMode = Enum.AuthorityMode.Server`, which in turn requires
`NextGenerationReplication`, `PlayerScriptsUseInputActionSystem`,
`SignalBehavior = Deferred`, `UseFixedSimulation` and `StreamingEnabled` [S21].

Observable rules for scripts:

- Clients still do not gain general replication write access. They send input
  actions; the server simulates and sends authoritative state. The client
  predicts locally and rolls back when the authoritative state differs
  [S21].
- Code that must run during prediction is bound with
  `RunService:BindToSimulation()` and may only touch members labelled
  "simulation access". Creating, destroying or reparenting data-model instances
  inside such a callback is not allowed; intent is recorded in attributes and
  applied outside the simulation [S21].
- Properties and attributes on predicted instances synchronise through the
  simulation channel. A mismatch triggers rollback and resimulation; attribute
  limits are those in 3.6.2 [S21].
- Client network ownership is disabled: parts remain server-owned and are
  predicted instead [S21].
- `RunService.Rollback` and `Misprediction` mark corrections in the frame
  schedule; their detailed semantics belong to a future prediction/physics spec
  [R1].
- `RemoteEvent`/`RemoteFunction` may still be used for discrete communication,
  but they are not ordered against predicted property/attribute updates [S21].

`Decision`: the classic (non-predicted) model is the baseline for this
specification. The prediction channel must not be used to bypass authority: a
client's predicted values are reconciled to the server, never accepted as the
server's state. The detailed prediction rules are an open question and a future
spec (5.8).

### 3.16 What scripts must not assume

The following are common mistakes that this contract deliberately does not
support:

- that an instance created on the server exists on a client when a remote fired
  immediately afterwards is handled (`WaitForChild` or a later signal is
  required) [S4][C6];
- that a property change is visible before a remote handler fired after it
  (V27);
- that two different instances or two different properties change atomically;
- that an unreliable event arrives at all, or in order, or relative to a
  reliable event;
- that a client-created instance is visible to the server or another client;
- that a client-side property/tag/attribute write reaches the server;
- that `PlayerAdded` fires for a player who joined before the connection was
  made;
- that `DataModel.Loaded` means all streamed content or persistent models are
  present;
- that a server-created instance passed through a remote is non-`nil` on a
  client that has not received it yet.

## 4. Test vectors

All vectors assume one server and one client unless stated. A second client is
named `C2`. Output lines are prefixed `S:` (server), `C:` (the first client) and
`C2:` (the second client). The deterministic harness provides:

- a fixed frame loop: server work for frame `N`, then replication receive for
  frame `N`, then client work for frame `N`;
- zero latency: a transport send in frame `N` is delivered at the start of frame
  `N+1`, before client scripts run;
- an instance/property stream applied before the reliable remote stream within a
  receive, unless the vector says otherwise;
- immediate signals unless stated;
- `task.wait(n)` resuming at frame `N+n`;
- one client attached at start unless the vector says otherwise.

`WaitForChild(name, 0)` returns `nil` if the child is absent; a positive timeout
is measured in frames. Prints of sets are sorted before joining so iteration
order does not affect the expected text. The vectors are deterministic and need
no network.

### V1. Creation with parent-last applies state before `ChildAdded`

Server:

```lua
--!strict
local part = Instance.new("Part")
part.Name = "Crate"
part.Size = Vector3.new(4, 4, 4)
part.Position = Vector3.new(10, 5, 0)
part.Color = Color3.fromRGB(0, 170, 0)
part.Parent = workspace

task.wait(2)
print("S:created", part.Name, part.Position.X, part.Position.Y, part.Position.Z)
```

Client:

```lua
--!strict
local Workspace = game:GetService("Workspace")

Workspace.ChildAdded:Connect(function(child)
    if child.Name == "Crate" then
        print("C:childAdded", child.ClassName, child.Parent and child.Parent.Name,
            child.Size.X, math.floor(child.Color.G * 255 + 0.5))
    end
end)

task.wait(3)
local crate = Workspace:FindFirstChild("Crate")
print("C:final", crate ~= nil, crate and crate.Position.X,
    crate and crate.Position.Y, crate and crate.Position.Z)
```

Expected output:

```text
C:childAdded Part Workspace 4 170
S:created Crate 10 5 0
C:final true 10 5 0
```

Assertions:

- `ChildAdded` fires after the replica is parented;
- all initial properties are already present in the handler;
- the client observes the same final transform.

### V2. Burst property writes are ordered and end at the last value

Server:

```lua
--!strict
local part = Instance.new("Part")
part.Name = "Spinner"
part.Parent = workspace

task.wait(2)
for i = 1, 5 do
    part.CFrame = CFrame.new(i, 0, 0)
end
task.wait(2)
print("S:final", math.floor(part.Position.X))
```

Client:

```lua
--!strict
local part = workspace:WaitForChild("Spinner")
local seen: {number} = {}

part:GetPropertyChangedSignal("CFrame"):Connect(function()
    table.insert(seen, part.Position.X)
end)

task.wait(5)
local ordered = true
for i = 2, #seen do
    if seen[i] < seen[i - 1] then
        ordered = false
    end
end
print("C:final", math.floor(part.Position.X), ordered)
print("C:count", #seen)
```

Expected output:

```text
S:final 5
C:final 5 true
C:count 1
```

Assertions:

- the final position is the last server write;
- `seen` is non-decreasing (the canonical harness coalesces the burst into one
  delivery, so `C:count` is 1);
- no intermediate value arrives after a later one.

### V3. Client writes are local; a same-value server write does not overwrite

Server:

```lua
--!strict
local part = Instance.new("Part")
part.Name = "Flag"
part.Color = Color3.fromRGB(255, 0, 0)
part.Parent = workspace

task.wait(2)
print("S:color", part.Color.G)
part.Color = Color3.fromRGB(255, 0, 0) -- same value: no replication
print("S:sameWrite")

task.wait(2)
part.Color = Color3.fromRGB(0, 0, 255)
print("S:blue")
```

Client:

```lua
--!strict
local part = workspace:WaitForChild("Flag")
part.Color = Color3.fromRGB(0, 255, 0)
print("C:local", part.Color.G)

task.wait(3)
print("C:afterSame", part.Color.G)

task.wait(3)
print("C:afterBlue", part.Color.B)
```

Expected output:

```text
C:local 1
S:color 1
S:sameWrite
S:blue
C:afterSame 1
C:afterBlue 1
```

Assertions:

- the server's part stays red until the explicit blue write; it never sees the
  client's green;
- the same-value server write sends nothing, so the client's green persists at
  the frame of the blue write;
- the later blue write overwrites the client's local value.

### V4. A client-created instance is local-only

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

remote.OnServerEvent:Connect(function(_player, value)
    print("S:value", value, "workspaceGhost", workspace:FindFirstChild("Ghost") ~= nil)
end)

task.wait(4)
```

Client:

```lua
--!strict
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")

local ghost = Instance.new("Part")
ghost.Name = "Ghost"
ghost.Parent = workspace
remote:FireServer(ghost)
print("C:parented", ghost.Parent and ghost.Parent.Name)
```

Expected output:

```text
C:parented Workspace
S:value nil workspaceGhost false
```

Assertions:

- the client sees its own part in `Workspace`;
- the server receives `nil` and has no `Ghost` part.

### V5. A remote may overtake instance replication

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Players = game:GetService("Players")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()

task.wait(1) -- ensure the client has the RemoteEvent itself
local part = Instance.new("Part")
part.Name = "Late"
part.Parent = workspace
remote:FireClient(player, part)

task.wait(2)
remote:FireClient(player, part)
```

Client:

```lua
--!strict
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")

remote.OnClientEvent:Connect(function(value)
    print("C:arg", value and value.Name or "nil")
end)

task.wait(6)
```

Transport: in the receive where both arrive, deliver the remote message **before**
the part's creation record.

Expected output:

```text
C:arg nil
C:arg Late
```

Assertions:

- the first message resolves to `nil` because the replica does not exist yet;
- after the creation record has been applied, the second message resolves to
  the part.

### V6. `ServerStorage` has no client service and yields `nil` arguments

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local ServerStorage = game:GetService("ServerStorage")
local Players = game:GetService("Players")

local visible = Instance.new("RemoteEvent")
visible.Name = "Probe"
visible.Parent = ReplicatedStorage

local hidden = Instance.new("RemoteEvent")
hidden.Name = "Hidden"
hidden.Parent = ServerStorage

local secret = Instance.new("Part")
secret.Name = "Secret"
secret.Parent = ServerStorage

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()
task.wait(2)
visible:FireClient(player, secret)
hidden:FireClient(player, "ignored")
print("S:fired")
```

Client:

```lua
--!strict
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")

remote.OnClientEvent:Connect(function(value)
    print("C:arg", value)
end)

local ok = pcall(function()
    return game:GetService("ServerStorage")
end)
print("C:serverStorage", ok)
task.wait(4)
```

Expected output:

```text
C:serverStorage false
S:fired
C:arg nil
```

Assertions:

- `ServerStorage` is absent on the client, so `GetService` raises;
- the visible remote delivers `nil` for the secret part;
- firing the hidden remote does not raise on the server and produces no client
  output.

### V7. Reliable RemoteEvents are ordered across instances

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Players = game:GetService("Players")

local a = Instance.new("RemoteEvent")
a.Name = "A"
a.Parent = ReplicatedStorage

local b = Instance.new("RemoteEvent")
b.Name = "B"
b.Parent = ReplicatedStorage

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()
task.wait(2)
a:FireClient(player, "A1")
b:FireClient(player, "B1")
a:FireClient(player, "A2")
task.wait(2)
```

Client:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local a = ReplicatedStorage:WaitForChild("A")
local b = ReplicatedStorage:WaitForChild("B")

a.OnClientEvent:Connect(function(value) print("C:got", value) end)
b.OnClientEvent:Connect(function(value) print("C:got", value) end)
task.wait(4)
```

Expected output:

```text
C:got A1
C:got B1
C:got A2
```

Assertions:

- ordering holds across different remote instances on one connection;
- all three handlers start in fire order.

### V8. A reliable message waits for a handler

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Players = game:GetService("Players")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()
task.wait(2)
remote:FireClient(player, "one")
remote:FireClient(player, "two")
task.wait(2)
```

Client:

```lua
--!strict
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")

task.wait(3) -- no handler during the arrivals
remote.OnClientEvent:Connect(function(value)
    print("C:got", value)
end)
task.wait(3)
```

Expected output:

```text
C:got one
C:got two
```

Assertions:

- both messages were queued while no handler existed;
- connecting the handler drains the queue in arrival order;
- nothing is dropped.

### V9. A yielding handler does not block later messages

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Players = game:GetService("Players")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()
task.wait(2)
remote:FireClient(player, "first")
remote:FireClient(player, "second")
task.wait(3)
```

Client:

```lua
--!strict
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")

remote.OnClientEvent:Connect(function(value)
    print("C:start", value)
    if value == "first" then
        task.wait(2)
    end
    print("C:end", value)
end)
task.wait(6)
```

Expected output:

```text
C:start first
C:start second
C:end second
C:end first
```

Assertions:

- the second message starts while the first handler is suspended;
- each message runs on its own thread;
- ordering applies to handler start, not completion.

### V10. Unreliable messages are unordered, may drop, and oversize ones drop

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Players = game:GetService("Players")

local u = Instance.new("UnreliableRemoteEvent")
u.Name = "U"
u.Parent = ReplicatedStorage

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()
task.wait(2)
u:FireClient(player, string.rep("x", 2000)) -- over 1000 bytes: dropped
u:FireClient(player, "U1")
u:FireClient(player, "U2")
u:FireClient(player, "U3")
print("S:sent")
task.wait(3)
```

Client:

```lua
--!strict
local u = game:GetService("ReplicatedStorage"):WaitForChild("U")

u.OnClientEvent:Connect(function(value)
    if type(value) == "string" then
        print("C:got", value)
    end
end)
task.wait(6)
```

Transport: drops the oversized message and `U2`, and delivers `U3` before `U1`.

Expected output:

```text
S:sent
C:got U3
C:got U1
```

Assertions:

- the oversized message is dropped without a sender error;
- unreliable delivery is not reliable and not ordered;
- delivered strings are printed in arrival order, not fire order.

### V11. Client-to-server arguments, copies and instance resolution

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

local shared = Instance.new("Part")
shared.Name = "SharedPart"
shared.Parent = workspace

remote.OnServerEvent:Connect(function(player, first, second, third, fourth)
    if typeof(first) == "Instance" then
        print("S:instance", first == shared)
        return
    end
    print("S:player", player:IsA("Player"))
    print("S:table", first.n)
    print("S:function", second)
    local key = next(third)
    print("S:keyType", typeof(key))
    print("S:playerArg", fourth == player)
end)

task.wait(8)
```

Client:

```lua
--!strict
local Players = game:GetService("Players")
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")
local shared = workspace:WaitForChild("SharedPart")

remote:FireServer(shared)

local t = { n = 1 }
remote:FireServer(t, function() end, { [shared] = true }, Players.LocalPlayer)
t.n = 2
task.wait(2)
```

Expected output:

```text
S:instance true
S:player true
S:table 1
S:function nil
S:keyType string
S:playerArg true
```

Assertions:

- a server-created instance resolves to the server's own object;
- a function argument becomes `nil`;
- an `Instance` table key becomes a string;
- a `Player` argument resolves to the same player as the engine-supplied first
  parameter;
- the table is copied at send time, so the later `t.n = 2` is not seen.

### V12. RemoteFunction round trip, return tuple and function argument

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local rf = Instance.new("RemoteFunction")
rf.Name = "RF"
rf.Parent = ReplicatedStorage

rf.OnServerInvoke = function() print("S:bad") return "bad" end -- replaced below
rf.OnServerInvoke = function(_player, tableArg, functionArg)
    print("S:function", functionArg)
    tableArg.x = 99
    return "ok", tableArg, 3
end

task.wait(8)
```

Client:

```lua
--!strict
local rf = game:GetService("ReplicatedStorage"):WaitForChild("RF")

local t = { x = 1 }
local a, b, c = rf:InvokeServer(t, function() end)
print("C:return", a, b.x, c)
print("C:orig", t.x)
```

Expected output:

```text
S:function nil
C:return ok 99 3
C:orig 1
```

Assertions:

- only the last `OnServerInvoke` assignment executes;
- arguments and returns are deep-copied;
- functions become `nil`;
- multiple return values arrive as a tuple.

### V13. RemoteFunction errors propagate and recovery works

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local rf = Instance.new("RemoteFunction")
rf.Name = "RF"
rf.Parent = ReplicatedStorage

local calls = 0
rf.OnServerInvoke = function()
    calls += 1
    print("S:call", calls)
    if calls == 1 then
        error("boom")
    end
    return "recovered"
end

task.wait(8)
```

Client:

```lua
--!strict
local rf = game:GetService("ReplicatedStorage"):WaitForChild("RF")

local ok1, err1 = pcall(function()
    return rf:InvokeServer()
end)
print("C:first", ok1, string.find(tostring(err1), "boom") ~= nil)

local ok2, value = pcall(function()
    return rf:InvokeServer()
end)
print("C:second", ok2, value)
```

Expected output:

```text
S:call 1
C:first false true
S:call 2
C:second true recovered
```

Assertions:

- the callback error reaches the caller's `pcall`;
- the remote remains usable after the error;
- the caller's thread is suspended until the response.

### V14. An invocation queues until `OnServerInvoke` is assigned

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local rf = Instance.new("RemoteFunction")
rf.Name = "RF"
rf.Parent = ReplicatedStorage

task.wait(3)
print("S:assign")
rf.OnServerInvoke = function(_player, value)
    print("S:callback", value)
    return "late"
end
task.wait(5)
```

Client:

```lua
--!strict
local rf = game:GetService("ReplicatedStorage"):WaitForChild("RF")

print("C:before")
local value = rf:InvokeServer("ping")
print("C:value", value)
```

Expected output:

```text
C:before
S:assign
S:callback ping
C:value late
```

Assertions:

- the client yields while no callback exists;
- assigning the callback drains the pending invocation;
- the response returns to the original thread.

### V15. InvokeClient, empty returns and context errors

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Players = game:GetService("Players")

local rf = Instance.new("RemoteFunction")
rf.Name = "RF"
rf.Parent = ReplicatedStorage

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()
task.wait(2)
local count = select("#", rf:InvokeClient(player, "ping"))
print("S:clientReturned", count)

local ok = pcall(function()
    return rf:InvokeServer()
end)
print("S:invokeServerError", ok)
task.wait(4)
```

Client:

```lua
--!strict
local Players = game:GetService("Players")
local rf = game:GetService("ReplicatedStorage"):WaitForChild("RF")

local ok = pcall(function()
    return rf:InvokeClient(Players.LocalPlayer)
end)
print("C:invokeClientError", ok)

rf.OnClientInvoke = function(value)
    print("C:got", value)
    -- returns no values
end

task.wait(8)
print("C:done")
```

Expected output:

```text
C:invokeClientError false
C:got ping
S:clientReturned 0
S:invokeServerError false
C:done
```

Assertions:

- `InvokeClient` is server-only and `InvokeServer` is client-only;
- a client callback that completes with no values is an empty response, not a
  hang;
- the server's `select("#", ...)` sees zero return values.

### V16. Table copying, key conversion, aliasing and cycles

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

local keyPart = Instance.new("Part")
keyPart.Name = "KeyPart"
keyPart.Parent = workspace

remote.OnServerEvent:Connect(function(_player, value)
    if type(value) ~= "table" then
        return
    end
    if value.a and value.b then
        print("S:alias", rawequal(value.a, value.b))
        return
    end
    if value.self == value then
        print("S:cycleArrived")
        return
    end
    local keys: {string} = {}
    for key in value do
        table.insert(keys, typeof(key))
    end
    table.sort(keys)
    print("S:keys", table.concat(keys, ","))
end)

task.wait(8)
```

Client:

```lua
--!strict
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")
local keyPart = workspace:WaitForChild("KeyPart")

local shared = { v = 1 }
remote:FireServer({ a = shared, b = shared })

remote:FireServer({ [keyPart] = true, [true] = "yes", [1] = "numeric" })

local cyclic = {}
cyclic.self = cyclic
local ok, err = pcall(function()
    remote:FireServer(cyclic)
end)
print("C:cyclicError", ok, string.find(tostring(err), "cyclic") ~= nil)

task.wait(4)
```

Expected output:

```text
C:cyclicError false true
S:alias true
S:keys number,string,string
```

Assertions:

- a shared sub-table stays shared within one message;
- `Instance` and boolean keys become strings;
- numeric keys stay numbers;
- a cyclic table is rejected on the sender with a `cyclic` error before any
  message is sent, so the client's error print comes before the server's
  deliveries.

### V17. Tuple positions, trailing nils, functions, numbers and buffers

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

remote.OnServerEvent:Connect(function(_player, ...)
    local count = select("#", ...)
    if count == 0 then
        print("S:empty", count)
        return
    end
    local a, b = ...
    if count == 2 and a == 1 then
        print("S:trailing", count, b)
        return
    end
    print("S:function", a)
    print("S:mid", b)
    local _, _, numberValue, bufferValue = ...
    print("S:numberOk", math.abs(numberValue - 0.3) < 1e-12)
    print("S:buffer", typeof(bufferValue), buffer.len(bufferValue))
end)

task.wait(8)
```

Client:

```lua
--!strict
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")

remote:FireServer()
remote:FireServer(1, nil)
remote:FireServer(function() end, nil, 0.1 + 0.2, buffer.fromstring("abc"))
task.wait(4)
```

Expected output:

```text
S:empty 0
S:trailing 2 nil
S:function nil
S:mid nil
S:numberOk true
S:buffer buffer 3
```

Assertions:

- a zero-argument call delivers zero arguments;
- a trailing `nil` is preserved as a tuple position;
- functions and `nil` arguments become `nil`;
- the double value and the buffer copy survive.

### V18. Destroy replication preserves client-local children

Server:

```lua
--!strict
local x = Instance.new("Folder")
x.Name = "X"
x.Parent = workspace

local y = Instance.new("Folder")
y.Name = "Y"
y.Parent = x

local z = Instance.new("Part")
z.Name = "Z"
z.Parent = y

task.wait(2)
x:Destroy()
print("S:destroyed")
task.wait(3)
```

Client:

```lua
--!strict
local x = workspace:WaitForChild("X")
local y = x:WaitForChild("Y")

local localPart = Instance.new("Part")
localPart.Name = "Local"
localPart.Parent = y

x.Destroying:Connect(function()
    print("C:destroyingX", x.Parent ~= nil, y.Parent ~= nil)
end)
y.Destroying:Connect(function()
    print("C:destroyingY", x.Parent ~= nil, y.Parent ~= nil)
end)

task.wait(6)
print("C:after", x.Parent == nil, y.Parent == nil,
    localPart.Parent == nil, localPart:IsDescendantOf(game))
```

Expected output:

```text
S:destroyed
C:destroyingX true true
C:destroyingY false true
C:after true true true false
```

Assertions:

- the destroy set fires `Destroying` in preorder;
- at `X.Destroying`, `X` is still parented and `Y` is still under `X`;
- at `Y.Destroying`, `X` is already detached;
- the client-local part is not destroyed but loses its parent;
- all replicas end detached.

### V19. Detach and re-entry reuse the replica and resynchronise it

Server:

```lua
--!strict
local ServerStorage = game:GetService("ServerStorage")

local part = Instance.new("Part")
part.Name = "Mover"
part.Color = Color3.fromRGB(255, 0, 0)
part.Parent = workspace

task.wait(2)
part.Parent = ServerStorage
print("S:detached")

task.wait(2)
part.Color = Color3.fromRGB(0, 255, 0)
part.Parent = workspace
print("S:reentered")
task.wait(3)
```

Client:

```lua
--!strict
local part = workspace:WaitForChild("Mover")
part:GetPropertyChangedSignal("Color"):Connect(function()
    print("C:colorChanged", math.floor(part.Color.G * 255 + 0.5))
end)

task.wait(2)
print("C:detached", part.Parent == nil)

task.wait(4)
print("C:same", workspace:FindFirstChild("Mover") == part, part.Parent ~= nil)
```

Expected output:

```text
S:detached
C:detached true
S:reentered
C:colorChanged 255
C:same true true
```

Assertions:

- leaving scope detaches without destroying;
- the connection survives;
- re-entry reuses the same object and applies the value changed while detached.

### V20. Player join: `PlayerAdded`, character and `Loaded`

Server:

```lua
--!strict
local Players = game:GetService("Players")

Players.PlayerAdded:Connect(function(player)
    print("S:added", player.Name, player.Character == nil, player.Parent == Players)
    player.CharacterAdded:Connect(function(character)
        print("S:charAdded", character.Parent == nil,
            character:FindFirstChildOfClass("Humanoid") ~= nil)
    end)
    player.CharacterAppearanceLoaded:Connect(function()
        print("S:appearance")
    end)
end)

task.wait(12)
```

Client (in `StarterPlayerScripts`):

```lua
--!strict
local Players = game:GetService("Players")
local player = Players.LocalPlayer

print("C:local", player ~= nil, player.Name)
print("C:loaded", game:IsLoaded())

local added = 0
Players.PlayerAdded:Connect(function()
    added += 1
end)

local appearance = false
player.CharacterAppearanceLoaded:Connect(function()
    appearance = true
end)

local character = player.Character
if not character then
    character = player.CharacterAdded:Wait()
end
-- The model may be parented after CharacterAdded; allow the remainder of
-- the character's replication to settle before checking the tree.
task.wait(4)
print("C:character", character ~= nil, character.Parent ~= nil,
    character:FindFirstChildOfClass("Humanoid") ~= nil)

task.wait(6)
print("C:addedCount", added)
print("C:appearance", appearance)
```

Harness: the server completes character spawn and appearance loading within
the first two frames, while the client reaches `StarterPlayerScripts` on a later
frame.

Expected output:

```text
S:added Alice true true
S:charAdded true true
S:appearance
C:local true Alice
C:loaded true
C:character true true true
C:addedCount 0
C:appearance false
```

Assertions:

- `PlayerAdded` runs before the character exists and before it is parented;
- `CharacterAdded` runs with the character not yet in `Workspace`;
- `CharacterAppearanceLoaded` is server-only;
- the client's `LocalPlayer` exists and `DataModel.Loaded` has fired;
- the client's later `PlayerAdded` connection does not receive the local
  player;
- the client sees the character in the tree with its `Humanoid`.

### V21. Player leave: removal order and dropped messages

Server:

```lua
--!strict
local Players = game:GetService("Players")
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

local function hook(player: Player)
    player.CharacterRemoving:Connect(function()
        print("S:charRemoving", player.Name)
    end)
end

Players.PlayerAdded:Connect(function(player)
    print("S:added", player.Name)
    hook(player)
end)
for _, player in Players:GetPlayers() do
    print("S:existing", player.Name)
    hook(player)
end

Players.PlayerRemoving:Connect(function(player, reason)
    print("S:removing", player.Name, reason.Name)
    remote:FireClient(player, "late")
    print("S:lateFireOk")
end)

Players.ChildRemoved:Connect(function(child)
    if child:IsA("Player") then
        print("S:childRemoved", child.Name)
    end
end)

task.wait(14)
print("S:count", #Players:GetPlayers())
```

Client A (in `StarterPlayerScripts`):

```lua
--!strict
local Players = game:GetService("Players")

local function hook(player: Player)
    player.CharacterRemoving:Connect(function()
        print("C:charRemoving", player.Name)
    end)
end

Players.PlayerAdded:Connect(function(player)
    print("C:added", player.Name)
    hook(player)
end)
Players.PlayerRemoving:Connect(function(player, reason)
    print("C:removing", player.Name, reason.Name)
end)
Players.ChildRemoved:Connect(function(child)
    if child:IsA("Player") then
        print("C:childRemoved", child.Name)
    end
end)

task.wait(14)
print("C:count", #Players:GetPlayers())
```

Harness: client A joins at frame 1, client B (`Bob`) joins at frame 4 and
disconnects at frame 10 while alive and spawned.

Expected output:

```text
S:added Alice
S:added Bob
C:added Bob
S:removing Bob Unknown
S:lateFireOk
S:charRemoving Bob
S:childRemoved Bob
C:removing Bob Unknown
C:charRemoving Bob
C:childRemoved Bob
S:count 1
C:count 1
```

Assertions:

- `PlayerRemoving` precedes the character removal and the `Player` removal on
  both peers;
- the client sees the same lifecycle order as the server;
- a remote fired to a player during `PlayerRemoving` does not raise and is not
  delivered;
- the reason for a normal disconnect is `Unknown`.

### V22. Containers and the client startup order

Place configuration: a `LocalScript` `RF` in `ReplicatedFirst`; a `ModuleScript`
`Shared`, a `LocalScript` `Bad` and a `RemoteEvent` `Probe` in
`ReplicatedStorage`; a `Part` `Secret` in `ServerStorage`; a `Script` `Boot` in
`ServerScriptService`; a `LocalScript` `SP` in `StarterPlayerScripts`.

`RF`:

```lua
--!strict
print("C:rf", game:IsLoaded(), game:GetService("Players").LocalPlayer ~= nil)
local ok = pcall(function()
    return game:GetService("ServerStorage")
end)
print("C:rfServerStorage", ok)
local ok2 = pcall(function()
    workspace.FilteringEnabled = false
end)
print("C:filteringWrite", ok2, workspace.FilteringEnabled)
```

`Bad`:

```lua
--!strict
print("C:bad")
```

`Boot`:

```lua
--!strict
local part = Instance.new("Part")
part.Name = "WorldPart"
part.Parent = workspace

local secret = Instance.new("Part")
secret.Name = "Secret"
secret.Parent = game:GetService("ServerStorage")
print("S:boot")
```

`SP`:

```lua
--!strict
workspace:WaitForChild("WorldPart", 2)
print("C:sp", game:IsLoaded(),
    game:GetService("ReplicatedStorage"):FindFirstChild("Shared") ~= nil)
print("C:world", workspace:FindFirstChild("WorldPart") ~= nil)
print("C:secret", workspace:FindFirstChild("Secret") ~= nil)
```

Expected output:

```text
S:boot
C:rf false true
C:rfServerStorage false
C:filteringWrite false true
C:sp true true
C:world true
C:secret false
```

Assertions:

- `ReplicatedFirst` scripts run before `DataModel.Loaded` and have
  `LocalPlayer`;
- `ServerStorage` is unavailable on the client;
- `FilteringEnabled` reports `true` and cannot be written from a script;
- `StarterPlayerScripts` run after `Loaded`, with `ReplicatedStorage` content
  present;
- a `LocalScript` in `ReplicatedStorage` does not run;
- `ServerStorage` content never appears in `Workspace` or anywhere on the
  client.

### V23. Streaming: stream-in, `Loaded`, persistent models

Place configuration: `StreamingEnabled = true`, `StreamingMinRadius = 64`,
`StreamingTargetRadius = 512`, `StreamOutBehavior = Opportunistic`. The server
creates a `Near` part at the origin, a `Far` part at `(5000, 0, 0)`, an
`AtomicFar` model at `(5000, 0, 0)` with `ModelStreamingMode = Atomic`, a
`PersistentModel` with `ModelStreamingMode = Persistent`, and a part-less
`ContainerModel`. On `PlayerAdded`, the server sets the player's
`ReplicationFocus` to a part at the origin. A `ReplicatedFirst` `LocalScript`
`PersistentWatch` listens for `PersistentLoaded`; the harness delivers the
persistent models and that event at frame 6, after the initial snapshot.

`PersistentWatch`:

```lua
--!strict
local Workspace = game:GetService("Workspace")
local Players = game:GetService("Players")

Workspace.PersistentLoaded:Connect(function(player)
    print("C:persistentLoaded", player == Players.LocalPlayer)
end)

task.wait(12)
```

Client (`StarterPlayerScripts`):

```lua
--!strict
local Workspace = game:GetService("Workspace")

local near = Workspace:WaitForChild("Near", 3)
local far = Workspace:WaitForChild("Far", 0)
print("C:loaded", game:IsLoaded())
print("C:near", near ~= nil)
print("C:far", far ~= nil)
print("C:atomicFar", Workspace:FindFirstChild("AtomicFar") ~= nil)
print("C:container", Workspace:FindFirstChild("ContainerModel") ~= nil)
print("C:persistentAtStart", Workspace:FindFirstChild("PersistentModel") ~= nil)

local ok = pcall(function()
    Workspace.StreamingEnabled = false
end)
print("C:streamingWrite", ok)

task.wait(6)
print("C:persistentAfter", Workspace:FindFirstChild("PersistentModel") ~= nil)
```

Expected output:

```text
C:loaded true
C:near true
C:far false
C:atomicFar false
C:container true
C:persistentAtStart false
C:streamingWrite false
C:persistentLoaded true
C:persistentAfter true true
```

Assertions:

- `DataModel.Loaded` is true when `StarterPlayerScripts` run;
- near content is streamed in, far parts and far atomic models are absent;
- a part-less `Legacy` model container is present;
- persistent models are not part of `DataModel.Loaded` and arrive before
  `PersistentLoaded`;
- an early `ReplicatedFirst` listener observes `PersistentLoaded` on the
  client; a later connection may miss it;
- `StreamingEnabled` cannot be changed from a script at runtime.

### V24. Streaming: stream-out and re-stream preserve the replica

Place configuration as in V23, with `StreamingTargetRadius = 256`. The server
creates `FocusA` at the origin, `FocusB` at `(5000, 0, 0)` and a `Near` part at
the origin, and sets the player's `ReplicationFocus` to `FocusA`. It switches to
`FocusB` at frame 3 and back to `FocusA` at frame 8.

Server:

```lua
--!strict
local Players = game:GetService("Players")

local a = Instance.new("Part")
a.Name = "FocusA"
a.Anchored = true
a.CFrame = CFrame.new(0, 0, 0)
a.Parent = workspace

local b = Instance.new("Part")
b.Name = "FocusB"
b.Anchored = true
b.CFrame = CFrame.new(5000, 0, 0)
b.Parent = workspace

local near = Instance.new("Part")
near.Name = "Near"
near.Anchored = true
near.CFrame = CFrame.new(0, 0, 0)
near.Parent = workspace

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()
player.ReplicationFocus = a

task.wait(3)
player.ReplicationFocus = b
print("S:focusB")

task.wait(5)
player.ReplicationFocus = a
print("S:focusA")
task.wait(4)
```

Client:

```lua
--!strict
local Workspace = game:GetService("Workspace")

local near = Workspace:WaitForChild("Near", 3)
print("C:near", near ~= nil)

local removed = false
Workspace.ChildRemoved:Connect(function(child)
    if child == near then
        removed = true
        print("C:removed", near.Parent == nil)
    end
end)

local parentChanged = false
near:GetPropertyChangedSignal("Parent"):Connect(function()
    parentChanged = true
end)

task.wait(4)
print("C:out", removed, near.Parent == nil)

local again = Workspace:WaitForChild("Near", 5)
print("C:in", again == near, near.Parent ~= nil, parentChanged)
```

Expected output:

```text
C:near true
S:focusB
C:removed true
C:out true true
S:focusA
C:in true true true
```

Assertions:

- stream-out detaches the part and fires `ChildRemoved` on `Workspace`;
- the part is not destroyed; its connection survives;
- re-streaming returns the same object;
- local references remain valid across the cycle.

### V25. Network ownership: server assignment, client simulation, errors

Server:

```lua
--!strict
local Players = game:GetService("Players")

local part = Instance.new("Part")
part.Name = "Ball"
part.Parent = workspace

local anchored = Instance.new("Part")
anchored.Name = "Anchor"
anchored.Anchored = true
anchored.Parent = workspace

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()

print("S:auto", part:GetNetworkOwnershipAuto(), part:GetNetworkOwner() == nil)
part:SetNetworkOwner(player)
print("S:owner", part:GetNetworkOwner() == player, part:GetNetworkOwnershipAuto())
part:SetNetworkOwner(nil)
print("S:server", part:GetNetworkOwner() == nil)
part:SetNetworkOwnershipAuto()
print("S:autoAgain", part:GetNetworkOwnershipAuto())

local can, reason = anchored:CanSetNetworkOwnership()
print("S:anchoredCan", can, string.find(reason, "Anchored") ~= nil)
local ok, err = pcall(function()
    anchored:SetNetworkOwner(player)
end)
print("S:anchoredError", ok, string.find(tostring(err), "Anchored") ~= nil)

part:SetNetworkOwner(player)
task.wait(4)
print("S:pos", math.floor(part.Position.X + 0.5))
```

Client:

```lua
--!strict
local part = workspace:WaitForChild("Ball")

local ok, err = pcall(function()
    part:SetNetworkOwner(nil)
end)
print("C:setError", ok, string.find(string.lower(tostring(err)), "server") ~= nil)

task.wait(2)
part.CFrame = CFrame.new(5, 5, 5)
print("C:moved")
```

Expected output:

```text
S:auto true true
S:owner true false
S:server true
S:autoAgain true
S:anchoredCan false true
S:anchoredError false true
C:setError false true
C:moved
S:pos 5
```

Assertions:

- automatic ownership starts on the server;
- `SetNetworkOwner(player)` makes the client the owner and turns automatic off;
- `SetNetworkOwner(nil)` returns ownership to the server;
- `SetNetworkOwnershipAuto()` restores automatic mode;
- an anchored part cannot be assigned an owner and reports a reason;
- the ownership API is server-only;
- the owning client's transform change reaches the server.

### V26. Attributes and tags replicate; tags replace as a set

Server:

```lua
--!strict
local part = Instance.new("Part")
part.Name = "PoweredPart"
part.Parent = workspace
part:SetAttribute("Power", 42)
part:AddTag("Powered")

task.wait(2)
part:AddTag("Charged")
local tags = part:GetTags()
table.sort(tags)
print("S:tags", table.concat(tags, ","))
task.wait(3)
```

Client:

```lua
--!strict
local part = workspace:WaitForChild("PoweredPart")
print("C:attr", part:GetAttribute("Power"), part:HasTag("Powered"))

part:AddTag("LocalOnly")
task.wait(4)
local tags = part:GetTags()
table.sort(tags)
print("C:tags", table.concat(tags, ","))
```

Expected output:

```text
C:attr 42 true
S:tags Charged,Powered
C:tags Charged,Powered
```

Assertions:

- attributes and tags replicate with the instance;
- the server's later tag change sends the complete set;
- the client's local `LocalOnly` tag is overwritten by that set.

### V27. Property change and remote have no relative order

Server:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Players = game:GetService("Players")

local remote = Instance.new("RemoteEvent")
remote.Name = "Probe"
remote.Parent = ReplicatedStorage

local part = Instance.new("Part")
part.Name = "Before"
part.Parent = workspace

local player = Players:GetPlayers()[1] or Players.PlayerAdded:Wait()
task.wait(2)
part.Name = "After"
remote:FireClient(player, "check")
task.wait(3)
```

Client:

```lua
--!strict
local remote = game:GetService("ReplicatedStorage"):WaitForChild("Probe")
local part = workspace:WaitForChild("Before")

remote.OnClientEvent:Connect(function()
    print("C:atRemote", part.Name)
end)

task.wait(6)
print("C:after", part.Name)
```

Transport: in the receive where both arrive, deliver the remote message **before**
the property update.

Expected output:

```text
C:atRemote Before
C:after After
```

Assertions:

- the remote handler can observe the old property value;
- the property update is applied later in the same receive;
- a script must not assume "property then remote" ordering.

## 5. Open questions

The decisions in this document are canonical for rustblox. Each item records the
alternative or the reason the source is insufficient, so a later spec can change
the decision deliberately rather than accidentally.

### 5.1 Local writes and replica lifetime

1. **Client `Destroy()` of a server replica.** Canonical: it is local, the
   replica is gone, and later replication records for that identity are ignored
   on that client. The original engine's behaviour after the client locally
   destroys a server instance is not documented. An alternative is to recreate
   the replica on the next server update; that would surprise scripts holding
   the destroyed reference.
2. **Re-entry identity for ordinary parenting.** Canonical: detach and re-entry
   reuse the same replica, including for `Parent = nil`/`ServerStorage` moves,
   not only streaming. Streaming documentation explicitly keeps Luau state
   across stream-out [S12]; ordinary replication is inferred to behave the same
   way. The alternative is a fresh replica on re-entry.
3. **Reference properties to out-of-scope instances.** Canonical: a property
   whose value references an instance the receiver cannot see becomes `nil` and
   is not retried later. Whether the original engine re-sends the property when
   the target enters scope is unknown.
4. **Client-local tag/attribute overwrite timing.** Canonical: the server sends
   tags as a complete set and attributes individually; a local change survives
   until the server next changes that data. This matches R2 but the exact
   per-packet granularity is not public.

### 5.2 Ordering and coalescing

1. **How many `Changed` signals a burst produces.** Canonical: zero or more,
   always in order and ending at the final value. The original engine coalesces
   property changes but does not publish its batching policy.
2. **Cross-instance delivery order.** Canonical: no atomicity and no order
   guarantee beyond ancestor-before-descendant and per-instance/per-property
   order. A stronger total order would be observable, but the public reference
   explicitly declines to guarantee one [S3].
3. **Same-value server writes.** Canonical: no replication record, so a
   client-local divergence is not repaired. An alternative is a periodic full
   resync; that is not documented and would be expensive.
4. **Queued reliable messages across different remote instances.** Canonical:
   per-instance FIFO queues; no relative order is promised when handlers connect
   at different times. The public reference promises in-order delivery to a
   connected handler, not a cross-instance drain order [S4].

### 5.3 Attributes

1. **Attribute replication limits.** Canonical: the 64-attribute, 50-character
   name and 50-character string-value limits apply to prediction sync under
   server authority [S21]. Whether ordinary attribute replication has the same
   limits is unknown; R2 imposes no such limits.
2. **Client attribute writes in classic mode.** Canonical: local only, exactly
   like property writes. Under server authority, predicted attributes are
   synchronised through the simulation channel only inside bound callbacks.
3. **Attribute change granularity.** Canonical: individual `(name, value)`
   records. The original engine may coalesce several attribute changes into one
   update; scripts can only rely on the final values and the `AttributeChanged`
   signals they observe.

### 5.4 Remote limits, queues and functions

1. **Reliable payload ceiling.** Canonical: 65,536 bytes, raising on the sender.
   The public reference gives no reliable ceiling; the only documented numeric
   payload limit is 1000 bytes for unreliable messages [S6]. The original
   engine's behaviour for a very large reliable message may instead be a drop
   with a log entry.
2. **Unreliable size accounting.** Canonical: the 1000-byte limit applies to the
   encoded payload after compression. The reference warns that buffers and other
   object types are compressed, so a script cannot reliably predict the encoded
   size [S6]. The exact boundary and the compression policy are not public.
3. **Queue capacities.** Canonical: 256 messages or 1 MiB per queue, dropping
   the newest and logging. The reference says only that the queue is limited in
   count and memory [S4]. The original values are not public.
4. **RemoteFunction pending-callback overflow.** Canonical: the invocation is
   discarded and logged, and the caller remains suspended forever. An
   alternative is to raise on the caller; the reference does not say [S4].
5. **Empty RemoteFunction return.** Canonical: a callback that completes with no
   values returns an empty tuple and the caller resumes. The `RemoteFunction`
   reference says "If the client doesn't return a value, the server yields
   forever" [S7]; this is read as "never completes", not "returns no values".
6. **Nested remote functions.** Canonical: allowed. A callback that invokes a
   remote function back into the still-waiting caller can deadlock; the engine
   does not detect it. The reference does not discuss re-entrancy.
7. **InvokeClient when the client has no replica of the RemoteFunction.**
   Canonical: the server waits indefinitely (the client cannot run the
   callback); it raises only on disconnect. The reference does not say.
8. **Function arguments in returned tables.** Canonical: converted to `nil` at
   any depth. The documented function limitation discusses top-level arguments;
   deep conversion follows from the table copy rules [S4].

### 5.5 Streaming

1. **`StreamingEnabled` default.** Canonical: `true` for new places, stored
   value for a loaded place. The reference says new Studio places enable it by
   default [S12]; it does not state a host default for a bare `Workspace`.
2. **Streaming property scriptability.** The streaming guide says the streaming
   properties are not scriptable [S12], while the API dump carries no
   `NotScriptable` tag on most of them [T1]. Canonical: runtime writes raise;
   place loading and Studio may set them. This might require a curated
   scriptability rule rather than relying on the dump.
3. **`DataModel.Loaded` and streamed content.** Canonical: `Loaded` waits only
   for the non-streamed initial snapshot; streamed parts may arrive before or
   after it. The reference says streamed content may be missing at join but does
   not pin the exact boundary [S3][S12].
4. **`PersistentLoaded` and `Loaded` order.** Canonical: `Loaded` first, then
   persistent models, then `PersistentLoaded`. The reference says experience
   loading happens before persistent loading [S11], and the event fires on both
   server and client [C11]. Events are not replayed to a listener that connects
   after they fired, so a client script that runs after `Loaded` may miss it;
   the canonical test listens from `ReplicatedFirst`.
5. **`ReplicatedFirst` runtime changes.** Canonical: the initial pre-pass is
   once, later changes replicate incrementally. The data-model page says the
   contents are replicated "only once" [S2]; this may instead mean that
   `ReplicatedFirst` is never updated after join.
6. **Per-player container scope.** Canonical: server-created `PlayerGui` and
   `Backpack` descendants replicate only to the owning player. `PlayerGui`
   carries the historical `PlayerReplicated` tag [T1], which R4 stores but does
   not interpret.
7. **Streaming model edge cases.** Exact priority, retention beyond the target
   radius, predictive prefetch areas, SLIM and `EnableSLIMAvatars` are out of
   scope. The canonical rules above describe only the observable membership of
   the client's tree.
8. **Stream-out of client-created instances.** Canonical: exempt unless under a
   server-created instance, as documented [S12]. The exact treatment when a
   client-created instance is under a streamed server part is not specified.

### 5.6 Serialisation

1. **Non-string key text.** Canonical: Luau `tostring(key)`. The text for a
   table/function userdata includes an address and is not stable; two keys can
   collide. Scripts must not rely on the text. The reference says only that
   non-string keys become strings [S4].
2. **Shared sub-tables within one message.** Canonical: alias-preserving.
   Whether the original engine preserves internal aliasing is not documented;
   a copy that duplicated shared sub-tables would be valid under "tables are
   copied".
3. **Cycles.** Canonical: always rejected with a sender error, including in
   Studio. Community reports show Studio sometimes accepts cycles while live
   servers reject them [C5]; rustblox chooses the safe live behaviour.
4. **Unsupported value types.** Canonical: functions and threads become `nil`;
   userdata becomes `nil` unless it is an `Instance` or supported datatype. The
   function-to-`nil` rule is documented [S4]; the other conversions follow the
   same principle.
5. **Buffer support.** Canonical: buffers cross as byte copies and count after
   encoding. The reference mentions buffers being encoded and compressed in
   unreliable events [S6], but does not define the boundary.
6. **Native `vector` values.** Canonical: unsupported and converted to `nil`
   until a mapping is defined. The `Vector3` datatype is supported.
7. **Instance resolution while detached or streamed out.** Canonical: a
   receiver resolves an identity if it retains any replica, even one parented to
   `nil`. The reference only discusses "not visible" instances and the
   replication race [S4][C6].
8. **Nil tuple positions.** Canonical: preserved, including trailing nils. The
   reference warns against `nil` values in tables but does not discuss tuple
   arity.

### 5.7 Network ownership

1. **Client-side getters.** Canonical: the whole Network Ownership API is
   server-only, including `GetNetworkOwner` and `GetNetworkOwnershipAuto`,
   following community-observed engine errors [C3]. The public reference does
   not state the restriction on the getters.
2. **Automatic assignment policy.** Canonical: qualitative proximity plus
   client capacity, per S13. The exact radius, hysteresis, reassignment cadence
   and treatment of complex mechanisms are not public.
3. **Detached parts.** Canonical: `CanSetNetworkOwnership` reports `false` and
   `SetNetworkOwner` raises for a part not in `Workspace`. The reference says
   only that ownership applies to physically simulated parts [S14].
4. **Owner leaving.** Canonical: the departing owner's assemblies revert to
   automatic ownership; another client or the server may receive them. The
   reference does not describe the transfer.
5. **Ownership of anchored assemblies within a mechanism.** Canonical:
   anchoring one assembly moves only that assembly to server ownership and
   unanchoring restores its previous state, per S13. The observable timing of
   the move relative to the anchor write is not pinned.
6. **Ownership and streaming.** Canonical: client simulation is limited to
   streamed areas and streamed-out assemblies stop simulating locally [S12].
   The exact interaction when an owned assembly streams out is not specified.

### 5.8 Server authority

1. **Prediction details.** The rollback, resimulation, `BindToSimulation`,
   input-action and prediction-status rules belong to a future prediction/physics
   spec. This document fixes only the direction rule: prediction never makes a
   client's state authoritative.
2. **Attribute and property sync granularity.** The reference says mismatches
   trigger a rollback and that attributes are the primary custom-state channel
   [S21]. Which properties are synchronised, and in what units, is deferred.
3. **Mixed classic and server-authority places.** The setup requirements make
   the mode place-wide [S21]; rustblox will not support a per-script or
   per-container mode switch. This is a decision, not an open question.

### 5.9 Player lifecycle

1. **`PlayerAdded` for the local player.** Canonical: the local `Player` is in
   `Players` before client scripts run, and client scripts do not observe its
   `PlayerAdded`. This matches the reference's solo-playtest warning [S9] and
   the 2019 report [C1]. The alternative, replaying the event to a later
   connection, is not documented.
2. **`LocalPlayer` in `ReplicatedFirst`.** Canonical: guaranteed non-`nil`.
   Older documentation and community reports disagree [C2]; the modern loading
   order and the 2018 announcement support the guarantee.
3. **`PlayerRemoving` versus `CharacterRemoving`.** Canonical: `PlayerRemoving`
   first, then `CharacterRemoving`, then removal from `Players` [S9][C9]. The
   reference documents `PlayerRemoving` before `ChildRemoved` but does not
   order it against `CharacterRemoving`.
4. **Destroy after leave.** Canonical: the server destroys the `Player` and the
   character after their handlers, as a deferred `Destroy()` [C8]. Whether the
   character is always destroyed together with the `Player`, or separately on
   respawn, follows R2's `Destroy` rules and the 2023 announcement.
5. **Client-side `CharacterAdded` parent state.** Canonical: the client sets
   `Player.Character` and fires `CharacterAdded` before the model is parented to
   `Workspace`, mirroring the documented server order [S10]. The client's
   replication stream could legitimately parent first; scripts should not rely
   on `Parent == nil` in the handler.
6. **Character destruction on respawn.** Canonical: the old character receives
   `CharacterRemoving`, is removed, and is destroyed after handlers [C8]. The
   exact interleaving with the new character's `CharacterAdded` is not pinned;
   the new character is a distinct model with a distinct identity.
7. **Player object after disconnect.** Canonical: the replica is destroyed after
   `PlayerRemoving` and `ChildRemoved`. Holding a reference after that yields a
   destroyed instance, consistent with R2.

### 5.10 Containers and services

1. **Services on the client.** Canonical: `ServerStorage` and
   `ServerScriptService` are absent, so `GetService` raises. The reference says
   they are never replicated [S17][S18]; the exact `GetService` error text is not
   specified.
2. **`PlayerScripts` access.** Canonical: client-only, `NotReplicated`; the
   server cannot see its contents. The data-model page says the server cannot
   access the container [S2].
3. **Starter container copy timing.** Canonical: `StarterPlayerScripts` copies
   after `DataModel.Loaded`; `StarterGui`/`StarterPack` copy per spawn;
   `StarterCharacterScripts` copy into the character. The exact order among the
   three spawn copies and the character's own replication is not public.
4. **`ReplicatedStorage` script execution.** Canonical: `LocalScript`s do not
   run there, and `Script`s run only when their `RunContext` makes them
   eligible, per the class reference [S16] and R3.
5. **A `RemoteEvent` in `ServerStorage`.** Canonical: no client replica, so
   messages are discarded and logged. The reference requires the remote to be
   visible to both sides [S4][S5].
6. **`FilteringEnabled` reported value.** Canonical: reading it returns `true`
   and writing it raises, because the property is discontinued, hidden and
   `NotReplicated` [S11][T1]. The reference does not say what a discontinued
   property should report; `true` is chosen to make the always-on rule visible
   and testable.

## 6. Non-goals and compatibility notes

- **Wire protocol.** Packet framing, field encoding, compression, delta
  encoding, sequencing, retransmission and congestion control are a separate
  spec. This document constrains only what scripts observe.
- **No non-filtering mode.** The historical pre-filtering replication of client
  instance and property changes is not implemented and is not configurable
  [C10].
- **Server is not a trust boundary by itself.** The authority rules say what the
  engine replicates; they do not validate gameplay. Remote arguments, especially
  client-owned physics and `Touched`, must be validated by server scripts [S13].
- **`NotReplicated` is not "invisible".** Specialised channels carry base-part
  transforms, visual state, physics and script start state. Implementers must
  consult the subsystem that owns a property rather than treating the tag as a
  blanket "no client value" rule.
- **`rbx-variant::Variant` is not the remote value model.** `Variant` describes
  property values. The remote codec must also handle Luau tables, buffers,
  functions, threads, enum items and instance references; those are script
  values, not property variants.
- **Limits are policy.** The documented 500-per-second and 1000-byte numbers are
  the compatibility floor. The 65,536-byte reliable ceiling and queue sizes are
  rustblox policy and may be revisited without changing script semantics beyond
  the documented error/drop behaviour.
- **Streaming is a membership filter, not a second data model.** A streamed-out
  instance still exists on the client as a detached replica; a client-created
  instance is never replaced by a server instance, and a server instance is
  never replaced by a client instance.
- **Tests are deterministic.** The provided vectors use frame counts and
  explicit transport ordering; they do not depend on wall-clock time, random
  drops or the host's scheduler beyond the frame loop above.

## Implementation notes (this repository)

These notes record how `crates/rbx-net` implements this specification and
where the implementation has to work around a missing `rbx-dom` API. They are
normative for the current code and should be revised with the code.

### Layout and protocol

`rbx-net` is split into `transport` (the delivery contract and the in-memory
loopback), `wire` (frame layout and checked primitives), `value` (the
`NetValue` model, the table graph and the codec), `message` (handshake,
replication, remotes and ownership messages), `server`, `client`, `classes`,
`rate` and `remote` (bounded queues).

The wire format is specified in `docs/spec/net-protocol.md`. The server and
client obey the reliability split there: replication, reliable events and
remote functions are separate reliable-ordered lanes, unreliable events are a
best-effort lane, and the receiver may apply the lanes in either order. The
default is replication first; `ReceiveOrder::RemotesFirst` reproduces the
receive where a remote message is handled before the instance or property
record that arrived with it. Because rbx-net exposes events to its host as a
queue rather than running script handlers itself, the order is observable for
instance references (an unstaged replica resolves to `nil`) and for the state
the host reads after the receive, not for a handler-time property read.

### The replica tree

The server's data model and every client replica are normal reflection-backed
`Dom` values. A replica is created with `Dom::create_for_load`, which accepts
known concrete classes that `Instance.new` refuses, including services,
`Terrain`, `PlayerGui` and `Player`, while still rejecting unknown and abstract
classes (see `docs/spec/dom-instance.md` section 16 for the class rule and its
approximation). The replica's reflected defaults are materialised at creation.

Replicated state is applied with `Instance::load_property`. That method
validates the declared property's existence, type, coercions, enum item and
reference class, but does not apply the `ReadOnly` and `NotScriptable`
script-access tags, so values that reached the client through the authoritative
creation record or a replicated property record are restored. Client scripts
still go through the script-facing write path.

On the server, accepting a connection for a `Player` creates that player's
`PlayerGui` with `create_for_load` when the host has not supplied one. The
container is parented before the join snapshot is computed, so it follows the
per-player scoping rule (3.3): the owner's client receives it, other clients do
not. A host may supply its own `PlayerGui`; the server then keeps it.

Server-only services remain absent from a client replica because they are
tagged `NotReplicated` and never enter the replicated scope, not because the
replica registry hides them. Refusing a script-facing `GetService` for them is
part of the script host's service policy; the replication layer itself never
creates a server-only service on a client.

### Net ids, scope and replication

- Net ids are assigned lazily, before the first message that names an
  instance, and are never reused. An instance that has never been replicated
  and is not referenced has no id.
- Scope is recomputed by a preorder walk of the server tree when a structural
  event, a `CFrame`/`Position` change, a focus change, a streaming setting or a
  memory-pressure change invalidates it. Property-only sends use the
  differential set captured from the DOM event queue; they do not walk the
  tree.
- The server drains the DOM event queue at the start of every send phase and
  keeps the occurrences for the host through `take_dom_events`. A host that
  also dispatches DOM signals must use that list rather than calling
  `Dom::drain_events` itself; replication has already observed the changes.
- A receive applies all `Create` records in a replication batch by first
  materialising their replicas detached, then applying state and parenting in
  record order. A property that references another instance created in the
  same batch therefore resolves instead of becoming `nil`.
- Property, attribute and tag coalescing is per send phase. The surviving
  value is read from the server tree at serialisation time, so a burst ending
  in a value sends that value once. Same-value writes produce no event and no
  record, exactly as 3.6.1 says.
- `Name` is synthesized into every create and resync because the DOM does not
  store it in the property map. `NotReplicated` properties, `Parent` and
  `ClassName` never appear in the ordinary path.
- Service roots are created through `DataModel:GetService`, which parents the
  service immediately. The client applies the creation state right after, and
  rbx-net never dispatches DOM signals itself, so a host that drains and
  dispatches the queue after the receive still observes the service with its
  replicated state. A future replica constructor would let services follow the
  same state-before-parent order as other instances.
- Attribute records are individual `(name, value)` entries; tags are always
  the complete sorted set. A re-entry sends `Resync` before the re-attaching
  `Reparent`, so the client applies state first and then parents the replica.
- The initial scope walk places `ReplicatedFirst` before the other
  data-model roots and skips starter template services (`StarterGui`,
  `StarterPack`, `StarterPlayer` and the starter script containers), which the
  host copies into player containers rather than replicating as a tree.
- A destroy set is emitted once per client that ever received the instance,
  in the server's preorder. Before destroying, the client detaches every
  direct child of each destroyed replica that is not itself in the set, so
  client-only descendants survive with a `nil` parent. The identities are then
  retired and later records for them are ignored.
- `SnapshotComplete` is sent after the initial replication frames. The client
  queues `Loaded` at the end of that receive phase, so the host observes it
  after the initial instances have been applied.
- A client may destroy a server replica locally with
  `ReplicationClient::destroy_local`; the identity is retired on that client
  and later records are ignored, per 5.1.

### Streaming

`StreamingConfig` mirrors the place settings. It defaults to disabled in
`ServerConfig` because `rbx-net` is not a place loader and a bare server has
no meaningful focus; the host copies the stored settings in when it loads a
place. Radii default to the documented 64 and 1024 studs, stream-out defaults
to `LowMemory`, and non-atomic models default to the legacy behavior.
`StreamingConfig` is authoritative for the filter; a host that needs scripts
to read consistent `Workspace` streaming properties should mirror the config
onto the server's `Workspace` instance.

A replication focus is a position set through
`set_replication_focus`/`set_replication_focus_instance`; without one the
origin is used. A part streams in at the target radius. With
`StreamOutBehavior::Opportunistic` it streams out beyond the target;
with `LowMemory` it is retained there until `set_memory_pressure(true)`, and
content inside the minimum radius is never streamed out. `Persistent` models
are included as one unit after the initial snapshot (the client's `Loaded`
event precedes them), a part-less `Atomic` model replicates, an `Atomic` model
with parts follows any visible part as one unit, `Nonatomic` models keep their
non-part descendants while parts follow themselves, and `Improved` hides a
model container whose parts are all outside scope. Persistent-per-player registration is explicit through
`add_persistent_player`/`remove_persistent_player`. Stream-in and re-entry use
`Create`, `Resync` and `Reparent`, so the replica object and any Luau
reference survive the cycle.

### Remotes

- Server-to-client remote events are queued at the call and flushed in the
  send phase. A message for a remote the client does not yet have is
  discarded with a diagnostic; there is no queue for an unseen remote.
- A reliable event with no handler is queued per `(remote, direction, sender)`
  on the receiver. A client-to-server queue is keyed by remote and sender; a
  server-to-client queue is keyed by remote. Each queue holds 256 messages or
  1 MiB, whichever comes first, and drops the newest with
  `Remote event invocation discarded`. Connecting a handler drains the queue
  in FIFO order; server queues for one remote drain in sender order.
- An unreliable event with no handler is dropped. Oversized unreliable
  payloads are dropped by the sender without an error; reliable payloads over
  65,536 bytes raise a typed error before anything is sent.
- `RemoteFunction` invocation and response are explicit:
  `invoke_server`/`invoke_client` return a `CallId`, a host answers with
  `respond_to_invocation`, and the answer reaches the peer as a client event
  or server event. If the session ends while a call is outstanding, the call
  is cancelled; the host observes `ClientEvent::Disconnected` or
  `ServerEvent::ClientDisconnected` and drops it. There is no script thread
  to raise the original engine's invocation error on. A missing callback
  queues the invocation with the same bound as events and drains when
  `set_function_ready` turns it on. An empty
  return tuple is a normal completed call. An error result carries the
  responder's text and reaches the caller as `Err`.
- The client's three outbound buckets are independent and hold 500 messages
  each, refilled by the client's tick rate. Reliable events and function
  invocations wait in FIFO order when the bucket is empty; unreliable events
  are dropped. Server-to-client traffic has no fixed message-rate cap.
- The rate buckets and payload accounting follow section 3.11 exactly; the
  codec measures the encoded argument tuple, excluding frame overhead.

### Ownership

The implementation models ownership per instance, not per assembly: a part's
`OwnershipState` is automatic, server-owned, or owned by one client. A part
with no recorded state is automatic, so `SetNetworkOwner(nil)` on an untouched
part changes it to explicit server ownership and sends a record.
`set_network_owner`, `set_network_ownership_auto`, `network_owner` and
`network_ownership_auto` are server-side APIs. Anchored parts and parts that
are not under `Workspace` are rejected before any message exists. Changes
broadcast an `Ownership` operation to every client that knows the part; a
disconnecting owner's parts become automatic and are broadcast to the
remaining clients. There is no transform upload and no physics simulation in
this revision; those belong to the physics subsystem.

### Player association and lifecycle

`connect` may associate a server `Player` instance with a connection. The
welcome message carries its net id and the scope walk restricts that player's
`PlayerGui`/`Backpack` subtrees to that client. `PlayerAdded`,
`CharacterAdded`, `PlayerRemoving` and the rest of 3.14 are signal-level
behaviour of the script host; `rbx-net` provides the replicated `Player`
object and the per-client scope but does not run or sequence those signals
itself.

### Limits and errors

`MAX_RELIABLE_PAYLOAD` (65,536), `MAX_UNRELIABLE_PAYLOAD` (1,000),
`QUEUE_MAX_MESSAGES` (256), `QUEUE_MAX_BYTES` (1 MiB),
`CLIENT_MESSAGES_PER_SECOND` (500) and the frame limit (4 MiB) are exported as
constants. Errors are a typed `NetError` over `CodecError`, `ProtocolError`,
`TransportError` and `DomError`; a malformed frame or a state operation the
DOM rejects closes the client session rather than panicking. Diagnostics such
as a dropped invocation are available from `take_diagnostics`.

### Test coverage

`crates/rbx-net/tests/loopback.rs` drives a server and up to two clients over
loopback and covers the vectors that do not need a script host: P1-P4 (codec,
sharing, cycles, keys), P5/P6 (handshake and version rejection), P7 (creation
state and ordering), P8 (coalescing and same-value writes), P9 (destroy order
and client-local children), P10 (detach/re-entry identity and resync order),
P11/P12 (reliable vs unreliable ordering and transport drops), P13/P14
(payload limits), P15 (both missing-handler queues and their overflow) and
P16 (ownership and release on disconnect). Streaming coverage includes
stream-out/re-stream identity, `LowMemory` pressure, persistent, atomic and
non-atomic models, and player-scoped containers. Remote-function coverage
includes both directions, missing callbacks, empty tuples and error
propagation.

Not covered because the behaviour belongs to later integrations: Luau
`RemoteEvent`/`RemoteFunction` bindings, script signal dispatch, physics
transform uploads, player lifecycle signals, sockets and authentication.
Specialised property channels (`BasePart` transform/visual/physics state and
script start state) are not part of the ordinary property path implemented
here; a later subsystem owns them. Streaming follows a part subtree and does
not group unanchored assembly siblings. The join snapshot is ordered by the
server tree, not by the script-visible phases of 3.7.3; `PersistentLoaded`
and the `Loaded` ordering are exposed as client events for the script host.

### Script host integration (`rbx-script` and `player::engine::net`)

The script host reaches the network layer through the `NetworkService` trait in
`rbx-script`. `RemoteEvent` and `UnreliableRemoteEvent` expose `FireServer`,
`FireClient` and `FireAllClients`; `RemoteFunction` exposes `InvokeServer` and
`InvokeClient`; `Players.LocalPlayer` is host-owned on the client. The trait is
installed with `ScriptContext::set_network_service`; without one, remote calls
raise a typed `NetworkError::NoService` and no network signal fires.

**Values.** The trait carries `RemoteArgs`, a host-neutral tuple of
`RemoteValue`s with a `RemoteGraph` table arena. Nil, booleans, numbers,
strings, buffers, tables, instance handles, enum items and datatypes are
represented; functions, threads, unsupported userdata and native vectors become
`nil`, a table entry whose value becomes `nil` is omitted, a `nil` key is
rejected and a cyclic table raises before anything is sent. Keys that have no
remote representation (functions, threads, native vectors, unsupported
userdata) become the kind text `rbx_net` assigns them. `player` converts
each graph to and from `rbx_net::{NetGraph, NetValue}` one for one, so table
identity and sharing survive one message. Instance handles become net ids on
the authoritative side and resolve against the receiver's replicas; an
unresolved identity becomes `nil`. Enum values travel by enumeration name and
number, not by the sender's local item name.

**Remote events.** A connection to `OnServerEvent` or `OnClientEvent` registers
the remote with `rbx_net`, so the missing-handler queues drain when a handler
connects. Reliable and unreliable events use the same signal; the
`UnreliableRemoteEvent` class selects the unreliable lane. Handlers start in
message order and obey `SignalBehavior`. `FireClient` with a disconnected
player and `FireAllClients` with no clients are no-ops; `InvokeClient` on a
disconnected player raises on the caller.

**Remote functions.** `InvokeServer`/`InvokeClient` take their argument snapshot,
queue the invocation, and yield the calling thread on a parked call token.
The callback runs on its own thread, so it may yield; its return tuple (or its
error text) answers the caller when it completes. Assigning `OnServerInvoke`
or `OnClientInvoke` marks the callback ready for the matching side and drains
queued invocations; assigning `nil` unmarks it. A callback assigned on the
wrong side is stored locally but has no remote effect. An error in a callback
is reported on the responder and raised on the caller's thread.

**Character movement.** The client's native controller records each frame's
world move vector, jump request, rotation frame and optional root yaw in the
client `CharacterSystem`; `Session` forwards the newest snapshot to `rbx_net`
as a `CharacterIntent` on the unreliable lane. The server validates rate,
sequence, magnitude and ownership and resolves the target from the session's
own `Player.Character` before the host sees it; the host applies the intent
through the server `CharacterSystem`'s `Humanoid:Move`/`Jump` path in the
receive phase, before that frame's physics step. The server publishes
`Humanoid.NetworkHumanoidState` on every authoritative transition, and a
client reads it through the host raw property path, so remote procedural
animation uses the replicated state rather than inferring it. This remains
server-authoritative: a client's local `Move`/`Jump` writes are presentation
only, and the authoritative pose returns through ordinary `CFrame` property
deltas.

**Players.** The session emits `Players.PlayerAdded` and
`Players.PlayerRemoving` from `rbx_net`'s connection events.
`PlayerRemoving` carries the `PlayerExitReason` item before the `Player` is
destroyed at the send point; the current transport reports only local closes,
so the reason is always `Unknown`. `Players.LocalPlayer` is the client's own
`Player` replica and is never replicated as a property; it is `nil` on the
server. Client scripts do not observe `PlayerAdded` for their own player, per
3.14.2.

**Session order.** `player::engine::Session` creates every `Player` and
completes each client's join snapshot before it starts the server scripts. That
makes server remote-handler and callback registration cover every connected
client (the `rbx-net` handler sets are per client slot). The queued
`ClientConnected` events fire `PlayerAdded` at the first receive phase after
boot. Each client then boots over its replica; `StarterPlayerScripts` is
exported from the server tree and imported into a client-only `PlayerScripts`
container, and a `LocalScript` in `ReplicatedFirst` runs directly from the
replica.

**Frame points.** The host calls the service's `receive` at the start of
`ScriptContext::advance`, dispatches the resulting events, and calls `send`
after the `Heartbeat` drain. Received events therefore precede the same frame's
`PreAnimation`; under `Deferred` their handlers queue and run at that point.
The server service reports `consumes_dom_events`, so the script host leaves
tree occurrences in the `Dom` queue instead of discarding them: the
replication server drains the queue at its send point and sees script property
and structure writes. Client-side writes remain local.

**Tree handles.** `player` builds the script host and the network endpoint over
one tree through `rbx-dom`'s `Dom` handle clone: a clone shares the arena,
event hub and observer, reports the same `identity()`, and keeps
`is_same_tree` true across handles. It does not fork the tree.

Not covered by the script boundary in this revision: client-side
`PlayerAdded`/`PlayerRemoving` for other players, character lifecycle
signals, `Players:GetPlayers`/`GetPlayerFromCharacter`, streaming foci driven
by scripts, and network ownership script APIs. Those remain with later
integrations; the session tests cover the remote event, remote function
(both directions and a yielding callback), unreliable event, player signals,
property replication, networked character movement (client intent, server
motion, replicated pose and authoritative `Jumping` state) and CLI output.
