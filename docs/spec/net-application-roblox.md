# Roblox application-layer replication protocol

Status: draft for implementation. This document specifies the layer above
RakNet: session setup, the initial snapshot, instance and property
replication, remote invocations, tag and attribute carriage, streaming,
network ownership and the physics/humanoid channel. It is the application
half of the compatible transport; the packet envelope and reliability layer
are specified in `docs/spec/net-transport-roblox.md`.

The script-observable behaviour is specified in `docs/spec/net-replication.md`.
Where this document and that one differ, this document describes the wire and
that one describes what scripts see; a compatible server must satisfy both.

## 1. Scope

Covered:

- the top-level application packet IDs above RakNet, their direction and their
  payload layouts;
- the `ID_DATA` (`0x83`) subpacket container and every replication subpacket
  documented by public dissectors;
- the join sequence: the client's protocol-sync/join-validation request, the
  dictionary-format reply, the network schema, the globals/service record and
  the compressed initial snapshot;
- referents (peer id plus instance id), instance creation records, property
  sets and property updates;
- the property value encoding used by replication, including its type tags,
  integer varints, floating-point formats, strings and string caches, content,
  CFrame quantisation, enums, references, tuples/arrays/dictionaries and the
  newer value types;
- remote-event and remote-function invocation encoding, argument tuples,
  limits, throttling and ordering;
- tag and attribute carriage, and how it relates to the file-format blobs;
- streaming region messages, atomic/persistent delivery, ownership properties
  and the physics/humanoid packet;
- authentication at the wire level: the ticket envelope (`0x8A`), the
  join-validation request (`0x90`) and the authentication-derived fields a
  real client puts in its join data;
- the requirements an independent server must meet so that an unmodified
  client accepts the session.

Out of scope:

- RakNet framing, acknowledgements, split packets, retransmission, MTU
  discovery and reliability classes. Those belong to
  `docs/spec/net-transport-roblox.md`;
- obtaining, refreshing or validating the auth ticket itself. The ticket is
  supplied to the server by its caller (an auth component); how a credential
  is entered, how an account is created, how the ticket is obtained from
  Roblox and how anti-bot proofs are computed is a separate auth spec. This
  document only defines the field that carries the ticket and the fields
  derived from it;
- chat, terrain clustering, asset delivery, animation and audio. Their packet
  IDs are listed for completeness, but their payloads are not specified here;
- the Luau challenge (`0x9B`), integrity hashes (`ID_REPLIC_HASH`), the ROCKY
  challenge/response, ticket-hash algorithms and other anti-bot proofs. Those
  belong to the separate auth spec;
- the physics solver, character controller and interpolation. Only the wire
  representation is described;
- the exact engine scheduling of replication. The order requirements below
  are what an unmodified client needs, not a copy of the engine's scheduler.

## 2. Sources and confidence

Only public, community-maintained protocol documentation was used. No
decompiled or disassembled client code was consulted. No protocol
implementation's source is copied or paraphrased line by line; field layouts
are restated as facts and every vector here is derived from the rules in this
document.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Sala / `roblox-dissector`, MIT, by Gskartwii (mirrored as `Arisstath/raknet-dissector`): <https://github.com/Gskartwii/roblox-dissector>, wiki <https://github.com/Arisstath/roblox-dissector/wiki/Packet-types>, `peer/` decoders | Top-level packet IDs, `0x83` subpacket table, 2020-era field layouts, schema dump format, physics quantisation constants, join order in a community server, `ID_SUBMIT_TICKET` field order, the candidate join-data field set used by a public client emulator |
| S2 | `userinfected/raknet-decryption`, public Python dissector (no licence file): <https://github.com/userinfected/raknet-decryption>, `README.md` and `src/packets/` | 2026-era field layouts, little-endian schema/property/event IDs, versioned `ID_NEW_SCHEMA`, newer value types, `0x16 SCHEMA_DATA` |
| S3 | Celery documentation, RakNet page: <https://celeryrblx.github.io/lua/rnet/> | RakNet opcode names, the statement that physics is exempt from acknowledgements, packet-ID cross-check |
| S4 | Roblox Creator Hub, *Remote events and callbacks*: <https://create.roblox.com/docs/scripting/events/remote> | Reliable/unreliable ordering promises, throttling behaviour, argument limitations, separate remote queues |
| S5 | Roblox Creator Hub class references: <https://create.roblox.com/docs/reference/engine/classes/RemoteEvent>, `UnreliableRemoteEvent`, `RemoteFunction` | Approximately 500 requests/second per client per remote type, the 1,000-byte unreliable ceiling, yielding and callback rules |
| S6 | Community *Reference API Roblox* by Anaminus, CC BY-SA 4.0: <https://robloxapi.github.io/ref/class/Instance.html>, `BasePart`, `Humanoid`, `RemoteEvent`, `RemoteFunction`, `UnreliableRemoteEvent`, enum `HumanoidStateType` | Hidden member names and signatures, `Hidden`/`NotReplicated`/`NotScriptable` tags, `NetworkOwnerV3`, `AttributesReplicate`, `Tags`, `NetworkHumanoidState`, the four hidden `RemoteOnInvoke*` events and `OnRemoteServerEvent` |
| S7 | Roblox Creator Hub, `Player:GetJoinData` and deep links: <https://create.roblox.com/docs/reference/engine/classes/Player#GetJoinData>, <https://create.roblox.com/docs/production/promotion/deeplinks> | `placeId`/`userId` in join data, context for the join-validation string |
| S8 | This repository: `docs/spec/net-replication.md`, `docs/spec/formats-binary.md`, `docs/spec/formats-attributes.md`, `docs/spec/reflection.md` | Script-observable requirements, file-format value layouts for cross-reference, attribute/tag blob layouts |
| S9 | Community *Game Join v1* API reference: <https://rozod.alrovi.com/reference/classic/gamejoinv-1/> | Names and types of the join response fields (`characterAppearanceId`, `SuperSafeChat`, platform, locale, membership), used as a cross-check for the auth-derived join-data keys |

Confidence markers used on every table row and claim:

| Marker | Meaning |
|:------|:--------|
| **High** | Two independent public dissectors agree, or one dissector plus explicit API documentation agree on the field. |
| **Medium** | One dissector states the field, or two dissectors agree on the field but one source predates a format revision. |
| **Low** | A single or indirect source, or an engineering inference from the API surface. Treated as a hypothesis. |
| **Open** | Sources conflict or are silent. The candidate answers are in section 15. |

`[INFERENCE]` marks a conclusion that is not directly stated by a source.

## 3. Notation and terms

- `uN`, `iN`: unsigned/signed integer of `N` bits.
- `f32`, `f64`: IEEE-754 binary32/binary64.
- Multi-byte integers are **big-endian** unless the row says LE. The
  replication layer is a big-endian protocol with deliberate little-endian
  islands: referent instance ids, and (in the current schema generation) schema
  and property/event indices.
- `varuint`: unsigned LEB128. Seven bits per byte, low group first, high bit
  set on every byte but the last.
- `varsint(N)`: zigzag signed LEB128. `u = (n << 1) ^ (n >> (N-1))`; the
  decoder computes `(u >> 1) ^ -(u & 1)`.
- **Referent**: a peer id plus an instance id that names one replicated
  instance. Section 6.
- **Peer id**: the 32-bit namespace part of a referent. Zero is the null
  referent.
- **Instance id**: a 32-bit id allocated within one peer namespace.
- **Class id**: the index of a class in the server's network schema. The
  schema is sent before any instance record.
- **Local property index**: the position of a property in its own class's
  property list. Used by instance creation records.
- **Global property index**: the position of a property in the schema's
  flattened property list, in class order. Used by `PROP` and `CFRAME_ACK`.
- **Global event index**: the flattened event list, in class order. Used by
  `EVENT`.
- **Profile A / Profile B**: the two public layout generations. Profile A is
  the 2020 dissector (big-endian `u16` ids, no schema version header). Profile
  B is the 2026 dissector (little-endian `u16` ids, schema format ≥3). The
  current-client target is Profile B. Section 4.3 and open question Q1.

## 4. Envelope and message catalogue

### 4.1 Application envelope

Each RakNet user-data payload begins with a one-byte application packet id.
Reliability is chosen by the sender per packet; the application layer does not
carry its own sequence numbers. Two wrappers exist:

| Wrapper | Layout | Confidence |
|:--------|:-------|:-----------|
| `ID_TIMESTAMP` (`0x1B`) | `u8` id `0x1B`, then two `u64` timestamps (seconds and a second counter), then the wrapped packet id and body. A newer client may emit only the first `u64`. | Medium [S1][S2] |
| RakNet reliability layer | Standard RakNet reliability prefix. Out of scope here; see the transport spec. | High [S3] |

`ID_TIMESTAMP` is used for physics and some timing-sensitive packets. A
receiver must unwrap it before dispatching the inner id. Whether the two
timestamps are seconds and a monotonic counter, or two independent times, is
not public; treat them as opaque and echo nothing (Q7).

### 4.2 Top-level packet ids

Directions are from the point of view of the stock client. `C→S` is client to
server, `S→C` is server to client, `BIDI` is both. A direction marked `?` is
inferred from use or from one source only.

| Id | Name | Direction | Payload summary | Confidence |
|:--:|:-----|:----------|:----------------|:-----------|
| `0x81` | `ID_SET_GLOBALS` | S→C | Six policy bools, peer id varuint, two `u32` script keys (absent in Studio), service list. Section 5.5. | High [S1][S2] |
| `0x82` | `ID_TEACH_DESCRIPTOR_DICTIONARIES` | S→C | Descriptor/dictionary teaching payload. Not decoded publicly. | Low [S2] |
| `0x83` | `ID_DATA` | BIDI | Container of replication subpackets. Section 4.3. | High [S1][S2][S3] |
| `0x84` | `ID_MARKER` | S→C | `u32` marker id. A value of `1` is observed after the globals record. Purpose unknown. | Medium [S1][S2] |
| `0x85` | `ID_PHYSICS` | BIDI | Transforms, velocities, motors, humanoid state and child bodies. Section 12.3. | High [S1][S2] |
| `0x86` | `ID_TOUCHES` | BIDI | Repeated `(referent, referent, u8 isTouch)` until a null referent. Section 12.4. | High [S1][S2] |
| `0x87` | `ID_CHAT_ALL` | S→C | Legacy chat. Not specified. | Low [S1][S2] |
| `0x88` | `ID_CHAT_TEAM` | S→C | Legacy team chat. Not specified. | Low [S1][S2] |
| `0x89` | `ID_REPORT_ABUSE` | C→S | Abuse report. Not specified. | Low [S1][S2] |
| `0x8A` | `ID_SUBMIT_TICKET` | C→S | AES-protected ticket envelope: player id, opaque client ticket, data-model hash, protocol version, security key, platform, product name, ticket hashes, session id, golden hash. Section 5.2. | Medium [S1][S2][S3] |
| `0x8B` | `ID_CHAT_GAME` | ? | Chat. Not specified. | Low [S1][S2] |
| `0x8C` | `ID_CHAT_PLAYER` | ? | Chat. Not specified. | Low [S1][S2] |
| `0x8D` | `ID_CLUSTER` | S→C | Terrain voxel cluster. Not specified. | Low [S1][S2] |
| `0x8E` | `ID_PROTOCOL_MISMATCH` | S→C | Protocol mismatch notification. Payload not public. | Low [S2][S3] |
| `0x8F` | `ID_PREFERRED_SPAWN_NAME` | C→S | `var-length string` spawn name. | Medium [S1] |
| `0x90` | `ID_PROTOCOL_SYNC` | C→S | AES-protected join-validation request. Section 5.1. | Medium [S1] |
| `0x91` | `ID_SCHEMA_SYNC` | ? | Named but not publicly decoded. Section 5.4. | Low [S2][S3] |
| `0x92` | `ID_PLACEID_VERIFICATION` | C→S | `varsint(64)` place id. | High [S1][S2] |
| `0x93` | `ID_DICTIONARY_FORMAT` | S→C | `u8` flags, `u16` parameter count, parameter name/value string pairs. Section 5.3. | High [S1] |
| `0x94` | `ID_HASH_MISMATCH` | S→C | Hash mismatch notification. Payload not public. | Low [S2][S3] |
| `0x95` | `ID_SECURITYKEY_MISMATCH` | S→C | Security-key mismatch notification. Payload not public. | Low [S2][S3] |
| `0x96` | `ID_REQUEST_STATS` | C→S | `u8` request; when true, `u32` version follows. | Medium [S1] |
| `0x97` | `ID_NEW_SCHEMA` | S→C | Compressed network schema. Section 5.4. | High [S1][S2][S3] |
| `0x98` | `ID_KICK_MESSAGE` | S→C | `u32` byte length then UTF-8 message. | High [S2] |
| `0x9B` | `ID_LUAU_CHALLENGE` | BIDI | Server: `u32 int1`, `u32 challenge`, `u32 scriptLen`, script bytes, 32-byte signature. Client: `u32 challenge`, `u32 response`. | Medium [S2] |
| `0xA2` | `ID_DATA_PING` | BIDI | Segmented blob ping. Not specified. | Low [S2] |
| `0xA3` | `ID_DATA_PING_BACK` | BIDI | Reply to `0xA2`. | Low [S2] |
| `0xA4` | `ID_UNRELIABLE_DATA_PING` | BIDI | Unreliable variant. | Low [S2] |
| `0xA7` | `ID_EARLY_DATA_PING` | BIDI | Pre-session ping. | Low [S2] |

A server needs only `0x81`, `0x83`, `0x85`, `0x86`, `0x90` (read), `0x92`
(read), `0x93` (write), `0x97` and `0x98` to bring up a client. All other
application packets may be ignored or omitted without breaking replication,
except that the client may wait for the ticket exchange of section 5.2.

### 4.3 `ID_DATA` container

`ID_DATA` (`0x83`) has no length prefix of its own. Its body is a sequence of
subpackets:

```text
ID_DATA body
├── Subpacket[0]
│   ├── u8 subpacket id
│   └── body (layout selected by the subpacket id)
├── Subpacket[1] ...
└── u8 0x00                 // end marker; required
```

The `0x00` end marker is itself the subpacket id `ID_REPLIC_END`; it has no
body. A subpacket body is **not** length-delimited. A receiver that does not
know a subpacket id cannot find the next one, so an unknown id must terminate
decoding of the whole `ID_DATA` message. A server must never emit an id the
target client does not know (Q9).

The subpacket list below is the union of the 2020 and 2026 public tables. The
2026 source adds `0x16`; the 2020 source names `0x08` and `0x09`, which the
2026 source does not decode.

| Id | Name | Direction | Body | Confidence |
|:--:|:-----|:----------|:-----|:-----------|
| `0x00` | `ID_REPLIC_END` | BIDI | none. Terminates the container. | High [S1][S2] |
| `0x01` | `ID_REPLIC_DELETE_INSTANCE` | BIDI | one referent. A null referent is legal and is ignored. | High [S1][S2] |
| `0x02` | `ID_REPLIC_NEW_INSTANCE` | BIDI | instance creation record. Section 7. | High [S1][S2] |
| `0x03` | `ID_REPLIC_PROP` | BIDI | property update. Section 8.1. | High [S1][S2] |
| `0x04` | `ID_REPLIC_MARKER` | BIDI | `u32` marker id. | High [S1][S2] |
| `0x05` | `ID_REPLIC_PING` | BIDI | `u8` packet version; version ≤1: `u64` timestamp; version 2: `u32`, `u32` timestamp, three `f32`; then `u32` sendStats, `u32` extraStats. | Medium [S1] |
| `0x06` | `ID_REPLIC_PING_BACK` | BIDI | `u8` isPingBack (true), `u64` timestamp, `u32` sendStats, `u32` extraStats. | Medium [S1] |
| `0x07` | `ID_REPLIC_EVENT` | BIDI | event invocation. Section 8.2. | High [S1][S2] |
| `0x08` | `ID_REPLIC_REQUEST_CHAR` | ? | Named only. | Low [S1] |
| `0x09` | `ID_REPLIC_ROCKY` | BIDI | `u8` sub-id then: 0 → five `u32`; 4 → `u8` + `u32`; 5 → `u32` challenge; 6 → `u32` challenge + `u32` response. Anti-cheat/identity probe. | Medium [S1] |
| `0x0A` | `ID_REPLIC_CFRAME_ACK` | C→S | referent, `u16` global property index, `u8` count, count × `varuint` version. | Medium [S1] |
| `0x0B` | `ID_REPLIC_JOIN_DATA` | S→C | compressed initial snapshot. Section 5.6. | High [S1][S2] |
| `0x0C` | `ID_REPLIC_UPDATE_CLIENT_QUOTA` | C→S | `u32` quota diff (interpreted as `i32`), `u16` max region radius (interpreted as `i16`). | Medium [S1][S2] |
| `0x0D` | `ID_REPLIC_STREAM_DATA` | S→C | `u8` bool1, `u8` bool2; when both false, a stream-info region; then a complete `0x0B` body. Section 12.1. | Medium [S1][S2] |
| `0x0E` | `ID_REPLIC_REGION_REMOVAL` | S→C | stream-info region, `u32` count, `u8` compressed; then count referents, optionally inside a zstd region. | Medium [S1][S2] |
| `0x0F` | `ID_REPLIC_INSTANCE_REMOVAL` | S→C | one referent. Streaming-related; differs from delete in an unknown way. | Medium [S1][S2] |
| `0x10` | `ID_REPLIC_TAG` | S→C | `u32` tag id. `12` = `ReplicatedFirst` replication finished, `13` = initial join data finished. Not `CollectionService` tags. | High [S1][S2] |
| `0x11` | `ID_REPLIC_STATS` | S→C | versioned developer-console stats. Section 8.3. | Medium [S1] |
| `0x12` | `ID_REPLIC_HASH` | C→S | `u8` count (or `0xFF` + `u8`), `u32` nonce, count × `u32` hash, optional three `u64` security tokens. | Medium [S1][S2] |
| `0x13` | `ID_REPLIC_ATOMIC` | S→C | referent (instance), referent (parent). Completes an atomic transfer by parenting the root. | Medium [S1][S2] |
| `0x14` | `ID_REPLIC_STREAM_DATA_INFO` | S→C | stream-info region, `u32` value (interpreted as `i32`). | Medium [S1][S2] |
| `0x16` | `ID_REPLIC_SCHEMA_DATA` | S→C | `u8` version, `u32` compressed length, `u32` decompressed length, zstd bytes. Follow-up game state after the schema. | Low [S2] |

## 5. Join sequence

The join is a sequence of application packets whose order matters. Two public
observations constrain it: the dissector wiki's packet list [S2][S3] and a
community server that was written against the 2020 client [S1]. The
community server's order is used here as the observed baseline.

### 5.1 `ID_PROTOCOL_SYNC` — the join-validation request

The client sends `0x90` before any replication. The body is AES-protected (see
below). After decryption the plaintext is:

| Offset | Size | Field | Meaning | Confidence |
|:------:|:----:|:------|:--------|:-----------|
| 0 | 1 | `int2` | Unknown discriminator. | Low [S1] |
| 1 | 4 | `schemaVersion` | `u32BE` client schema version. | Medium [S1] |
| 5 | 1 | `int1` | Unknown byte. | Low [S1] |
| 6 | 2 | `flagCount` | `u16BE` count of requested feature flags. | Medium [S1] |
| 8 | … | `flags` | `flagCount` × var-length string (each `varuint` length + bytes). | Medium [S1] |
| … | … | `joinData` | var-length string of `key=value` pairs. Only `placeId=<digits>` is confirmed by a decoder; the candidate key set, including the authentication-derived keys, is in section 5.2.2. | Medium [S1][S7] |
| … | … | `versions[0]` | `i32BE`. | Medium [S1] |
| … | … | `extra?` | If `versions[0] & 0x0C == 0`, one `u32BE` follows and is skipped. | Low [S1] |
| … | … | `versions[1]` | `i32BE`. If `versions[0] & 0x50 == 0`, one `u32BE` follows and is skipped. | Low [S1] |
| … | … | `versions[2]` | `i32BE`. If `versions[0] & 0xA0 == 0`, one `u32BE` follows and is skipped. | Low [S1] |
| … | … | `versions[3]` | `i32BE`. If `versions[0] & 0x900 == 0`, one `u32BE` follows and is skipped. | Low [S1] |
| … | … | `versions[4]` | `i32BE`. | Medium [S1] |

The five version words are opaque to a compatible server. They are probably
client build, platform, protocol and content revisions; do not interpret them.

**Protection.** `0x90` is AES-128-CBC with a static key and an all-zero IV,
after a 16-byte block permutation: the first ciphertext block, then the
remaining blocks from the end to the start. Public dissectors publish the key;
this specification deliberately does not reproduce it. Implementations that
need to accept a stock client can read it from the cited public dissector
[S1]. The exact permutation is a low-confidence observation; a server that
only talks to rustblox clients can define its own key exchange and ignore this
packet (Q6).

A server that targets an unmodified client must **decrypt** this packet or it
cannot read the join string. It does not have to accept the client's
`schemaVersion`; the server's schema is authoritative (section 13).

### 5.2 Authentication at the wire level

Authentication has two distinct parts on the wire:

1. **The credential** is carried in `ID_SUBMIT_TICKET` (`0x8A`) as an opaque
   *client ticket*. The ticket is produced outside this protocol (by the
   client's authentication component) and is handed to the rustblox server by
   its caller. Obtaining, refreshing or validating that ticket, entering
   credentials, creating accounts and computing anti-bot proofs are a separate
   auth spec; this document only defines the envelope that carries the ticket
   and the identity fields derived from it.
2. **The join-validation request** is `ID_PROTOCOL_SYNC` (`0x90`). It carries
   the place id, requested flags, client version words and a `joinData` string
   with identity-adjacent key/value pairs. It does not carry the ticket.

#### 5.2.1 `ID_SUBMIT_TICKET` (`0x8A`)

The packet body is AES-encrypted, like `0x90`. The key is deterministic,
derived from the place id and three of the five version words in `0x90`, not
from the user's credential; public client emulators implement the derivation
[S1]. It is an obfuscation/anti-tamper measure, not a secret shared with
Roblox. The server-side auth component may decrypt it, or the implementation
may arrange for the auth component to receive the ciphertext (Q27).

After decryption the plaintext is, in order:

| Offset | Size | Field | Meaning | Confidence |
|:------:|:----:|:------|:--------|:-----------|
| 0 | 1–10 | `playerId` | `varsint(64)` Roblox user id. Negative or placeholder values are used by some test clients. | Medium [S1] |
| … | … | `clientTicket` | var-length string. The opaque credential from the auth service. This is the only field this document treats as authentication material. | Medium [S1] |
| … | … | `dataModelHash` | var-length string. A hash/identity of the place or data model. | Low [S1] |
| … | 4 | `protocolVersion` | `u32BE`; observed as `36`, but the value is client-build dependent. | Low [S1] |
| … | … | `securityKey` | var-length string. An engine security key, not the user's credential. | Low [S1] |
| … | … | `platform` | var-length string, e.g. a platform identifier. | Medium [S1] |
| … | … | `robloxProductName` | var-length string. Product/build name. | Low [S1] |
| … | varuint | `ticketHash` | `varuint`; a hash of `clientTicket` in non-Studio sessions. | Low [S1] |
| … | varuint | `hash2` | `varuint`; related to `ticketHash` by a fixed offset in the public emulator. | Low [S1] |
| … | varsint | `luauResponse` | `varsint(32)`; the response to a Luau challenge, keyed by `clientTicket`. | Low [S1] |
| … | … | `cryptoHash` | var-length string. A second ticket-derived hash. | Low [S1] |
| … | … | `sessionId` | var-length string. Client session identifier. | Medium [S1] |
| … | 4 | `goldenHash` | `u32BE`. A build/security sentinel. | Low [S1] |

Studio sessions omit the four ticket-hash fields (`ticketHash`, `hash2`,
`luauResponse`, `cryptoHash`); the 2020 decoder keys off the Studio password
in the RakNet connection request [S1]. The field order is the important part;
the semantic labels after `clientTicket` are mostly inferred from the
dissector's names and the values' use.

**What the server should do with it.** The wire layer must parse enough of the
packet to reach `clientTicket` and the identity fields, then hand them to the
auth component. It must not invent a ticket, and it must not treat a missing
or malformed ticket as a valid identity. For a live-service-compatible
session, the auth component is the piece that decides whether the ticket
belongs to the claimed `playerId`; that decision is outside this document. A
local test server may accept a synthetic ticket and a chosen `playerId`; the
unmodified client still expects to send a real one.

The `securityKey`, `goldenHash`, `dataModelHash` and ticket hashes are
anti-bot/anti-tamper values. They do not authenticate the user by themselves.
A server that ignores them can still read `playerId` and `clientTicket`, but a
stock client may refuse to proceed if the server's replies do not match what
it expects (Q27).

#### 5.2.2 `ID_PROTOCOL_SYNC` join data

The `joinData` field of section 5.1 is a text string, not a binary structure.
Only `placeId=<digits>` is confirmed by a public decoder [S1]. The public
`Player:GetJoinData` surface exposes `PlaceId`, `UserId`, `SourcePlaceId`,
`SourceGameId`, `TeleportData`, `LaunchData`, `SourceAssetId`,
`MembershipType`, `VIPServerId`, `VIPServerOwnerId` and `GameJoinContext`
[S7], and the community Game Join v1 reference names `characterAppearanceId`,
`SuperSafeChat`, platform, locale and membership fields [S9]. A public client
emulator's join-data record uses the field set below [S1]. The names are
reproduced as candidates; the exact serialisation (separator, order, escaping,
optional fields) is not public.

| Candidate key | Type | Authentication-derived? | Confidence |
|:--------------|:-----|:------------------------|:-----------|
| `placeId` | integer | No | High [S1] |
| `userId` / `UserId` | integer | Yes — the authenticated user | Medium [S1][S7] |
| `UserName` | string | Yes | Low [S1] |
| `AccountAge` | integer | Yes — account age in days | Low [S1] |
| `MembershipType` | string/integer | Yes — membership tier | Medium [S1][S7] |
| `CharacterAppearanceId` | integer | Yes — avatar/appearance identity | Medium [S1][S9] |
| `CharacterAppearance` | string | Yes — appearance payload reference | Low [S1] |
| `LocaleId` / `Locale2Id` / `Locale2IdRef` | string | Client locale, not identity | Low [S1] |
| `OsPlatform` / `platform` | string | Client platform | Low [S1][S9] |
| `SuperSafeChat` | boolean | Account setting | Low [S1][S9] |
| `GameChatType` | string | Account/place setting | Low [S1] |
| `VRDevice` | string | Client device | Low [S1] |
| `IsTeleportedIn` | boolean | Session provenance | Low [S1] |
| `FollowUserId` | integer | Social provenance | Low [S1] |
| `gameInstanceId` / `jobId` | string | Server instance, not identity | Medium [S7] |

A server must treat every one of these as a client-supplied claim. The
authoritative identity is the one the auth component derives from the ticket,
not the string in `0x90`; a client can put any `userId` in the join data. The
join string is nevertheless required for a real client to join: the stock
client fills it and the server is expected to accept the packet. Whether the
server echoes any of it back, and in which order, is part of the auth spec.

The server populates the joined player's `Player` instance from the
authenticated identity, not from the join string:

| Player member | Source | Confidence |
|:--------------|:-------|:-----------|
| `Player.UserId` | auth component's verified user id | High for the field, medium for the exact value width |
| `Player.AccountAge` | auth component | Medium |
| `Player.MembershipType` | auth component | Medium |
| `Player.Name` / `Player.DisplayName` | auth component (username/display name) | Medium |
| `Player.CharacterAppearanceId` | auth component or join data | Low |
| `Player.LocaleId` | client locale (not authoritative identity) | Low |

The values replicate as ordinary properties in the `Player` creation record;
the ticket's `playerId` is only a claim until the auth component confirms it.
`Player.UserId` has wire type `Int64` in the reflection schema; whether the
server sends it as `Int64` (tag 44) or `Int` (tag 10) depends on the schema's
declared type and is not special-cased by the protocol.

#### 5.2.3 Place verification and spawn name

| Message | Direction | Layout | Confidence |
|:--------|:----------|:-------|:-----------|
| `ID_PLACEID_VERIFICATION` (`0x92`) | C→S | `varsint(64)` place id. | High [S1][S2] |
| `ID_PREFERRED_SPAWN_NAME` (`0x8F`) | C→S | var-length string. | Medium [S1] |

`0x92` lets the client assert the place it believes it joined. It is not an
authentication token; a client can lie. A server that hosts more than one
place should compare it with the place it is serving and reject a mismatch
with a kick message, but the join data's `placeId` and the ticket are the
authoritative context.

### 5.3 `ID_DICTIONARY_FORMAT` — feature-flag reply

Server reply to `0x90`:

| Offset | Size | Field | Values | Confidence |
|:------:|:----:|:------|:-------|:-----------|
| 0 | 1 | `flags` | Bit 0: `ProtocolSchemaSync`. Bit 1: `APIDictionaryCompression`. Other bits reserved, zero. | Medium [S1] |
| 1 | 2 | `paramCount` | `u16BE` count. | Medium [S1] |
| 3 | … | `params[]` | Repeat: `u16BE` name length + bytes; `u16BE` value length + bytes. Value is the text `true` or `false`. | Medium [S1] |

The client requests feature flags in `0x90`; the reply reports the server's
choice for each. The 2020 community server echoed a fixed allow-list and set
both flag bits false [S1]. A minimal compatible server sets both bits false,
returns every requested flag as `false`, and sends no `0x82`. If a client
requires a flag to be true, behaviour is unknown (Q5).

### 5.4 `ID_NEW_SCHEMA` and `ID_SCHEMA_SYNC`

The server sends the entire network schema before any instance record. The
client uses it to interpret class ids, property ids, the per-property value
type, event argument types, enum ids, content prefixes and preshared strings.

**Outer frame.** Profile B (current target):

| Offset | Size | Field | Confidence |
|:------:|:----:|:------|:-----------|
| 0 | 1 | packet id `0x97` (outside this region) | High |
| 1 | 4 | `compressedLen` little-endian `u32` | Medium [S2] |
| 5 | 4 | `decompressedLen` little-endian `u32` | Medium [S2] |
| 9 | `compressedLen` | zstd frame | High [S1][S2] |

Profile A used big-endian lengths and had no schema-format header [S1].
The two dissectors disagree here; Q4.

**Decompressed body, Profile B (schema format ≥ 3):**

```text
u8   schemaFormatVersion          // >= 3
u32  reserved0 (LE)
u32  reserved1 (LE)
varuint enumCount
  enumCount × { varuint nameLen, name bytes, u8 bitSize }
varuint classCount
varuint globalPropertyCount
varuint globalEventCount
classCount × {
  varuint nameLen, name bytes
  varuint localPropertyCount
    localPropertyCount × {
      varuint nameLen, name bytes
      u8 type                       // section 9 tag
      if type == 7:  u16 enumId     // BE
      if type == 60: u8 subtype     // unknown meaning
    }
  u16 unknown                       // BE, purpose unknown
  varuint localEventCount
    localEventCount × {
      varuint nameLen, name bytes
      varuint argCount
      argCount × { u8 type, u16 enumId }   // enumId BE
    }
}
varuint contentPrefixCount
  contentPrefixCount × { varuint len, bytes }
varuint optimizedStringCount
  optimizedStringCount × { varuint len, bytes }
```

Profile A has no `schemaFormatVersion` or reserved words; the body starts
directly with `enumCount` and uses big-endian ids in the instance records
instead [S1]. The class property list order is the local index order used by
creation records; the flattened class-order list is the global index order
used by `PROP` and `EVENT`. The receiver caches this mapping.

`ID_SCHEMA_SYNC` (`0x91`) is named by the public id tables but its body is not
publicly decoded [S2][S3]. It may be an alternative or an addition to
`0x97`. A server can omit it if the client accepts `0x97`; Q5.

### 5.5 `ID_SET_GLOBALS` — peer id, policy flags and service roots

| Offset | Size | Field | Meaning | Confidence |
|:------:|:----:|:------|:--------|:-----------|
| 0 | 1 | `streamJob` | Streaming enabled. | High [S1][S2] |
| 1 | 1 | `filteringEnabled` | Always true in the modern protocol. | High [S1][S2] |
| 2 | 1 | `bool1` | Unknown policy flag. | Low [S1][S2] |
| 3 | 1 | `bool2` | Unknown policy flag. | Low [S1][S2] |
| 4 | 1 | `bool3` | Unknown policy flag. | Low [S1][S2] |
| 5 | 1 | `characterAutoSpawn` | Server auto-spawn policy. | Medium [S1][S2] |
| 6 | 1–5 | `peerId` | `varuint`; the peer id used by the server's referents. The 2020 wiki describes it as a peer id assigned to the client, so ownership is an open question. | Medium [S1][S2] |
| … | 4 | `scriptKey` | `u32BE` LocalScript signing key. Omitted for Studio sessions. | Medium [S1] |
| … | 4 | `coreScriptKey` | `u32BE` core-script signing key. Omitted for Studio sessions. | Medium [S1] |
| … | 1–5 | `serviceCount` | Profile B: little-endian `u32`; Profile A: `varuint`. | Medium [S1][S2] |
| … | … | `services[]` | Repeat: referent, `u16` class id, `u8 watchChanges`, `u8 watchChildren`. | High [S1][S2] |

The service list introduces the top replication containers: `Workspace`,
`Players`, `ReplicatedFirst`, `ReplicatedStorage`, `Lighting`, and so on. Each
entry creates a service placeholder in the client tree before its children
arrive. `watchChanges` and `watchChildren` tell the client which streams the
server will feed for that subtree; the 2020 community server sends `true/true`
for most services and `false` for a few [S1]. A compatible server should send
the actual services its snapshot uses, with `watchChanges` and
`watchChildren` true whenever it will send property or child updates below
that root.

The DataModel itself is implicit and has no referent.

### 5.6 `ID_REPLIC_JOIN_DATA` — the initial snapshot

`0x0B` is a compressed batch of instance creation records. Its body:

| Offset | Size | Field | Confidence |
|:------:|:----:|:------|:-----------|
| 0 | 4 | `instanceCount` big-endian `u32` | High [S1][S2] |
| 4 | 4 | `compressedLen` big-endian `u32` | High [S1][S2] |
| 8 | 4 | `decompressedLen` big-endian `u32` | High [S1][S2] |
| 12 | `compressedLen` | zstd frame containing `instanceCount` creation records | High [S1][S2] |

Each record is the same creation record as `0x02` (section 7) but with one
property round instead of two, strings encoded inline without the string
cache, and content encoded as a plain var-length string. The count, not a
terminator, delimits the records. A snapshot may be split across several
`0x0B` subpackets, each with its own header and zstd frame [S1].

Deferred strings (`SharedString`, `LuauString`) are a hazard: the 2020 decoder
resolves them **after all instance records of the subpacket**, on the
decompressed stream [S1], while the 2026 decoder does not resolve them in join
data at all [S2]. A compatible server should not place `SharedString` or
`LuauString` values in the join snapshot; if it must, append the resolution
records at the end of the decompressed stream and test against the target
client (Q10).

### 5.7 Required join order

The observed community-server order, which a compatible server should follow:

1. RakNet connection handshake completes.
2. Client sends `0x90` `ID_PROTOCOL_SYNC`; server answers `0x93`
   `ID_DICTIONARY_FORMAT`.
3. Client sends `0x8A` (the ticket envelope) and `0x92` (place). The server
   hands the envelope to its auth component; `clientTicket` and `playerId` are
   the authentication material. The server may send the schema and globals
   before the auth decision completes, but must not send player-specific
   state until the identity is resolved. A server may also read `0x8F`.
4. Server sends `0x97` `ID_NEW_SCHEMA`.
5. Server sends `0x81` `ID_SET_GLOBALS` with the peer id and the service list.
6. Server optionally sends `0x84` `ID_MARKER` with value `1`.
7. Server sends the `ReplicatedFirst` subtree as `0x0B` join data and then
   `ID_REPLIC_TAG` value `12`.
8. Server sends the remaining roots as one or more `0x0B` batches, parents
   before children, and then `ID_REPLIC_TAG` value `13`.
9. Steady state: `0x02`, `0x03`, `0x07`, `0x85`, `0x86`, streaming packets and
   remote traffic.

Confidence: medium. The schema before the snapshot and globals before the
snapshot are **high** (the snapshot cannot be decoded without the schema, and
its service referents cannot resolve without the globals). The marker and the
tag-12 position are **medium** (one community server). The client may tolerate
a different order for the marker; it will not tolerate a missing schema or
missing globals.

`ID_REPLIC_TAG` 13 is what lets `DataModel.Loaded` fire on the client. Sending
it before the last creation record makes scripts observe an incomplete tree;
sending it after all records is required for the observable contract in
`net-replication.md` §3.13.6.

## 6. Referents and instance identity

### 6.1 Encoding

```text
Referent
├── varuint peerId        // 0 = null; no instance id follows
└── u32 instanceId        // little-endian, only when peerId != 0
```

| Field | Width | Meaning | Confidence |
|:------|:-----:|:--------|:-----------|
| `peerId` | varuint | Namespace. `0` is the null referent. | High [S1][S2] |
| `instanceId` | `u32` LE | Instance within that peer's namespace. | High [S1][S2] |

A null referent is a single `0x00` byte. It means "no instance": absent
parent, nil value, or a delete request with no target (legal and ignored).

The server's peer id comes from `ID_SET_GLOBALS`. A referent whose peer id is
the server's id names a server instance. A referent with another peer id names
an instance created by that peer (used for client-created instances and
possibly for per-peer namespaces). The 2020 dissector calls the
`ID_SET_GLOBALS` value `ServerPeerID` and treats matching referents as
`RBXServer` [S1]; the 2020 wiki says the server assigns the peer id to the
client [S3]. Both cannot be exactly right. Q8 records the candidates.

Instance ids are allocated by the owner of the namespace. The protocol does
not carry an allocation message; ids appear when the instance first crosses
the boundary. They must not be reused for a different instance while the
session lives, because a late referent would otherwise resolve to the wrong
instance.

### 6.2 Resolution and forward references

The receiver resolves a referent against its replica table, including detached
and streamed-out replicas (`net-replication.md` §3.10.5). A miss yields `nil`
for a value and is an error for a creation record's parent unless the parent
is a service or DataModel root.

Creation records are normally parent-first because the client's tree attach
and `ChildAdded` order need the parent to exist. The wire does not forbid a
forward referent: the 2020 decoder creates a placeholder for a not-yet-seen
referent in `NEW_INSTANCE` and in property values [S1]. A server should still
emit parents first; a client that uses the forward-reference path is not
guaranteed to fire `ChildAdded` in the same order.

No referent survives a server restart: ids are per server process, not
persistent identities.

## 7. Instance creation records

Both `0x02` and each record inside `0x0B` use the same shape.

### 7.1 Record layout

```text
CreationRecord
├── Referent self
├── u16 classId                 // Profile B: little-endian; Profile A: big-endian
├── u8  deleteOnDisconnect
├── PropertySet
└── Referent parent             // null = DataModel root or no parent
```

| Field | Width | Meaning | Confidence |
|:------|:-----:|:--------|:-----------|
| `self` | referent | The instance being created; must not be null. | High [S1][S2] |
| `classId` | `u16` | Index into the schema class list. | High [S1][S2] |
| `deleteOnDisconnect` | `u8` | Observed boolean. When true the client deletes the instance if the connection closes; the exact semantics are not public. | Medium [S1][S2] |
| `properties` | `PropertySet` | Initial replicated state. | High [S1][S2] |
| `parent` | referent | Placement parent. Null means the implicit DataModel root for a service, or no parent for a detached instance. | Medium [S1][S2] |

A `classId` outside the schema list is fatal: the receiver cannot know the
property list and cannot skip the record. A server must use exactly the class
ids from the schema it sent.

### 7.2 Property sets

A property set is a list of `(local index, value)` pairs, ended by `0xFF`:

```text
PropertySet (creation record)
├── Round 1
│   ├── u8 localPropertyIndex   // < 0xFF
│   ├── value                   // type from schema[class].properties[index]
│   └── ... until 0xFF
├── u8 0xFF
├── Round 2
│   ├── u8 localPropertyIndex
│   ├── value
│   └── ... until 0xFF
└── u8 0xFF
```

Join-data records use **one** round and a single `0xFF`; incremental creation
records use **two** rounds and two `0xFF` bytes. The split exists because
strings and references are resolved in a later pass:

| Round | Value types (wire tags) | Confidence |
|:------|:------------------------|:-----------|
| First | `String` (1), `ProtectedString0` (3), `ProtectedString3` (6), `Instance` (28), `Content` (33), `SystemAddress` (34), `LuauString` (47) | Medium [S1] |
| Second | every other type | Medium [S1] |

The 2026 decoder reads two rounds without enforcing the membership [S2]; a
server should follow the 2020 split because that is what the stock client's
decoder is shaped around. A class may have at most 255 schema properties
because the index is one byte; the terminator `0xFF` is not a property index.

The value is encoded according to the property's declared type, without a
type tag on the wire. This is why the schema must match the encoder exactly.
A property that is absent from the set keeps its class default on the client.
Only replicated properties of the class belong in the set; `NotReplicated`
properties must not appear.

Creation-record state is complete: every ordinary property the server wants
the client to observe is present. The client applies the state before
attaching the instance to its parent, so a `ChildAdded` handler sees the
initial state (`net-replication.md` §3.5).

### 7.3 Parent and re-parenting

The trailing parent referent places the new instance. A later move is a
`PROP` whose global property index equals the **total number of global schema
properties** (not any class's local count); its value is a referent. This is
the "explicit Parent property" convention [S1][S2].

A null parent referent on `PROP Parent` detaches the instance. On a service
creation record, a null parent means the DataModel root. The two cases are
distinguished by the record kind, not by an extra flag; Q24.

Streaming stream-out uses this same detached-parent state rather than a
destroy (`net-replication.md` §3.13.3).

## 8. Property, event and control subpackets

### 8.1 `ID_REPLIC_PROP`

```text
PropertyUpdate
├── Referent self                 // must not be null
├── u16 globalPropertyIndex       // Profile B: LE; Profile A: BE
├── u8  hasVersion
├── [if hasVersion and direction == C→S] varsint(32) version
└── value
```

| Case | Value encoding | Confidence |
|:-----|:---------------|:-----------|
| `globalPropertyIndex < totalProperties` | typed value of that global property | High [S1][S2] |
| `globalPropertyIndex == totalProperties` | referent (the new Parent) | High [S1][S2] |
| `globalPropertyIndex > totalProperties` | malformed; discard the message | Medium [S1][S2] |

The `hasVersion` byte is present in both directions, but the version field
follows **only in client-to-server updates** [S1]. The 2026 decoder, which
often lacks direction information, tries both shapes and accepts the one that
consumes a plausible value [S2]. A server writing to a client sets
`hasVersion = 0`; a server reading from a client must accept both. The version
is a per-property update sequence used with `CFRAME_ACK` to suppress stale
client transforms.

After the value, any deferred string resolutions introduced by it follow
immediately (section 9.2). The next subpacket id follows that.

A property update must name an instance the receiver already has. A miss is
silently ignored by the client, not a fatal error (`net-replication.md`
§3.6.2). The server must still send creates before updates for the same
instance; otherwise the client permanently loses the value.

### 8.2 `ID_REPLIC_EVENT`

```text
EventInvocation
├── Referent self                 // must not be null
├── u16 globalEventIndex          // Profile B: LE; Profile A: BE
└── argument[0..argCount-1]       // types from the event schema
```

There is no argument count and no per-argument type tag: the event schema
declares the exact argument list, and each argument is encoded as that type.
Deferred string resolutions follow the last argument. A `globalEventIndex`
outside the schema's event list is malformed.

The argument types that matter for remotes are `Tuple` (29), `Int` (10),
`Instance` (28) and `String` (1). Section 10 maps the remote classes onto
event invocations. `net-replication.md` §3.8–3.9 specifies what handlers see.

### 8.3 Control subpackets

| Message | Layout | Use | Confidence |
|:--------|:-------|:----|:-----------|
| `ID_REPLIC_MARKER` (`0x04`) | `u32` id | Sequencing/control marker. Value 1 observed after globals. | Medium [S1][S2] |
| `ID_REPLIC_PING` (`0x05`) | see table 4.3 | Performance stats and ping. | Medium [S1] |
| `ID_REPLIC_PING_BACK` (`0x06`) | see table 4.3 | Reply. | Medium [S1] |
| `ID_REPLIC_TAG` (`0x10`) | `u32` id | Completion markers 12 and 13. | High [S1][S2] |
| `ID_REPLIC_CFRAME_ACK` (`0x0A`) | referent, `u16` global prop, `u8` count, count × `varuint` version | Client acknowledges received CFrame versions. | Medium [S1] |
| `ID_REPLIC_ATOMIC` (`0x13`) | referent instance, referent parent | Ends an atomic transfer. | Medium [S1][S2] |
| `ID_REPLIC_STATS` (`0x11`) | `u32` version; version ≥5: `f64 total`, two memory-stat lists; version ≥3: datastore stats; job list (bool-terminated); script list (bool-terminated); five `f32` | Developer-console stats. | Medium [S1] |
| `ID_REPLIC_HASH` (`0x12`) | see table 4.3 | Client integrity hashes. | Medium [S1][S2] |
| `ID_REPLIC_ROCKY` (`0x09`) | see table 4.3 | Anti-cheat challenge/response. | Medium [S1] |

`ID_REPLIC_STATS` layout details (2020 source): version 5+ memory block is
`f64BE total`, then `u32BE` count and repeat `{u32BE nameLen, bytes, f64BE
value}` twice (developer tags, internal categories). Version 3+ datastore block
is `u8 enabled`; when true six `u32BE` counters. Job list is repeated
`{u8 continue=0, u32BE nameLen, bytes, f32, f32, f32}` then `u8 1`. Script list
is `{u8 continue=0, u32BE nameLen, bytes, f32, u32}` then `u8 1`. Finally five
`f32BE` values: average ping, physics packets/s, data KB/s, physics KB/s,
throughput ratio. A server can omit stats entirely; the developer console then
shows nothing.

## 9. Property value encoding

### 9.1 Type tags

The wire type is chosen by the schema. In a `Tuple`, `Array`, `Dictionary` or
`Map`, each element carries an explicit one-byte tag. Enum elements also carry
a `u16` enum id in that context; it is big-endian in both public dissectors,
as it is in the schema declaration. The id indexes the schema's enum list; it
is not a file-format enum id. The table below is the union of both public
dissectors.

| Tag | Type | Wire body | Confidence |
|:---:|:-----|:----------|:-----------|
| `0x00` | `Nil` | none | High [S1][S2] |
| `0x01` | `String` | cached string (9.2) | High [S1][S2] |
| `0x02` | `StringNoCache` | `varuint` length + bytes | High [S1][S2] |
| `0x03` | `ProtectedString0` | none; treated as empty | Low [S1][S2] |
| `0x04` | `ProtectedString1` | unknown; treated as empty by both dissectors | Low [S1][S2] |
| `0x05` | `ProtectedString2` | unknown; described as encrypted | Low [S1] |
| `0x06` | `ProtectedString3` | none; described as Studio protected string | Low [S1] |
| `0x07` | `Enum` | `varuint` ordinal; enum id from schema (or `u16` in a tuple) | High [S1][S2] |
| `0x08` | `BinaryString` | `varuint` length + bytes | High [S1][S2] |
| `0x09` | `Bool` | `u8`; `0` false, nonzero true | High [S1][S2] |
| `0x0A` | `Int` | `varsint(32)` | High [S1][S2] |
| `0x0B` | `Float` | `f32BE` | High [S1][S2] |
| `0x0C` | `Double` | `f64BE` | High [S1][S2] |
| `0x0D` | `UDim` | `f32BE` scale, `i32BE` offset | High [S1][S2] |
| `0x0E` | `UDim2` | UDim X, UDim Y | High [S1][S2] |
| `0x0F` | `Ray` | origin Vector3 simple, direction Vector3 simple | High [S1][S2] |
| `0x10` | `Faces` | `u32BE` bitmask (9.4) | High [S1][S2] |
| `0x11` | `Axes` | `u32BE` bitmask (9.4) | High [S1][S2] |
| `0x12` | `BrickColor` | `u16BE` palette number | High [S1][S2] |
| `0x13` | `Color3` | three `f32BE` R,G,B | High [S1][S2] |
| `0x14` | `Color3uint8` | three `u8` R,G,B | High [S1][S2] |
| `0x15` | `Vector2` | two `f32BE` | High [S1][S2] |
| `0x16` | `SimpleVector3` | three `f32BE` | High [S1][S2] |
| `0x17` | `ComplicatedVector3` | bit-packed; not decoded by either public dissector | Low |
| `0x18` | `Vector2int16` | two `i16BE` | High [S1][S2] |
| `0x19` | `Vector3int16` | three `i16BE` | High [S1][S2] |
| `0x1A` | `SimpleCFrame` | position Vector3 simple, `u8` selector, conditional matrix (9.3) | High [S1][S2] |
| `0x1B` | `ComplicatedCFrame` | position, selector, conditional quantised matrix (9.3) | High [S1][S2] |
| `0x1C` | `Instance` | referent | High [S1][S2] |
| `0x1D` | `Tuple` | `varuint` count, then typed elements with tags (9.5) | High [S1][S2] |
| `0x1E` | `Array` | same as Tuple | High [S1][S2] |
| `0x1F` | `Dictionary` | `varuint` count, then `{varuint keyLen, bytes, typed value}` | High [S1][S2] |
| `0x20` | `Map` | same as Dictionary in both public dissectors | Medium [S1][S2] |
| `0x21` | `Content` | `u8` prefix selector, then string or signed number (9.6) | High [S1][S2] |
| `0x22` | `SystemAddress` | `varuint` peer id | High [S1][S2] |
| `0x23` | `NumberSequence` | `u32BE` count, then `(f32 time, f32 value, f32 envelope)` | High [S1][S2] |
| `0x24` | `NumberSequenceKeypoint` | `f32 time, f32 value, f32 envelope` | High [S1][S2] |
| `0x25` | `NumberRange` | two `f32BE` min,max | High [S1][S2] |
| `0x26` | `ColorSequence` | `u32BE` count, then `(f32 time, Color3, f32 envelope)` | High [S1][S2] |
| `0x27` | `ColorSequenceKeypoint` | `f32 time, Color3, f32 envelope` | High [S1][S2] |
| `0x28` | `Rect2D` | four `f32BE` minX,minY,maxX,maxY | High [S1][S2] |
| `0x29` | `PhysicalProperties` | `u8 custom`; when true five `f32BE` (9.7) | High [S1][S2] |
| `0x2A` | `Region3` | two Vector3 simple | High [S1][S2] |
| `0x2B` | `Region3int16` | two Vector3int16 | High [S1][S2] |
| `0x2C` | `Int64` | `varsint(64)` | High [S1][S2] |
| `0x2D` | `PathWaypoint` | Vector3 simple, `u32BE` action | High [S1][S2] |
| `0x2E` | `SharedString` | 16-byte digest, deferred (9.2) | High [S1][S2] |
| `0x2F` | `LuauString` | 16-byte digest, `varuint` signature length, signature bytes; deferred | High [S1][S2] |
| `0x30` | `DateTime` | `u64BE` Unix milliseconds | High [S1][S2] |
| `0x31` | `OptimizedString` | `u8` header; inline or preshared (9.6) | High [S1][S2] |
| `0x33` | `WorldPivotData` | `u8` flags, three little-endian `f32` | Low [S2] |
| `0x37` | `Capabilities` | `varuint` security-capability bitfield | Low [S2] |
| `0x3A` | `FacsReplicationData` | unknown | Low [S2] |
| `0x3C` | (schema subtype) | Schema only: one extra `u8` subtype follows the type byte in a property declaration. Value layout unknown. | Low [S2] |
| `0x3D` | `ContentLike` | same as `Content`; in join data a plain var-length string | Low [S2] |

Tags `0x32`, `0x34`–`0x36`, `0x38`, `0x39`, `0x3B` are unassigned in the
public tables. A server must not emit an unassigned tag; the client cannot
skip its body. Q11.

### 9.2 Strings, caches and deferred resolution

**Cached string** (wire type 1 and the default string form in property state):

| First byte | Meaning | Confidence |
|:----------:|:--------|:-----------|
| `0x00` | empty string | High [S1][S2] |
| `0x01`–`0x7F` | look up slot `b` in the per-direction string cache | High [S1][S2] |
| `0x80`–`0xFF` | inline: `u32BE` byte length, then bytes; store at slot `b & 0x7F` | High [S1][S2] |

Slot `0` is unreachable: index `0x00` returns the empty string before any
lookup, while an inline string with index `0x80` is stored at slot 0. An
encoder should therefore use slots `1..127` (`0x81..0xFF`) and reserve `0x00`
for the empty string. A cache hit whose slot has never been written is a
protocol error; the receiver cannot recover because the string body is absent.
The cache is per connection and per direction and is reset when the session
ends. Join data does not use this cache: its strings are always
`varuint`-length inline.

**Deferred string** (`SharedString`, `LuauString`): the value carries a
16-byte digest. The actual bytes appear later in the same subpacket, as a
resolution list that is read after the enclosing value set:

```text
resolve record
├── 16-byte digest
├── u8 format        // 0 = bytes follow, 1 = already known
└── [format 0] varuint length + bytes
```

Resolution records are emitted in first-use order. Format 1 is only legal if
that digest was already resolved earlier in the session; format 0 repeated for
the same digest is an error. The receiver caches the bytes by digest and
substitutes them into every value that named it. This is how `Tags` (a
`SharedString`) carries its blob. In creation records the resolutions follow
the property rounds; in `PROP` they follow the value; in `EVENT` they follow
the last argument; in join data they follow all records (Q10).

### 9.3 CFrame quantisation

**Simple CFrame (`0x1A`).** Three `f32BE` position components, then a `u8`
selector:

- selector `0`: nine `f32BE` matrix values, row-major `R00 R01 R02 R10 ... R22`.
- selector `1..36`: no matrix bytes. The selector is the **same numeric
  special-rotation id as the file format**. It indexes a 6×6 construction
  over the six signed axes: `index = selector - 1`, `column0` is the signed
  axis at `index / 6`, `column1` is the signed axis at `index % 6`, and the
  third column is their cross product. Selector 2 is identity, and the
  selectors `2,3,5,6,7,9,10,12,13,14,16,17,20,21,23,24,25,27,28,30,31,32,34,35`
  are exactly the 24 proper rotations listed in `formats-binary.md` §3.15.
  The remaining twelve selectors
  (`1,4,8,11,15,18,19,22,26,29,33,36`) pick parallel or antiparallel columns,
  produce a zero third column, and are singular. A server must never emit
  them; a receiver should reject a matrix with a zero column rather than
  accept a singular CFrame.
- selector `> 36`: malformed.

**Complicated CFrame (`0x1B`).** Three `f32BE` position components, then the
same selector. Selector `0` is followed by a six-byte quantised rotation:

```text
u16 v1
u32 v2
mode = v2 >> 30                  // 0..3
c0 = sign_extend(v1, 16) / (16383 * sqrt(2))
c1 = sign_extend((v2 >> 15) & 0x1FFFF, 17) / (16383 * sqrt(2))
c2 = sign_extend(v2 & 0x1FFFF, 17) / (16383 * sqrt(2))
```

The four quaternion components are placed in the order given by
`mode -> omitted index`: `0 -> {1,2,3}`, `1 -> {0,2,3}`, `2 -> {0,1,3}`,
`3 -> {0,1,2}`. The missing component is
`sqrt(max(0, 1 - c0² - c1² - c2²))`, and the quaternion is converted to a
row-major rotation matrix:

```text
1-2(y²+z²)   2(xy-wz)     2(xz+wy)
2(xy+wz)     1-2(x²+z²)   2(yz-wx)
2(xz-wy)     2(yz+wx)     1-2(x²+y²)
```

Confidence: high for the field layout (both dissectors agree); medium for the
exact rounding and for which properties use simple versus complicated. A
receiver must reject a selector above 36 rather than read a matrix that is not
there.

The physics packet uses a different, independently quantised CFrame; see
section 12.3. Do not reuse the property encoder for physics.

### 9.4 Faces and Axes

Both are `u32BE` bitmasks, and both use the **reverse** bit order of the
file-format types in `formats-binary.md` §3.9–3.10:

| Wire bit | Faces | Axes |
|:--------:|:------|:-----|
| 0 | Front | Z |
| 1 | Bottom | Y |
| 2 | Left | X |
| 3 | Back | — |
| 4 | Top | — |
| 5 | Right | — |

Reserved high bits are written zero and ignored on read. A conversion between
the wire and the file format must reverse the low bits; a straight copy
produces the opposite faces.

### 9.5 Tuples, arrays, dictionaries and maps

`Tuple` and `Array` are identical on the wire:

```text
varuint count
count × {
  u8 typeTag
  [typeTag == 7] u16 enumId
  value
}
```

Every element carries its own type tag, so `nil` positions and heterogeneous
values are representable and trailing `nil`s are preserved by the count.
Nested tuples are legal; the 2026 decoder limits nesting depth to 4, but that
is a viewer limit, not a protocol limit [S2].

`Dictionary` and `Map` are identical in both public dissectors:

```text
varuint count
count × {
  varuint keyLen
  key bytes                 // UTF-8 or arbitrary bytes; treated as a string
  u8 typeTag
  [typeTag == 7] u16 enumId
  value
}
```

Only string keys are representable. `net-replication.md` §3.10.3 requires
numeric table keys to survive as numbers, and mixed numeric/string keys to
survive as their original types. The documented wire shape cannot express
that directly. Candidates are in Q12; do not invent a key-type byte.

There is no back-reference or table-sharing tag in either dissector, so the
documented encoding cannot preserve table aliasing inside one message and
cannot represent a cycle. `net-replication.md` §3.10.3 requires aliasing to be
preserved and cycles to be rejected. The cycle half is consistent; the
aliasing half is not explained by the public wire shape (Q12).

### 9.6 Content and optimized strings

**Content (`0x21`).** One `u8 baseSelector`. The prefix is
`schema.contentPrefixes[baseSelector >> 1]`. Bit 0 selects the suffix form:

- bit 0 = 0: `varuint` length + bytes, concatenated after the prefix;
- bit 0 = 1: `varsint(64)` number, rendered in decimal and concatenated after
  the prefix.

`baseSelector >> 1` must be within the content-prefix table. In join data a
`Content` value is instead a plain `varuint`-length string carrying the whole
URI, with no prefix selector [S1][S2]. `ContentLike` (`0x3D`) behaves like
`Content` outside join data and like a plain string inside it [S2].

**OptimizedString (`0x31`).** One `u8 header`:

- `header <= 0x7F`: the string length is `header`; `0x7F` means a `varuint`
  length follows. Then that many bytes.
- `header > 0x7F`: preshared index is `header & 0x7F`; `0x7F` means a
  `varuint` index follows. The value is `schema.optimizedStrings[index]`.

This is a compression mechanism for repeated script strings; a server that
does not populate the optimized-string table can avoid emitting it.

### 9.7 Physical properties and newer values

**PhysicalProperties (`0x29`)**: one `u8 custom`. When zero, the value is the
class default and no more bytes follow. When nonzero, five `f32BE` values in
order: density, friction, elasticity, friction weight, elasticity weight.
There is no acoustic-absorption field on the wire. The file format's flag byte
and optional sixth float are a different encoding; see `formats-binary.md`
§3.23 for the storage form. A server that needs to reproduce a non-default
acoustic absorption cannot do so through this property encoding; that field is
storage-only in the public format (Q13).

**WorldPivotData (`0x33`)**: `u8 flags` then three `f32` **little-endian**
components. This is a single-source observation; the little-endian floats are
unusual for this protocol and are a low-confidence fact [S2]. The flags are
uninterpreted.

**Capabilities (`0x37`)**: `varuint`. Interpreted as a security-capability
bitfield; the bit assignment is the reflection layer's, not this document's.

**FacsReplicationData (`0x3A`) and the type-`0x3C` subtype**: not publicly
decoded. Do not emit.

### 9.8 Cross-reference to file-format types

Where the wire and the `.rbxl`/`.rbxm` file format carry the same value, the
payload semantics coincide but the container differs (the file format uses
component streams, interleaving and transforms; the wire uses record-major
big-endian values). The important exceptions:

| Wire type | File-format counterpart | Difference |
|:----------|:------------------------|:-----------|
| `Faces` / `Axes` | `formats-binary.md` §3.9–3.10 | Wire bit order is reversed. |
| `NumberSequence` | §3.19 | Same `(time, value, envelope)` order; wire is big-endian and uses `u32BE` count. |
| `ColorSequence` | §3.20 | File stores time,R,G,B,unused; wire stores time,Color3,envelope. The envelope is meaningful on the wire. |
| `PhysicalProperties` | §3.23 | File has flags and optional acoustic absorption; wire has a bool and five floats only. |
| `CFrame` | §3.15 | Both use a selector byte and the same 24 special-rotation ids (2–35). The wire writes position first, then the selector/matrix; the file format writes a rotation record and the position in a separate stream. Wire selector 0 is nine `f32` matrix values; file selector 0 is nine little-endian matrix values. |
| `SharedString` | §3.26 | File index into `SSTR`; wire 16-byte digest plus deferred resolution. |
| `Int32` / `Int64` | §3.3 / §3.25 | File zigzag/interleave streams; wire zigzag LEB128. |
| `String` | §3.1 | File length-prefixed records; wire cached-string form in property state, var-length in join data. |
| `BinaryString` | §3.1 | Wire has an explicit type tag and `varuint` length. |
| `Color3uint8` | §3.24 | File is three byte streams; wire is three adjacent bytes. |
| `Content` | §3.32 | File pools URIs and object referents; wire uses a prefix/suffix selector. |
| `Tags` | `formats-attributes.md` §6 | File `SharedString`/blob; wire `SharedString` value with the same blob bytes if the API-surface hypothesis in section 11 holds. |
| `AttributesSerialize` | `formats-attributes.md` §4 | File-only `NotReplicated` property; the replicated carrier is `AttributesReplicate` (section 11). |

The wire's enum id is a schema index, not the file-format enum table. Enum
**values** are the same numeric enum items; enum **ids** are not.

## 10. Remote events and remote functions

### 10.1 RemoteEvent

Public API surface [S6]:

- `RemoteEvent` has visible signal `OnServerEvent(player, arguments)` and
  `OnClientEvent(arguments)`, plus a hidden `OnRemoteServerEvent(arguments:
  Tuple)`.
- `UnreliableRemoteEvent` has the same surface but no delivery or ordering
  promise.
- `RemoteFunction` has the four hidden events `RemoteOnInvokeServer(id: int,
  player: Player, arguments: Tuple)`, `RemoteOnInvokeClient(id: int,
  arguments: Tuple)`, `RemoteOnInvokeSuccess(id: int, arguments: Tuple)` and
  `RemoteOnInvokeError(id: int, arguments: string)` [S6].

The only publicly documented wire carrier for all of these is
`ID_REPLIC_EVENT` (`0x07`). The event schema supplies the argument types; the
`arguments` parameter is a `Tuple`, whose payload carries per-element type
tags. The mapping below is `[INFERENCE]` from the hidden member names and
signatures; the event **ids** depend on the server's schema and are not fixed:

| Operation | Direction | Instance class | Schema event (hypothesis) | Arguments on the wire |
|:----------|:----------|:---------------|:--------------------------|:----------------------|
| `FireServer` | C→S | `RemoteEvent` / `UnreliableRemoteEvent` | `OnRemoteServerEvent` | one `Tuple` |
| `FireClient` / `FireAllClients` | S→C | `RemoteEvent` / `UnreliableRemoteEvent` | `OnClientEvent` | one `Tuple` |
| `InvokeServer` | C→S | `RemoteFunction` | `RemoteOnInvokeServer` | `Int` id, `Instance` player, `Tuple` args |
| `InvokeClient` | S→C | `RemoteFunction` | `RemoteOnInvokeClient` | `Int` id, `Tuple` args |
| successful return | responder→caller | `RemoteFunction` | `RemoteOnInvokeSuccess` | `Int` id, `Tuple` values |
| error return | responder→caller | `RemoteFunction` | `RemoteOnInvokeError` | `Int` id, `String` message |

The `player` argument of `RemoteOnInvokeServer` is the caller's `Player`
replica. A client knows its own `LocalPlayer`, so it can send it; a server
must not trust it and should derive the caller from the connection, exactly as
it does for `OnServerEvent`. Whether the stock client actually sends the
player argument is unconfirmed (Q16).

The call id is a server-visible 32-bit integer in the reflection API. It is
encoded as `Int` (zigzag LEB128) because that is the declared parameter type.
Whether the engine uses a wider internal counter is unknown.

`RemoteEvent` arguments are a single `Tuple` value. A `FireServer(1, nil)`
therefore encodes one Tuple with two elements: `Double 1.0` and `Nil`; the
server's `OnServerEvent` prepends the `Player` locally. The client does not
send the player for a plain remote event. This preserves trailing nils and
zero-argument calls (an empty tuple).

### 10.2 Argument value rules

The tuple element tags are the same type tags as section 9.1. The script-level
conversions are specified in `net-replication.md` §3.10; the wire facts are:

| Script value | Wire element | Confidence |
|:-------------|:-------------|:-----------|
| `nil` | tag 0, no body | High |
| boolean | tag 9, `u8` | High |
| number | tag 12, `f64BE` | High |
| string | tag 1 (cached) or tag 2 (inline) | High [S1][S2] |
| table | tag 29/30 for arrays, 31/32 for string-keyed maps | Medium |
| `buffer` | tag 8 `BinaryString` | Medium |
| `EnumItem` | tag 7, enum id `u16BE`, ordinal `varuint` | High for shape; medium for the exact enum id |
| Roblox datatype | its tag from section 9.1 | High |
| `Instance` | tag 28 + referent; unresolved → `nil` | High |
| function/thread/userdata | encoded as `nil` (tag 0) | High (observable [S4]) |
| cyclic table | rejected on the sender before encoding | High (observable [S4]) |

The "encoded as `nil`" rule is the script-visible one; the wire simply
contains no value for that position. An encoder may emit tag 0.

The `String` cache is per direction and persists across messages on the
connection. An encoder that does not want to manage 127 slots can use
`StringNoCache` (tag 2) for every remote string. Inside property state it
cannot: the schema declares `String`, so the cached form is mandatory.

### 10.3 Limits, throttling and ordering

| Property | Value | Source | Confidence |
|:---------|:------|:-------|:-----------|
| Reliable `RemoteEvent` ordering | reliable and ordered per connection and direction, across all `RemoteEvent` instances | [S4] | High |
| Reliable `RemoteFunction` | reliable; responses follow their own invocation; separate queue from events | [S4] | High |
| Relative order of events and functions | not guaranteed | [S4] | High |
| Unreliable remote | no delivery, no order, no relation to reliable traffic | [S4] | High |
| Client-to-server rate | approximately 500 requests/s per client, shared across all instances of one remote type | [S5] | High |
| Reliable excess | delayed and processed later, order kept | [S4] | High |
| Unreliable excess | dropped; no sender error | [S4][S5] | High |
| Unreliable payload ceiling | 1,000 bytes; over-size messages are dropped | [S5] | High |
| Reliable payload ceiling | no public engine ceiling; rustblox policy is 65,536 bytes, raised on the sender before sending | `net-replication.md` §3.11 | Medium |
| Missing-handler queue | bounded in count and memory; excess dropped newest with an error; exact capacities not public | [S4] | High for existence, open for numbers |
| Server-to-client rate | no documented fixed cap | [S4] | Medium |

The wire does not carry a rate-limit token, a sequence number or a queue
depth. Throttling is a sender/receiver policy above the encoding. A compatible
server should enforce the documented client-to-server limits per client and
per remote family; exceeding them must produce the observable behaviour in
`net-replication.md` §3.11, not a new wire message.

Reliability is a RakNet property, not an application field. Reliable remotes
travel on a reliable (ordered) channel; unreliable remotes travel with a
RakNet unreliable reliability. The exact reliability byte and ordering channel
are not publicly documented per remote family (Q17). If a server puts all
remote families on one reliable-ordered channel, scripts observe a stronger
order than promised; that is allowed but should not be relied on.

## 11. Attributes and CollectionService tags

This is the area where the public wire evidence is weakest. The following is
what can be established:

1. `ID_REPLIC_TAG` (`0x10`) carries a `u32` completion id, not a tag string.
   Values 12 and 13 mark replication milestones. It is **not** the
   `CollectionService` tag channel [S1][S2].
2. The reflection API has three attribute-related properties and one tag
   property on `Instance` [S6]:

| Member | Stored type | Tags | Significance |
|:-------|:------------|:-----|:-------------|
| `Attributes` | `string` | Hidden, ReadOnly, NotReplicated, NotScriptable | Local read-only cache. |
| `AttributesReplicate` | `string` | Hidden, NotScriptable | **Not** `NotReplicated`; the only attribute-related carrier that can cross the wire. |
| `AttributesSerialize` | `BinaryString` | Hidden, NotReplicated, NotScriptable | File-format blob; file-only. |
| `Tags` | `SharedString` | Hidden, NotScriptable | **Not** `NotReplicated`; the only tag carrier that can cross the wire. |

3. `AttributesSerialize` and `Tags` have well-known file layouts in
   `formats-attributes.md` §4 and §6: a little-endian record list for
   attributes, and a NUL-joined string set for tags. The engine's
   save/load path uses those blobs; `Tags` may be stored as `SharedString` in
   a file (`formats-binary.md` §3.26).

The simplest hypothesis consistent with the API surface is `[INFERENCE]`:

- attributes replicate as an ordinary `PROP`/creation-record property named
  `AttributesReplicate`, wire type `String` (tag 1, cached). The text encoding
  of its value is unknown. Candidates: the same record list as
  `AttributesSerialize`, or a textual `name=value` list (Q14).
- CollectionService tags replicate as an ordinary property named `Tags`,
  wire type `SharedString` (tag 46). The shared-string payload is the
  NUL-joined tag blob, and the deferred resolution mechanism delivers it.
  The server's tag set replaces the client's set on every update; this matches
  the observable rule that a client-side tag is dropped when the server next
  updates tags [S6].
- A tag or attribute change is therefore a `PROP` update, not a dedicated
  subpacket. The devforum observation that tag and attribute replication can
  overwrite client changes "in the same frame" is consistent with both
  arriving as property updates in one server replication step.

The alternatives are a dedicated subpacket that public dissectors do not
decode, or a hidden event on the instance. Neither is in the public packet
tables. A server that emits ordinary `PROP` updates for `Tags` and
`AttributesReplicate` is following the only publicly supported path; it must
test against the target client because the property names are hidden and the
client may refuse to accept a schema property with them (Q14).

Do not send `AttributesSerialize` over the wire: the reflection layer marks it
`NotReplicated`, and the client will not treat it as the live attribute map.

## 12. Streaming, ownership, physics and humanoids

### 12.1 Streaming

All streaming messages are server-to-client except the client quota update.

| Packet | Layout | Meaning | Confidence |
|:-------|:-------|:--------|:-----------|
| `ID_REPLIC_UPDATE_CLIENT_QUOTA` (`0x0C`) | `u32BE quotaDiff`, `u16BE maxRegionRadius` | Client reports its memory budget and maximum region radius. | Medium [S1][S2] |
| `ID_REPLIC_STREAM_DATA` (`0x0D`) | `u8 bool1`, `u8 bool2`, optional stream-info, then a full `0x0B` body | Brings a region of instances into scope. The booleans probably distinguish initial, persistent, or final batches; their exact meaning is not public. | Medium for layout, open for booleans [S1][S2] |
| `ID_REPLIC_REGION_REMOVAL` (`0x0E`) | stream-info, `u32BE count`, `u8 compressed`; then count referents, optionally zstd-compressed with the profile's region envelope | Removes a streamed region from scope. | Medium [S1][S2] |
| `ID_REPLIC_INSTANCE_REMOVAL` (`0x0F`) | one referent | Removes one streamed instance. The difference from `DELETE_INSTANCE` is not public; it is probably "stream out without destroy". | Medium [S1][S2] |
| `ID_REPLIC_STREAM_DATA_INFO` (`0x14`) | stream-info, `u32BE value` | Metadata for a streamed region. Value meaning unknown. | Medium [S1][S2] |
| `ID_REPLIC_ATOMIC` (`0x13`) | referent instance, referent parent | Ends an atomic/persistent model transfer by attaching the root. | Medium [S1][S2] |

**Stream info** (used by `0x0D`, `0x0E`, `0x14`):

```text
u8 wide
if wide != 0:
  i32 x, i32 y, i32 z     // each big-endian
else:
  i8 x, i8 y, i8 z
```

The three coordinates identify a streaming region/cell. The 2020 writer uses
the 8-bit form only when every component is in `(-127, 127)`; otherwise the
32-bit form. A reader must accept both.

`ID_REPLIC_STREAM_DATA` embeds a complete join-data body, so the same schema
and reference rules apply. A streamed-in subtree is parent-first, exactly like
the initial snapshot.

Streaming semantics that scripts observe — radius retention, `Persistent`,
`Atomic`, `Nonatomic`, `Parent = nil` stream-out, re-synchronisation on
re-entry — are specified in `net-replication.md` §3.13. The wire only carries
the create/remove/atomic membership changes; it does not carry a "streaming
enabled" flag beyond `ID_SET_GLOBALS.streamJob` and the place's
`Workspace.StreamingEnabled` property.

### 12.2 Network ownership

Network ownership is not a dedicated subpacket in the public tables. It rides
the ordinary property channel `[INFERENCE]`:

| Property | Type tag | Value | API tags | Confidence |
|:---------|:--------:|:------|:---------|:-----------|
| `NetworkOwnerV3` | `SystemAddress` (34) | `varuint` peer id. `0` presumably means the server; other values name a client. | Hidden, NotScriptable (not NotReplicated) [S6] | Medium for property existence and type; low for the `0` meaning |
| `NetworkOwnershipRule` | `Enum` (7) | `NetworkOwnership` enum ordinal | Hidden, NotScriptable [S6] | Medium |
| `NetworkIsSleeping` | `Bool` (9) | `u8` | Hidden, NotScriptable [S6] | Medium |
| `NetworkOwnerChanged` event | `EVENT` with a `SystemAddress` argument | Fires on ownership change | Hidden event [S6] | Low |

The client learns who simulates a part from `NetworkOwnerV3` plus the physics
packet's sender. The server relays transforms from the owner to the other
clients. Anchored parts are always server-owned; an ownership change is a
property update, and a disconnect that releases owned parts produces a fresh
`PROP` value (Q15).

`net-replication.md` §3.12 specifies the script API and the ownership
eligibility rules. The wire does not carry an "ownership request" message: the
client's only ownership-related upload is physics state for parts it owns.

### 12.3 `ID_PHYSICS` (`0x85`)

`0x85` is a sequence of body entries terminated by a null referent. It is the
high-frequency channel for transforms, velocities, motors, humanoid state and
child bodies. It is exempt from reliable acknowledgement [S3], so a receiver
must tolerate loss and reordering.

```text
Physics packet
├── Referent body
├── u8 flags
├── body payload (direction-dependent)
└── ... until a null referent
```

| Field | Meaning | Confidence |
|:------|:--------|:-----------|
| `flags & 0x1F` | `HumanoidStateType` ordinal (0..31). Values 0–16 and 18 are documented [S6]: FallingDown 0, Ragdoll 1, GettingUp 2, Jumping 3, Swimming 4, Freefall 5, Flying 6, Landed 7, Running 8, RunningNoPhysics 10, StrafingNoPhysics 11, Climbing 12, Seated 13, PlatformStanding 14, Dead 15, Physics 16, None 18. Values 9 and 17 are historically unused. | High for the field position; medium for exact enum mapping |
| `flags & 0x20` | When set, **no** child-body list follows. When clear, a child list follows. | Medium [S1][S2] |
| `flags & 0xC0` | Unknown. | Low |

**Client-to-server body payload:**

```text
motors         // varuint count, then motor records
cframe         // physics CFrame
linearVelocity // physics velocity
rotVelocity    // physics velocity
u8 hasPlatformChild
[if true] Referent platformChild
```

**Server-to-client body payload:**

```text
motors
u8 historyCount
historyCount × {
  f32BE interval
  physics data (no motors)   // cframe, linear, rotational, platform child
}
[if flags & 0x20 == 0] child list:
  repeated { Referent child, physics data with motors } until null referent
```

The server-to-client form carries a short movement history so the client can
interpolate a remote assembly; the client-to-server form carries only the
current state. A server that does not interpolate can send `historyCount = 0`.

**Physics CFrame.** Quantised per component, not the property encoding:

```text
u8 flags
exp = flags >> 3
scale = 2^exp
signX = (flags >> 2) & 1; signY = (flags >> 1) & 1; signZ = flags & 1

if exp <= 4:
    u32 packed
    x = sign_extend((signX << 10) | (packed >> 20), 11) * (1/1024) * scale
    y = sign_extend((signY << 10) | ((packed >> 10) & 0x3FF), 11) * (1/1024) * scale
    z = sign_extend((signZ << 10) | (packed & 0x3FF), 11) * (1/1024) * scale
elif exp <= 10:
    u16 vx, vy, vz
    component = sign_extend((sign << 16) | v, 17) * (1/65536) * scale
else:
    u32 v1, v2
    x = sign_extend((signX << 21) | (v1 >> 11), 22) * (1/2097152) * scale
    y = sign_extend((v2 >> 21) | (((signY << 11) | (v1 & 0x7FF)) << 10), 22) * (1/2097152) * scale
    z = sign_extend((v2 & 0x1FFFFF) | (signZ << 21), 22) * (1/2097152) * scale
```

The constants are `1/1024 = 0.00097751711`, `1/65536 = 0.000015259022` and
`1/2097152 = 0.00000047683739` [S1][S2]. The 2020 source contains a bug in the
largest-exponent branch where the Z component overwrites Y; the 2026 source
computes all three correctly. Follow the 2026 form. Negative zero is not
distinguished.

**Physics rotation matrix.** `u16 v1`, `u32 v2`; `mode = v2 >> 30`; components
`c0 = sign_extend(v1,16)/(16383*sqrt2)`,
`c1 = sign_extend((v2>>15)&0x1FFFF,17)/(16383*sqrt2)`,
`c2 = sign_extend(v2&0x1FFFF,17)/(16383*sqrt2)`; place them in the
`mode`-dependent slots as in section 9.3 and take the fourth component from
`sqrt(1 - c0² - c1² - c2²)`. Convert the quaternion to the same row-major
matrix.

**Physics velocity.** `u8 flags`; zero means zero velocity. Otherwise
`exp = (flags >> 4) - 1`, `scale = 2^exp`, then `u32 packed`:
`x = sign_extend(packed >> 20, 12) * (1/2048) * scale`,
`y = sign_extend((packed >> 8) & 0xFFF, 12) * (1/2048) * scale`,
`z = sign_extend(((flags & 0x0F) << 8) | (packed & 0xFF), 12) * (1/2048) *
scale`.

**Motor record.** `u8 flags`; bit 0: a physics position follows; bit 1: a
packed rotation follows. The rotation is one `u32`: `mode = v >> 30`, three
10-bit signed components divided by `511*sqrt2`, fourth from `sqrt`. Motors
model moving parts such as wheels; a server that does not simulate them sends
`motors = 0`.

**Humanoid state.** The low five bits of every physics entry carry the
sender's `HumanoidStateType`. The same state is also an ordinary replicated
property `Humanoid.NetworkHumanoidState` (type `Enum`, hidden, not
`NotReplicated`) [S6]. A server should set the property on every authoritative
transition and include it in the character's creation state; the physics flags
are a redundant low-latency copy. The client uses them only for remote
characters whose Humanoid it does not simulate.

**Known limits and tolerances.** A receiver must cap motor count, history
count and child count; the public sources use 65,536 as an excessive motor
count and otherwise trust the length. A malformed physics body is best
discarded for that entry; a disconnect is not required. Do not apply the
property CFrame decoder to this payload.

### 12.4 `ID_TOUCHES` (`0x86`)

Repeated records until a null referent:

```text
Referent part1
Referent part2      // must not be null
u8 isTouch          // nonzero = Touch began, zero = TouchEnded
...
Referent null       // terminator
```

`isTouch` is a one-byte boolean. The sender is the peer that simulated the
touch; the server validates gameplay effects (`net-replication.md` §3.12.4).
The terminator is a null referent, not a zero `isTouch`.

## 13. Writing a compatible server

This section states the minimum an independent server must do for an
unmodified client to join and stay connected. It is policy derived from the
facts above; where a choice is unobservable it is marked.

### 13.1 Required message order

1. **RakNet session.** Complete the RakNet handshake. Accept the client's
   `SupportedVersion` and echo a compatible value; the exact constant is not
   public, so use the value the client sent and the capability intersection
   (Q3).
2. **Protocol sync reply.** Read `0x90` (decrypt if the client is stock),
   and answer `0x93` with both flag bits false and a `false` value for every
   requested flag.
3. **Ticket.** Receive `0x8A`, decrypt if the implementation owns the key,
   and hand `playerId` plus `clientTicket` to the auth component. Do not send
   player-specific state until that component returns an identity. `0x92` and
   `0x8F` may be read at this point.
4. **Schema before any instance.** Send `0x97` with a schema that covers every
   class, property and event the server will mention. No instance record may
   precede it.
5. **Globals before any snapshot.** Send `0x81` with the server peer id and
   every service root the snapshot will use. The snapshot's referents and
   service parents are unresolvable otherwise.
6. **Optionally `0x84` marker 1.** One community server does this; a client
   that does not need it ignores an unknown marker value.
7. **Initial snapshot.** Send `ReplicatedFirst` first, then tag `12`; then the
   remaining roots, parents before children, then tag `13`.
8. **Steady state.** Send creates, property updates, events, physics, touches
   and streaming changes on the reliable-ordered `0x83`/`0x85`/`0x86` paths.
   Never send an update for an instance before its create, except a forward
   reference inside a create/property value, which the stock client tolerates
   but which can reorder `ChildAdded`.

The client may send `0x92`, `0x8A`, `0x8F`, `0x90` and `0x96` at various
points. A server should read and discard what it does not use rather than
disconnect: the stock client's exact send order varies by build.

### 13.2 Required fields

| Message | Required content | Consequence of omission |
|:--------|:-----------------|:------------------------|
| `0x93` | One `u8` flags byte and a `u16` count. | Client waits or misparses the flag reply. |
| `0x90` | A parseable `joinData` containing at least `placeId`; the rest of the string is client-supplied. | A server that keys the place from it cannot resolve the session. |
| `0x8A` | A parseable AES envelope with `playerId` and `clientTicket`; the ticket must be one the auth component accepts. | The identity is unresolved; a live-service server must reject the join. |
| `0x97` | Every class/property/event used later, valid counts, content prefixes for every `Content` value, optimized strings for every optimized value. | Client cannot decode a referenced id and disconnects. |
| `0x81` | Non-zero peer id; a service entry for each root parent used by the snapshot. | Referents resolve to the wrong namespace or fail. |
| `0x0B` | A 12-byte header whose lengths match the zstd frame, then exactly `instanceCount` records. | Decompression or record walk fails. |
| Creation record | Non-null self, valid class id, a `0xFF` terminator for each round, a parent referent. | The client cannot find the end of the property set. |
| `PROP` | Non-null self, valid global property index or the Parent sentinel, correct value shape. | Discarded or, for an unknown id, fatal. |
| `EVENT` | Non-null self, valid global event index, exactly the schema's argument list. | Discarded or fatal. |
| `ID_REPLIC_TAG` 13 | Sent once, after the last initial create. | `DataModel.Loaded` never fires, or fires early. |

### 13.3 Tolerances

- **Unknown top-level packet id.** A client should ignore it or log it. A
  server must not rely on this; send only ids the target build knows.
- **Unknown `0x83` subpacket id.** Fatal for the message because subpacket
  bodies are not length-delimited. Do not send one.
- **Unknown schema class name.** The client can create an instance only if
  its own class registry has that name. Whether it falls back to `Instance`,
  errors, or disconnects is not public (Q9). Send only real class names from
  the target client's registry.
- **Unknown schema property or event name.** The client may ignore the
  member or fail schema validation; not public. Send only real members.
- **Unknown property type tag.** Fatal inside the current property value,
  because there is no length to skip. Do not emit one.
- **Null delete referent.** Legal; ignore.
- **Null property referent.** Legal; means `nil` or no parent.
- **Cache miss.** Fatal for the message; the receiver cannot invent the
  missing string. Keep the per-direction cache consistent.
- **Duplicate create for a known instance.** Not publicly specified. Treat as
  a re-sync or ignore; do not rely on the client's choice.
- **Update for an unknown instance.** The client ignores it. It is not a
  reason to disconnect, but it loses the value.
- **Late message after delete.** The identity is retired; the client ignores
  it. A server that sends one is buggy.

### 13.4 Version gating

The protocol has no single major/minor number. Compatibility is negotiated at
several layers:

| Layer | Mechanism | What a server must do | Confidence |
|:------|:----------|:----------------------|:-----------|
| RakNet | `ID_OPEN_CONNECTION_REQUEST_1` protocol version (`5`), `SupportedVersion` `u32` and `Capabilities` `u64` in request/ reply 2 | Accept the client's version and capability set; reply with a compatible intersection. The public dissector lists capability bits for streaming, Luau replication, versioned id sync, shared-string hashing, system-address-as-peer-id and others. | Medium [S1] |
| Application | `ID_PROTOCOL_SYNC.schemaVersion` | Advisory; the server's schema is authoritative. Ignore it or use it for logging. | Low [S1] |
| Authentication | `ID_SUBMIT_TICKET.protocolVersion` (observed 36), `securityKey`, `goldenHash`, ticket hashes | Must match what the target client build expects; the auth component owns this. A mismatch is an auth failure, not a replication failure. | Low [S1] |
| Schema | `ID_NEW_SCHEMA` format version byte (≥3 in Profile B) | Emit the format the target client understands. A Profile A client expects no version header; a Profile B client expects it. | Medium [S1][S2] |
| Replication | class/property/event ids and type tags | Must exactly match the schema just sent. | High |
| Failure | `0x8E`, `0x94`, `0x95`, `0x98` | On an unrecoverable mismatch, send a kick message (`0x98`) and disconnect. Do not attempt to resynchronise. | Medium [S2] |

A rustblox server should target one schema generation (Profile B for current
clients) and reject a client whose schema format it cannot produce. The
client's `SupportedVersion` should be echoed rather than validated against a
hard-coded table until the values are publicly known (Q3).

### 13.5 What an unmodified client will not accept

- A property update or event whose `0x83` subpacket body is truncated. There
  is no per-subpacket length, so the next byte is interpreted as the next
  subpacket id.
- A schema whose flattened counts do not equal the sum of the class lists.
  The client indexes the global list by id; a mismatch maps `PROP` ids to the
  wrong classes.
- A creation record with a parent referent that has never been introduced and
  is not a service. The client may hold the instance detached forever.
- A `Content` selector whose prefix index is out of range.
- A `CFrame` selector above 36 or a truncated quantised matrix.
- An `ID_DATA` message without the trailing `0x00`.
- A remote tuple element with an unassigned type tag.
- A reliable payload larger than the transport's split budget. RakNet can
  split, but an unmodified client has limits; keep reliable messages well
  below the transport's maximum and follow `net-replication.md` §3.11.

## 14. Test vectors

All vectors were computed from the rules above with a scratch encoder, not
extracted from a capture. They use **Profile B** (little-endian `u16` ids,
2026 schema generation), peer id `1`, and a synthetic schema:

| Schema item | Value |
|:------------|:------|
| class `0x0003` | `Folder`, local property 0 = `Name` (`String`) |
| class `0x0012` | `Part`, local properties 0 = `Anchored` (`Bool`), 1 = `Name` (`String`), 2 = `CFrame` (`SimpleCFrame`) |
| class `0x0021` | `Workspace` |
| class `0x0040` | `RemoteEvent`, event `300` = `OnRemoteServerEvent(Tuple)` |
| class `0x0041` | `RemoteFunction`, event `301` = `RemoteOnInvokeServer(Int, Instance, Tuple)` |
| global property `101` | `Part.Anchored` (`Bool`) |
| global property `200` | `Instance.Tags` (`SharedString`) |
| global property `201` | `Instance.AttributesReplicate` (`String`) |
| global total property count | `202` |
| global event `300` | `RemoteEvent.OnRemoteServerEvent` |
| global event `301` | `RemoteFunction.RemoteOnInvokeServer` |

Hex is uppercase, space-separated. A trailing `00` on an `ID_DATA` vector is
the required end marker, not part of the last subpacket.

### T1. Null referent

```text
00
```

One byte: `peerId = 0`, no instance id. Used for `nil`, no parent, and the
touches terminator.

### T2. Server referent, instance id 42

```text
01 2A 00 00 00
```

`peerId` varuint `01`; instance id `0x0000002A` little-endian. Total 5 bytes.

### T3. `ID_REPLIC_DELETE_INSTANCE` for instance 42

```text
01 01 2A 00 00 00 00
```

| Byte(s) | Field |
|:--------|:------|
| `01` | `0x83` subpacket id `ID_REPLIC_DELETE_INSTANCE` |
| `01 2A 00 00 00` | referent |
| `00` | `ID_REPLIC_END` |

### T4. `ID_REPLIC_PROP`, bool property

```text
03 01 2A 00 00 00 65 00 00 01 00
```

| Byte(s) | Field |
|:--------|:------|
| `03` | `ID_REPLIC_PROP` |
| `01 2A 00 00 00` | instance 42, peer 1 |
| `65 00` | global property `101` (`Part.Anchored`) LE |
| `00` | `hasVersion = false` |
| `01` | `Bool` true |
| `00` | end marker |

Profile A variant: the property index is big-endian, so bytes 6–7 are
`00 65`; the rest is unchanged.

### T5. `ID_REPLIC_NEW_INSTANCE`, `Part` named "Part"

```text
02 01 2A 00 00 00 12 00 00
01 80 00 00 00 04 50 61 72 74
FF
FF
01 07 00 00 00
00
```

| Byte(s) | Field |
|:--------|:------|
| `02` | `ID_REPLIC_NEW_INSTANCE` |
| `01 2A 00 00 00` | self: instance 42 |
| `12 00` | class `0x0012` (`Part`) LE |
| `00` | `deleteOnDisconnect = false` |
| `01` | first-round local property 1 (`Name`) |
| `80 00 00 00 04 50 61 72 74` | cached string slot 0, `u32BE` length 4, ASCII `Part` |
| `FF` | end of first round |
| `FF` | end of second round (no second-round properties) |
| `01 07 00 00 00` | parent: peer 1, service instance 7 |
| `00` | end marker |

Total 27 bytes. Profile A: class id bytes are `00 12`; the local property
index and cached string are unchanged.

### T6. `ID_REPLIC_EVENT`, remote event with arguments `(1.5, "hello")`

```text
07 01 04 03 02 01 2C 01
02
0C 3F F8 00 00 00 00 00 00
02 05 68 65 6C 6C 6F
00
```

| Byte(s) | Field |
|:--------|:------|
| `07` | `ID_REPLIC_EVENT` |
| `01 04 03 02 01` | instance 0x01020304 |
| `2C 01` | global event 300 LE |
| `02` | Tuple count 2 |
| `0C 3FF8000000000000` | element tag `Double`, 1.5 |
| `02 05 68656C6C6F` | element tag `StringNoCache`, length 5, `hello` |
| `00` | end marker |

The event's schema argument is one `Tuple`; the tuple carries the per-element
types. Profile A: event index bytes are `01 2C`.

### T7. `ID_REPLIC_EVENT`, `RemoteFunction:InvokeServer` call id 7 with `("hi")`

```text
07 01 0D 0C 0B 0A 2D 01
0E
01 09 00 00 00
01 02 02 68 69
00
```

| Byte(s) | Field |
|:--------|:------|
| `07` | `ID_REPLIC_EVENT` |
| `01 0D 0C 0B 0A` | `RemoteFunction` instance 0x0A0B0C0D |
| `2D 01` | global event 301 LE (`RemoteOnInvokeServer`) |
| `0E` | first argument `Int`, zigzag(7) |
| `01 09 00 00 00` | second argument `Instance`, caller `Player` id 9 |
| `01 02 02 68 69` | third argument `Tuple`: count 1, element `StringNoCache` length 2 `hi` |
| `00` | end marker |

Total 20 bytes. The event schema's argument list is `(Int, Instance, Tuple)`,
so no type tags appear for those three arguments; only the tuple's element has
one. The `player` argument is the hypothesis of section 10.1.

### T8. `ID_REPLIC_JOIN_DATA`, one `Folder` record

Record (10 bytes, decompressed):

```text
01 42 00 00 00 03 00 00 FF 00
```

| Byte(s) | Field |
|:--------|:------|
| `01 42 00 00 00` | self: peer 1, instance 66 |
| `03 00` | class `3` (`Folder`) LE |
| `00` | `deleteOnDisconnect = false` |
| `FF` | end of the single join-data property round (no properties) |
| `00` | parent = null (DataModel root) |

The join-data wrapper around a compressed version of this record:

```text
00 00 00 01
00 00 00 13
00 00 00 0A
28 B5 2F FD 20 0A 51 00 00 01 42 00 00 00 03 00 00 FF 00
```

| Byte(s) | Field |
|:--------|:------|
| `00000001` | `instanceCount = 1` BE |
| `00000013` | `compressedLen = 19` BE |
| `0000000A` | `decompressedLen = 10` BE |
| `28B52FFD...` | one zstd frame of those 10 bytes |

The zstd bytes are an implementation artifact: any frame that decompresses to
the 10-byte record and whose lengths match is equivalent. The frame above was
produced by zstd level 3 and is 19 bytes. A server should compute the two
lengths from the actual frame, never from a constant.

### T9. `ID_SET_GLOBALS`, one `Workspace` service

```text
00 01 01 01 01 01
01
11 22 33 44
55 66 77 88
01 00 00 00
01 07 00 00 00
21 00
01
01
```

| Byte(s) | Field |
|:--------|:------|
| `00 01 01 01 01 01` | streamJob=false, filteringEnabled=true, bool1..3=true, autoSpawn=true |
| `01` | peer id 1 |
| `11223344` | script key BE |
| `55667788` | core script key BE |
| `01000000` | service count = 1, Profile B LE |
| `01 07 00 00 00` | service referent: peer 1, instance 7 |
| `21 00` | class `0x0021` (`Workspace`) LE |
| `01` | watchChanges |
| `01` | watchChildren |

Profile A: the service count is the varuint `01`, and the class id is
`00 21`. Studio sessions omit the two script keys.

### T10. `ID_REPLIC_PROP`, `Tags` as `SharedString` with deferred resolution

```text
03 01 2A 00 00 00 C8 00 00 2E
00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F
00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F
00
03 41 00 42
00
```

| Byte(s) | Field |
|:--------|:------|
| `03` | `ID_REPLIC_PROP` |
| `01 2A 00 00 00` | instance 42 |
| `C8 00` | global property 200 (`Tags`) LE |
| `00` | `hasVersion = false` |
| `2E` | type `SharedString` |
| `00 01 ... 0F` | 16-byte digest |
| `00 01 ... 0F` | digest repeated in the resolution record |
| `00` | format 0: bytes follow |
| `03` | length 3 |
| `41 00 42` | `A\0B`, the NUL-joined tag blob |
| `00` | end marker |

The resolution record is emitted after the property value and before the next
subpacket. Format 1 would omit the length and bytes and reuse a digest already
resolved earlier in the session.

### T11. `ID_REPLIC_PROP`, `AttributesReplicate` as `String`

```text
03 01 2A 00 00 00 C9 00 00 01 81 00 00 00 05 41 42 43 44 45 00
```

| Byte(s) | Field |
|:--------|:------|
| `03` | `ID_REPLIC_PROP` |
| `01 2A 00 00 00` | instance 42 |
| `C9 00` | global property 201 LE |
| `00` | `hasVersion = false` |
| `01` | type `String` |
| `81` | cached string, new slot 1 |
| `00000005` | length 5 |
| `4142434445` | `ABCDE` (placeholder; the real attribute text is unknown) |
| `00` | end marker |

This is the `[INFERENCE]` carrier of section 11. It is included so the
byte-level shape is testable, not as a claim about the attribute text format.

### T12. `ID_PHYSICS`, one body at the origin with identity rotation

```text
01 2A 00 00 00
00
00
00 00000000
0000 C0000000
00
00
00
00
```

| Byte(s) | Field |
|:--------|:------|
| `01 2A 00 00 00` | body referent |
| `00` | flags: humanoid state 0 (FallingDown), bit 5 clear (children list present) |
| `00` | motor count 0 |
| `00 00000000` | physics coords: exp 0, signs 0, 11-bit triple all zero |
| `0000 C0000000` | rotation: mode 3, three 17-bit components zero → identity quaternion `(0,0,0,1)` |
| `00` | linear velocity flags 0 |
| `00` | rotational velocity flags 0 |
| `00` | no platform child |
| `00` | null referent terminates the entry list |

Total 22 bytes. The identity rotation is encoded with mode 3 because the
omitted quaternion index for mode 3 is 3 (`w`), so the three transmitted
components are zero and `w = sqrt(1) = 1`.

### T13. `ID_SUBMIT_TICKET` plaintext (structural vector)

This is the **plaintext** that is AES-encrypted before the `0x8A` body. The
ciphertext is not shown: its key is derived from the place and version words
and the anti-bot details belong to the auth spec. The hash fields below are
placeholders, not valid for a real client.

```text
F2 C0 01
06 54 49 43 4B 45 54
02 64 6D
00 00 00 24
01 4B
05 57 69 6E 33 32
06 72 6F 62 6C 6F 78
B4 24
00
00
01 43
01 53
C0 01 CA FE
```

| Byte(s) | Field |
|:--------|:------|
| `F2 C0 01` | `playerId = 12345`, varsint64 zigzag LEB128 |
| `06 54 49 43 4B 45 54` | `clientTicket = "TICKET"` |
| `02 64 6D` | `dataModelHash = "dm"` |
| `00 00 00 24` | `protocolVersion = 36` BE |
| `01 4B` | `securityKey = "K"` |
| `05 57 69 6E 33 32` | `platform = "Win32"` |
| `06 72 6F 62 6C 6F 78` | `robloxProductName = "roblox"` |
| `B4 24` | `ticketHash = 0x1234` varuint (placeholder) |
| `00` | `hash2 = 0` varuint (placeholder) |
| `00` | `luauResponse = 0` varsint (placeholder) |
| `01 43` | `cryptoHash = "C"` |
| `01 53` | `sessionId = "S"` |
| `C0 01 CA FE` | `goldenHash = 0xC001CAFE` BE |

Total 44 bytes. Studio sessions omit `ticketHash`, `hash2`, `luauResponse`
and `cryptoHash`, making the plaintext 6 bytes shorter. The field order is
the testable part; the values after `clientTicket` are not an authentication
proof by themselves.

### T14. Profile A/B endianness delta

For any vector above containing a `u16` schema id (T4 property index, T5 class
id, T6 event index, T7 event index, T9 class id), swap the two bytes to move
between Profile B (LE) and Profile A (BE). The referent instance id and the
join-data header stay little-endian/big-endian exactly as shown; the string
cache and property values do not change. This vector pair is the quickest way
to detect which generations a target client accepts.

## 15. Open questions

Each question lists the candidate answers and the evidence. No candidate is
promoted to fact in this document.

**Q1. Which id endianness does the current client use?**
Candidates: (a) Profile B, little-endian `u16` class/property/event ids and
little-endian schema/property counts, as the 2026 dissector states [S2];
(b) Profile A, big-endian ids, as the 2020 dissector states [S1]; (c) the
format changed between the two eras, so both are right for their respective
client builds. The schema-format header and the newer value types make (c)
likely. Resolve with a local capture against the target client build.

**Q2. Do schema and instance records really use different endianness for the
same id?**
`NEW_INSTANCE` uses a class id, `PROP` a property id and `EVENT` an event id.
All three are `u16`. In Profile B they appear little-endian; in Profile A,
big-endian. The referent instance id is little-endian in both. A mixed-endian
record is unusual but consistently reported. Candidate: the ids are actually
one-endian and one dissector has a bug. A byte-level test with a known class
id above 255 would settle it.

**Q3. What are the RakNet capability and version values?**
The public dissector lists capability bit meanings (streaming, Luau
replication, versioned id sync, shared-string hashing, system-address peer ids)
but not the numeric `SupportedVersion` the server should echo. Candidates:
echo the client's value; use a fixed build value; use the value the server's
own reference client sends. A server that echoes is unlikely to be rejected,
but the client may require specific capability bits to enable features.

**Q4. Is the schema outer compression envelope BE or LE?**
The 2020 source reads big-endian lengths; the 2026 source reads little-endian
and expects a schema-format version byte plus two reserved words [S1][S2].
Candidates: the envelope changed with schema format 3; the older source is
wrong; the newer source is wrong. Treat the envelope as versioned: read the
first byte of the region; a value ≥3 suggests the new header. Resolve with a
capture.

**Q5. What are `ID_SCHEMA_SYNC` (`0x91`) and
`ID_TEACH_DESCRIPTOR_DICTIONARIES` (`0x82`)?**
Both are named but not publicly decoded. Candidates: `0x91` is a compact
schema delta, a schema hash exchange, or an alternative full schema; `0x82`
is the shared descriptor dictionary negotiated by `0x93`'s
`APIDictionaryCompression` bit. A server that does not set those bits and
sends `0x97` may omit both. If a client waits for `0x91` before accepting
`0x97`, the sequence needs revision.

**Q6. What exactly does the `0x90` protection do?**
The AES key is public in dissectors; the IV is zero; a 16-byte block
permutation precedes CBC. Candidates: the permutation is an artifact of the
capture's split-packet assembly, not part of the cipher; the key/IV have
changed; the packet is only obfuscated, not authenticated. A rustblox-only
session can use a different handshake and ignore this packet. A stock client
requires the exact scheme.

**Q7. What is the serialisation of the join-data string, and is the ticket
packet required before replication?**
Only `placeId` is confirmed by a public decoder; `GetJoinData` exposes
`PlaceId` and `UserId`, and deep links define `placeId` and `userId`. The
separator, escaping, key order, optional fields and any signature over the
string are unknown; the candidate key set is in section 5.2.2. Likewise,
whether a stock client waits for a server response to `0x8A` before it will
accept replication, and whether a server can omit ticket processing for a
local test client, is unknown. Candidates: accept any ticket and proceed;
require the packet but not its contents; require the auth component's verdict
before sending player-specific state. The last is the only safe choice for a
live-service-compatible server.

**Q8. Which peer owns the `ID_SET_GLOBALS` peer id?**
Candidates: (a) it is the server's own namespace, so server referents match
it and client-created instances use another id [S1]; (b) it is the client's
assigned namespace, so the server's referents are the non-matching ones [S3].
The observable requirement is only that every referent resolves; a server can
choose one convention as long as it is self-consistent. The stock client may
assume one of the two.

**Q9. How does the client tolerate unknown schema members and packet ids?**
Candidates: disconnect as a protocol violation; ignore the member/event; create
a generic `Instance` for an unknown class; log and continue. The
non-length-delimited `0x83` subpackets make unknown subpacket ids fatal at
least for the rest of the message. Unknown schema **names** may be softer than
unknown **ids**. A server should stay inside the target client's registry.

**Q10. Where do join-data deferred strings resolve?**
The 2020 decoder resolves them after all records of the subpacket [S1]; the
2026 decoder does not resolve them in join data [S2]. Candidates: after all
records; per record; not allowed in join data. The safest server behaviour is
to avoid `SharedString`/`LuauString` in the initial snapshot and deliver such
values later through `PROP`.

**Q11. What are the unassigned/new value types?**
Type `0x17` (ComplicatedVector3) is bit-packed and not decoded. Types
`0x32`, `0x34`–`0x36`, `0x38`, `0x39`, `0x3B` are unassigned. Type `0x3C`
carries an extra subtype byte in the schema. Types `0x33`, `0x37`, `0x3A`,
`0x3D` have only single-source or no layout. Candidates: reserved; removed;
new engine types. A server must not emit them until their layouts are known.

**Q12. How are non-string table keys and table aliasing encoded?**
The only public table encodings use string keys and carry no back-reference.
`net-replication.md` requires numeric keys to survive as numbers and aliases
to be preserved. Candidates: (a) numeric keys are stringified with a canonical
text and parsed back; (b) a table-reference tag exists but is not in the
public dissectors; (c) the observable requirement is rustblox policy that the
stock engine does not actually meet. The cycle rejection is consistent with
(a). Resolve with a black-box test of a mixed-key table and a repeated
sub-table.

**Q13. Where did acoustic absorption go?**
The file-format PhysicalProperties has an optional sixth float; the wire value
has only five floats and a bool. Candidates: the field is not replicated; it
rides a separate hidden property; it is part of a newer type. A server cannot
send a non-default acoustic absorption through the documented property value.

**Q14. How are attributes and tags actually encoded?**
The API surface points at `AttributesReplicate` (`String`) and `Tags`
(`SharedString`), both without `NotReplicated` [S6]. Candidates: (a) they are
ordinary `PROP` values with the file-format blobs (Section 11); (b) a
dedicated `0x83` subpacket or hidden event that public dissectors do not
decode; (c) the client computes them from a different hidden property. The
`AttributesReplicate` text format is completely unknown; the `Tags` blob is
probably the NUL-joined set. A stock client may reject a schema property with
these hidden names.

**Q15. How does ownership reach the client and what is the null owner?**
`NetworkOwnerV3` is a `SystemAddress` and is not marked `NotReplicated` [S6].
Candidates: `0` means the server; a null referent means automatic; the
property is only a hint and the real owner is the physics sender. The
`SetNetworkOwner(nil)` case must be distinguishable from "no opinion" for
scripts, but the wire value for that distinction is not public. Ownership
change ordering relative to the first physics packet from the new owner is
also unknown.

**Q16. Are the `RemoteOnInvoke*` events really the wire events, and what is
the call-id width?**
The hidden member names and signatures strongly suggest it [S6], but no
public capture maps them to `EVENT` ids. Candidates: exactly those four
events; a single `RemoteOnInvoke` event with a discriminator; a dedicated
subpacket. Whether the client sends the `player` argument or the server
injects it is also unknown. The call id is declared `int`; whether it is a
32-bit or 64-bit counter is unknown.

**Q17. Which RakNet reliability and ordering channel carries each remote
family?**
Reliable `RemoteEvent` and `RemoteFunction` are documented reliable and
ordered; unreliable remotes are documented unordered [S4]. The exact
reliability byte, ordering channel and split policy are not public. Candidates:
one ordered channel for all `0x83`, separate channels for events and
functions, or separate channels per remote class. The observable "no order
between events and functions" suggests separate channels or separate queues.

**Q18. What do the streaming booleans and removal kinds mean?**
`STREAM_DATA.bool1/bool2` are unlabelled. Candidates: initial/persistent/
final batch, or "compressed"/"has region", or "player-specific". The
difference between `INSTANCE_REMOVAL` and `DELETE_INSTANCE` is also unnamed;
the likely distinction is stream-out versus destroy. `STREAM_DATA_INFO`'s
`i32` is unlabelled.

**Q19. What are replication tags other than 12 and 13?**
The 2020 source names only 12 and 13. Candidates for other values: character
spawn, persistent-model completion, streaming pause, reconnect. A server
should use only 12 and 13 until more are known.

**Q20. What is `ID_MARKER` (`0x84`) and the marker 1 after globals?**
One community server sends `1` after `ID_SET_GLOBALS` [S1]. Candidates: a
protocol epoch, a schema revision, or a "client may now create instances"
gate. A client that does not see it may still proceed, but the server should
send it to match the observed sequence.

**Q21. How does the client treat a duplicate create or a re-parent to an
unknown referent?**
Candidates: replace the existing replica, ignore, or error. The observable
contract only requires re-entry via `Resync`/`Reparent`. A server should never
send a duplicate create for a live instance.

**Q22. Is `ID_TIMESTAMP` mandatory for physics?**
The wiki says physics packets carry a timestamp header [S3]. The 2020 decoder
reads two `u64` timestamps; the 2026 decoder accepts one or two. Candidates:
always two; one in newer builds; optional. A server should send two zero
timestamps if it is unsure, or omit the wrapper if the client accepts a bare
`0x85`.

**Q23. What are the exact rate-bucket parameters and queue capacities?**
Official docs say approximately 500 requests/s per client per remote type and
that queues are bounded [S4][S5]. The exact refill, burst and queue numbers
are engine policy. `net-replication.md` §3.11 chooses rustblox values. A
compatible server may use those values; a client cannot observe the
difference except at the boundary.

**Q24. Does a null parent referent mean DataModel or `nil`?**
In a creation record for a service, null means the DataModel root; in a
`PROP Parent` update, null means detached. Candidates: the record kind
disambiguates (as assumed here); a service is special-cased by class; the
client uses a separate root referent. The wire has no explicit DataModel
referent.

**Q25. Is there a reliable payload ceiling in the stock client?**
The only official per-message ceiling is the 1,000-byte unreliable limit; no
reliable ceiling is documented [S5]. Candidates: none (RakNet splits), a
transport MTU-derived cap, or an internal cap around 64 KiB. rustblox uses
65,536 bytes as policy; a stock client may accept more or less.

**Q26. How are instance ids allocated and retired?**
Ids appear without an allocation message and are per peer namespace. Whether
ids are monotonic, dense, or reused after delete is not public. The observable
requirement is that a live referent never resolves to a different instance.
A server should use a monotonic counter per peer and never reuse an id while
the session lives.

**Q27. What is the ticket key derivation, and what must the server echo?**
`ID_SUBMIT_TICKET` is AES-encrypted. Public client emulators derive the key
from the five version words of `0x90` and the RakNet handshake, and compute
`ticketHash`, the second hash, `luauResponse` and `goldenHash` from
`clientTicket` [S1]. Candidates: the server decrypts with the same derivation;
the auth component receives the ciphertext and decrypts it out of process; the
server accepts the envelope opaquely and trusts `playerId` only after the auth
component confirms it. The anti-bot algorithms (`ticketHash`, `luauResponse`,
`goldenHash`, `ID_REPLIC_HASH`, `ROCKY`, `0x9B`) belong to the separate auth
spec. Whether the stock client validates a server challenge or expects a
particular `goldenHash`/`securityKey` reply before accepting the session is
unknown.

**Q28. Which authentication-derived join-data fields are actually present,
and are they signed?**
Section 5.2.2 lists candidate keys from a public client emulator, the
`GetJoinData` surface and the Game Join v1 response [S1][S7][S9]. Candidates:
only `placeId` and `userId`; the full Game Join v1 set; a build-dependent
subset. Whether the join string carries a signature or MAC over its fields is
unknown. A server must treat every field as a client claim; the auth
component's verdict on the ticket is the authority.

**Q29. How does a server reject a bad ticket without breaking the client?**
Candidates: `ID_KICK_MESSAGE` (`0x98`) with a UTF-8 reason; a bare disconnect;
`ID_SECURITYKEY_MISMATCH` (`0x95`); `ID_PROTOCOL_MISMATCH` (`0x8E`); or a
ticket-specific error. The client's displayed error and reconnect behaviour
are not public. A server should prefer `0x98` because its payload is known,
and must not send replication for a rejected identity.

## 16. Implementation notes: join envelope in `rbx-net` (2026-12-11)

These notes record the concrete join-envelope choices of the compatible
session layer in `crates/rbx-net/src/roblox/messages.rs` and
`session/`. They do not change the tables above; they say which candidate this
implementation writes and which tolerance it adds.

### 16.1 `0x8A` submit ticket

- Rustblox writes the current plaintext field order from the transport spec
  section 8.3: `player_id` zigzag LEB128, `client_ticket` varstring,
  `protocol_version` `u32LE`, `security_key`, `platform` and `product_name`
  varstrings, `ticket_hash` and `ticket_hash_xor` varuints, `crypto_hash` and
  `session_id` varstrings, then the little-endian `0xC001CAFE` trailer.
- There is no AES layer and no RUPP envelope on the rustblox-to-rustblox
  boundary (section 5.2 and transport section 7.6 keep both out of scope).
  The decoder also accepts the legacy big-endian form (extra
  `data_model_hash` and `luau_response`) by checking the trailing magic; it
  fails closed when neither form parses.
- `ticket_hash` is an FNV-1a 64 of the ticket bytes in this implementation;
  the real algorithm is OPEN (Q27). The `0x0BADF00D` relation is checked only
  as a format diagnostic. It is never an authentication decision.
- The ticket is caller-supplied, opaque, and never parsed, stored after the
  verifier call, logged or cached. Only the `TicketVerifier`'s verdict and the
  returned `VerifiedIdentity` (player id) are retained.

### 16.2 `0x90`, `0x92`, `0x8F` and `0xA7`

- `0x90` is one flag byte, a LEB128 byte length and the opaque JSON document.
  The pre-JSON flag-list width is `[INFERENCE]`; it is isolated in
  `CLIENT_INFO_FLAGS`. The legacy AES binary form is out of scope.
- `0x92` writes the current zigzag-LEB128 nonce. The decoder falls back to the
  legacy eight-byte big-endian place id when the body is not one varint.
- `0x8F` is a LEB128 varstring; an empty spawn name is legal.
- `0xA7` writes the observed `u16LE` count plus 16-byte hashes. The session
  treats it as optional, never requires it before accepting a join, and bounds
  the body. Its identity (`ID_EARLY_DATA_PING` vs `SharedStringHashes`) stays
  the open question of transport section 8.2.

### 16.3 Server reply messages

- `0x93`: `u8` flags (only bits 0 and 1 accepted), `u16BE` count, then
  `u16BE` name and value lengths. Values are opaque text. The default reply is
  empty with flags zero.
- `0x9B`: `u32BE` first word, `u32BE` challenge, `u32BE` script length, script,
  then an optional 32-byte signature. Encoding omits the signature when the
  configured value has none; decoding accepts either the signed form of the
  application spec or the shorter form of the transport spec. The server does
  not send a challenge by default and implements no solver; a client answers
  only with its configured answer or closes cleanly.
- `0x81`: the MED six-flag Player layout with the peer id as a varuint, both
  `u32BE` script keys, a varuint service count and referent/class/watch
  entries. Both keys are always present so the decoder needs no out-of-band
  Studio flag; the current profile's longer flag prefix and trailing byte are
  OPEN and are not guessed.
- `0x97`: the current form — two selector bytes `A3 CF`, `00 00`, a `u32LE`
  decompressed length, then a Zstd frame. The decompressed schema and snapshot
  are opaque to the session. The decoder delegates to `rbx-raknet`, which
  accepts both the current and the legacy stored/Zstd region forms.
- `0x84`/`0x04`: little-endian marker and echo (the legacy big-endian reading
  is one constant away). `0x98`: `u32BE` byte length then UTF-8 text.

### 16.4 Ordering

Rustblox implements the transport spec's order: `0x93`, optional `0x9B`,
`0x81`, `0x97`, `0x84`, then `0x83`; the client echoes `0x04` before it
reports a completed join, and the server waits for that echo before it reports
`Joined` or allows application sends. The client tolerates `0x93` and `0x9B`
arriving before or after its own `0x8A`.

This order differs from section 5.7 step 4-5, which lists `0x97` before
`0x81`. The client accepts either order (it reports `Joined` when both are
present and the marker is acknowledged), so the conflict is contained; which
order an unmodified client requires remains part of Q5/Q29 territory and needs
a capture. The session's builders put `0x81` before `0x97` because transport
section 8.1 and the task's message list do.

### 16.5 Fields still `[INFERENCE]`

The `0x90` flag width, the `0x8A` ticket hash algorithm, the `0x97` selector
meaning, the `0x84` byte order, the current `0x81` prefix, `0x9B` signature
presence, the `0xA7` body meaning, the `0x16` trailer and the rejection reason
codes are inference or local policy. Each is isolated in one constant,
function or decoder branch, and the transport spec section 17.3 lists them.

## 17. Implementation notes: join data in `rbx-net` (2026-12-11)

These notes record the concrete choices of
`crates/rbx-net/src/roblox/join/`. They do not change the tables above; they
say which reading this implementation writes, which it only accepts, and
which value types have no representation yet.

### 17.1 Shape and public entry points

- `JoinSchema` owns the Profile B schema body of section 5.4: format version,
  two reserved words, enums, classes with local property and event lists, and
  the content-prefix and optimised-string tables. `JoinSchema::from_reflection`
  builds one from the compiled-in reflection database for a requested class
  set; `JoinSchema::encode`/`decode` produce the decompressed `0x97` payload.
  The session's existing `encode_schema_frame` wraps it; the `0xA3 0xCF`
  selector of section 16.3 is unchanged.
- `JoinData` is a peer namespace plus creation records in wire order.
  `JoinData::encode` writes one full `0x0B` item body (count, lengths, zstd
  frame); `JoinData::encode_batches` splits at record boundaries for a chain
  cap. `JoinData::decode`/`decode_many` read bodies, sharing one deferred
  string cache across bodies.
- `JoinInstance` carries the referent, resolved class name,
  `deleteOnDisconnect`, the property map and the parent referent. Its
  `encode_incremental`/`decode_incremental` expose the two-round
  `ID_REPLIC_NEW_INSTANCE` layout; join data uses the one-round layout.
- `ServerSession::send_join_data(now_ms, &JoinData, &JoinSchema)` encodes and
  sends the batches. The caller still sends the `0x10` tag values 12 and 13.
  `ClientSession` copies every received `0x0B` item body into an internal list;
  `join_data_bodies()` exposes it and `decode_join_data(&JoinSchema)` returns
  the typed value after the join.

### 17.2 Schema ids and indices

- A wire class id is the zero-based position in the class table, as in section
  5.4. `JoinSchema::class_id` and `class_by_id` make the mapping explicit.
- A local property index is the zero-based position in that class's property
  list. A class may have at most 255 declarations so the last index is `0xFE`.
- The global property list is the concatenation of the class property lists
  in class order: every local declaration is one entry, and the entry carries
  the declaring wire class id and that class's wire type. A class's local
  index `i` maps to `class_offset + i`; `global_property_index_for_class`
  returns that index and `parent_global_property_index` returns the total,
  which is the `Parent` sentinel of section 7.3. The older name table is kept:
  `global_property_index(name)` returns the first entry for a name.
  `[INFERENCE]`: the public layout sends the class lists and a global count but
  not the global list itself, so the flattening rule is not stated directly.
  This implementation reads section 13.5's "flattened counts ... sum of the
  class lists" as a concatenation, which is the only rule that keeps a
  class's declaration authoritative when two classes use one name with
  different types. A body whose declared count equals the older
  first-name-occurrence total is decoded in that layout instead, and
  re-encoding it preserves the peer's form.
- `JoinSchema::from_reflection` sorts classes and enums by name, includes every
  superclass of a requested class, orders a local list from the inheritance
  root to the class (nearest declaration wins for overridden names), skips
  `NotReplicated` properties and skips value types this layer cannot encode.
  Event lists are empty because join data does not use them. A peer with its
  own schema must send the same class and property ordering.
- Enum ids index the schema enum list. Enum values on the wire are the numeric
  enum item values of the reflection database, not item indices and not
  schema ids. `[INFERENCE]`; the schema table itself carries only names and bit
  sizes, so ordinal-as-index is not decidable from it.

### 17.3 Join versus incremental property rounds

- A join record has one property round and one `0xFF`. `0x02` records use two
  rounds and two `0xFF` bytes. The first incremental round is the membership of
  section 7.2: `String` (1), `ProtectedString0` (3), `ProtectedString3` (6),
  `Instance` (28), `Content` (33), `SystemAddress` (34) and `LuauString` (47);
  every other type is second-round. The decoder does not enforce the split on
  input.
- Join strings are `varuint` length plus bytes for the whole string family.
  The incremental layout uses the per-direction cached-string table for tags 1,
  3 and 6 and the raw var-length form for tag 2. `StringCache` implements the
  slot rules of section 9.2; join data never touches it.
- Section 9.1 calls the protected-string bodies empty. Section 9.2 says join
  strings are always inline. Rustblox writes the bytes in both layouts; this
  `[INFERENCE]` is isolated in `PROTECTED_STRING_CARRIES_BYTES`.
- Join `Content` is a `varuint` string holding the whole URI. Incremental
  `Content` uses the prefix/suffix selector; a URI with no matching schema
  prefix is a typed unsupported-value error, not a silent empty value.

### 17.4 Values

- The codec covers every section 9 tag with a public layout. A declared
  property type selects the body; a container element carries its own tag and,
  for `Enum`, its `u16BE` schema enum id. Tuple/array/dictionary/map decode
  into `NetworkValue`, including `Nil` positions and trailing nils.
- `NetworkValue` is the wire value model. It also carries wire-only values
  (`SystemAddress`, `DateTime`, `PathWaypoint`, single sequence keypoints,
  `WorldPivotData`) that `rbx_variant::Variant` cannot store.
  `from_variant`/`to_variant` report those as unsupported rather than folding
  them into a lookalike.
- `rbx_variant::Variant` has no tuple, array, dictionary or map variant, so
  such values cannot come from a live property. They remain decodable through
  `NetworkValue` for the future `PROP`/`EVENT` layers; a `Tree` property that
  needs one is reported as unsupported.
- Faces and axes use the reversed wire bit order of section 9.4. Both
  conversions are public and tested.
- Simple CFrame encoding writes selector `0` plus the nine `f32BE` matrix
  entries, or a special selector when the matrix is bit-exactly one of the 24
  proper signed rotations. The rotations are generated from the signed-axis
  rule of section 9.3 rather than copied as a table; the twelve parallel
  selectors are rejected as singular on read. Position always comes first.
- Complicated CFrame decoding follows section 9.3 literally, including the
  17-bit sign extensions and the omitted-component reconstruction. Encoding a
  non-special rotation in that form is reported unsupported: the documented
  `0x1FFFF` component masks occupy the same bits as the two-bit mode, so an
  arbitrary rotation cannot be quantised and read back by the same formula
  without altering it. A special rotation round-trips exactly.
- `SharedString` writes a 16-byte digest. The digest algorithm is not public
  (`[INFERENCE]`); rustblox uses the first 16 bytes of SHA-256 and isolates it
  in `shared_string_digest`. Resolutions are emitted in first-use order after
  all records in a batch as format `0`. Format `1` is accepted only when an
  earlier batch or the supplied cache already resolved that digest; a repeated
  format `0` is an error. An unresolved digest is an error after the stream
  ends. `Tags` encodes as the NUL-joined blob in a `SharedString`.
- Physical properties custom values write the five documented floats; reading
  sets acoustic absorption to the live default of `1.0` because the wire has
  no such field. A non-zero ColorSequence envelope is rejected on read because
  `rbx_variant` has no envelope field; rustblox writes zero.
- `NetworkValue` conversions are type-directed. `Content` on the wire covers
  both `Content` and `ContentId`, and `SharedString` covers both a blob and a
  tag list; after decoding a record the class and property name are resolved
  through the same reflection database to restore the declared live type when
  the wire tag is less specific.

### 17.5 Tree and dom conversion

- `JoinData::from_tree` walks roots and child lists depth-first, so parents
  precede children. Every item must be reachable from a root; an orphan,
  duplicate referent or missing item is a typed error. Properties absent from
  the class's schema list are treated as non-replicated and omitted; a present
  property whose variant has no wire form is an error.
- `JoinData::to_tree` returns a `rbx_formats::Tree` with the referent map,
  classes, properties, parent links, child order and root order. A record whose
  parent is null or outside the batch becomes a root while keeping the recorded
  parent link. Server-peer referents map to the instance id, other namespaces
  pack into the high 32 bits. Duplicate referents and parent cycles are typed
  errors.
- `JoinData::import_into` and the free `import_tree` call the existing
  `rbx_formats::dom::tree_to_dom` bridge; they do not duplicate its property,
  tag, attribute or class policies. The reference rewrite is the bridge's.

### 17.6 Value types reported as unsupported

The following `rbx_variant::Variant` values have no encoding in this layer and
return `JoinError::UnsupportedValue` with the class and property:
`OptionalCFrame`, `Font`, `NetAssetRef`, `AssetContentMap`, `UniqueId` and
`Attributes`; `Content::Object` is rejected because a property content value is
a URI, not an owned object. `Tags` is supported through the shared-string blob.

The following wire layouts are decoded only as `NetworkValue` because
`rbx_variant` cannot store them: `Nil`, tuple/array/dictionary/map, system
address, single number/colour sequence keypoints, path waypoint, date-time,
world pivot and non-special `ComplicatedCFrame` encoding. The following tags
are not decoded at all because their layout is not public: `0x17`
`ComplicatedVector3`, `0x32/0x34-0x36/0x38-0x39/0x3B` (unassigned, and an
unknown schema type is a typed error), `0x3A` `FacsReplicationData` and the
schema-only `0x3C` subtype. `0x2F` `LuauString` is read far enough to consume
the digest and signature and resolves to a `SharedString`; the signature is
not represented and the tag is never emitted.

### 17.7 Tests

`crates/rbx-net/tests/roblox_join.rs` drives a `Dom` with a Model, Part,
Script, ClickDetector and Folder through `dom_to_tree`, `JoinData::from_tree`,
`ServerSession::send_join_data`, in-memory transport,
`ClientSession::decode_join_data`, `to_tree`, `import_into` and compares every
surviving property and the live values, including enum, CFrame, Vector3,
Color3, Content, ProtectedString and Ref. `data.rs` and `value.rs` add the T8
vector, the two-round incremental record, deferred shared strings, nested
containers, and tag/truncation/mutation sweeps that must stay typed.

## 18. Implementation notes: physics and humanoids in `rbx-net` (2026-12-11)

These notes record the concrete choices of
`crates/rbx-net/src/roblox/physics/`. They do not change the tables above;
they say which reading this implementation writes, which it only accepts and
which constants are local policy.

### 18.1 Shape and entry points

- `PhysicsPacket` is either `Client(Vec<ClientBody>)` or
  `Server(Vec<ServerBody>)`; the direction chooses the body layout, so a
  client body can never be applied as a server body by accident.
- `PhysicsMessage` adds the optional `0x1B` timestamp wrapper.
  `PhysicsPacket::decode_body` reads the body alone; `PhysicsMessage::decode`
  accepts either a bare `0x85` or `0x1B`. `PhysicsSnapshot::encode_packets`
  splits a server snapshot at body boundaries and returns complete `0x85`
  messages.
- `ServerSession::send_physics_message` and `send_physics_snapshot` send on
  `Reliability::Unreliable` (RakNet channel 0). `send_physics_packets` and the
  free `broadcast_physics` let a host encode a snapshot once and send the
  same bytes to every joined client. `ClientSession::send_physics_message`
  has the matching client-to-server direction.
- The decoder caps root bodies, motors, history samples, children and the
  complete message (`PhysicsLimits`). The motor cap is the public `65,536`;
  the other caps are rustblox policy and far above the 20 Hz transform
  stream.

### 18.2 Quantisation

- Position branches, signs and the 11/17/22-bit component counts follow
  section 12.3. The encoder picks the smallest exponent whose branch holds
  every component and rounds to the nearest unit. That exponent policy is
  local; the decoder accepts every exponent 0-31.
- The published 22-bit formula has overlapping bit ranges for Y and Z
  (`v2 >> 21` is 11 bits while Z claims bit 21). This implementation reads
  X as 21 magnitude bits in `v1`, Y as 11 bits in `v1` plus 10 bits in `v2`,
  and Z as 21 bits in `v2`; this is the non-overlapping reading and it
  reproduces the T12 position.
- The published rotation formula writes 17-bit `c1`/`c2` masks over the
  same word as the two-bit mode. This implementation uses the
  non-overlapping 16/15/15 layout that reproduces T12: `c0` is the signed
  16-bit `v1`, `c1` is `v2` bits 15-29, `c2` is `v2` bits 0-14 and the mode
  is `v2` bits 30-31. The omitted component is the largest quaternion
  component, so the two transmitted 15-bit components are at most
  `1/sqrt(2)`. The quaternion is converted to the row-major matrix of
  section 9.3.
- Velocities are exactly the documented flags/12-bit split. Zero writes one
  zero byte. The exponent is 0-14; a larger value is a typed out-of-range
  error, not a saturation.
- Motor position uses the same position codec. Motor rotation uses three
  signed 10-bit components at bits 0-9, 10-19 and 20-29 with the omitted
  quaternion index in bits 30-31. The spec names the component count and the
  mode but not their order, so that order is `[INFERENCE]`.
- Encoders reject NaN and infinity for every float field. The only
  floating-point field the decoder can reject is the history interval;
  position, rotation and velocity payloads are integer-quantised and always
  finite.

### 18.3 Timestamp wrapper

- A bare `0x85` is accepted. For `0x1B`, the decoder reads one `u64` and
  accepts the one-timestamp form when the next byte is `0x85`; otherwise it
  reads a second `u64` and requires `0x85` after it. A wrapper whose
  timestamp byte happens to equal `0x85` is read as the one-timestamp form.
  The server's default snapshot send is bare; a host that wants the
  timestamped form constructs `PhysicsMessage::timestamped` (two zero
  timestamps are legal).
- Timestamps are opaque. Nothing validates, orders, echoes or uses them for
  interpolation; a host may read them for diagnostics.

### 18.4 Entry and child-list termination

Section 12.3 says both the entry list and a server child list end at a null
referent, and T12 contains exactly one trailing null for a body whose child
bit is clear. This implementation reads one null as the child-list terminator
and, when it is the last byte, as the packet terminator too. A server body
with the "no child list" bit set has no child null, so the encoder appends an
explicit packet null after the last such body. The decoder also accepts EOF
immediately after a complete body. This is `[INFERENCE]`; it reproduces T12
and is self-consistent between the rustblox encoder and decoder, but a stock
peer's exact multi-root termination is not publicly documented.

T12 is treated as a **client-to-server** body. Its byte layout is exactly the
client payload of section 12.3 (motors, current CFrame and velocities, then
`hasPlatformChild`); it has no history count and no child list. Decoding it
as the server form would need a history count that the vector does not carry.

### 18.5 Snapshot, replica and the no-echo upload

- A `PhysicsSnapshot` is wire-shaped: the physics subsystem supplies
  `ServerBody` values with a history. The host encodes once with
  `encode_packets` and broadcasts the messages.
- `PhysicsReplica::apply` resolves a wire referent through an explicit
  `Referent`-to-`Ref` binding, or through the join-data convention (server
  instance ids map to the low 32 bits) when no binding exists. It writes
  `CFrame`, `AssemblyLinearVelocity` and `AssemblyAngularVelocity` with
  `Instance::load_property`, inside `Dom::without_event_observer` so a host
  that mirrors tree changes as local actions does not treat an authoritative
  transform as a script write. The drain queue still records the change.
- `PhysicsReplica::encode_upload` remembers the last applied remote values.
  It emits a client body only for an owned referent whose current values
  differ; applying a packet and immediately uploading produces nothing. This
  is the no-echo/teleport guard: one local move produces one upload, and a
  remote apply produces none.
- The root entry's humanoid state is written to the `Humanoid` that owns the
  part: the search checks the part and each ancestor's direct children for a
  `Humanoid` and writes `NetworkHumanoidState` with a load-mode write. This
  is the same value the `player` character system already reads for remote
  animation.

### 18.6 Network ownership and sleeping

Application section 12.2 puts `NetworkOwnerV3` (`SystemAddress`, tag 34) and
`NetworkIsSleeping` (`Bool`, tag 9) on the property channel, not on `0x85`.
`NetworkStateUpdate` encodes each present field as one `0x83/0x03` body.
`NetworkStateTracker` applies the sleeping flag to the replica and records
the owner peer, because `rbx_variant` cannot store a `SystemAddress`. A
client does not upload either property.

### 18.7 Limits and tests

`crates/rbx-net/src/roblox/physics/tests.rs` covers T12 as a client body, a
server body with two history samples, motors and a child, both timestamp
forms, empty packets, snapshot splitting, the motor cap and a 2,000-case
mutation sweep in both directions. `crates/rbx-net/tests/roblox_physics_visual.rs`
drives a server with one two-part assembly through the in-memory session,
decodes the packet, applies it, compares the CFrame and velocities with the
selected quantisation tolerance, asserts the Humanoid state, checks that the
apply produces no upload, and then checks that a local move produces exactly
one.

### 18.8 Fields still `[INFERENCE]`

- Flags bits 6-7: the spec calls them unknown. They are carried unchanged in
  `ClientBody::unknown_flags`/`ServerBody::unknown_flags` and never
  interpreted as sleeping or ownership; those two states use the property
  channel above.
- The child-list/entry termination reading of 18.4.
- The non-overlapping 22-bit position packing and 16/15/15 rotation layout of
  18.2.
- The motor rotation component bit order.
- The one-versus-two-timestamp detection of 18.3.
- The encoder's exponent selection and the omitted-quaternion-component
  choice (largest component).
- `NetworkOwnerV3 == 0` meaning the server.
- The `PhysicsLimits` values other than the 65,536 motor count.

Everything else — the entry flags' low five bits, the "no child list" bit,
the client and server field order, the motor presence bits, the velocity
layout, the history interval width, the humanoid ordinals and the T12 bytes —
follows the tables in sections 12.3 and 14.

## 19. Implementation notes: visual and specialised properties in `rbx-net` (2026-12-11)

### 19.1 The channel choice

`BasePart.Size`, `BasePart.Color` and `Part.Shape` are `NotReplicated` in the
compiled-in reflection database, so section 7.2 keeps them out of a creation
record and the ordinary join path never carries them. Section 3.6.1 of
`net-replication.md` still requires a server write to become visible through a
specialised visual channel. The application tables publish no dedicated
visual packet, so this implementation uses the only documented post-join
property carrier, `ID_REPLIC_PROP` (`0x83/0x03`). This is `[INFERENCE]`: the
property tags and the script contract are documented, the carrier is
documented, but the choice of carrier for *these* properties is inferred.

Both peers must build the schema with
`JoinSchema::from_reflection_with_specialized` (wrapped as
`visual::schema_with_specialized`) and the names in
`SPECIALIZED_PROPERTY_NAMES`. That constructor keeps the named properties in
the class and global property tables even when they are `NotReplicated`, so a
`0x03` global index can address them. The global entry belongs to the class
declaration (section 19.6), so the index carries that class's own wire type
rather than whichever class happened to declare the name first.
`JoinData::from_tree` still skips every `NotReplicated` property, so a
creation record never carries one. A peer that does not enable the channel
uses the plain `from_reflection` schema and must not receive a visual update.

### 19.2 Property ownership on the wire

| Property | Carrier | Direction | Value |
|:---------|:--------|:----------|:------|
| `BasePart.Size` | `0x03` | server to client | `Vector3` (three `f32BE`) |
| `BasePart.Color` | `0x03` | server to client | `Color3` (three `f32BE`) |
| `Part.Shape` | `0x03` | server to client | enum ordinal (`varuint`) |
| `BasePart.NetworkOwnerV3` | `0x03` | server to client | `SystemAddress` (`varuint` peer) |
| `BasePart.NetworkIsSleeping` | `0x03` | server to client | `Bool` (`u8`) |
| `BasePart.CFrame`, assembly velocities | `0x85` | both | section 12.3 |
| every other replicated property | `0x03` ordinary | server to client | section 9 |

Visual values are server-authoritative. There is no client-to-server visual
form and a client-local `Size`/`Color`/`Shape` write is never uploaded.
`VisualUpdate` has no direction field because the only valid direction is
server to client.

### 19.3 Coalescing and ordering

`VisualQueue` keys pending entries by `(referent, VisualProperty)`. A later
push replaces the value but keeps the queue position, so a burst of writes to
one property produces one body carrying the last server value, while
different properties and instances keep their first-write order. This is the
"coalesce any number, never reorder" rule of `net-replication.md` section
3.7.2. `VisualQueue::encode_bodies` is deterministic; re-encoding an
unchanged queue produces the same bytes.

The server sends all queued bodies as one reliable-ordered `0x83` chain. The
session's chain walk cannot delimit a schema-dependent `0x03` body, so the
receiver gets a `ChainRemainder` with the bodies and their `0x03` item ids
back to back. `VisualUpdate::decode_bodies`,
`VisualReplica::apply_chain`, `NetworkStateUpdate::decode_bodies` and
`NetworkStateTracker::apply_chain` walk that run. A chain that mixes a
`0x03` body with a different subpacket id is rejected; a sender must keep
specialised updates in their own chain.

### 19.4 Client apply path and network state

`VisualReplica` binds wire referents to local `Ref` values, resolves the
concrete class, checks that the class can carry the property
(`BasePart.Size`/`Color`, `Part.Shape`), writes with `Instance::load_property`
and remembers the applied value. A missing replica is ignored, matching the
per-property rule of `net-replication.md` section 3.6.1.

`NetworkStateTracker` writes `NetworkIsSleeping` with a load-mode write and
records `NetworkOwnerV3`'s peer id in a map keyed by `Ref`; the instance tree
has no `SystemAddress` value. A `0x03` body whose global index names neither
a visual nor a network-state property is rejected as
`VisualError::NotSpecialized`.

### 19.5 Tests and remaining `[INFERENCE]`

`crates/rbx-net/tests/roblox_physics_visual.rs` builds a Part with `Size` and
`Color`, exports it, asserts the creation records omit both, queues three
visual writes (two to `Size`), asserts the queue coalesces to two, sends them
over the in-memory session, applies the chain remainder and checks the final
values and the recorded applied values. It also sends `NetworkOwnerV3` and
`NetworkIsSleeping` and checks the tracker and the replica's
`NetworkIsSleeping`. A 1,000-case malformed-body sweep must return typed
errors only.

`colliding_visual_properties_use_class_relative_global_entries` adds a
synthetic schema whose `Other` class declares `Color` as `BrickColor` and
`Shape` as `Float32` before `Part` declares them as `Color3` and the
`PartType` enum. It round-trips the schema, changes `Color` and `Shape` after
the join, sends one `0x03` chain, asserts the log holds no `0x0B`, and checks
that the client applies both values. The schema unit tests also cover a real
reflection schema with `AlignOrientation.Color` (`BrickColor`) and
`AudioTremolo.Shape` (`Float32`).

The remaining carrier inference is the choice itself: using `0x03` and a
specialised schema for visual and network-state properties rather than an
undocumented dedicated packet. The `0x03` body layout, the global index, the
property tags, the enum/value encodings, coalescing and the server-to-client
direction are documented. `NetworkOwnerV3 == 0` for the server is the
application spec's own low-confidence reading and is marked `[INFERENCE]` in
`visual/network.rs`. The flattening rule of the global property table is a
separate `[INFERENCE]`, recorded in section 19.6.

### 19.6 Class-relative global property entries (2026-12-11)

The earlier schema keyed the global property table by name, so a `0x03`
global index resolved `Color` or `Shape` to whichever class declared the name
first. A class such as `AlignOrientation` sorts before `BasePart` and declares
`Color` as `BrickColor`; `AudioTremolo` declares `Shape` as `Float32`. A
Part's `Color3`/`PartType` update therefore decoded with the wrong body
width, and `net-replication.md` section 3.6.1 routed those two values around
the global index.

The global table now follows the flattened class-order list literally: one
entry per class-local declaration, in class order, each carrying the
declaring class's wire id and that class's wire type. A class's local index
`i` maps to `class_offset + i`. `global_property_index_for_class` is the
`0x03` index; `global_property_index(name)` remains the name-table lookup
(first declaration). `0x03` encoding resolves the index through the class
entry and decoding uses the entry's own wire type, so `Color`, `Shape` and
`Size` all travel as ordinary `0x03` updates. Creation records still omit
them because of the `NotReplicated` tag.

`[INFERENCE]`: the public layout sends the class lists and a global count but
not the global list itself, so the flattening rule is not stated directly.
This implementation reads section 13.5's "flattened counts ... sum of the
class lists" as a concatenation, which is the only rule that keeps a class's
declaration authoritative. The schematic mapping is therefore:

```text
globalPropertyCount = sum over classes of localPropertyCount
globalIndex(class, local) = sum of localPropertyCount of earlier classes + local
globalProperty[globalIndex] = { classWireId, name, wireType, enumId? }
```

The on-wire class lists already carry every one of those facts, so the only
changed value is the declared count. It is unchanged when no two classes
declare the same name, and grows by exactly the repeated declarations
otherwise.

For compatibility, `JoinSchema::decode` accepts either declared count: the
per-class total or the older first-name-occurrence total. It records which
layout the peer's body used, and `encode` reproduces it. A `0x03` body from a
legacy peer keeps the old name index and type, because that is what the peer
encoded; `global_property_index_for_class` resolves both classes through the
name slot for such a schema. `net-replication.md` section 3.6.1 records the
same routing.

## 20. Implementation notes: remote events and functions in `rbx-net` (2026-12-11)

The remote layer is `crates/rbx-net/src/roblox/remote/`. It is additive: the
session layer still hands every non-remote chain item to the opaque
`ApplicationHandler`, and `0x07` items reach the remote decoder only after a
session's `enable_remotes` installed a decoded join schema and an instance map.

### 20.1 Wire shape and schema ids

`remote::codec` writes and reads one `ID_REPLIC_EVENT` (`0x07`) body:

```text
referent                       // peer varuint + u32LE instance, or one 0x00
u16LE global event index       // the peer schema's, not a fixed constant
<the schema event's arguments> // no element tags at this level
[deferred shared-string records]
```

The schema event selects the operation. `RemoteEvent` and
`UnreliableRemoteEvent` declare `OnRemoteServerEvent(Tuple)` and
`OnClientEvent(Tuple)`; `RemoteFunction` declares
`RemoteOnInvokeServer(Int, Instance, Tuple)`,
`RemoteOnInvokeClient(Int, Tuple)`, `RemoteOnInvokeSuccess(Int, Tuple)` and
`RemoteOnInvokeError(Int, String)`. This name/signature mapping is
`[INFERENCE]` from section 10.1's hidden-member table; the event ids are the
schema's first-occurrence global event indices.

A reflection-built schema has empty event lists, so
`remote::schema::with_remote_events` (and the `remote_schema` shorthand)
appends these declarations to the remote classes a schema already contains.
Adding `OnRemoteServerEvent`/`OnClientEvent` to both event classes is
harmless: `JoinSchema::rebuild` indexes global events by first occurrence of
the name. A schema without a class is left alone, and an existing declaration
with the same name is kept (the codec reports `SchemaMismatch` if its
argument list differs).

The call id is a signed 32-bit integer written as `varsint` (zigzag LEB128),
because the declared parameter type is `Int`. The client writes its local
`Player` referent into `RemoteOnInvokeServer`'s `player` argument; the server
ignores that referent and uses the connection's verified player id. Whether
the stock client sends the argument is open (Q16); rustblox writes it, and a
server accepts a null referent too.

### 20.2 Argument tuple elements

Tuple elements use the section 9 tags directly. The encoder writes:

| Script value | Tag | Body |
|:-------------|:---:|:-----|
| `nil` | `0x00` | none |
| boolean | `0x09` | `u8` |
| number | `0x0C` | `f64BE` |
| string | `0x02` | `varuint` length + bytes |
| buffer | `0x08` | `varuint` length + bytes |
| `EnumItem` | `0x07` | `u16BE` schema enum id + `varuint` value |
| `Instance` | `0x1C` | referent; an unmapped instance becomes `nil` |
| array table | `0x1E` | `varuint` count + tagged elements |
| non-array table | `0x20` | `varuint` count + `{varstring key, tagged value}` |
| datatype | its section 9 tag | section 9 body |
| function, thread, userdata, unsupported datatype | `0x00` | none |

The string form is `StringNoCache` for every tuple element, which section 10.2
permits for a remote encoder. A schema-declared `String` argument (the
`RemoteOnInvokeError` message) uses the cached form instead, because the
declaration says `String`; the 127-slot cache is per direction and lives in
the codec state.

Tables are copied, never aliased. The published tuple/dictionary layout has no
key-type byte and no back-reference tag (section 9.5, Q12), so three choices
are forced and marked `[INFERENCE]`:

- a table whose keys are exactly `1..=n` in insertion order uses the array
  tag; every other table uses the map tag;
- map keys are strings on the wire. A string key is written byte-for-byte; a
  numeric key uses its decimal form and any other key uses a stable type name.
  Scripts must not rely on the text (section 3.10.3). The receiver gets a
  string key, so a numeric map key does not survive as a number;
- two references to one graph table are encoded as two independent copies and
  decode as two tables. The layout cannot express sharing.

Cyclic graphs are rejected before encoding. Nesting is limited to
`RemoteLimits::max_table_depth` (128) and element counts to
`max_table_entries` (65,536). Nil table entries are omitted by the sender and
by the receiver, matching Lua table semantics. A trailing `nil` in the
top-level tuple is preserved because the tuple carries a count.

The deferred-string list may follow the last argument. Rustblox reads it to
the end of the body, and tolerates one trailing `0x00` because the transport's
`0x83` chain walk cannot delimit a `0x07` body and returns it as a
`ChainRemainder` together with the chain terminator. A `0x16` compressed batch
is scanned the same way before the opaque handler sees it, so a remote item
carried inside a batch still reaches the remote decoder.

### 20.3 Lanes, ordering and limits

| Concern | Choice |
|:--------|:-------|
| reliable events | one FIFO for every `RemoteEvent` instance, sent as `Reliability::ReliableOrdered` on channel 0 |
| remote functions | a second FIFO for invocations and responses; no order relative to events |
| unreliable events | sent as `Reliability::Unreliable`; no queue and no order |
| client-to-server rate | one token bucket per remote family: 500 messages/s, burst 500 |
| reliable excess | left at the head of its FIFO and sent at a later frame |
| unreliable excess | dropped and logged |
| server-to-client rate | no documented cap, so never delayed |
| unreliable payload | 1,000 bytes of encoded `0x07` body; rejected before queueing |
| reliable payload | 65,536 bytes of encoded body; rejected before queueing |
| missing-handler queue | 256 messages or 1 MiB per `(remote instance, sender)`; newest dropped and logged |

The rate buckets apply only to a client's outgoing events and `InvokeServer`
requests. A response to `InvokeClient` is not a request and is never delayed,
so a client cannot deadlock a server callback behind an exhausted bucket. The
server role has no buckets. `take_outgoing` visits the event FIFO, then the
function FIFO, then the unreliable FIFO; relative order between the reliable
families is not promised by section 3.9.4.

A reliable event or invocation that arrives with no handler is queued, not
delivered, and a handler connection (`set_event_handler`) or callback
assignment (`set_function_ready`) drains the matching queues in arrival order.
Unreliable events are dropped immediately when no handler is connected.
Overflow drops the newest item and records a `RemoteWarning`; the canonical
reliable text is `Remote event invocation discarded`. Queue keys follow the
section 3.8.3 decision: per remote instance and direction, with the sender's
player id on the server.

The unreliable ceiling is a typed `RemoteError::PayloadTooLarge` at the host
boundary even though section 3.8.4 says the sender raises no *script* error:
the adapter is expected to log or ignore it and never raise into the script
thread. The typed error is what makes the drop testable and prevents an
oversized body from entering a queue. The reliable ceiling is raised on the
sender for events, invocations and return tuples; an oversized return tuple is
answered with a `RemoteOnInvokeError` so the caller's thread errors instead of
hanging.

### 20.4 Host boundary and session integration

`remote::RemoteBoundary` is the script-facing trait: `fire_server`,
`fire_client`, `fire_all_clients`, `invoke_server`, `invoke_client`,
`respond`, `set_event_handler`, `set_function_ready`, `take_events` and
`take_warnings`. Every parameter and event is a `RemoteArgs`/`RemoteValue`
graph, a `Ref`, a `RemoteCall` token or an error string; no wire tag, referent
or encoded body crosses the boundary. `RemoteService` implements it and
`RemoteInstances` isolates the referent-to-tree-handle mapping (the default
identity map writes one peer namespace, packs another peer's id into the high
32 bits, and maps an unmapped instance to `nil`).

A `RemoteDelivery` is `Event`, `Invocation` or `Result`. `Invocation` carries
a `RemoteCall` token that `respond` consumes; `Result` carries the caller's
original token and either the return tuple or the callback's error text.
`RemoteService::disconnect` turns every pending caller token into an error
result so a parked script thread does not hang after the transport closes.

`ClientSession` and `ServerSession` own a `RemoteService`, install it with
`enable_remotes(schema, instances, local_player)`, route received `0x07`
chain items to it during `poll`, and send the queued bodies with
`send_remotes(now_ms)` at the frame's send point (after the `Heartbeat` drain,
per `script-host.md` section 14.7). The server derives the sender from the
verified identity; the client has no sender. `send_remotes` wraps each body in
its own `0x83` chain, so two reliable events fired in order stay in order on
the reliable-ordered lane.

### 20.5 Tests and remaining `[INFERENCE]`

`crates/rbx-net/tests/roblox_remote.rs` covers both event directions with
every element tag (including invalid UTF-8 strings, buffers, enum items,
datatypes, arrays, maps and an unmapped instance), the unreliable lane, a
synchronous and a yielding server callback, an `InvokeClient` round trip, a
missing event handler and a missing function callback queued then drained,
handler errors reaching the caller, unreliable overflow and the 65,537-byte
reliable rejection, cyclic tables, ordering across two `RemoteEvent`
instances, wrong-context calls and the T6/T7 byte vectors. The service unit
tests pin the 256-message queue bound and the rate buckets. Session tests use
the in-memory transport only.

Everything marked `[INFERENCE]` is isolated:

- the hidden event names, argument lists and the client-sent `player`
  referent (`remote::schema`, `remote::codec::event_for`, and the
  `remote::codec` module docs);
- the array/map tag choice, key stringification and duplicated aliasing
  (`RemoteCodec::encode_table` and `key_bytes`);
- the choice to return a typed error for an oversized unreliable body
  (`RemoteService::encode_and_queue`) while the script adapter suppresses the
  raise;
- the queue keys and capacities, which section 3.11 marks `Decision`s
  (`RemoteLimits` and `RemoteService::deliver_event`).

The section 11 attribute and tag carriers are a different channel and remain
out of scope for this layer.

## 17. Live join field notes (2026-12-12)

A live Game Join response and a live client exchange add the following
observations. They are recorded here because they change what the join
envelope must carry; they do not promote any open question to fact.

| Observation | Detail | Confidence |
|:------------|:-------|:-----------|
| Join-script session fields | A current join script carries `APIsecurityToken` (a JWT), `RandomSeed1` (64-byte base64), `SessionId` (a JSON document string containing `SessionId`, `GameId`, `PlaceId`, `UniverseId` and metadata), `ClientPublicKeyData` (JSON with `applications.RakNetEarlyPublicKey`, versions and a `creationTime`), `EphemeralEarlyPubKey` (percent-encoded 32-byte key), `TokenValue` (16-byte base64), `NetStackTokenValue` (16-byte base64), `TokenGenAlgorithm` (`1`), `PepperId` (`i64`), `NetStackPort` and `NetStackConfig` (percent-encoded JSON with `pubKey`, `port`, `caps`, `certHashes`). | HIGH for presence; LOW for semantics |
| `0x90` echo | The client claims `RandomSeed1`, `SessionId`, `APIsecurityToken`, `ClientPublicKeyData` and `EphemeralEarlyPubKey` back in its `0x90` JSON. `session_id` is treated as opaque bytes; the JSON-document form above is what the live response carries. | MED |
| `0x8A` carriage | `TokenValue` selects RakNet; `NetStackTokenValue` selects RbxTransport. They are different 16-byte values for the same join. | HIGH for the difference; MED for the selection rule |
| Disconnect 280 | The official 0.745 client reaches `Connection accepted`, creates a replicator, then receives RakNet disconnect reason `280` ("Disconnected from game, please reconnect") about 2.5 s later on a live join. | LOW; the reason is not public |
| `0x9B` / `0xF8` challenge | The challenge is ~1.9-2 KB. Public research reports that it decodes (XOR + xxh32 + zstd) to Luau bytecode whose opcodes are remapped, runs against a sandbox with Roblox globals and a bespoke PCG `Random`, and must be answered inside a ~15 ms window. The answer is a `u32`; the carrier differs by transport (`0x9B` over RakNet, `0xF8` rewritten to `0x9B` on RbxTransport). This implementation does not solve it. | LOW-MED (public write-up; not reproduced here) |
| Spawn attestation | The same public research reports that the server decides whether to spawn the local character from a session-bound attestation only the genuine client produces, so a reimplementation can receive replication without a character. That matches the observed disconnect; treat "character spawn" as an OPEN acceptance risk, not a replication-decode bug. | LOW |

The join envelope implementation sends the fields it has (`RandomSeed1`,
`SessionId`, `APIsecurityToken`, `ClientPublicKeyData`,
`EphemeralEarlyPubKey`) and leaves `__joinTicket` absent until its exact
shape is observed. The server may treat a missing `__joinTicket` as a stall;
this is one of the reasons a live join does not complete.

