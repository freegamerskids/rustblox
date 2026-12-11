# rustblox interim network protocol (RBXN)

> **Status: interim.** The project owner decided on 2026-12-11 that `rbx-net`
> will speak Roblox's own client/server wire protocol. This document describes
> the current in-tree protocol, which remains the working transport until the
> compatible one lands; it is then deleted together with its implementation.
> The compatibility specs are `docs/spec/net-transport-roblox.md` (transport and
> session framing) and `docs/spec/net-application-roblox.md` (replication and
> remote-value layer). Nothing here may be derived from decompiled client code.

This document specifies the interim wire protocol used between rustblox peers.
It is an original protocol. The protocol constrains only the two rustblox peers; the observable
behaviour that scripts see is specified separately in
`docs/spec/net-replication.md`, and this document must not weaken it.

## 1. Scope

This spec covers:

- the transport contract the protocol relies on, and the in-memory loopback
  transport used by tests;
- frame layout, frame size limits, channel identification and versioning;
- the value model carried inside frames, including instance references,
  tables, sharing and cycle rejection;
- the handshake, rejection and session identity;
- reliable-ordered and unreliable traffic, and the four logical streams that
  make up one session;
- every message and replication operation: instance creation, re-entry,
  destruction, reparenting, property, attribute and tag deltas, remote events,
  remote functions, character movement intent and network-ownership changes;
- the initial snapshot, stream-in and stream-out, coalescing and the ordering
  rules the protocol guarantees;
- byte limits, queue capacities and the client-to-server message-rate policy.

Out of scope:

- sockets, TLS, congestion control, packet loss detection and retransmission
  timers. Those belong to a future transport implementation; this document
  defines the contract such a transport must satisfy;
- the Luau bindings of `RemoteEvent`, `UnreliableRemoteEvent` and
  `RemoteFunction` (a later script-integration task);
- physics simulation and transform uploads. Only ownership state and its
  messages are modelled;
- compression and encryption.

## 2. Sources and status

The protocol is a rustblox design decision, owned by
`docs/spec/net-protocol.md`. Its requirements come from:

| Key | Source | Used for |
|:---:|:-------|:---------|
| R1 | `docs/spec/net-replication.md` | Replication semantics, ordering, coalescing, remotes, limits and ownership behaviour the protocol must carry |
| R2 | `docs/spec/dom-instance.md` | Instance identity, parent semantics, `Destroy` and signal order |
| R3 | `docs/spec/reflection.md` | `NotReplicated` class and property tags, class inheritance |
| R4 | `AGENTS.md` | Crate layering and clean-room rules |

Where this document says **Decision**, the number or shape is a rustblox
policy rather than an inherited fact. Decisions are recorded in section 14 so
a later revision can change them deliberately.

## 3. Terms

- **Session**: one connection between the server and one client, from
  handshake to disconnect.
- **Frame**: the unit the transport moves. A frame has a lane and a payload
  containing exactly one message.
- **Lane**: a logical stream inside a session. Lanes are `Control`,
  `Replication`, `Event`, `Function` and `Unreliable`.
- **Reliable lane**: a lane with reliable, ordered delivery.
- **Unreliable lane**: a lane with best-effort, unordered delivery.
- **Net id** (`NetId`): a non-zero 64-bit identity the server assigns to an
  authoritative instance the first time it might cross a client boundary. It
  is never reused for the lifetime of the server.
- **Client id** (`ClientId`): a non-zero 32-bit session identity the server
  assigns at handshake. It is not reused.
- **Call id** (`CallId`): a 64-bit id chosen by the invoker of a
  `RemoteFunction`; it identifies the response on the same session and
  direction.
- **Replica**: the client-side instance that represents one authoritative
  instance.
- **Character intent**: one frame of the owning client's movement, jump and
  facing request for its own character. It names no character and carries a
  sequence number; the server resolves it to the sender's `Player.Character`.
- **Snapshot**: the initial set of replication operations for a freshly
  handshaken client, ended by `SnapshotComplete`.

## 4. Transport contract

The protocol is written against the following trait, expressed in Rust terms
as `rbx_net::Transport`:

| Method | Contract |
|:-------|:---------|
| `send(reliability, frame)` | Hands one complete frame to the transport. With `ReliableOrdered`, frames are delivered exactly once and in send order while the session stays open. With `Unreliable`, a frame may be dropped, duplicated or delivered out of order; the transport must never partially deliver a frame. |
| `receive()` | Returns the next complete frame, or `None` when none is currently buffered. Frames from different reliabilities are returned in an unspecified interleaving. |
| `close()` | Tears the session down. Frames already handed to a connected transport may still be delivered, but no new frame is accepted. |
| `is_connected()` | Whether the session can still carry frames. |

The protocol itself does not implement retransmission, acknowledgements,
sequencing or congestion control. Those are transport responsibilities. A
future socket transport satisfies the contract with a reliable ordered stream
(for the four reliable lanes) and a datagram channel (for the unreliable
lane).

The in-memory loopback implementation in `rbx_net::transport` satisfies the
contract exactly. Its unreliable lane can be scripted per send to deliver,
drop or defer a frame, so tests can pin receive order without a network.

## 5. Framing

Every frame has a ten-byte header followed by its payload:

| Offset | Size | Field | Meaning |
|:------:|:----:|:------|:--------|
| 0 | 4 | `magic` | ASCII `RBXN` |
| 4 | 1 | `header_version` | `1` |
| 5 | 1 | `lane` | `0` Control, `1` Replication, `2` Event, `3` Function, `4` Unreliable |
| 6 | 4 | `payload_len` | Little-endian `u32`, the payload length in bytes |
| 10 | `payload_len` | `payload` | Exactly one encoded message |

Rules:

- A frame with a different magic, a different header version, an unknown lane
  or a payload length that does not match the bytes handed over is a protocol
  violation. The receiver closes the session.
- The payload is never empty; an empty payload is a protocol violation.
- The maximum payload is 4,194,304 bytes (4 MiB). A larger frame is a protocol
  violation and is never decoded. This is `MAX_FRAME_PAYLOAD`.
- Lanes `Control`, `Replication`, `Event` and `Function` are reliable and
  ordered. Lane `Unreliable` is unreliable. The reliability the transport
  reports for a frame must match its lane; a mismatch is a protocol
  violation.
- A message must fit in one frame. The replication encoder splits a batch of
  operations across frames but never splits one operation.

All multi-byte integers in payloads are little-endian. `bool` is one byte,
`0` or `1`; any other byte is malformed. A length prefix is a little-endian
`u32` and is bounded by the remaining payload. A string is a length-prefixed
byte sequence validated as UTF-8 where the field names it a string; a
`Bytes` field carries arbitrary bytes.

## 6. Value model

`rbx_net::NetValue` is the protocol's value model. It is deliberately not
`rbx_variant::Variant`, which describes property storage and cannot represent
Luau tables, buffers, functions or threads.

### 6.1 Value tags

| Tag | Rust variant | Wire body |
|:---:|:-------------|:----------|
| `0x00` | `Nil` | none |
| `0x01` | `Bool` | `u8` |
| `0x02` | `Number` | `f64` bit pattern, little-endian |
| `0x03` | `Int32` | `i32` |
| `0x04` | `Int64` | `i64` |
| `0x05` | `String` | `Bytes` |
| `0x06` | `BinaryString` | `Bytes` |
| `0x07` | `ProtectedString` | `String` |
| `0x08` | `Buffer` | `Bytes` |
| `0x09` | `TableNew` | `u32` table index, `u32` entry count, then entries |
| `0x0A` | `TableRef` | `u32` table index previously introduced |
| `0x0B` | `Instance` | `u8` presence, then `u64` net id when present |
| `0x0C` | `Enum` | `String` enumeration name, `u32` value |
| `0x0D` | `Datatype` | `u8` datatype tag and fields |
| `0x0E` | `Content` | `u8` kind and payload |
| `0x0F` | `ContentId` | `String` |
| `0x10` | `SharedString` | `Bytes` |
| `0x11` | `SecurityCapabilities` | `u64` |
| `0x12` | `OptionalCFrame` | `u8` presence, then twelve `f32` |
| `0x13` | `PhysicalProperties` | `u8` presence; when present five `f32`, then from minor `2` a sixth `f32` |
| `0x14` | `Font` | `String` family, `u16` weight, `u8` style, `u8` face presence, optional `String` |
| `0x15` | `Unsupported` | none; behaves as `Nil` |

`Unsupported` records the values the replication spec converts to `nil`:
functions, threads, userdata and native Luau vectors. It has no wire body: an
encoder writes the `Nil` tag in its place, and a decoder never produces an
`Unsupported` value. A host may therefore build an argument containing
`Unsupported` and the receiver observes `Nil`.

A `Number` is the Luau number type (a double). `Int32` and `Int64` exist for
property state, whose declared type must be preserved; remote-argument hosts
only produce `Number` from Luau numbers. Likewise `BinaryString`,
`ProtectedString`, `Content`, `ContentId`, `SharedString`,
`SecurityCapabilities`, `OptionalCFrame`, `PhysicalProperties` and `Font` are
property-only values.

The `PhysicalProperties` body carries the five documented physical values:
density, friction, elasticity, friction weight and elasticity weight. Minor
`2` appends the acoustic absorption as a sixth `f32`. A session that
negotiated minor `0` or `1` keeps the five-field body: the encoder omits the
field and the decoder reads the `1.0` default. Acoustic absorption is a
hidden, non-scriptable field of the storage format, and it travels only
inside this value; it is not a separate replicated property.

### 6.2 Datatypes

The `Datatype` body starts with one of these tags:

| Tag | Datatype | Fields |
|:---:|:---------|:-------|
| `0x00` | `Axes` | three `u8` booleans: X, Y, Z |
| `0x01` | `Faces` | six `u8` booleans: right, top, back, left, bottom, front |
| `0x02` | `BrickColor` | `u16` palette number |
| `0x03` | `CFrame` | twelve `f32`: position X, Y, Z, then rotation `R00`..`R22` row-major |
| `0x04` | `Color3` | three `f32`: R, G, B |
| `0x05` | `Color3uint8` | three `u8`: R, G, B |
| `0x06` | `ColorSequence` | `u32` count, then per keypoint `f32` time and three `f32` colour channels |
| `0x07` | `NumberSequence` | `u32` count, then per keypoint `f32` time, `f32` value, `f32` envelope |
| `0x08` | `NumberRange` | two `f32`: min, max |
| `0x09` | `Ray` | six `f32`: origin X, Y, Z, direction X, Y, Z |
| `0x0A` | `Rect` | four `f32`: min X, min Y, max X, max Y |
| `0x0B` | `Region3` | six `f32`: min X, Y, Z, max X, Y, Z |
| `0x0C` | `Region3int16` | six `i16`: min X, Y, Z, max X, Y, Z |
| `0x0D` | `UDim` | `f32` scale, `i32` offset |
| `0x0E` | `UDim2` | UDim X then UDim Y |
| `0x0F` | `Vector2` | two `f32` |
| `0x10` | `Vector2int16` | two `i16` |
| `0x11` | `Vector3` | three `f32` |
| `0x12` | `Vector3int16` | three `i16` |

Decoders rebuild the shared value types through their public constructors.
Where a constructor validates (`NumberRange`, `Rect`, sequences,
`ColorSequenceKeypoint`), a wire value that fails validation is malformed and
closes the session; the encoder only emits values that were constructible in
the first place. Colour-sequence channels outside `0.0..=1.0` are malformed.

### 6.3 Content

The `Content` body is a one-byte kind:

- `0`: no content (`Content::None`);
- `1`: `String` URI (`Content::Uri`);
- `2`: `u8` presence, then `u64` net id (`Content::Object`).

An absent object reference is content kind `0`.

### 6.4 Tables

A table is encoded once and later occurrences use `TableRef`. The encoder
walks values depth-first and assigns table indices `0, 1, 2, …` in first-visit
order. `TableNew` carries its assigned index; `TableRef` must name an index
already introduced. This preserves internal aliasing: two references to the
same table in one value decode to one receiver table.

Tables have canonical keys only: numeric keys are `Number` and string keys are
`String`. A host building a table through `NetGraph` applies the script
conversion at insertion time:

- a number key stays a number;
- a string key stays a string;
- every other key value becomes a string: `true`/`false` for booleans,
  `Instance:<id>` for an instance, `Enum.<name>.<value>` for an enum item,
  `buffer`, `table`, `function`, `thread`, `userdata` or a datatype name.
  Two distinct keys that stringify alike collide; the later insertion
  replaces the earlier value. Scripts must not rely on the text.
- a `Nil` key is malformed and `NetGraph::insert` returns an error;
- an entry whose value is `Nil` is not stored.

A table may not be cyclic. The encoder detects a table that is re-entered
while it is still being written and returns `CyclicTable`; the caller raises
the error on the sender and sends nothing, matching the replication spec.
Sharing without a cycle is allowed and preserved.

Decoder limits: nested table depth at most 128, at most 65,536 tables per
message, at most 65,536 entries per table, and at most 4 MiB of decoded value
bytes per message. Exceeding a limit is a protocol violation.

### 6.5 Instance references

`Instance(Some(id))` is an instance reference by net id. `Instance(None)` is
`nil`. Resolution happens in the replication layer, not the codec:

- the receiver looks up the net id in its replica table, including replicas
  that are detached or streamed out;
- a hit yields that replica; a miss yields `nil`.

The encoder never rewrites references. The server includes a net id only for an
instance that has one; an instance that has never been replicated is encoded as
`Instance(None)`.

## 7. Versioning and handshake

The protocol version is a major/minor pair. This document defines major `1`,
minor `2`:

- `PROTOCOL_MAJOR = 1`, `PROTOCOL_MINOR = 2`.
- Minor `1` introduces the client-to-server `CharacterIntent` message. A
  session that negotiated minor `0` never sends it: the client drops the
  queued intent, and a server that receives one anyway treats it as an
  unknown message and disconnects the peer.
- Minor `2` adds the acoustic-absorption field to a `PhysicalProperties`
  value. A session that negotiated minor `0` or `1` keeps the five-field
  body: the encoder writes only the five documented values and the decoder
  reads the `1.0` default.
- Majors are incompatible. A peer that receives a different major sends
  `ServerReject` with `IncompatibleVersion` and closes.
- Minors are additive. A server accepts a client whose minor is less than or
  equal to its own and replies with the negotiated (client's) minor. A peer
  never sends a message or field introduced after the negotiated minor.
- Within major `1`, an unknown message tag, lane or value tag is a protocol
  violation rather than being ignored. Adding a message tag requires a minor
  increase and a negotiated minor that permits it.

The handshake is:

1. The client opens the transport and sends `ClientHello` on the `Control`
   lane: negotiated major (`u16`), minor (`u16`), and a non-secret `u64` nonce
   for logging.
2. The server checks the version. On failure it sends `ServerReject` with a
   code (`1` incompatible version, `2` malformed handshake, `3` server full)
   and a UTF-8 detail string, then closes.
3. On success the server sends `ServerWelcome` on `Control`: negotiated major
   and minor, a `u64` session id, the assigned `u32` client id (non-zero), and
   an optional net id for the client's own `Player`. The player net id is
   present when the server associated a `Player` with the connection; the
   instance itself arrives in the snapshot or incrementally.
4. The server sends the client's snapshot on the `Replication` lane, ending
   with `SnapshotComplete` on `Control`.
5. Steady state follows.

Rules:

- The first frame from a client must be `ClientHello` on `Control`. Any other
  frame, or a second hello, is a protocol violation.
- The client's first received frame must be `ServerWelcome` or
  `ServerReject`; anything else is a protocol violation.
- `ServerWelcome` and every later message may share one transport batch; the
  reliable-ordered control lane guarantees the client processes them in
  order.
- No application message is accepted before the handshake completes.
- A peer that violates a rule is disconnected. The receiving side records the
  protocol error as the disconnect reason; it does not attempt to
  resynchronise.

## 8. Lanes and ordering

| Lane | Reliability | Carries | Ordering guarantee |
|:-----|:------------|:--------|:-------------------|
| `Control` | reliable | `ClientHello`, `ServerWelcome`, `ServerReject`, `SnapshotComplete` | Handshake order |
| `Replication` | reliable | `Replication` batches and `Ownership` operations | The instance/property stream order below |
| `Event` | reliable | reliable remote events | Fire order across all remote-event instances in one direction |
| `Function` | reliable | remote-function invocations and responses | Invocation order across all remote-function instances in one direction; a response follows its invocation |
| `Unreliable` | unreliable | unreliable remote events and `CharacterIntent` | None; `CharacterIntent` carries its own sequence |

The four reliable lanes are ordered independently, exactly as
`docs/spec/net-replication.md` requires: the instance/property stream is not a
barrier for reliable remote events, reliable events are not a barrier for
remote functions, and none of them orders an unreliable message.

The receiver's receive phase drains all buffered frames, then applies lanes in
this default order: `Control`, `Replication`, `Event`, `Function`,
`Unreliable`. A host may choose `RemotesFirst` instead, which applies
`Event`, `Function`, `Unreliable` before `Replication`; this is how the
replication spec's test vectors where a remote overtakes a property change are
exercised. Neither order is a protocol guarantee: scripts must not rely on a
relative order between the streams.

## 9. Message catalog

All messages start with a one-byte tag from one registry.

### 9.1 Control

| Tag | Message | Fields |
|:---:|:--------|:-------|
| `0x01` | `ClientHello` | `u16` major, `u16` minor, `u64` nonce |
| `0x02` | `ServerWelcome` | `u16` major, `u16` minor, `u64` session, `u32` client, `Option<u64>` player net id |
| `0x03` | `ServerReject` | `u8` code, `String` detail |
| `0x04` | `SnapshotComplete` | none |

### 9.2 Replication

Tag `0x10` introduces a `Replication` message: `u32` operation count followed
by that many operations, each a one-byte tag.

| Tag | Operation | Fields |
|:---:|:----------|:-------|
| `0x01` | `Create` | `u64` net id, `String` class, `ParentRef` parent, `State` state |
| `0x02` | `Destroy` | `u32` count, then `u64` net ids in application order |
| `0x03` | `Reparent` | `u64` net id, `ParentRef` parent |
| `0x04` | `SetProperty` | `u64` net id, `String` name, `NetValue` value |
| `0x05` | `SetAttribute` | `u64` net id, `String` name, `Option<NetValue>` value |
| `0x06` | `SetTags` | `u64` net id, `u32` count, `String` tags in sorted order |
| `0x07` | `Resync` | `u64` net id, `State` state |
| `0x08` | `Ownership` | `u64` net id, `Option<u32>` owner client id, `u8` automatic |

`State` is:

| Field | Encoding |
|:------|:---------|
| properties | `u32` count, then `(String name, NetValue value)` pairs sorted by name using byte order |
| attributes | `u32` count, then `(String name, NetValue value)` pairs sorted by name |
| tags | `u32` count, then `String` names in sorted order |

`ParentRef` is a one-byte kind:

- `0` DataModel root;
- `1` attached to a net id: followed by `u64`;
- `2` detached (`nil`).

An `Ownership` operation with no owner and `automatic = 1` means automatic
ownership; with no owner and `automatic = 0` means the server owns it; with an
owner the named client owns it and `automatic = 0`. A client id in an
ownership operation names a session; a client that has no replica for the net
id ignores the operation.

### 9.3 Event lane

| Tag | Message | Fields |
|:---:|:--------|:-------|
| `0x20` | `RemoteEvent` | `u64` remote net id, tuple of `NetValue` |

### 9.4 Function lane

| Tag | Message | Fields |
|:---:|:--------|:-------|
| `0x30` | `RemoteFunctionInvoke` | `u64` call id, `u64` remote net id, tuple of `NetValue` |
| `0x31` | `RemoteFunctionResult` | `u64` call id, `u8` status (`0` ok, `1` error), then either a tuple of `NetValue` or a `String` error |

A tuple is a `u32` count followed by that many values, so `nil` positions,
including trailing ones, are preserved. Zero values is a valid empty tuple.

### 9.5 Unreliable lane

| Tag | Message | Fields |
|:---:|:--------|:-------|
| `0x21` | `UnreliableEvent` | `u64` remote net id, tuple of `NetValue` |
| `0x22` | `CharacterIntent` | `u32` sequence, three `f32` movement components, `bool` jump, `u8` rotation frame, presence `bool` and optional `f32` root yaw |

`CharacterIntent` was introduced in minor `1` and travels client to server.
The movement components are a world-space direction whose length is the
requested speed fraction, in the frame named by the rotation byte: `0`
movement-relative (the usual world-space form), `1` camera-relative. A root
yaw is present only for camera-relative intent; it is an absolute world yaw in
radians. `bool` is the protocol's one-byte boolean.

The server validates every intent before the host sees it:

- it drops an intent whose sequence is not newer than the last accepted one
  for that session;
- it drops an intent beyond the rate bucket of section 13;
- it replaces a non-finite movement with zero and clamps a longer vector to
  unit length;
- it drops a non-finite root yaw, normalizes a finite one to `[-π, π]`, and
  clears a yaw on a movement-relative intent;
- it resolves the target from the session's own `Player.Character` and drops
  the intent when that player has no character or the character has no
  `Humanoid`. The message has no target field, so a client cannot address
  another player's character.

An `UnreliableEvent` or `CharacterIntent` received on any other lane, or a
reliable message received on the unreliable lane, is a protocol violation.

## 10. Replication stream semantics

### 10.1 Scope

The server decides scope; the protocol carries the result. A client's
replicated scope follows `docs/spec/net-replication.md` section 3.3:

- classes tagged `NotReplicated` never cross;
- `ServerStorage` and `ServerScriptService` subtrees never cross;
- a player's `PlayerGui` and `Backpack` subtrees cross only to that player;
- starter templates (`StarterGui`, `StarterPack`, `StarterPlayer`, and the
  starter script containers) are copied per player by the host and never
  cross as a tree;
- `Workspace` content is filtered by the streaming configuration when
  streaming is enabled;
- everything else reachable from the data model crosses.

The protocol has no "unscoped" instance identity. A client learns about an
instance only through a `Create` operation.

### 10.2 Net ids

The server assigns a net id to an authoritative instance before the first
operation that mentions it. Net ids are non-zero, monotonically increasing and
never reused. They appear in `Create`, `Destroy`, `Reparent`, `Resync`,
`SetProperty`, `SetAttribute`, `SetTags`, `Ownership`, remote-event and
remote-function messages, and in instance values.

### 10.3 Create

`Create` carries the class, the placement parent and the complete replicated
initial state: every ordinary property whose descriptor is not
`NotReplicated`, the complete attribute map and the complete tag set.

The client creates a detached replica, applies properties, attributes and
tags, and only then attaches it to the parent. Consequently a `ChildAdded`
handler observes a replica whose initial state is already present.

`Create` is always preceded, in the same lane, by a `Create` for the parent
when the parent is another instance, and by the service root's `Create` when
the parent is the data model. The data model itself has no net id and is
implicit.

### 10.4 Reparent, detach and re-entry

`Reparent` has three forms:

- attach to a net id: the replica is re-parented within the client's tree;
- `DataModel`: the replica becomes a direct child of the data-model root;
- `nil`: the replica is detached. Its subtree leaves scope with it, but no
  replica is destroyed, no connection is broken and the client's instance
  reference stays valid.

Re-entry uses `Resync` and then `Reparent` in that order:

1. the server sends a complete `State` for every re-entering instance whose
   replica already exists;
2. instances created while the subtree was out of scope are sent as `Create`
   records, parent-first;
3. the server re-attaches the topmost re-entering instance with one
   `Reparent`.

The client applies `Resync` to the existing replica, overwriting replicated
properties, attributes and tags with the server's current state. Local values
for `NotReplicated` properties and client-only children are unaffected. Because
the re-attachment happens after the state, a `ChildAdded` handler on the new
parent sees synchronised state.

### 10.5 Destroy

A server `Destroy()` set is sent as one `Destroy` operation listing the
instances the server's destroy reached, in the server's preorder. Every client
that ever received the instance, even one whose replica is detached or
streamed out, receives the operation; a client that never received the
instance receives nothing.

The client applies the set within one receive phase:

- it first detaches any child that is not part of the destroy set and is not a
  server replica, so client-only children survive with no parent;
- it applies `Destroy` to each listed replica in order, which fires
  `Destroying` in preorder, detaches and locks each replica, and disconnects
  its connections.

After a destroy the identity is retired: later operations for the same net id
are ignored by the client and are a protocol error if sent by the server.

### 10.6 Property, attribute and tag deltas

- `SetProperty` carries one ordinary property's latest value. The server
  coalesces any number of writes to the same property between two send phases
  into at most one operation, and never reorders the surviving values.
- The server sends no operation for a write that leaves the value unchanged.
  The comparison uses `Variant` equality, which is also the DOM's
  change-detection rule.
- Properties tagged `NotReplicated` never appear. Specialised channels are
  owned by other subsystems and are not part of this protocol.
- `Humanoid.NetworkHumanoidState` (enum `HumanoidStateType`) is an ordinary
  replicated property: the reflection database tags it `Hidden` and
  `NotScriptable` but not `NotReplicated`. The server writes it on every
  authoritative state transition and includes it in each character's create
  state, so a client can pick the pose for a remote character from the
  server's state instead of inferring it. The client reads it through the
  host's load-mode property read, not the script-facing read.
- `SetAttribute` carries one `(name, value)` update or removal. Attributes are
  individually coalesced per name.
- `SetTags` always carries the complete tag set, sorted. The client replaces
  the replica's set: tags absent from the list are removed, tags present are
  added, in sorted order.
- After a `Create` or `Resync`, the client has the server's state at the time
  the record was serialised. A later delta wins.

### 10.7 Operation order in one send phase

The server emits operations for one client in this order:

1. `Destroy` sets, in server preorder;
2. detach `Reparent` operations for subtrees leaving scope;
3. `Create` and `Resync` operations, ancestors first; a re-entering
   instance's `Resync` precedes the re-attach;
4. property, attribute and tag deltas for instances that were attached before
   the pass and stay attached;
5. `Reparent` operations for re-attachment and in-scope moves;
6. `Ownership` operations;
7. `SnapshotComplete` when this pass completes the initial snapshot.

An instance listed in a destroy set is excluded from the other steps in that
pass. An instance that enters scope in the pass gets its deltas through
`Create` or `Resync`, not through a separate delta. An instance that leaves
scope in the pass gets no delta.

A batch may be split across several frames, but the order above is preserved
across the frames. A single operation is never split.

### 10.8 Initial snapshot

For each handshaken client the first replication pass performs a complete
scope walk and emits a `Create` for every in-scope instance not already known,
ancestors first, each with its full state. The walk places `ReplicatedFirst`
before the other data-model roots. The pass ends with `SnapshotComplete` on
the control lane.

`SnapshotComplete` tells the client that `DataModel.Loaded` may fire. It does
not imply that streamed-out content or persistent models are present; those
follow in later passes, exactly as the replication spec requires.

### 10.9 Stream-in and stream-out

Streaming is a membership filter over `Workspace`; the protocol uses the same
`Create`, `Resync`, `Reparent` and `Destroy` operations as any other scope
change:

- **stream-in** of an instance the client never saw: `Create` with its
  subtree, parent-first, carrying full state;
- **stream-out**: a `Reparent` to `nil` for the topmost leaving instance. The
  replica and its subtree stay alive, and the client keeps the net-id mapping;
- **re-stream**: `Resync` of every retained replica in the subtree that is
  still in scope, then a `Reparent` that re-attaches the topmost instance.

The server chooses when to stream. `StreamingMinRadius` content never streams
out. `StreamingTargetRadius` bounds stream-in. `StreamOutBehavior::LowMemory`
streams out beyond the minimum radius only while the host reports memory
pressure; `Opportunistic` streams out content beyond the target radius
without pressure. A persistent model is delivered in full after the initial snapshot and never
streams out. An `Atomic` model enters and leaves as one unit. A `Nonatomic` model's
parts follow their own eligibility while its non-part descendants follow the
model streaming behavior.

### 10.10 Coalescing across passes

Deltas are captured once per send phase, so a burst of writes between two
send phases produces at most one value per property, attribute or tag set.
Creates and destroys are not coalesced with each other: an instance created
and destroyed between two send phases is never mentioned to a client that did
not previously know it, while a client that already knew it receives the
destroy.

## 11. Remote events and functions

### 11.1 Remote events

A reliable remote event is a `RemoteEvent` message on the `Event` lane. The
sender encodes the argument tuple at call time; mutation after the call does
not affect the message. Reliable events are delivered in fire order across all
remote-event instances; the receiver starts handlers in that order.

An unreliable remote event is an `UnreliableEvent` message on the
`Unreliable` lane. The transport may reorder or drop it, and the protocol adds
no ordering. The sender drops a message whose encoded argument tuple exceeds
1,000 bytes without an error; the receiver drops an unreliable message when it
has no handler for the remote.

Delivery is by net id. The receiver looks the remote up among its replicas of
class `RemoteEvent` or `UnreliableRemoteEvent`:

- no replica, or a replica of another class: the message is discarded;
- replica present but detached: it is still a replica and receives the
  message;
- reliable message and no handler connected: it is queued per remote instance,
  up to 256 messages or 1 MiB of payload, then new arrivals are dropped with a
  diagnostic.

### 11.2 Remote functions

An invocation is a `RemoteFunctionInvoke` on the `Function` lane; the
responder answers with `RemoteFunctionResult` carrying the same call id.
Invocations and responses are reliable while the session stays open, and a
response follows its invocation on the function lane. They are not ordered
against event-lane messages.

- If the responder has no callback assigned, the invocation is queued per
  remote instance until one is assigned, with the same 256-message / 1 MiB
  bound and newest-drop policy.
- An error result carries the responder's error text as a UTF-8 string; the
  caller reports it as an invocation error.
- An empty tuple response is a normal completed call with zero values.
- A response whose call id is unknown is discarded.
- A callback that was already running when its client disconnected may finish;
  its response is discarded.

### 11.3 Payload limits

All limits count the encoded argument tuple, excluding message and frame
overhead:

| Limit | Value | On excess |
|:------|:------|:----------|
| Unreliable remote event | 1,000 bytes | Sender drops silently |
| Reliable remote event | 65,536 bytes | Sender raises a typed error; nothing is sent |
| Remote function invocation | 65,536 bytes | Sender raises a typed error; nothing is sent |
| Remote function response | 65,536 bytes | Responder raises a typed error; the call remains outstanding |

## 12. Network ownership

Ownership state is server-side. A part's state is either automatic, owned by
the server, or owned by one client. The server broadcasts an `Ownership`
operation to every client that knows the part whenever the state changes.

- `SetNetworkOwner(player)` produces `owner = Some(client)`,
  `automatic = false`.
- `SetNetworkOwner(nil)` produces `owner = None`, `automatic = false`.
- `SetNetworkOwnershipAuto()` produces `owner = None`, `automatic = true`.
- A client that disconnects releases every part it owned; those parts become
  automatic and are broadcast again.
- Anchored parts and parts outside `Workspace` are not eligible; the server
  rejects the request before any message is produced.

The protocol carries no transform uploads: simulating an owned assembly is
out of scope for this revision. A future physics channel would add an
unreliable transform message and would not change the ownership messages.

## 13. Limits and throttling

| Constant | Value | Applies to |
|:---------|:------|:-----------|
| `MAX_FRAME_PAYLOAD` | 4,194,304 bytes | Every frame |
| `PROTOCOL_MAJOR`, `PROTOCOL_MINOR` | `1`, `2` | Handshake |
| `CHARACTER_INTENT_BURST` | 16 | Accepted character intents between two server receive phases |
| `CHARACTER_INTENTS_PER_SECOND` | 240 | Character-intent refill at the 60 Hz tick rate |
| `MAX_RELIABLE_PAYLOAD` | 65,536 bytes | Reliable remote event, function invocation and response |
| `MAX_UNRELIABLE_PAYLOAD` | 1,000 bytes | Unreliable remote event |
| `QUEUE_MAX_MESSAGES` | 256 | One missing-handler reliable queue |
| `QUEUE_MAX_BYTES` | 1,048,576 bytes | One missing-handler reliable queue |
| `CLIENT_MESSAGES_PER_SECOND` | 500 | Client-to-server sends, per remote category |
| Default tick rate | 60 per second | Rate refill |

The client-to-server rate limit has three independent buckets: reliable
remote events, unreliable remote events, and remote-function invocations.
Each has a capacity of 500 messages and refills at
`CLIENT_MESSAGES_PER_SECOND` per second using integer arithmetic on the
configured tick rate; the refill carries its remainder between ticks so the
long-run rate is exact. On an empty bucket:

- a reliable event waits in a per-bucket FIFO queue and is sent in order when
  a token is available;
- an unreliable event is dropped;
- a function invocation waits in the same kind of queue.

Character intent has its own server-side bucket, separate from the three
remote buckets: capacity `CHARACTER_INTENT_BURST` and a refill of
`CHARACTER_INTENTS_PER_SECOND` at the protocol's 60 ticks per second, applied
once at the start of each server receive phase. A controller sends at most one
intent per client frame, so ordinary play stays far below the limit; a burst
above it is dropped with a diagnostic and never reaches the host. Sequence
numbers are independent of the bucket: a stale intent is dropped even when a
token is available.

Server-to-client traffic has no fixed message-rate cap. The transport may
delay reliable frames under congestion but must not drop them while the
session is open. Unreliable server-to-client frames obey the same payload
limit and may be dropped by the transport.

Queue overflow on the receiver drops the newest message and records the
diagnostic `Remote event invocation discarded`; earlier queued messages are
never evicted.

## 14. Decisions and open questions

### 14.1 Decisions

1. **Own protocol.** Compatibility with Roblox's protocol is not attempted.
   The wire shapes above are rustblox policy.
2. **Reliability is a transport contract.** Frames carry no sequence, ack or
   retransmission fields. A future socket transport implements the reliability
   classes; the message layer is unchanged.
3. **Lane split.** The instance/property stream, reliable events, remote
   functions and unreliable messages are four independent lanes. This makes
   the "no global order" rule structural rather than an accident of
   scheduling.
4. **One message per frame.** Frames are simple to parse and bound. A
   replication batch may span frames; one operation may not.
5. **Net ids never reused.** A destroyed identity stays retired for the
   server's lifetime, so a late message cannot resolve to a new instance.
6. **`Resync` is a first-class operation.** Re-entry needs the complete state
   without recreating the replica; a separate operation makes that explicit
   and keeps create atomicity simple.
7. **Tags are full sets.** Tag replication follows the DOM contract and
   avoids tombstones.
8. **Table aliasing is preserved by `TableRef`.** The replication spec's
   observable aliasing rule is encoded directly, and cycle rejection happens
   in the encoder.
9. **Unsupported script values encode as `Nil`.** The sender does not need a
   second encoding pass and the receiver cannot observe the original value.
10. **Sorted state maps.** Property, attribute and tag records are sorted, so
    encodings are deterministic and tests can compare bytes.
11. **4 MiB frame limit.** Large enough for any realistic single-instance
    state, small enough to bound decoder memory.
12. **Character intent is a sequenced unreliable stream, not a remote event.**
    Movement needs freshness, not delivery guarantees: the newest intent is
    more useful than a retransmitted old one. The sequence number lets the
    server discard a reordered frame, and the validation rules in section 9.5
    make the host's view bounded even under abuse.
13. **Humanoid state uses a replicated property, not a new message.**
    `Humanoid.NetworkHumanoidState` already exists in the reflection database
    with the right enum type and without `NotReplicated`, so the ordinary
    create/property path carries it with no extra wire shape and no lifetime
    to manage. The client's host-side read supplies the state to remote
    procedural animation.
14. **Acoustic absorption rides the physical-properties value.** The field is
    appended only when both peers negotiated minor `2`, so an older session
    keeps the five-field body and reads the default. A non-default absorption
    therefore survives replication between current peers without adding a
    property, attribute or message.

### 14.2 Open questions

1. **Compression.** No compression is defined. A future transport may compress
   frames if the framing version changes.
2. **Encryption and authentication.** The protocol has no authentication; the
   host is responsible for who may open a connection.
3. **Handshake timeouts.** A connection that never sends `ClientHello` stays
   pending in this revision. A socket host would close it on a wall-clock
   timeout.
4. **Chunked large operations.** An operation larger than 4 MiB currently
   fails the send. A future minor could add a continuation operation.
5. **Ownership assemblies.** Ownership is per instance in the model. Real
   assemblies group parts; the message shape already allows a future
   `assembly` field without breaking the wire.
6. **Transform uploads.** Owned clients do not send physics state yet. The
   physics channel will define that message. `CharacterIntent` is a movement
   request for the humanoid controller, not a transform or velocity upload.
7. **Persistent-player streaming details.** The server exposes explicit
   persistent-player registration; priority and retention beyond the target
   radius are host policy.
8. **Backpressure.** The in-memory transport is unbounded. A socket transport
   needs a send queue bound and a policy for reliable deltas under sustained
   congestion.

## 15. Test vectors

The implementation tests live in `crates/rbx-net/tests/loopback.rs` and
`crates/rbx-net/src/*` unit tests. They cover:

| Vector | Input | Expected |
|:------:|:------|:---------|
| P1 | Encode and decode every value tag and datatype | Byte-identical value graph |
| P2 | Shared sub-table twice in one tuple | Decodes to one shared table (`TableRef`) |
| P3 | Cyclic table | `CyclicTable`, nothing encoded |
| P4 | Instance key, boolean key and string key in a table | Keys become strings; numeric keys stay numbers |
| P5 | Handshake with major `1`, minor `0` | `ServerWelcome`, then snapshot, then `SnapshotComplete` |
| P6 | Handshake with major `2` | `ServerReject` `IncompatibleVersion`, no snapshot |
| P7 | Create a `Part` with a name, colour and attribute | Client replica has the state before `ChildAdded` |
| P8 | Five property writes between send phases | One `SetProperty` carrying the last value |
| P9 | Destroy a subtree with a client-only child | `Destroy` set order; client-only child survives detached |
| P10 | Detach and re-enter with a property change | Same replica, state resynchronised, `Reparent` after `Resync` |
| P11 | Reliable events on two remote instances | Delivered in fire order |
| P12 | Unreliable script drops and defers | Arrival order follows the transport |
| P13 | Reliable message over 65,536 bytes | Typed sender error, nothing sent |
| P14 | Unreliable message over 1,000 bytes | Silent drop |
| P15 | 257 reliable events with no handler | 256 queued, newest dropped with diagnostic |
| P16 | Ownership assignment and disconnect | `Ownership` operations in order; release on disconnect |
| P17 | Intent from each of two clients | Target `Humanoid` is always the sender's own character |
| P18 | Intent with a long movement vector, a `NaN` component, a stale sequence and a camera yaw | Vector clamped to unit length, `NaN` becomes zero, stale intent ignored, yaw normalized; a movement-relative yaw is cleared |
| P19 | 30 intents buffered before one server receive | `CHARACTER_INTENT_BURST` accepted, the rest dropped with a rate-limit diagnostic |
| P20 | Intent from a client that negotiated minor `0` | The client queues nothing and the server receives no intent |
| P21 | `CustomPhysicalProperties` with acoustic absorption `0.25` on a minor-`2` session | The replica carries `0.25` |
| P22 | The same value on a minor-`1` session | The five-field body decodes and the replica reads the `1.0` default |
