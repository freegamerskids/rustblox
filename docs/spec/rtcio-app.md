# RtcIo application layer (RbxTransport)

Status: binary-recovered behavioural spec. Target pin: Android `libroblox.so`
from `com.roblox.client` (`lib/x86_64/libroblox.so`, 118,268,784 bytes,
BuildID `00ce2627eafafafe6257fdf5a544879fa2da7424`; the x86_64 split of the
same 0.750 client family as the desktop pin `0.750.0.7502041`). Unless noted,
addresses refer to Android. [§16](#16-macos-transport-behaviour) independently
checks the macOS image. Live observations are identified separately.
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

**Corrections to the original interpretation (§§5, 8.7).** The reliable
open is the seven-byte stream header itself, not another message on `ctrl`.
Both endpoints announce startup with `00 00`; this is not a data-channel
acknowledgement. `01 08` on `ctrl` is a disconnect, not a set/ack or an
alternate open. Channel 1 elicited a reproducible rejection, not a successful
join. The earlier channel-0 experiments below are historical.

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
application startup, close and **unreliable** channel announcements.
A reliable channel opens with its own stream header, not a second message
on `ctrl`. Game traffic runs in application 4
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
the same 7-byte header (magic 6, version 1, app, wire id `ctrl`, normalized
slot `0x20`) followed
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

The payload follows immediately. In the native send path with reserved
headroom the sender writes the **four-byte** form, even for short messages
(0x3283d60–0x3283d89). The reader
(0x32987e2) accumulates the prefix across QUIC stream reads and then reads the
declared number of payload bytes. An oversized declared length is handled by
the connection's receive limits (`RbxTransportRtcioLimitRecvChannels`,
`RtcIoRecvChannelLimitExceeded`, receive-overflow abort).

The initial `06` has a different role: the six-byte reliable open descriptor
has a one-byte length and forms the seven-byte stream header (§5). It is
not an example of ordinary post-header message framing.

## 5. Control channel messages

**Android open path (HIGH, static).** The reliable open is the first
seven bytes of **the stream being opened**. The descriptor at 0x3298d60
is `01 <app u8> <channelId u32be>` (length 6, fields at 0x3298d93,
0x3298dae and 0x3298dc5–0x3298dd9). At 0x3298169–0x3298187 the header
writer selects this descriptor, then puts its length in one byte
(0x32981af) before the six bytes (0x32981ea). Its caller at
0x3282f57–0x3283010 supplies the new stream's app and channel and a
seven-byte header buffer. The matching decoder is 0x3298224. Thus
`06 01 04 00 00 00 00` opens channel 0 on its own stream; sending the same
bytes **again on app-4 `ctrl`** confuses stream headers with application
control messages.

| Payload on `ctrl` | Meaning | Evidence |
|---|---|---|
| `00 00` | Application startup, no parameters | 0x32c7b34–0x32c7b9f opens `ctrl` and sends the two bytes produced at 0x3298524. With eight bytes of headroom (0x3298542–0x329854c), framing is `80 00 00 02 00 00` (§4). |
| `01 08 <domain u32be> <reason u32be>` | Application close, eight bytes of status | 0x53b846c–0x53b84a8 supplies `0x100` for the replication close domain and the caller's disconnect reason, via app vtable `+0xa8` (0x6b7b778 → 0x32c4448). The close path sends the pair at 0x32c44f0–0x32c4546. The serializer 0x329830a writes tag 1, length 8 (byte at 0x6ed9be), then the two words in network order. These are **not** opening arguments, sequence numbers or an acknowledgement. |
| `02 <app u8> <channelId u32be> <wireId u32be>` | Unreliable channel announcement | 0x32c4be4 → 0x32c4c00; serialization 0x32c4c55 → 0x3298e14, sent on `ctrl` at 0x32c4ca3–0x32c4cab. |

The receiving dispatch at 0x32c94bd–0x32c957b independently distinguishes
tags 0 (0x32985ae), 1 (0x32983ea, event 7 at 0x32c9500), and 2
(0x3298ee8). In particular the `01` on a **stream header** names a
reliable channel; the `01` on an **already open control stream** means
close. No `01 08` pair exists for successful open. The actual peer messages
in §8.7 confirm both **client → server** (bi streams, startup call
0x32c7b63 → 0x3298524) and **server → client** (uni streams) use
`80 00 00 02 00 00`. The close construction above is **client → server**;
the live **server → client** close used domain `0x101` rather than `0x100`.
References to “acks” in historical tests mean only the observed startup bytes.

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

* Startup at 0x53b8df4 calls the channel opener (0x53b86fa). It requests
  **all 14** channels in ascending order, starting at **0** (0x53b8771–
  0x53b87ad). The settings lookup at 0x53b8150 and app-open call at
  0x53b8799 (vtable `+0x88`, 0x6b7b758 → 0x32c4a38) select reliable
  transport for 0 and 1. Only 3, 5, 6 and 11 request unreliable transport,
  subject to the force-reliable setting (0x32c4ab0–0x32c4ac5). Only the
  unreliable branch at 0x32c4ae2–0x32c4ae6 leads to the separate
  announcement in §5. Request order does not prove first packet routing or
  inter-stream delivery order.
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
payload identifies the content. Accept all 14 data channels (`0..=13`).
The first join channel is unresolved statically: opening channel 0 first
does not imply sending the join there. Use channel 1 based on §8.7.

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

The immediate close correlated with the extra write to `ctrl`. These
experiments predate the correction in §5. Delaying the write avoided the
immediate close but did not make it a valid reliable-channel open.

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

### 8.6 Historical deferred control and item-wrapper tests (2026-12-12)

The old implementation waited for both peer control headers and startup
messages, then sent the redundant reliable descriptor on app-4 `ctrl`,
delayed and opened channel 0. No other peer bytes followed the two startup
messages. The application close was code 0 at 10,048 ms with a 150 ms
delay, 10,046 ms without a delay and 10,049 ms with a 150 ms delay and
`00 00 00 08 00 00 00 00` prepended to `0x90`. A 400 ms delay was observed
for only 3 s. Neither the extra write nor the delay is part of §5.

### 8.7 Corrected startup, reliable open and rejection

Each row used a fresh Game Join for place 920587237, edge-address SNI,
the original RUPP join token, drained receives and a 12 s observation
window. Times below are milliseconds from opening the controls. Both
directions exchanged these startup bytes, normally client on
bi streams 0 and 1, server on its own uni streams 0 and 1:

```
app 0  06 01 00 63 74 72 6c 80 00 00 02 00 00
app 4  06 01 04 63 74 72 6c 80 00 00 02 00 00
```

Send the client startup immediately, wait for both peer headers and
startups, then open client bi stream 2 with `06 01 04 00 00 00 01` and
write `90`, `92`, `8a`, `8f` as separate shortest-prefix messages. No
delay, item wrapper or additional `ctrl` open. In one 91 ms run the
framed prefixes and payload sizes were `68 17 90 00 93 50 …` (10,263),
`06 92 …` (6), `46 b5 8a …` (1,717), `02 8f 00` (2). Omitted bytes
include credentials. No schema, join data, DATAGRAM or positive
channel acknowledgement arrived in any row.

**Rejection.** At 71 and 91 ms the server returned application error
`0x10100000101`. On server uni stream 1, after the startup, the extra
14 bytes in the captured repeat were:

```
80 00 00 0a 01 08 00 00 01 01 00 00 01 01
```

The decrypted QUIC frame was `1d c0 00 01 01 00 00 01 01 00`: application
CONNECTION_CLOSE (`1d`, not transport `1c`), eight-byte QUIC varint
`(0x101 << 32) | 0x101`, empty reason. This repeats the same domain and
reason, not a second failure. A QUIC close can arrive without delivery of
the final stream message. Three unchanged channel-1 repeats opened data
at 30 ms and closed at **51, 61, 61 ms**, all with that code, the latter
two also with those 14 bytes. Queued receive segments were 6, 7, 7 with
none dropped; those are not QUIC packet counts. A further repeat took
61 ms. Sending channel 1 before peer startup also rejected at 151 ms;
the gate is a client scheduling choice, not a proven peer requirement.

Android 0x32622e8 and 0x326231c interpret domains `0x100..=0x13f` as
disconnects with the second word naming `ConnectionError`. These are
client-side status conversions, not evidence of the server's validation
predicate. Name dispatch 0x32623d9 (table 0x6ec864), reflection
0x1e09471/0x1e094ab, cross-checked against the pinned 0.750.0.7502041
[Full-API-Dump.json](https://github.com/MaximumADHD/Roblox-Client-Tracker/blob/4b5c98b994505976bace94f57b458306d223e7f2/Full-API-Dump.json)
and [DeepStrings.txt](https://github.com/MaximumADHD/Roblox-Client-Tracker/blob/4b5c98b994505976bace94f57b458306d223e7f2/DeepStrings.txt):

| Reason | Name | Case |
|---:|---|---|
| 256 | DisconnectErrors | 0x32623fc |
| 257 | DisconnectBadhash | 0x326272b |
| 258 | DisconnectSecurityKeyMismatch | 0x32626d7 |
| 259 | DisconnectProtocolMismatch | 0x326274d |
| 260 | DisconnectReceivePacketError | 0x3262759 |

**Other rows.** Every entry below received only the two startup messages
and application close code 0, empty reason. The data stream header was
`06 01 04 00 00 00 <channel>`. Early means before peer startup, late
means after; deferred client startup sent the join late in both cases.

| Client startup / data | Close ms |
|---|---:|
| immediate / early channel 0 | 10046 |
| immediate / late channel 0 | 10068 |
| deferred / early channel 0 header | 10052 |
| deferred / late channel 0 | 10055 |
| immediate / early channel 0, four-byte data prefixes | 10051 |
| same with client uni streams | 10053 |
| open 1,2,4,8,9,10,12,13 early; join late on each in turn, fresh run per channel | 10048, 10045, 10042, 10042, 10051, 10050, 10047, 10050 |
| same set, no join | 10052 |

With additional instrumentation **inside the writer**, both control
headers (7 bytes each) and startups (6 each) were written, then channel
1's header (7) before any data. Each listed framed write completed locally.
This does not prove receipt. Even the full channel-1 control for this
experiment timed out, so the ladder does **not** isolate a failing packet.

| Prefix sent on channel 1 | Stream 2 write lengths | Close ms |
|---|---|---:|
| `90` | 10254 | 10052 |
| `90 92` | 10244, 7 | 10037 |
| `90 92 8a` | 10246, 7, 1719 | 10050 |
| `90 92 8a 8f` | 10250, 7, 1720, 3 | 10048 |
| full, all eight headers | 10261, 7, 1718, 3 | 10057 |
| idle, all eight headers | none | 10053 |

A paired repeat had the same control bytes, no deliberate delay and a
data-open timestamp 30 ms from control setup in both builds. The instrumented writer
reported app-4 then app-0 startup write completions, 10253, 7, 1719, 3
data bytes and 25 queued receive segments before close at 10111 ms.
The capture build logged startup enqueue order, not actual transmission
order, and got the 61 ms rejection with 7 segments. Wire scheduling
and exact QUIC packet counts were not measured. The timeout therefore
does not establish that the edge never read the data or why it closed.

**Limits of the result.** Changing the channel-0 framing width, adding
the tested wrapper, and opening the poll set did not produce application
data. None of these rows establishes a requirement for channel 1 beyond
the observed rejection. A separate offline check using a 510-byte
ticket matched the desktop image's two hash stages and the encoded
ticket bytes and self-check (`join-ticket-encryption.md` §6.5). The
`0x90` document's `__joinTicket` object is not the raw ticket string.
The desktop key builder used image globals and a constant tail, not
per-join inputs (§6.4; 0x105aa1439, 0x105aa1499–0x105aa14ac,
0x1057c4007–0x1057c4017). This neither verifies the entire `0x8A`
against a native session nor identifies the rejected hash.

### 8.8 Live run with the official `0x92` nonce (2026-12-13)

The baseline rows above sent the place id in `0x92`. The desktop writer is
`0x1057c772e`: it draws one 32-bit random word and writes
`(random32 << 32) | (random32 ^ 0xB04E784F)` as a zigzag varint. The build
word `0xB04E784F` is the XOR of `mix(0x0867D029)` and the low 16 bits of
`mix(0xEAFBDF7F) | 0xF7B30000`; the mixer `0x105aa0dc9` was executed from a
relocated image to obtain it. The live client now sends that shape
(`join-ticket-encryption.md` §10 Q7).

One fresh join (place 920587237, RtcIo edge, keep-join-token, 3 s window)
produced this sequence. Times are milliseconds from the first RUPP datagram;
lengths are application/QUIC payload lengths, never contents.

| t (ms) | Direction | Observation |
|---:|---|---|
| 2 | client | RUPP-wrapped QUIC Initial |
| 21 | server | Retry |
| 40 | client | post-Retry Initial |
| 41 | client | TLS 1.3 completes; ALPN `rbx-rtcio`; exporter keys |
| 42–64 | client | control streams and reliable channel open; `0x90`, `0x92`, `0x8A`, `0x8F` sent in the corrected shape |
| 59 | server | 520-byte and 74-byte 1-RTT application packets |
| 64 | client | queued join packets drain (several 1,231-byte writes at the path MTU) |
| 83 | server | 73-byte and 65-byte 1-RTT packets |
| 84 | server | session event `Rejected { code: 257, reason: BadHash, kick_message: None }`, then `Disconnected` |

`257` is the `ConnectionError.DisconnectBadhash` code in §8.7. No feature
reply, globals, schema, join data or kick text was delivered. The nonce
change did not remove the rejection. Packet sizes and arrival times do not
identify the contents of the earlier packets or the rejected field.

### 8.9 `0x90`/`0x92`/`0x8A` field provenance audit (2026-12-13)

This revision audits every computed value on the join path and classifies it as
verified against the image, copied from the join script, or synthesised by
rustblox. The static key tables and the live writer agree on this set.

**`0x90` document keys (HIGH for the key names, MED for types).** The writer
serializes a join-data object whose keys come from three sources:

| Source | Keys |
|---|---|
| Join script / `SerializedClientFields` | `PlaceId`, `GameId`, `UserId`, `UserName`, `DisplayName`, `MembershipType`, `AccountAge`, `CharacterAppearanceId`, `UniverseId`, `SessionId`, `RandomSeed1`, `ClientPublicKeyData`, `EphemeralEarlyPubKey`, `RccVersion`, `PlaceVersion`, `APIsecurityToken`, `GameChatType`, `WhoCanWhisperChatWithMeInExperiences`, `MatchmakingAttributes`, `PartyId`, `FollowUserId`, `UgcLocale`, `PrivateServerID`, `PrivateServerOwnerID`, `CountryCode`, `AlternateName`, `HasVerifiedBadge`, `VerifiedAMP`, `SuperSafeChat`, `TextChatRestrictionStatus`, `VoiceMutingPlatformType`, `ClientDeviceRamMegabytes`, `PlatformName`, `OsPlatform`, `OsPlatformName`, `Locale2IdRef`, `Locale2Info`, `VrDevice` |
| Client-generated transport/session data | `ClientVersion` (build constant `0.750.0.7502041`, `0x106cc00b4`), `Platform`, `ProductName`, `joinData` query, `RawJoinData`, `ClientJoinData`, `GameJoinContext`, `UserAgentStr`, `ClientRobloxVersion`, `ClientEngineVersion`, `ClientRobloxChannel`, `UdmuxToken`, `DebugGameId`, `Rm3Tier0CadenceSeconds` |
| Ticket echo | `__joinTicket` (the whole `joinTicket` object, `0x106d28c5a`) |

The key tables are at `0x1069a7d90`–`0x1069a7eb0` (join-script parser) and
`0x106ccc7a2`–`0x106cccac5` (`Players.cpp` client-join-data builder); the
`ClientJoinData`/`RawJoinData`/`GameJoinContext` keys are added by the
PlayerConfigurer at `0x1058b1e00`–`0x1058b2200`. **No key in this set carries
a P-256 point.** The only key-sized values are `ClientPublicKeyData` (a JSON
document carrying the 32-byte X25519 `RakNetEarlyPublicKey`),
`EphemeralEarlyPubKey` (32-byte X25519), `RandomSeed1` (64 bytes) and the
`UdmuxToken`/`TokenValue`/`NetStackTokenValue` opaque tokens; none is derived
from a P-256 pair.

**`0x8A` fields (HIGH; builder `0x1057c3ef4`).** `UserId` from `[peer+0x200]`,
`ClientTicket` from `[peer+0x208]`, protocol version from `[peer+0x138]`, the
58-byte `security_key` build constant (`0x105aa12dc`), the platform and
product varstrings, the two ticket-hash varuints (`XXH32(ticket, seed 1)` and the
build mixer), an **empty** `crypto_hash` varstring, `SessionId` from
`[peer+0xef8]`, and the `0xC001CAFE` marker. `[peer+0xef8]` is the merge
target of the decrypted server fields (`join-ticket-encryption.md` §4.6), so a
successful open replaces the join script's 1.1 KB `SessionId` JSON with the
server-supplied value; without the open the join-script value is what the
current client sends.

**`0x92` nonce (HIGH; builder `0x1057c772e`).** One fresh random 32-bit word,
written as `(r << 32) | (r ^ 0xB04E784F)` in a zigzag varint. The build word is
derived from the mixer at `0x105aa0dc9`; the generator is `0x102e1aa90`. rustblox
previously wrote the place id, which was synthesised; it now writes the
official shape.

**Limit of this audit.** These are candidate field sources, not a comparison
against a successful macOS game session. The presence of ticket processing
in an image that also contains server code does not establish that the
outbound game client runs it. In particular, the role of the session ID in
the rejection is OPEN.

### 8.10 Live retry after the key-publication test (2026-12-13)

Two fresh live RtcIo joins (place 920587237, current shared tree, zero render
frames) were made after the join-ticket probing in
`join-ticket-encryption.md` §5.8. Both ended differently from §8.8:

| t (ms) | Direction | Observation |
|---:|---|---|
| 0–~100 | client | RUPP, QUIC/TLS `rbx-rtcio`, control startup, `0x90`, `0x92`, `0x8A`, `0x8F` sent exactly as in §8.8 (`session_id_len` 1100–1102, fresh `0x92` nonce) |
| — | server | no 1-RTT application packet, no `0x93`/`0x81`/`0x97`, no close frame |
| ~30,000 | client | `Disconnected(Local { reason: Some(520) })` |

`520` is `JoinRejection::Timeout` (`0x0208`), the client's own deadline.
No peer close was observed. Neither run delivered join data, schema or
globals. This is not a second observation of the peer rejection in §8.8.
Rate limiting is one hypothesis; the available evidence does not distinguish
it from loss, receive-side issues or a peer waiting for more data.

### 8.11 The two close shapes and the send-pacing limit (2026-12-13)

An instrumented client that prints quinn's own `ConnectionError` separates two
closes that both looked like "the server dropped us":

| Shape | Wire | Meaning |
|---|---|---|
| `APPLICATION_CLOSE` `0x10100000101` plus the control close `01 08 00 00 01 01 00 00 01 01` on app-4 `ctrl` | domain `0x101`, reason-word `0x101` | `ConnectionError` 257, `DisconnectBadhash`. Arrives ~10 ms after the **last** datagram of the join burst, only when the whole burst was delivered (the server acked packets 5..=15) |
| bare `APPLICATION_CLOSE` code `0` , empty reason | no control close | The server's join deadline firing at 10.0–10.3 s because the join message never completed; it carries no domain, so a status mapping that only looks at stream closes reports `Remote { reason: None }` |

Rejection requires the complete `0x8A`. `0x90` and `0x92` never draw it, and
whenever the tail of the burst is lost the connection simply idles to the 10 s
deadline. The stalls before this measurement were a client bug, not a server
behaviour: **quinn 0.11 does not pace sends**, so our eleven datagrams left
back to back and the edge's per-flow queue dropped the tail, which quinn then
never retransmitted (loss detection needs a later packet's ack, and PTO only
sends PING). Measured per-flow burst limits on this edge: 4–11 datagrams,
varying per connection and cooldown.

`rbx-rtcio` now paces reliable writes (32 KB/s base, doubling every 4 KB, 4 MB/s
cap, `RUSTBLOX_RTCIO_PACE_BPS` override) and reports both close shapes through
`RUSTBLOX_RTCIO_IO_LOG=1`.

BadHash still stands with the image-derived hash pair (`mix32(XXH32(ticket))`),
and a `raw` hash with complete delivery drew silence rather than a join. The
RCC advertises `RccVersion` `0.750.0.7502040` while the pinned client is
`0.750.0.7502041`; the 58-byte security key and the hash mixer are build
constants, so that one-build skew is an open candidate, as is the server
cross-checking the ticket `SessionId` (`join-ticket-encryption.md` §10 Q1).

### 8.12 The probe switches do reach the wire; the ticket echo drives the outcome

**Correction.** An earlier version of this section claimed the matrix switches
never reached the transport. That was wrong: it compared a retry's log line
with the previous attempt's frame. Re-measured with the same run printing both
sides, the values agree:

| `RUSTBLOX_MATRIX_JOINTICKET` | `client_info.document_len()` | `ClientInfo::encode` | frame written |
|---|---:|---:|---:|
| default | 10,091 | 10,091 | 10,095 |
| `omit` | 2,660 | 2,660 | 2,664 |

Wire sizes of the four join messages, measured at the reliable channel:
`0x90` 10,095, `0x92` 10, `0x8A` 1,706, `0x8F` 2. All four are **fully
written** by 0.86 s from process start — the 10 KB document takes 211 ms at the
pacer's rate — so nothing is stalled in flow control or dropped by the pacer.

What the variants do, with the echo's content as the only change:

| Echo in `__joinTicket` | Outcome |
|---|---|
| omitted, or `{}` | `BadHash` rejection **1.5 s** after connect |
| `SerializedClientFields` only | join deadline close at 10.6 s, `reason: None` |
| `EncryptedServerFields` only | join deadline close at 10.6 s, `reason: None` |
| the full object (default) | join deadline close at 10.6 s, `reason: None` |

Two conclusions. First, our framing and parsing are sound: the server reads the
`0x90` well enough to reject it on the missing ticket input within 1.5 s.
Second, **any** echo that carries ticket material moves the server from the
fast rejection to a 10.6 s wait, whether it carries the serialized fields, the
encrypted fields, or both. So the server consumes the echo and then waits for
something our client does not send; the wait is not a missing-ticket failure.

### 8.13 The verdict depends on the server instance, not the document size

**Correction of an earlier reading.** Sizes 2.6–10 KB were first compared
across *different* matchmade servers and appeared to show a 4 KB threshold.
Pinning the server with `--job <id>` removes the variance: on one instance both
the 10 KB default document and the 3.8 KB merged document are answered with
`BadHash` in **1.13–1.18 s**, every time. Meanwhile unpinned joins land on
instances that answer, and on instances that stay silent to the 10.6 s
deadline. The size difference was confounded with instance selection.

`--job` is therefore mandatory for join experiments; a matchmade join is a coin
flip between two verdicts and explains the contradictory results in §8.8–§8.12.

With the pinned instance the loop is 1.2 s per attempt, and these all remain
rejected: `HASH=default`, `HASH=seed`, `HASH=seedraw`, `JOINTICKET=merge`,
`ORDER=spawn-first`, `PLATFORM=Windows`, `PLATFORM=android`,
`CLIENT_VERSION=rcc`. `HASH=raw` produced no verdict inside 10 s on the same
instance, the only variant that did not report `BadHash`.

Also negative, from the official Android client's live memory: the 40-byte
ASCII base of our 58-byte `security_key` does **not** occur anywhere in that
process, so the key is build/platform-specific rather than universal. Our
client advertises `Windows`/`Client` and sends the desktop key, which is at
least self-consistent.

That reframes the next step: find what the server waits for *after* a
well-formed echo. Candidates are an item-envelope response, a second message on
the control channel, or a value it expects inside the echoed fields.

### 8.14 The official Android client's join, observed in-process (2026-12-13)

Source: the official Android client build `2.748.0.1527` (`libroblox.so`
byte-identical to the analysed image) running under Cordial, joining place
1818 successfully. Two instruments, both in our own preload library:
`memcpy` sources matching a framed join message, and the stream data passed
to the image's `ngtcp2_conn_writev_stream_versioned` (`0x277c8c0`; ngtcp2
identified by its own diagnostic strings). Contents are recorded here only as
layouts and per-build constants; session values (ticket, tokens, seeds) are
never kept.

**Streams.** Every client stream is *unidirectional* (`stream_id % 4 == 2`).
In send order: headers for replication channels 0, 1, 2, 4, 7, 8, 9, 10, 12,
13; the app-4 and app-0 `ctrl` headers; both startups; then on `ctrl` the
unreliable-channel announcements `02 04 00000003 00000002`,
`02 00 00000001 0000000a`, `02 04 00000005 00000004`,
`02 04 00000006 00000006`, `02 04 0000000b 00000008`. The edge opens the same
ten reliable channels and announces its own unreliable channels 3, 5, 6, 11.
HIGH.

**Framing.** Data messages use the four-byte size prefix (`80 00 xx xx`)
whatever their length, like control messages. HIGH.

**Join messages, all on channel 1, in order** (HIGH):

| Id | Layout |
|---|---|
| `A8` | `A8`, the client ticket's last `;` field as one byte (18), then the base64-decoded third and fourth ticket fields (33 and 66 bytes), each behind a one-byte length. Builder `0x60f8281`; the fields are split from the ticket at `0x60fb1c0`. Sent only when the ticket has that shape. |
| `90` | `90 01`, protocol word `u32` LE (36), capability bytes `03 0E`, `u16` LE count and one-byte-length names of 54 synchronised flags, the JSON document as a varstring, then seven constant `u32` LE words `6FC03110 6FC03110 7350D184 941B7236 6FC03110 7B7B1A25 0E3C475F`. Builder `0x60f394e`. |
| `92` | the nonce varint |
| `8A` | the current layout with platform `Android`, product `?`, the 74-byte key `2e427f51…739404.` and the ticket-hash pair from the Android mixer (C word `0x71375635`, path selected by `C * 0x7DF4BBB0`). Builder at `0x60f42a0`. |
| `8F` | `8F 00` (empty spawn name) |
| `9B` | the challenge answer, eight bytes after the id, sent after the server's challenge |

**The `0x90` document** carries 24 join-script fields unchanged
(`APIsecurityToken`, `AccountAge`, `AgeChecked` as a decimal string,
`CharacterAppearance`, `DisplayName`, `DomainUserId`, `FollowUserId`,
`GameChatType`, `HasRobloxSubscription`, `HasVerifiedBadge`,
`MatchmakingAttributes`, `MembershipType`, `PartyId`, `PrivateServerID`,
`PrivateServerOwnerID`, `RandomSeed1`, `Rm3Tier0CadenceSeconds`,
`ServerClaimedTime`, `SuperSafeChat`, `UserId`, `UserIdMode`, `UserName`,
`VerifiedAMP`, `WhoCanWhisperChatWithMeInExperiences`), device/client facts
(`ClientRobloxVersion`, `OsPlatform`, `UserAgentStr`, locale fields, …), the
Game Join `joinTicket` object serialized as a JSON **string** under
`__joinTicket`, and four `rbx1<16 hex>` keys with base64 values whose names
change per session and do not occur in the image. It carries no place id,
session id, platform or product. HIGH for the key set; the `rbx1` values'
origin is OPEN.

**Server reply.** With this join the edge opens its channels and answers on
channel 1 with `0x93` in a little-endian layout: `93`, flags byte, `u16` LE
entry count, then name and value each behind a `u16` LE length. HIGH (two
live replies decoded completely).

**Client bug found on the way.** `rbx-rtcio`'s socket wrapper did not report
the inner socket's GRO segment count, so quinn sized its receive buffer for
one datagram (1,472 bytes) while the kernel still coalesced two. The second
datagram was cut short and failed authentication, every time the edge sent a
full-size packet followed by a small one — exactly the tail of `0x93`. With
the count delegated, `0x93` arrives intact. HIGH.

**The edge closes after `0x93` with `262`.** A 2026-12-13 live probe with the
corrected transport (below) reaches the `0x93` and nothing else: that server
uni stream carries exactly one framed message (`80 00 08 25` + 2085 bytes,
ending at the last byte of the stream), so the server sends **no** challenge
bytes, then resets the stream and closes with domain `0x100`, reason `0x106`
(`262`, `DisconnectSendPacketError`). Of the official client's post-`0x93`
traffic (`0x92`, `0x8A`, `0x8F`, then the `0x9B` answer) only the `0x93`
arrives, so the server's *next* send (the `0x9B` challenge, which the official
receives immediately after the `0x93`) is where RCC fails. The same close
appears with `0x92` omitted, with `0x8F` omitted and with four captured `rbx1`
attestation keys replayed, so none of those messages is the trigger. HIGH for
the observation, OPEN for the cause.

**`0x9B` wire layout is little-endian (HIGH, two captured pairs).** The server
message is `9b`, `u32` LE first word, `u32` LE challenge id, `u32` LE program
length and the program; `1 + 4 + 4 + 4 + length` equals the captured message
size exactly, so there is no trailing signature. Captured: first word
`0x40B07E1F`, id `0xD02C37C4`, 2026-byte program; first word `0x24816132`, id
`0x93C9AC09`, 2026-byte program. The client's answer is nine bytes, `9b`, the
same `u32` LE challenge id, and one `u32` LE answer (`9b c4372cd0 982a816e`
answered the first pair). The program bytes themselves are not yet captured
intact — the `memcpy` probe sees the message in chunks with unrelated
allocations interleaved (`join-security.md` §4.1), so the answer function is
untested rather than ruled out.

**Token and port for the RbxTransport join (HIGH, live).** The edge routes
kind-`0x02` datagrams on the **`NetStackTokenValue`**, not `TokenValue`, and
RUPP TLV2 must name the **`NetStackPort`** — the port dialled, which the
official client also writes in its own header. With `TokenValue` in the header
the edge stops answering as soon as adoption starts; with the NetStack pair it
answers the full join. Kind-`0x01` is forwarded for only the first handful of
datagrams (roughly a dozen): a run that keeps it keeps working for ~1 s and
then loses every acknowledgement, so the default policy adopts the server's
token from its first non-Retry datagram.

**Join tickets are single-use.** An authentic burst captured from the official
client and replayed byte-for-byte over rustblox's transport is answered with
`0x101/0x101` (`BadHash`), because the official client had already consumed
that ticket. Content differences cannot be probed this way.

**Still open.** Why RCC abandons its own `0x9B` write, and what the answer
function is. Some joins are never answered at all (code-0 close at 10 s) on
instances that answer others; that cause is likewise OPEN.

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

The first framed message on that stream is `80 00 00 02 00 00`. App 0
has the corresponding startup with `00` replacing `04` in its header.

The first reliable channel requested is channel 0. Its **new stream** starts
with `06 01 04 00 00 00 00`: size 6, reliable descriptor tag 1, app 4,
channel 0 (big-endian). There is no additional opening write to `ctrl`
and no `01 08` acknowledgement to await. Messages on the new stream carry
a size prefix and the complete packet. A separate unreliable announcement
would be `80 00 00 0a 02 04 <channelId u32be> <wireId u32be>` on `ctrl`.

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
- [ ] Write `80 00 00 02 00 00` immediately on each client control stream.
      After both peer headers and startups open app 4 channel 1 with
      `06 01 04 00 00 00 01` on its own bi stream. Do not send the
      descriptor again on `ctrl`. Accept all 14 channels (`0..=13`).
- [ ] Use §4 framing; accept all four widths. The §8.7 join used shortest
      data prefixes and no item wrapper. `0x8A` travels inside TLS without
      the RakNet body seal (`join-ticket-encryption.md` §6.2).
- [ ] Interpret `01 08` on control as close, not acknowledgement. Only
      unreliable channels have a separate announcement (§5).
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
| 0x329812c | reliable stream header writer: 1-byte size prefix + `OpenReliableChannelControl` |
| 0x3298d60 | `OpenReliableChannelControl` serialiser (`01 app cid`) |
| 0x3298e14 | `OpenUnreliableChannelControl` serialiser (`02 app cid wid`) |
| 0x3298ee8 | `OpenUnreliableChannelControl` parser and validators |
| 0x329830a | application close serializer `01 08 <domain> <reason>` |
| 0x3298524 | startup serializer `00 00` |
| 0x3283d76 | four-byte stream message length marker |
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

1. Which channel carries the official client's first game packet. The
   two-channel readiness notification alone does not establish this (§16.1).
2. Which validation causes the server's `DisconnectBadhash` (§8.7).
3. Which disconnect reason values are used for each application close
   condition (the encoding itself is resolved in §5).
4. The consumer, if any, of `QuicSessionCrypto` on the native `rbx-rtcio`
   path: the class is installed with AES-256-GCM but no seal/open call site
   was found in the stream framing code.
5. Unreliable-channel DATAGRAM prefix and how `wireId` is encoded on the
   datagram (see `quic-transport.md` §6.3).
6. Why some rows close at ≈10 s with code 0 while others receive an
   explicit rejection. The idle control alone cannot distinguish a join
   deadline from other causes. §8.14 narrows the rejection: with the
   Android join shape, `BadHash` stops and the edge answers with `0x93`.
7. Whether 0.750 wraps app-4 items in a `MegaReplicator` envelope.
   The channel-0 prefix test in §8.6 is not decisive.

## 16. macOS transport behaviour

Source: `RobloxPlayer` 0.750.0.7502041, Mach-O x86_64. Addresses below
are unslid virtual addresses in that image, not offsets in the Android build.
Evidence is from Biara call and data references, including references to
diagnostics and the application name table. **HIGH** means the distinction is
explicit in the image; **MED** means a supported behaviour inferred from
related diagnostics and call sites. Neither implies a particular feature flag
is enabled or a branch ran in a live session. No macOS packet capture was used.

### 16.1 Which client is this?

**HIGH.** The macOS application table at `0x1074e0950`, referenced at
`0x1030ef47e`, `0x1030f213c` and `0x1030f22cb`, agrees with §6 on all nine
entries, including control (0), replication (4) and the separate dummy service
(6). The strings adjacent to the control name are *not* the enum in order:
looking only there misses replication and security. A name in the table
does not establish that the application is active.

**HIGH.** The network client distinguishes transport selection, connection
creation, channel availability and failure to open a send channel. The
client connection site `0x1057bf256` refers through `0x104d8eca2` to the
connection start at `0x104dc634c`, which references the channel opening
operation at `0x104dc6170`. `0x104dc5a4c` and `0x104dc5c4e` distinguish a
send attempted before channel readiness. This is separate from the server
acceptance site `0x105972290` and dummy client sites `0x1057c0f56` and
`0x1057c1192`.

**MED.** A separate client interface supports buffering a message before
channel open (`0x105a67964`), flushing pending messages on receive-channel
availability (`0x105a687d4`, `0x105a69bec`), and reporting readiness of a
pair of channels (`0x105a6901e`). A receive-open event can occur during the
connection wait (`0x105a689b6`) or in ordinary event handling
(`0x105a67a66`). Both flush sites refer to the same send operation as an
immediate send. **No direct link from the replication start above to this
two-channel policy was established.** It is not evidence that every game
waits for two replies, that opening a channel admits a player, or that a
particular channel carries the first game message.

**HIGH for supported outcomes, OPEN for live policy.** Diagnostics distinguish
fallback in both directions between RakNet and RbxTransport, success on the
second transport, failure of both, and fallback unavailable. They retain the
original failure separately from the later result (`0x1057c497a`,
`0x1057c5004`, `0x1057c8574`, `0x1057c92a0`). Selection can also end with
no transport (`0x1057bef13`). These are not evidence of automatic retries
after an application rejection.

### 16.2 What an acknowledgement means

The macOS event catalogue (`0x10312c13a`) distinguishes handshake, stream
acceptance, application control, flow control, acknowledgement, loss, stream
close, application finish and connection close. These are local observations,
not a list of messages to expect in a packet dump. §2 describes the handshake
notification. In particular, keep the following observations separate:

| Observation | What it establishes | macOS evidence |
|---|---|---|
| Acknowledged stream range | Transport progress for bytes at a stream offset, not application consumption | `0x103104802` (HIGH) |
| Return data on a locally opened stream | The receive path recognises this as a channel acknowledgement; not every inbound stream is a reply of this kind | `0x1031062c8` (HIGH) |
| Receive-channel open | A channel is available to the receiving side; this is also a client event, not proof of game acceptance | `0x105a689b6`, `0x105a67a66` (HIGH) |
| Fragment or send completion | Per-fragment and per-send accounting are distinct. An unknown fragment, unknown send and a full completion queue have different diagnostics | `0x103166422`, `0x103107fd8` (HIGH) |

In §8.7 the peer startup arrived on peer-created streams. That observation
does not contradict the separate return-data case. Neither a stream ACK nor
an application startup indicates that a world snapshot was delivered.

### 16.3 Reliable streams and receive pressure

* **HIGH:** accepting a stream is distinct from identifying a channel. A
  receive can end with an incomplete header, a newly opened channel or a
  graceful end (`0x10310371e`, `0x1031062c8`). A partial header is not by
  itself a parse error. An unrecognised header, an out-of-range channel,
  and a duplicate receive channel are distinct (`0x1031069a2`, `0x103107558`).
* **HIGH:** send and receive registrations are directional. Duplicate opens
  are distinguished per direction (`0x1030ff5c6`); opening on a failed
  connection and failure of a deferred open also have distinct diagnostics
  (`0x103111dda`, `0x103108ee4`). Send and receive close have independent
  reasons (`0x1031018a4`, `0x103101dca`).
* **MED:** the stream payload path distinguishes a full receive queue from a
  stream parse failure (`0x103105aee`). A resume attempt can find the
  channel still blocked (`0x1031057a6`, which references the same payload
  handler). Do not count this as an unreliable packet drop. The receive
  interface distinguishes an unknown channel from an empty queue, and
  supports bounded reads with remaining-byte accounting (`0x1030ef81a`,
  `0x1030effb4`).
* **MED:** scheduling tracks priority, rescheduling and per-channel flow
  window offsets (`0x10316011e`, `0x103160700`, `0x10316269e`,
  `0x103162756`). These observations do not specify priority weights,
  fairness, queue sizes or the actual window negotiated by a peer.

### 16.4 Unreliable delivery and reassembly

**HIGH.** An application channel and its datagram routing ID are not
interchangeable. Both the application-level announcement handler
(`0x1030f2f82`) and the compatibility control handler (`0x10310279c`)
reference the same receive-registration checks (`0x1031021a0`). An
application mismatch, an invalid channel, an already-open channel and
reuse of an occupied routing ID are distinct failures. An announcement
that cannot be sent has a send-channel close path (`0x1030eec0c`).
This corroborates the *semantics* of §5, not a byte-for-byte comparison
of the macOS and Android encodings.

**HIGH.** One datagram is not necessarily one application message.
`0x103107872` distinguishes a malformed header, unknown routing ID,
uninitialised receive channel and delivery error. It references the
reassembly path at `0x1031651a8`, which distinguishes expired fragments,
invalid fragments and failed reconstruction. The reassembly byte budget
can discard a fragment (`0x103164fac`); duplicate fragment IDs are
recognised (`0x103166122`). Fragment acknowledgement tracking does not
by itself prove retransmission or ordered delivery. The exact prefix,
expiry interval and budget on a live session remain OPEN.

**HIGH for distinct outcomes.** A full unreliable receive queue can drop
one datagram. A separate aggregate receive limit accounts for both items
and bytes across the connection and can abort it (`0x1030f1678`). A
receive-channel count limit (`0x103160c0e`) is a third constraint. These
are different failure scopes, not one generic packet-loss counter.

### 16.5 Timers, paths and termination

| Condition | Supported outcome (MED unless noted) | macOS evidence |
|---|---|---|
| Temporary address lookup failure | Distinguished from name not found; retry with delay is supported | `0x102bf8668` |
| Socket buffer request fails | OS defaults can remain in use | `0x103187b2c`, `0x1031980e8` |
| Socket cannot support path MTU discovery | A client path can disable discovery and limit payload size | `0x103187b2c`, `0x1031980e8` |
| Oversized pending datagram | A datagram can be discarded without a stream-level success | `0x1031827c4` |
| Path MTU exceeded or transient send failure | Connection can stay open; a transient failure can be followed by idle expiry rather than immediate close | `0x103199b2c` |
| Candidate path incompatible with current socket resources, event loop or MTU discovery | Migration can be declined while the original path remains in use | `0x10318864e`, `0x103188e00` |
| Connection timer expiry | Handshake timeout and idle expiry are distinct (HIGH) | `0x103183714` |
| Channel has no application subscriber | A channel-only close is distinguished from a receive-initialisation failure that closes the connection | `0x1031069a2` |
| Stream reset, stream close, stateless reset or connection close | Distinct notifications (HIGH); stream close alone does not establish connection close | `0x1031858d6`, `0x1031041d6`, `0x103186444`, `0x103103df0` |
| Close completion | Synchronous, asynchronous, already closed and missing-reason cases exist; a missing reason is not a successful join | `0x1030fbf88`, `0x103110d1a`, `0x103111270`, `0x103103468`, `0x1030fbb60` |

### 16.6 What can be measured

**HIGH for available distinctions, not reporting cadence.** The transport
reports separate timestamps for first queued send and receive, counts and
bytes by priority, flow-control rejection versus messages larger than a
window, split versus unsplit messages, resend backlog, ignored receive
bytes, bytes in flight, smoothed RTT, RTT variation and packet loss
(`0x102be9e96`). The network bandwidth report separately accounts for
wire, payload, resent and ignored bytes (`0x10593a49e`). Receive-thread
overload has separate CPU and arrival-rate indicators (`0x102bf3440`).
Time since any received packet and time since the last *valid* received
packet are different measurements (`0x102be463f`, `0x102be5c56`).

Consequently UDP volume cannot measure replicated world size, and a quiet
application does not establish that the socket received nothing. The
explicit peer close in §8.7 and the local deadline in §8.10 are different
observations. Neither identifies a failing validation field, proves rate
limiting, or establishes a requirement for a client-held server decryption
key.
