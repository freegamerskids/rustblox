# RtcIo application layer (RbxTransport)

Status: binary-recovered behavioural spec. Target pin: Android `libroblox.so`
from `com.roblox.client` (`lib/x86_64/libroblox.so`, 118,268,784 bytes,
BuildID `00ce2627eafafafe6257fdf5a544879fa2da7424`; the x86_64 split of the
same 0.750 client family as the desktop pin `0.750.0.7502041`). Every claim
below is either read out of that image (addresses given) or cross-checked
against the live-proven transport facts in `docs/spec/quic-transport.md`.
No pseudocode is reproduced; layouts and behaviour only.

Scope: how a Rust client establishes the RtcIo application layer above
QUIC/TLS — what the first application bytes are, how applications and channels
are named and numbered, how the classic game packets (including the `0x8A`
join) are carried, which exporter keys are installed, and whether
`SSLKEYLOGFILE` can decrypt a capture.

Confidence labels: **HIGH** = read directly from code/data and consistent with
live observation; **MED** = one strong code path, not yet observed on a live
connection; **LOW/OPEN** = inferred or unresolved.

## 1. Verdict

There is **no RtcIo application handshake message**. The event named
`RbxTransport/RtcIo/Remote/Handshake` is a local event fired when the QUIC/TLS
handshake completes; it carries connection identifiers for diagnostics and is
never serialised onto a stream. The first bytes the client puts on the wire
above QUIC are:

1. a QUIC bidirectional stream whose first 7 bytes are the channel header
   `06 01 <app> <channelId be32>`, and
2. on that stream, messages consisting of a size prefix (1, 2, 4 or 8 bytes,
   selected by the top two bits of the first byte) followed by the payload.

The control channel (channel id `0x6374726c`, ASCII "ctrl") carries
channel-open control messages. Game traffic runs in application 4
(`Replication`) on data channels `0x00..0x1f`; the classic RakNet packets,
including `0x8A`, are the payload of those channel messages and are not
re-framed or re-labelled by the transport (with one exception: packet id
`0x8D` is moved from channel 1 to channel 13).

The TLS exporter keys are installed as a single `RBX::Security::QuicSessionCrypto`
holding two 32-byte keys (`c2s` first, `s2c` second) with AES-256-GCM selected.
`SSLKEYLOGFILE` is honoured only by the bundled libcurl HTTPS stack, not by the
QUIC/TLS transport, so a capture of `rbx-rtcio` **cannot** be decrypted from
that file.

## 2. `RbxTransport/RtcIo/Remote/Handshake` is not a wire message

Evidence:

| Fact | Address |
|---|---|
| The literal `RbxTransport/RtcIo/Remote/Handshake` exists once, and its only reference is the static event-name registration function | string 0x5777b7, `lea` at 0x1f31e89 (function 0x1f31c4e) |
| Other `RtcIo/Remote/*` names (`AcceptConnection`, `AcceptH3`, `NewAppConnection`, `StreamAccepted`, `AppFin`, `AppControl`, `OpenUnreliableChannel`, `Rx`, `Ack`, `Loss`, `FlowControl`, `ConnClose`) are registered by the same function | strings 0x36a0c7…, 0x5b0dbf, etc. |
| The QUIC handshake-complete path logs `Handshake complete. scid={}, dcid={}` and formats the two connection IDs through the TLS session vtable (`+0x138`, `+0x140`) | log 0x3c1464, function 0x328e2cc |
| The flag `RtcIoTransportConnApiHandshakeCIDDiagnostics` exists | flag name 0x3fb931 |
| No other code references the event name; listeners obtain the event object, not its wire name | xref scan over all `RIP`-relative loads |

Behaviour: when the QUIC handshake reaches its final state (`state == 9` in the
callback at 0x328e2cc), the connection reads the source/destination connection
IDs, emits the `Remote/Handshake` event with that metadata (CID diagnostics
only when the flag is on), then proceeds to the connection-ready path. Nothing
is sent to the peer at that point. The application layer is activated by the
first channel message, not by a handshake exchange.

Consequence for interop: do **not** wait for, or send, an application
"handshake" frame. After TLS completes, open a channel stream and start the
control protocol (§4, §5).

## 3. Channel header (first 7 bytes of every reliable channel stream)

Recovered from the streaming header decoder at 0x3298224 (complete, with a
7-byte minimum and byte-at-a-time state machine; the error strings
`Received unrecognized channel header`, `Invalid Channel Header`,
`Received too large channelId value` live in the same function at
0x32876ce).

| Offset | Size | Value | Notes |
|---:|---:|---|---|
| 0 | 1 | `0x06` | channel-header magic. Compared against a runtime-initialised global (0x713a918) that the lazy initialiser sets to 6 |
| 1 | 1 | `0x01` | channel-header version. Hard comparison |
| 2 | 1 | application id | accepted range 0..8; values >8 are rejected unless a debug flag (0x7020470) relaxes the check |
| 3 | 4 | channel id, **u32 big-endian** | loaded with `mov esi,[p+3]; bswap`; the decoder returns `(channelId << 32) \| app` |

After byte 6 the stream payload is a sequence of size-prefixed messages (§4).

**Directionality (live, 2026-12-12, HIGH after the capture refresh).** A live
edge answered a client-opened app-4 control/data pair on **server-initiated
unidirectional streams**: one app-0 and one app-4 stream, each beginning with
the same 7-byte header (magic 6, version 1, app, channel slot `0x20`) followed
by `80 00 00 02 00 00` — a 4-byte size prefix (length 2) and the 2-byte
control payload `00 00`. The client-initiated bidirectional streams carried
only the client's direction. A Rust client must accept `accept_uni` streams
and apply the same header and framing rules there; it must not assume the
server replies on the client's bidirectional stream.
Earlier capture runs recorded the 6-byte payload as undecoded because the
edge closed in the same flight. That was an artifact of the receive adapter
dropping all but the first GRO-coalesced datagram; the refreshed capture reads
the stream header and the 6-byte message before the close. The header is not
encrypted separately: it is inside the TLS-protected QUIC stream and is needed
to demultiplex before any payload processing.

The control channel's id on the wire is `0x6374726c` (ASCII `ctrl`, bytes
`63 74 72 6c` as a big-endian 4CC). Both the sender (`openSendChannel` at
0x3289498 and the stream lookup at 0x32836dc) and the receiver (0x32826b8)
map this value to internal slot `0x20`; a wire value of `0x20` also lands in
the control slot. Channel ids `0x00..0x1f` are data channels; `0x6374726c`
(and equivalently `0x20`) is the control channel.

## 4. Stream message framing

Every reliable channel — data and control — frames each message with a size
prefix decoded by 0x3263e4e. The top two bits of the first byte select the
field width; the remaining bits and the following bytes are the length,
big-endian.

| First byte bits 7..6 | Width | Length value | Max |
|---|---|---:|---:|
| `00` | 1 byte | `b0 & 0x3f` | 63 |
| `01` | 2 bytes | `((b0 & 0x3f) << 8) \| b1` | 16383 |
| `10` | 4 bytes | `((b0 & 0x3f) << 24) \| b1<<16 \| b2<<8 \| b3` | 2^30−1 |
| `11` | 8 bytes | `((b0 & 0x3f) << 56) \| b1<<48 \| … \| b7` | 2^62−1 |

The payload follows immediately. The sender uses the smallest form (the
control-message writer emits a single `0x06`/`0x0a` byte). The reader
(0x32987e2) accumulates the prefix across QUIC stream reads and then reads the
declared number of payload bytes. An oversized declared length is handled by
the connection's receive limits (`RbxTransportRtcioLimitRecvChannels`,
`RtcIoRecvChannelLimitExceeded`, receive-overflow abort).

This framing is confirmed independently for the control stream: the writer at
0x329812c writes a 1-byte length (`0x06`) and then the 6-byte payload; the
control reader at 0x3285976 parses the same prefix through 0x329870c.

## 5. Control channel messages

The control stream (channel id `0x6374726c` / slot `0x20`) carries
`RBX::RbxTransport::System::{OpenReliableChannelControl,
OpenUnreliableChannelControl}` objects (RTTI names at 0x6ed9ff, 0x6eda37,
0x6eda65). The payloads are produced by the class serialisers and consumed by
the parsers in the same namespace.

| Msg | Serializer | Wire payload (after the size prefix) |
|---|---|---|
| Open reliable channel | 0x3298d60 | `<0x01> <app u8> <channelId u32be>` — 6 bytes |
| Open unreliable channel | 0x3298e14 | `<0x02> <app u8> <channelId u32be> <wireId u32be>` — 10 bytes |
| Control ACK / app control (name not resolved) | 0x329830a, sent by `RtcAppConnection::sendControlMessage` (0x32c4448 → 0x32836dc) | `<0x01> <0x08> <a u32be> <b u32be>` — 10 bytes |

The first byte of the open messages is a message-type tag. The control reader
dispatches on it: a message whose leading byte is `0x02` is parsed as
`OpenUnreliableChannelControl` by 0x3298ee8; a separate reliable parser was
not isolated (the reliable payload layout is known from its serialiser and is
the same prefix plus app and channel id). The parser at 0x3298ee8 validates, in this
order: payload size (error `Invalid OpenUnreliableChannelControl size`), the
presence of an application byte (`… size, missing application`), the
application value (`… application value: {}`, must be ≤ 8), the channel id
(`… channelId`) and the wire id (`… wireId`). The reliable serializer's
`<0x01>` is the message tag, `<app>` the application.

`RbxTransportRtcIoClientForceReliableChannels` /
`…ServerForceReliableChannels` exist as flags, which is why the reliable and
unreliable open messages are separate classes: the transport can force all
channels onto reliable streams.

A third serializer (0x329830a) writes `01 08 <u32> <u32>`. It is used from
`RtcAppConnection::sendControlMessage` (0x32c4448) together with the
`RtcAppConnection` vtable method at index 20 (`set/ack`). The exact semantics
of the two u32s (channel id / wire id pair versus sequence numbers) is
**OPEN**; it is sent on the control channel like the open messages.

**Live 2026-12-12 (GRO fix).** After the client opens the app-0 and app-4
control streams, the edge sends `80 00 00 02 00 00` on each: the 4-byte size
prefix declares the 2-byte payload `00 00`. This is not the 10-byte
`01 08 …` form above. It behaves as a channel-ready/ack: the client can gate
application data on receiving one on each control stream. The `00 00`
message's semantics remain OPEN.

**Live 2026-12-12 (deferred handshake).** The gate is both events, not the
ack alone: the edge first opens its own app-0 and app-4 unidirectional
control streams (streams 0 and 1), each beginning with the 7-byte header and
then `80 00 00 02 00 00`. Waiting for both headers **and** both `00 00` acks
before sending `OpenReliableChannelControl` is what removes the immediate
close; see §8.6.

## 6. Applications

`RBX::RbxTransport::Application` is a 1-byte enum, 0..8. The reflection table
9 string pointers at 0x6b7ba18 gives the names by index; the application
parser and every open path reject index > 8, and the open paths additionally
reject applications 1..3 as reserved.

| Value | Name | Notes |
|---:|---|---|
| 0 | `RbxTransport_Control` | allowed sender (`RtcAppConnection::send` bitmask) |
| 1 | `RbxTransport_Reserved1` | rejected by create/open ("reserved application") |
| 2 | `RbxTransport_Reserved2` | rejected |
| 3 | `RbxTransport_Reserved3` | rejected |
| 4 | `Replication` | the game/network transport application |
| 5 | `Security` | not a permitted sender in `RtcAppConnection::send` (bitmask 0x51) |
| 6 | `DummyService` | allowed sender (test/dummy client) |
| 7 | `StudioRemoteDebug` | |
| 8 | `TeamTestCoordinator` | |

Evidence for 4 = game transport: the network-side `RbxTransportConnection`
constructor `createAndStart` (0x53b87ec) opens an application connection with
`edx = 4` (0x53b8af4) and then configures the Replication app (0x53b8b09,
`esi = 4`). The `RtcAppConnection` send path (0x32c50f4) only permits
applications 0, 4 and 6 (`cmp eax,6; bt 0x51`).

Per-application state is a 9-entry pointer table at `connection + 0xd0e0`
(index = application), and each application owns 0x21 (33) channel slots:
`0..0x1f` data and `0x20` control, at `app_ctx + 0x2f70` (send side) and
`app_ctx + 0x2d60` (receive side). This matches the "Refusing to open a
channel: there are already {} open channels" and
`RbxTransportRtcioLimitRecvChannels` limits.

## 7. Channel ids used by the game

The network transport (`RBX::NetworkBase::RbxTransportConnection`, typeinfo
name 0xa5e963, vtable address point 0x6db6008, object size 0xa28) multiplexes
the replication application over channel ids `0..13`.

Evidence:

* Its receive loop (0x53b855e) iterates `r12 = 0..0xe` and calls
  `RtcAppConnection::receivePopMaxBytes(channelId = r12, 0x7fffffff)`.
* Before the two "connection ready" channels are established it polls the
  bitset `0x3716` = channels **1, 2, 4, 8, 9, 10, 12, 13**; after
  `+0xa18` ("both channels ready") it polls all 14.
* Its send routine (0x53b8174) takes a channel id and the packet view and
  forwards to `RtcAppConnection::send` (0x32c50f4, vtable +0x58), which
  requires the channel bit to be set in the per-connection open mask
  (`+0x16a8`) and then enqueues the payload to the per-channel send context
  (`element size 0x68`) for transmission on the app-4 stream.
* The only payload-dependent routing in the send routine: if the requested
  channel is **1** and the packet's first byte is **0x8D**, the packet is sent
  on channel **13** instead (0x53b8278–0x53b828b). No other packet id changes
  the channel.

The transport therefore does not have a semantic "data/physics/replication"
channel enum of its own: the RtcIo channel id is the RakNet-style reliability
channel number chosen by the network layer, and the packet id inside the
payload identifies the content. A Rust client can send the join on the same
channel the official client uses for its first reliable packets (channel 0 or
1; the pre-ready poll set is the observable hint) and must accept packets on
all of `0..13`. Which exact channel the client's *first* join packet uses is
not resolved statically (MED); both 0 and 1 are open channels before
`connectionReady`.

## 8. How the classic join message (`0x8A`) travels

**Answer: as ordinary payload on a Replication (app 4) channel. It is not
given its own stream, not wrapped in an RtcIo message type, and not replaced
by the RtcIo control protocol.**

The network transport's send path is payload-transparent: it copies the
complete RakNet-framed packet (packet id byte + body) into a buffer and calls
`RtcAppConnection::send(channelId, packetBytes)`. The transport only inspects
the first byte for the single `0x8D → channel 13` rule. `0x8A` is not
inspected, so it goes on the channel id chosen by the caller exactly as the
RakNet path would have sent it.

Consequences:

* The `0x8A` body remains the classic join message from
  `docs/spec/join-security.md` §2.3. Its bytes are carried verbatim inside the
  channel message.
* The body is **not sealed** on RtcIo. The join builder skips the AES-128 body
  cipher when the RbxTransport predicate is true
  (`docs/spec/join-ticket-encryption.md` §6.2); the transport itself neither
  adds nor removes a seal. Send the plaintext §6.1 layout. (This supersedes
  the earlier OPEN note derived from `join-security.md` §3.2.)
* No RtcIo-layer AEAD is applied by the stream send/recv path that was
  recovered: the receive path parses the size prefix and hands the payload to
  the channel context unchanged, and the framing/serialiser code contains no
  seal/open call. The only AEAD primitive found for session crypto
  (0x430b163) is called exclusively from the RakNet steady seal/open
  (0x43077d1, 0x4307944), not from the RtcIo stream code. Treat the RtcIo
  channel payload as **TLS-protected only** (HIGH). The exporter-derived
  `QuicSessionCrypto` object exists and is filled (§9); its consumer was not
  located in the native-rbx-rtcio path, so do not build a second AEAD layer
  for the first interop attempt.

### 8.1 Live candidate matrix (2026-12-12)

Each row used a fresh Game Join, keep-join-token, the drain-mode receive fix,
and the gate on both `00 00` control acks. Every row reached TLS 1.3, ALPN,
the exporter and both control acks. Every row was then closed with
`APPLICATION_CLOSE` error code 0 and an empty reason **2–14 ms after the
first join data**, except one transient `0x8F`-first run that timed out before
the acks and did not reproduce. No row received `0x93`/`0x81`/`0x97` or any
app-4 data packet.

| Row | Change | Close after first data |
|---|---|---:|
| baseline | current join | 6–10 ms |
| `ClientVersion` | `0.750.0.7502040` (the join's `RccVersion`) | 8 ms |
| platform | `Windows`/`Client` in both `0x90` and `0x8A` | 2 ms |
| platform | `Android`/`Client` in both | 8 ms |
| platform | `rustblox`/`rustblox` in both | 4 ms |
| `0x90` keys | omit `ClientPublicKeyData` and `EphemeralEarlyPubKey` | 12 ms |
| `0x90` `joinData` | absent | 7 ms |
| `0x92` nonce | 0 bytes (message omitted) | 2 ms |
| `0x92` nonce | 6-byte varint | 2 ms |
| `0x8A` `SessionId` | empty | 8–12 ms |
| `0x8A` `SessionId` | synthetic 36-byte value | 3 ms |
| order | `0x90 → 0x92 → 0x8F → 0x8A` | 2 ms |
| channel | all join packets on channel 1 | 2 ms |
| channel | all join packets on channel 13 | 8 ms |
| channels | split: `0x90`→0, `0x92`→1, `0x8A`→13 | 2 ms |

Session-id provenance: the live join script's top-level `SessionId` is
1092–1093 bytes; it is the value `PlaceJoin::session_id()` feeds to the
`0x8A` (and the `0x90` document). Empty and synthetic values both close, so
the server is not merely checking presence or length. Whether the merged
`[peer+0xef8]` SessionId is this same top-level value or the decrypted
server-field value remains OPEN. Session-id content is **not** the close
trigger (§8.2): the same close arrives with no join payload sent at all.

`0x8A` field order in our encoder matches
`docs/spec/join-ticket-encryption.md` §6.1 exactly: `8A`, `UserId`, ticket,
protocol version, 58-byte `security_key`, platform, product, ticket hash,
ticket hash xor `0xF4520FF3`, empty `crypto_hash`, `SessionId`,
`0xC001CAFE`. The build constants from that spec are already wired in; they
are not the cause.

### 8.2 Close-trigger experiments (2026-12-12)

All rows are fresh joins, keep-token, drained receive, with a 3–9 s
observation window. “Close” means the edge sent
`APPLICATION_CLOSE { error_code: 0, reason: "" }`.

| Row | What the client did | Result |
|---|---|---|
| A idle after acks | opened app-0 + app-4 control + data, sent `OpenReliableChannelControl`, waited for both `00 00` acks, then sent **no join payload** | close **2 ms after the acks**, with zero join data |
| B one packet at a time | after acks, `0x90` only, then 500 ms steps | close 5 ms after `0x90`; `0x92`/`0x8A`/`0x8F` never sent |
| C garbage | after acks, one 16-byte app-4 payload, no packet id | close 8 ms after it |
| D server-stream write | opened no client channels; attempted to write on a server-initiated stream | server opened no uni streams and did not close for 30 s; the local join timeout fired |
| E no channels | opened and sent nothing | server did not close for 30 s; local timeout |
| F control replies | after acks, echoed `00 00` / sent `01 08 …` / both on the control streams | close 2–9 ms after the reply; no change |
| controls only, with `OpenReliable` | app-0 + app-4 control, data channel not opened | close 2–8 ms after the acks |
| controls only, **no open message** | app-0 + app-4 control; no `OpenReliableChannelControl` | server still opened both uni streams and sent `00 00` acks; **no close for 4–9 s** |
| app-4 control only | only the app-4 control stream + `OpenReliable` | server opened both control streams, acked, then closed 2 ms later |
| app-0 only | only the app-0 control stream, no message | server opened nothing and did not close |
| open message delayed 200–1000 ms | control streams opened, `OpenReliable` sent after the server’s streams/acks had arrived | **no close** for 4–9 s; the full `0x90/0x92/0x8A/0x8F` join was sent, but the server sent no schema packet, no join data and no reply |
| delayed open + data after acks | control handshake delayed, data channel opened only after acks | same: no close, join sent, no server reply |

Conclusion: the immediate close is triggered by sending
`OpenReliableChannelControl` **before the server’s own control streams/acks
have been observed**, not by the join content, the ticket, the security key or
the 0x8A body. With the open message delayed, the connection stays open, but
the edge still does not answer the join: the control handshake/schema stage is
incomplete. The earlier content matrix (§8.1) is therefore downstream of this
control-ordering bug.

§8.6 supersedes the timing part of this section: with both the peer stream
headers and both acks required, the 2–8 ms close disappears at every settle
interval tested, and the edge instead closes at ≈10.0 s with application
close code 0 after sending no further application bytes.

### 8.3 Message shape sent for `0x90`

Live `0x90` payload was 10,083 bytes, beginning
`90 00 df 4e 7b 22 41 50` (`0x90`, one flag byte `00`, a 2-byte LEB128 JSON
length, then `{"AP…`). On the wire it is:

```
06 01 04 00 00 00 00       RtcIo stream header: magic 6, version 1, app 4, channel 0
67 63                      size prefix: 2-byte form, length 10,083
90 00 df 4e 7b 22 41 50 …  classic 0x90 packet
```

There is **no extra `MegaReplicator`/item header** in our send. If 0.750
requires one, it is missing; the surface map below does not prove it does.

### 8.4 Surface-map cross-check (MED-LOW)

`freegamerskids/rbx-rust` `docs/re/network.md` is an owner-supplied surface map
of Roblox Studio build `e13de4601948480e` (2026-08-14). It is roughly four
months older than our Player: client `0.750.0.7502041`, GitHash `d494cdc4…`,
artifact mtime 2026-12-07 (the Mach-O has no in-band build date; see
`join-security.md` S1 note). It is a symbol/string map, not a wire spec. Treat
its structure as MED-LOW.
Its §2 ordering (SchemaDefinitionPacket → JoinDataItem → auth →
time sync) is not supported as authoritative for 0.750 and is contradicted by
our live observation that the edge sends no schema packet or join data at all
before closing. The map’s useful structural facts: RtcIo carries a
`MegaReplicator` over `NetworkStream` model, and security-key mismatch is a
named disconnect reason rather than a bare application close. Do not vendor
the file; cite the repository document.

### 8.5 Player local-RbxTransport hook strings (presence only)

`strings -a -n 4 RobloxPlayer | grep -cF <name>` on the Player above gives:

| String | Hits |
|---|---:|
| `rbxTransportPort` | 6 |
| `rbxTransportToken` | 7 |
| `RbxTransportServerPortOverride` | **0** |
| `RbxTransportDummyServerPortOverride` | 1 |
| `DebugLocalRccServerConnection` | 2 |
| `DebugLocalRccTicketTesting` | 1 |
| `DefaultGameServer` | 1 |
| `DebugGameServerHeaderBypass` | 1 |
| `Received RbxTransport port without token` | 1 |

So the Player image contains the local-testing vocabulary, including the
`DebugLocalRccServerConnection` + dummy-port pair that could select a no-RUPP
local RtcIo mode; `RbxTransportServerPortOverride` itself is absent. Presence
is **not** proof of parsing; no local-listener run has been done. MED.

`0x8A` field order in our encoder matches
`docs/spec/join-ticket-encryption.md` §6.1 exactly: `8A`, `UserId`, ticket,
protocol version, 58-byte `security_key`, platform, product, ticket hash,
ticket hash xor `0xF4520FF3`, empty `crypto_hash`, `SessionId`,
`0xC001CAFE`. The build constants from that spec are already wired in; they
are not the cause.

### 8.6 Deferred control handshake and the item-wrapper test (2026-12-12)

The live join now runs one explicit state machine, in `rbx-net`'s
`RtcioTransport` (`RtcioHandshakeStage`):

| Stage | Action / gate |
|---|---|
| `await-peer-control` | Open the app-0 and app-4 control streams. Send nothing. Wait until **both** edge uni control stream headers **and** both `00 00` acks have arrived. |
| `settle` | Send `OpenReliableChannelControl` (`01 04 00 00 00 00`) on the app-4 control stream, then wait the settle interval (default 150 ms; `--rtcio-settle-ms`, `RUSTBLOX_RTCIO_SETTLE_MS` or `RtcioHandshakeConfig::settle`, `0` allowed). |
| `open-data` | Open the app-4 data channel (bidirectional stream, header `06 01 04 00 00 00 00`). |
| `ready` | Flush the queued session packets (`0x90`, `0x92`, `0x8A`, `0x8F`) as channel messages. |

Live run (fresh Game Join, place 920587237, keep-join-token, drain receive,
12 s observation):

| Time (from control-stream open) | Event |
|---:|---|
| 0 ms | client opens bi stream 0 (app 0 `ctrl`) and 1 (app 4 `ctrl`); no control message |
| 31 ms | edge's uni streams 0 (app 0) and 1 (app 4) deliver their headers and `00 00` acks; gate opens |
| 31 ms | client sends `OpenReliableChannelControl` for (app 4, channel 0) |
| 182–185 ms | settle elapsed; client opens bi stream 2 (app 4, channel 0) and writes the join |
| 10,046–10,049 ms | edge closes: `closed by peer: 0` (`APPLICATION_CLOSE`, error code 0, empty reason) |

Server bytes after the handshake, every path: exactly two new streams, the
uni control streams 0 and 1, whose complete first messages (header + size
prefix + payload) are

```
app 0: 06 01 00 63 74 72 6c 80 00 00 02 00 00
app 4: 06 01 04 63 74 72 6c 80 00 00 02 00 00
```

i.e. payload `00 00` under a 4-byte size prefix. No third server stream, no
DATAGRAM, no schema packet and no join-data item arrived on any run.

Rows (12 s window each):

| Row | Change | Server bytes after acks | Close |
|---|---|---|---|
| deferred, settle 150 ms | default | the two `00 00` acks only | 10,048 ms, code 0 |
| deferred, settle 0 ms | no settle gap | the two `00 00` acks only | 10,046 ms, code 0 |
| deferred, settle 400 ms (`--rtcio-settle-ms 400`) | CLI override, 3 s probe | the two `00 00` acks only | probe ends first |
| deferred, settle 150 ms, item wrapper | `00 00 00 08 00 00 00 00` before `0x90` | the two `00 00` acks only | 10,049 ms, code 0 |

The item-wrapper row puts an eight-byte big-endian `<item type u32 = 8>
<sequence u32 = 0>` prefix in front of the classic `0x90` packet only
(`RUSTBLOX_RTCIO_ITEM_WRAPPER=1`; off by default). On the wire the app-4 data
stream then carries the 7-byte header, the size prefix (message length +8) and
`00 00 00 08 00 00 00 00 90 …`. **Result: identical to the unwrapped row.**
The wrapper hypothesis is not confirmed; an eight-byte 8/0 header around
`0x90` draws no more response than the bare packet. This does not rule out a
full-item protocol that wraps every packet or a different envelope shape.

The ≈10 s close is independent of the join content and of the wrapper: it
arrives at the same time in every row (and just after the 4–9 s observation
windows of §8.2, which is why the earlier runs reported "no close"). What the
edge waits for before that close, and before it would send schema/join data,
remains OPEN (§15).

## 9. Keys: exporter labels, install and use

### 9.1 Export

The TLS session export routine 0x3270994 calls BoringSSL's
`SSL_export_keying_material` (0x2ac5f40) twice on the same `SSL*`, with an
empty context (`use_context = 0`), 32-byte outputs and label length 0x1f:

| Call order | Label | Destination in the 65-byte result |
|---:|---|---|
| 1 | `EXPORTER-RBX-session-crypto-c2s` | bytes 0..31 |
| 2 | `EXPORTER-RBX-session-crypto-s2c` | bytes 32..63 |
| — | success flag | byte 64 (1 = both calls returned 1) |

The TLS session wrapper caches this 65-byte blob in its own object at `+0x70`
when the flag `RbxTransportCacheTlsKeyingMaterial` (0x701fe90) is on; the
method is the session vtable slot at 0x6b784d0 (function 0x3270c12). On any
exporter failure the caller logs `exportKeyingMaterial returned nullopt on a
live connection` (0x387441, function 0x329f7c6) and does not install keys.

### 9.2 Install

`RBX::Security::QuicSessionCrypto` (typeinfo name 0xb2e902, vtable
0x6f99080) is created by `make_shared` and filled by the installer at
0x6334a8c, which takes the shared pointer, two 32-byte key buffers and a
key-mode byte:

| Field (object offset) | Written value |
|---|---|
| `+0x28` key mode | the mode byte (0 on the client install path) |
| `+0x40..0x5f` key pair A | first 32-byte buffer |
| `+0x60..0x7f` key pair B | second 32-byte buffer |
| `+0x2a` keys installed | 1 |
| `+0x2d` cipher flags | 1 (bit 1 set = AES-256-GCM, as in `join-security.md` §1.1) |

Client install site: 0x60f746b (function 0x60f6e0c, the connection-accepted
handler that also contains the `ID_CONNECTION_REQUEST_ACCEPTED` handling).
It passes the export result in order, `keyA = c2s` (first 32 bytes) and
`keyB = s2c` (second 32), with `key_mode = 0`. Server-side install:
0x62776ab (listener event handler) with `key_mode = 1` and two other key
buffers, matching the four-key server constructor pattern from
`join-security.md` §1.1.

The constructor seeds two 8-byte counters with `0x754e657571696e55`
(`"UniqueNu"` little-endian) at `+0x10`/`+0x18`. The RakNet steady
seal/open builds its 12-byte AEAD nonce from the same seed plus the ASCII
tail `"mber"` (`"UniqueNumber"` at counter 0) and increments it with
`lock xadd` per packet (functions 0x4307700 / 0x43078ae). This is strong
evidence that the RtcIo crypto uses the same nonce scheme, but the
corresponding seal/open for `QuicSessionCrypto` was not located (MED).

### 9.3 What is not used

* No RakNet `PreAuthKey`, `kex_version`, KeyRing record, `PepperId`,
  `TokenGenAlgorithm`, `RandomSeed1`, `ClientPublicKeyData` or
  `EphemeralEarlyPubKey` material appears on the exporter/install path; the
  install function consumes only two 32-byte buffers and a mode byte (HIGH for
  the code path).
* The RUPP edge token and the TLS pin are the only transport credentials
  (§4.4 of `quic-transport.md`); RtcIo adds no ticket of its own.
* `NetStackTokenValue` is never a channel or application value.

## 10. `SSLKEYLOGFILE`

Verdict: **honoured, but only for the bundled libcurl HTTPS stack; the
rbx-rtcio QUIC/TLS session is not logged.** A packet capture of the game
transport cannot be decrypted offline from this file.

Evidence chain (all HIGH):

1. A global constructor (0x1fc261a, called at 0x1fc1290) runs at load and,
   if `getenv("SSLKEYLOGFILE")` returns a non-empty path, opens it with
   `fopen(path, "a")`, sets `setvbuf(fp, NULL, _IOLBF, 0x1000)`, and stores
   the `FILE*` in a global (0x7130088). A destructor (0x2f128ec) `fclose`s it.
   Failure to open leaves the global null and disables keylogging.
2. The writer callback (0x2f138d3) takes a line: if the file is not open or
   the line is empty it returns; it copies up to 256 bytes into a stack
   buffer, appends `\n` when the line lacks one, NUL-terminates and calls
   `fputs(buf, file)`. The adapter at 0x2f128e4 has the BoringSSL
   `keylog_callback(const SSL*, const char*)` shape: it drops the `SSL*`
   (moves `rsi` to `rdi`) and tail-jumps to the writer.
3. The callback is installed with `SSL_CTX_set_keylog_callback` (BoringSSL
   function 0x2acac10). Across the whole image that setter has exactly one
   call site: 0x2007d67, inside the SSL_CTX setup routine 0x20077bf. That
   routine's only callers (0x2006fa3 and 0x277b55c) are in the HTTP/TLS stack
   (curl `Curl_ossl_connect_step1`-style flow, which also sets
   `SSL_CTX_ctrl` options and the min/max protocol versions).
4. No other SSL_CTX receives a keylog callback; the QUIC/TLS contexts built
   by `RBX::RbxTransport::Protocol::Tls::{TlsContext,OsslContext}` (vtable
   address points 0x324c… functions) never call the setter.

File format: exactly the NSS key-log lines that BoringSSL passes to its
callback — `CLIENT_HANDSHAKE_TRAFFIC_SECRET …`, `SERVER_HANDSHAKE_TRAFFIC_SECRET …`,
`CLIENT_TRAFFIC_SECRET_0 …`, `SERVER_TRAFFIC_SECRET_0 …`, `EXPORTER_SECRET …`
(the label strings live at 0x30f1f1, 0x243367, 0x3bdd4a, 0x2d5187 and
`CLIENT_RANDOM` at 0x2b72e1), written append-only, line-buffered, one line per
`fputs`. There is no rotation, locking or re-open; the file handle lives for
the process.

Practical consequence: `SSLKEYLOGFILE` is useful for debugging the client's
HTTP/HTTPS traffic (including the join/auth API calls). It is not a way to
read `rbx-rtcio` post-handshake traffic; that requires instrumenting the TLS
exporter inside the client (both labels are known, §9.1).

## 11. Worked example — first application bytes, field by field

Scenario: official client has completed TLS on the `rbx-rtcio` ALPN and the
network layer is about to open the first replication channel (app 4, channel
0). It must first create (or have created) the app-4 control channel.

Control stream header:

| Byte(s) | Value | Source |
|---|---|---|
| 0 | `06` | channel-header magic constant |
| 1 | `01` | channel-header version |
| 2 | `04` | `Application::Replication` (enum table §6) |
| 3..6 | `63 74 72 6c` | control channel id `0x6374726c` ("ctrl") big-endian |

Then, on the same stream, the open-channel control message:

| Byte(s) | Value | Source |
|---|---|---|
| 0 | `06` | size prefix: tag `00`, length 6 |
| 1 | `01` | `OpenReliableChannelControl` message tag |
| 2 | `04` | application (Replication) |
| 3..6 | `00 00 00 00` | channel id 0 (first replication data channel) |

For an unreliable channel the second message is:

| Byte(s) | Value | Source |
|---|---|---|
| 0 | `0a` | size prefix: tag `00`, length 10 |
| 1 | `02` | `OpenUnreliableChannelControl` message tag |
| 2 | `04` | application |
| 3..6 | `<channelId u32be>` | channel id chosen by the transport |
| 7..10 | `<wireId u32be>` | wire id chosen by the opener (must be unique per app) |

Once the peer acknowledges the channel (the `01 08 …` control message, §5),
the network layer sends packets on the data stream for that channel: a stream
whose header is `06 01 04 <channelId be32>`, where each message is a size
prefix followed by the complete RakNet packet (first byte = packet id, e.g.
`8a` for the join). The receiver polls channel ids `0..13` and delivers the
payload to the network layer, which parses the packet id as usual.

## 12. Cross-check against the live-proven transport

| Claim in `quic-transport.md` | This document | Confidence |
|---|---|---|
| Reliable channel header is 7 bytes, magic 6, version 1, app, u32be channel id | Confirmed at 0x3298224/0x32876ce; sender maps `ctrl` to slot 0x20 | HIGH |
| Parser accepts app 0..8 | Confirmed; names resolved (§6) | HIGH |
| App 0 with channel id `0xffffffff` special init path | Not reproduced in this image; the special id here is `0x6374726c` ("ctrl"), mapped to slot 0x20 | MED — the `0xffffffff` observation may belong to the macOS build or a different layer |
| `RbxTransport_Control` app id unknown | Resolved: 0 | HIGH |
| Game replication app id unknown | Resolved: 4 (`Replication`) | HIGH |
| `Remote/Handshake` is the first application event, payload unknown | Resolved: local event at QUIC handshake completion, CID diagnostics only, no wire payload | HIGH |
| `0x8A` carriage unknown | Resolved: ordinary packet payload inside an app-4 channel message; transport does not inspect it | HIGH for the framing; MED for the channel number and for whether the join body is still sealed |
| Exporter labels/length correct, wiring unknown | Resolved: c2s then s2c, 32 bytes, empty context; installed into `QuicSessionCrypto` with AES-256-GCM; key mode 0 client / 1 server | HIGH for labels/order; MED for the record-level use |
| No KeyRing/preauth material on the QUIC path | Confirmed for the exporter/install path | HIGH |
| Session-crypto record format unknown | The class and flags are recovered; the AEAD nonce scheme matches the RakNet "UniqueNumber" scheme; no seal call was found on the native stream path | MED |

## 13. Interop checklist

A Rust client that wants to join over native `rbx-rtcio`:

- [ ] Complete QUIC v1 + TLS 1.3 (ALPN `rbx-rtcio`, pinned
      `certHashes[0]`, RUPP-wrapped datagrams) exactly as in
      `quic-transport.md` §10.
- [ ] Export `c2s = TLS-Exporter("EXPORTER-RBX-session-crypto-c2s","",32)`
      then `s2c = TLS-Exporter("…-s2c","",32)`; keep the order. Keep them
      available as a 64-byte blob in case a later protocol step needs them.
- [ ] Do not expect or send a `Remote/Handshake` frame. Treat QUIC handshake
      completion as the only handshake gate.
- [ ] For each application you use, open the control stream first: a QUIC
      bidirectional stream whose first 7 bytes are
      `06 01 <app> <channelId u32be>`; use channelId `0x6374726c` for the
      control channel (receivers also accept `0x00000020`).
- [ ] Defer `OpenReliableChannelControl` until the edge's own uni control
      streams **and** their `00 00` acks have both arrived; sending it earlier
      closes the connection in 2–8 ms (§8.2, §8.6). Open the data channel and
      send the join only after that, optionally with a settle gap.
- [ ] Frame every stream message with the size prefix of §4 (smallest form;
      must tolerate all four widths on receive) and read the declared payload.
- [ ] On the control stream send `OpenReliableChannelControl`
      (`01 <app> <channelId>`) and/or `OpenUnreliableChannelControl`
      (`02 <app> <channelId> <wireId>`); accept `01 08 <u32> <u32>` as an
      acknowledgement/other control message and log it until its semantics are
      pinned down.
- [ ] Do not add a `MegaReplicator`/item prefix to `0x90` unless a capture
      shows one: the eight-byte `<type 8><seq 0>` experiment drew no response
      (§8.6). Expect the edge to close ≈10 s after the join while it sends no
      reply.
- [ ] Use application 4 (`Replication`) for the game: header app byte 4, data
      channels `0x00..0x13` (send on 0 or 1 first; accept all 14 on receive).
- [ ] Send the existing `0x8A` join as the payload of a channel message on a
      Replication channel: size prefix, then the complete `0x8A` packet. Try
      the sealed body first; if rejected, try the unsealed body. Do not add an
      extra RtcIo encryption layer for the first attempt.
- [ ] Route packet id `0x8D` to channel 13 (official-client rule); route
      everything else by the channel chosen by the network layer.
- [ ] Do not rely on `SSLKEYLOGFILE` for the QUIC session; if offline
      decryption is needed, instrument the exporter calls or derive c2s/s2c
      from the TLS stack directly.
- [ ] Treat `Unreliable` channels as QUIC DATAGRAMs carrying a wire channel id
      (`OpenUnreliableChannelControl` gives the `channelId → wireId` map);
      exact datagram prefix remains OPEN (see `quic-transport.md` §6.3).

## 14. Evidence index (Android `libroblox.so`)

| Address | Fact |
|---|---|
| 0x3298224 | 7-byte channel-header decoder (magic global, version 1, app ≤ 8, u32be channel id) |
| 0x32982f1 | magic global initialised to 6 |
| 0x32876ce | streaming header accumulation state machine; `Invalid Channel Header`, `Received unrecognized channel header` |
| 0x32826b8 | receive-side channel lookup; `0x6374726c` → slot 0x20 |
| 0x32836dc | send-side stream lookup by (app, channelId); `ctrl` → slot 0x20; opens/queues the stream |
| 0x3289498 | `openSendChannel`; accepts channel id `0x6374726c` or `< 0x21` |
| 0x329812c | control-message writer: 1-byte size prefix + `OpenReliableChannelControl` |
| 0x3298d60 | `OpenReliableChannelControl` serialiser (`01 app cid`) |
| 0x3298e14 | `OpenUnreliableChannelControl` serialiser (`02 app cid wid`) |
| 0x3298ee8 | `OpenUnreliableChannelControl` parser and validators |
| 0x329830a | control message serialiser `01 08 <u32> <u32>` |
| 0x3285976 | control-stream receive loop; dispatches on message tag |
| 0x329870c / 0x32987e2 | size-prefix reader (1/2/4/8-byte, big-endian, 2-bit tag) |
| 0x3263e4e | size-prefix decoder |
| 0x6b7ba18 | 9-entry Application name table |
| 0x32c50f4 | `RtcAppConnection::send` (apps 0/4/6, channel id < 0x20 or ctrl) |
| 0x53b87ec | `RbxTransportConnection::createAndStart`; opens app 4 |
| 0x53b8174 | network send: packet → `RtcAppConnection::send`; `0x8D` → channel 13 |
| 0x53b855e | network receive loop over channel ids 0..13; pre-ready bitset 0x3716 |
| 0x328e2cc | QUIC handshake-state callback; `Handshake complete. scid={}, dcid={}` |
| 0x1f31c4e | event-name registry (only reference to `RbxTransport/RtcIo/Remote/Handshake`) |
| 0x3270994 | TLS exporter: c2s then s2c, 32 bytes, empty context |
| 0x3270c12 | cache 65-byte key blob in TLS session; gated by `RbxTransportCacheTlsKeyingMaterial` |
| 0x6334a8c | install two keys + key mode into `QuicSessionCrypto`; sets AES-256-GCM |
| 0x6334b18 | `QuicSessionCrypto` constructor; "UniqueNu" seed counters |
| 0x60f746b | client install site (key mode 0, c2s then s2c) |
| 0x62776ab | server listener install site (key mode 1) |
| 0x4307700 / 0x43078ae | RakNet steady seal/open (nonce "UniqueNumber" + counter; AES-GCM/ChaCha flag) |
| 0x1fc261a | `SSLKEYLOGFILE` open at load (append, line-buffered) |
| 0x2f138d3 | keylog writer (`fputs` line + `\n`) |
| 0x2f128e4 | BoringSSL keylog adapter |
| 0x2007d67 | single `SSL_CTX_set_keylog_callback` call site (HTTP/TLS stack) |
| 0x20077bf | HTTP SSL_CTX setup; callers are curl code paths |

## 15. Open questions

1. The exact channel number the official client's first join packet uses
   (0 or 1) — both are open before `connectionReady`.
2. Whether the `0x8A` body is still protected by the RakNet session seal when
   carried over RtcIo. The transport is seal-transparent.
3. The `01 08 <u32> <u32>` control message semantics.
4. The consumer, if any, of `QuicSessionCrypto` on the native `rbx-rtcio`
   path: the class is installed with AES-256-GCM but no seal/open call site
   was found in the stream framing code.
5. Unreliable-channel DATAGRAM prefix and how `wireId` is encoded on the
   datagram (see `quic-transport.md` §6.3).
6. What the edge is waiting for before it sends a schema packet, a join-data
   item or any other app-4 message. With the deferred handshake the
   connection survives the join but the edge answers nothing (§8.6).
7. The cause of the ≈10.0 s application close (code 0) that follows a
   deferred-handshake join with no server reply; it is independent of join
   content, the `0x90` item wrapper and the settle interval (§8.6).
8. Whether 0.750 wraps app-4 items in a `MegaReplicator` envelope at all.
   The eight-byte `<type 8><seq 0>` prefix before `0x90` changed nothing;
   a full item protocol over every packet, or another shape, is not tested.
9. Whether the app-4 data channel needs an additional control message
   (beyond `OpenReliableChannelControl`) before the edge reads its messages.
