# Roblox transport and session framing

> **Status: target spec.** This is the transport `rbx-net` implements. The
> replication layer that rides on top is specified separately in
> `docs/spec/net-application-roblox.md`; this document stops at the
> application-message envelope and the compression container.
>
> The document is a black-box specification. It contains no decompiled or
> disassembled code, no pseudocode derived from client binaries, and no source
> copied from an existing implementation. Every field layout is labelled with
> a confidence. Where public sources disagree, the disagreement is recorded in
> the open questions instead of being resolved by guessing.

## 1. Scope

This spec covers:

- the UDP datagram format used by Roblox, including the offline handshake
  packets, connection setup, keepalives and MTU discovery;
- the RakNet reliability layer: datagram and frame headers, reliability
  classes, ordering channels, split packets, ACK/NACK records, retransmission
  timers and windows;
- Roblox's changes to stock RakNet: the message IDs it renumbers, the message
  IDs it reserves for its own traffic, the timestamp wrapper, the extra
  handshake fields, the capability bitmap and the MTU/clock probe messages;
- the session layer: pre-join pings, the join request carrying an opaque
  ticket, client/server version fields, the server-assigned session identity,
  the wire-level authentication carriage, the server rejection paths, and the
  sequence that ends at initial replication;
- the compressed application frame: the `0x83` container and its sub-message
  dispatch table, the compressed batch (`0x16`), the join/schema frame
  (`0x97`), the LZ4 wrapper (`0xA9`), length fields, chunk boundaries and
  size limits;
- every Roblox message ID and `0x83` sub-message ID that could be sourced,
  with direction, body summary and confidence.

Out of scope:

- credential entry, account creation, cookie handling, ticket acquisition,
  ticket *issuance*, and the `0x9B` Luau challenge solver or any other
  anti-bot/anti-cheat decision. Those belong to a separate authentication
  spec. This spec covers the wire only: where the opaque ticket travels, how
  it is length-bounded, which version fields surround it, and which rejection
  messages the server can send. Rustblox never acquires a Roblox ticket and
  never validates one against Roblox;
- the RUPP edge envelope and Roblox's live-service encryption/sealing. Live
  Roblox traffic wraps RakNet datagrams in a RUPP header and seals application
  payloads; both are infrastructure-specific and are only named here so a
  reader does not mistake a capture of them for plain RakNet;
- the QUIC/RbxTransport path. It is a separate transport and is disabled by
  default in current Roblox deployments; this spec is the RakNet path;
- replication semantics, property encoding, instance lifecycle and remote
  event bodies. Those belong to `net-application-roblox.md`;
- congestion-control tuning beyond an implementable default.

### 1.1 Compatibility target

Rustblox peers implement this spec against each other. The wire shapes target
the forms a live Roblox service uses, so that a future compatible peer can
interoperate, but rustblox's own boundary forbids connecting to Roblox's live
infrastructure: no ticket acquisition, no authentication against Roblox, no
live-service connection. Where a real Roblox peer is involved, the boundary
stops at the join ticket and the session encryption. The join ticket is
supplied to the transport by its caller, as an opaque byte string. A rustblox
server accepts an opaque ticket blob from a rustblox client and does not
contact Roblox services. Credential entry, account creation, cookie handling,
ticket issuance and anti-bot challenge solving are a separate authentication
spec.

Observation basis: no local Roblox client was run for this document. The
Roblox-specific claims come from public dissector write-ups, public client
logs, public security write-ups and public capture-based documentation. That
is why current-profile claims carry LOW/MED confidence and why section 12
lists candidates rather than assuming a single current build.

Two wire profiles are defined:

- **Legacy profile** — the RakNet generation documented by the 2019-2020
  community dissectors: offline handshake IDs `0x05`/`0x06`/`0x07`/`0x08`,
  application IDs `0x81`-`0x98`, and the older `0x83` sub-message set.
- **Current profile** — the generation observed in 2025-2026 traffic: the
  offline handshake uses `0x7B`/`0x7E`/`0x78`/`0x7D`, the join handshake uses
  the JSON-form client-info message, and the compressed batch (`0x16`) and
  LZ4 wrapper (`0xA9`) appear.

Implementations MUST accept the legacy and current offline IDs on receive.
They SHOULD send the current profile by default, with the legacy IDs available
as a configuration switch for testing against older captures. The application
ID space is shared by both profiles; the differences are noted per message.

## 2. Sources and confidence

### 2.1 Source table

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | [RakNet protocol documentation](https://github.com/vp817/RakNetProtocolDoc) | Offline packet layouts, frame headers, reliability classes, ACK/NACK range encoding, retransmission timer formula, receive window, ordering-channel rules, MTU probing |
| S2 | [Bedrock Wiki: RakNet Protocol](https://wiki.bedrock.dev/servers/raknet) | Offline handshake sequence and field order, MTU padding, connected ping/pong |
| S3 | [Minecraft Wiki: RakNet](https://minecraft.wiki/w/RakNet) | Offline packet tables, frame-set packet layout, reliability table, ACK/NACK record layout |
| S4 | [RakNet manual: reliability types](https://github.com/facebookarchive/RakNet/blob/master/Help/reliabilitytypes.html) | Reliability semantics, ordered/sequenced behaviour, receipt modes |
| S5 | [RakNet manual: connecting](https://github.com/facebookarchive/RakNet/blob/master/Help/connecting.html) | Connection attempts, MTU probing with three sizes, connection password, timeout |
| S6 | [Anaminus/wireshark-roblox](https://github.com/Anaminus/wireshark-roblox) | Roblox UDP defaults, ACK/NACK IDs, `u24` little-endian record numbers, reserved/user ID boundary |
| S7 | [Arisstath/raknet-dissector wiki: packet types](https://github.com/Arisstath/raknet-dissector/wiki/Packet-types) | Roblox application IDs, directions, roles, join sequence, reliability of physics |
| S8 | [Gskartwii/roblox-dissector peer documentation](https://pkg.go.dev/github.com/Gskartwii/roblox-dissector/peer) | Field lists for application messages, ticket fields, `0x83` sub-message list, Zstd stream header, join-data chunk limit |
| S9 | [6E6B/raknet-decryption README](https://github.com/6E6B/raknet-decryption) | Current application ID list (`0x81`-`0x98`, `0x9B`, `0xA2`-`0xA4`, `0xA7`), `0x83` sub-message list incl. `0x16` |
| S10 | [Celery `rnet` documentation](https://celeryrblx.github.io/lua/rnet/) | Application ID table `0x81`-`0x97`, direction hints, capture behaviour |
| S11 | [Roblox Creator Hub: identify performance issues](https://create.roblox.com/docs/performance-optimization/identify) | Data-ping definition, "TCP-like retransmissions" wording, network vs data ping |
| S12 | [Roblox Creator Hub: client-server](https://create.roblox.com/docs/projects/client-server) | Replication, physics and chat are server-authoritative; physics ownership |
| S13 | [Roblox Creator Hub: `RemoteEvent`](https://create.roblox.com/docs/reference/engine/classes/RemoteEvent.md) and [`UnreliableRemoteEvent`](https://create.roblox.com/docs/reference/engine/classes/UnreliableRemoteEvent.md) | Reliable remote events vs unordered/unreliable variant |
| S14 | [rbx-dom: Roblox binary model format](https://dom.rojo.space/binary) | Compressed-block convention: zero compressed length means stored, Zstd magic `28 b5 2f fd` else LZ4 |
| S15 | [Boblox client-stack write-up](https://github.com/thetoaster97/Boblox-main) (`README.md`, `FINDINGS.md`) | Current 2025-2026 wire observations: renumbered handshake IDs, join order, `0x16`/`0x97`/`0xA9` layouts, ACK record tags, MTU pads, `0x51`-`0x56` usage. Community write-up; see 2.3 |
| S16 | [DevForum: Roblox RemoteEvents, instance and physics replication](https://devforum.roblox.com/t/in-depth-information-about-robloxs-remoteevents-instance-replication-and-physics-replication-w-sources/1847340) | Physics replication is unreliable/unordered at 20 Hz; remote events are reliable and ordered; head-of-line blocking |
| S17 | [DevForum: RakNet/RemoteFunction stall thread](https://devforum.roblox.com/t/raknetremotefunction-calls-failing-to-get-sentreturned-client-stops-replicating-to-the-server/4178856) | Client log counters for ping/pong and MTU ping/pong, selected MTU 1200, ack statistics |
| S18 | [DevForum: RCC packet-substitution report](https://devforum.roblox.com/t/unauthorized-game-editing-rcc-server-toctou-processes-arbitrary-client-substituted-packet-types-during-async-auth-kick-window/4986279) | `0xA7` has a `u16` count and carries shared-string/script hashes; asynchronous auth verdict and kick reason 257 (single public security write-up; wire-level claims only, low confidence) |

RakNet's own documentation and the public dissector write-ups are the
normative sources for the reliability layer. The Roblox-specific parts are
community observations; no claim about Roblox's current production protocol is
presented as frozen.

### 2.2 Confidence labels

| Label | Meaning |
|:-----:|:--------|
| **HIGH** | Confirmed by RakNet documentation and at least one independent public Roblox dissector, or by two independent public Roblox sources that agree on the wire layout |
| **MED** | Documented by one public dissector/write-up and consistent with the rest of the protocol; small details may drift between client versions |
| **LOW** | Single observation or an incomplete write-up; field order or meaning may be wrong or version-specific |
| **INF** | Inference from the stated rules, not directly observed. Always written as `[INFERENCE]` in prose |
| **OPEN** | Unknown; a candidate answer is listed in section 12 |

A layout marked **MED** is safe to implement defensively (decode, validate
lengths, fail closed), but an implementation that aims at byte-exact
interoperability must re-check it against the peer version it targets.

### 2.3 On S15

S15 is a public write-up from a client-stack research project. It mixes live
packet captures with its authors' binary analysis. This spec uses only its
wire-level observations, and only where they either match an independent
source or are needed for the current-profile additions (`0x7B`/`0x7E`/`0x78`/
`0x7D`, `0x16`, `0x97` outer form, `0xA9`). No disassembly, pseudocode or
implementation source from that project is reproduced. Claims taken only from
S15 are marked **LOW**. An implementation that must comply with the clean-room
policy should treat S15 as a lead to verify by black-box capture, not as
normative text.

S18 is a public security write-up that includes server-side analysis. This
spec uses only its prose wire claims: the `0xA7` count, the observation that a
join can be accepted before the authentication verdict, and kick reason 257.
No disassembly, code table or implementation detail from that report is
reproduced. The authentication flow itself remains out of scope; the transport
only defines carriage and rejection messages.

No local Roblox client was executed for this document. Black-box observation
of a live Roblox service was not attempted: the project boundary forbids
connecting to Roblox's live infrastructure, and no local client binary is
part of this repository.

## 3. Conventions

- **Datagram**: one UDP payload. RakNet treats each UDP payload as one
  datagram.
- **Frame** (or internal packet): one reliability-layer record inside a
  datagram. A datagram carries zero or more frames.
- **Message**: the bytes carried by one frame after reassembly. The first byte
  of a message is the message ID.
- **Chain**: the body of an `ID_DATA` (`0x83`) message, a sequence of typed
  sub-messages ended by sub-message ID `0x00`.
- **Legacy/current profile**: see 1.1.

Unless a field says otherwise, multi-byte integers are **big-endian**. Fields
that are explicitly little-endian say so. The `u24` type is a 24-bit unsigned
integer; on the wire in RakNet headers it is little-endian, while some
application fields use big-endian `u24`.

`LEB128` means an unsigned LEB128 varint (7 data bits per byte, low group
first, high bit means "more"). A zigzag varint stores a signed value as
`(value << 1) ^ (value >> 63)` before LEB128 encoding. A `varstring` is a
LEB128 byte length followed by that many bytes. An `u32string` is a 32-bit
length followed by bytes; the byte order is stated per field.

The **magic** is the 16-byte constant:

```
00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78
```

An **address** is:

- IPv4: `u8 version = 4`, then four address bytes stored bitwise-inverted
  relative to network order, then `u16` port big-endian. Total 7 bytes.
- IPv6: `u8 version = 6`, `u16` address family little-endian, `u16` port
  big-endian, `u32` flow info big-endian, 16 address bytes, `u32` scope id
  big-endian. Total 29 bytes.

The IPv4 inversion matters: `192.0.2.1` (`C0 00 02 01`) is transmitted as
`3F FF FD FE`. A decoder that reads the four bytes as an ordinary IPv4 address
will produce the wrong address.

## 4. Layering and session state

```
UDP payload
  └─ RakNet datagram (flags, sequence number, frames)
       └─ frame (reliability fields + payload bits)
            └─ message (message ID + body)
                 ├─ application message (0x81..0xA9)
                 ├─ timestamp wrapper (0x1B) around an application message
                 └─ ID_DATA (0x83) chain of sub-messages
```

The session state machine on each side:

| State | Entry | Accepts | Leaves on |
|:------|:------|:--------|:----------|
| `Disconnected` | start | offline ping, OCR1 | sending OCR1 → `Connecting`; receiving OCR1 → `Handshaking` |
| `Connecting` | OCR1 sent | Reply1, IncompatibleProtocol | Reply1 → send OCR2; timeout → retry or fail |
| `Handshaking` | OCR2 sent | Reply2 | Reply2 → `Connected` |
| `Connected` | Reply2 received | ConnectionRequest (server), ConnectionRequestAccepted (client) | accepted/new-incoming exchange → `JoinedTransport` |
| `JoinedTransport` | NewIncomingConnection sent/received | application messages, pings | join handshake completes → `Joining` |
| `Joining` | application join sequence | `0x90`, `0x92`, `0x8A`, `0x8F`, `0x93`, `0x9B`, `0x81`, `0x97`, `0x84`, `0x83` | first replication data → `Joined` |
| `Joined` | initial replication started | all application traffic | disconnect/kick → `Closing` |
| `Closing` | local close or `0x15` | nothing | `Disconnected` |

A rustblox implementation may collapse `JoinedTransport` and `Joining` into
one "application handshake" state, but it MUST enforce the packet ordering
rules in section 8.

## 5. Offline phase

Offline messages are UDP payloads whose byte 1 begins the 16-byte magic. They
are not framed by the reliability layer and carry no sequence number. The
first byte is the message ID. All offline messages are parsed as byte-aligned
fields (not bit-packed).

### 5.1 Message ID map

The stock RakNet IDs and the two Roblox generations:

| Current | Legacy | Name | Direction | Confidence |
|:-------:|:------:|:-----|:----------|:-----------|
| `0x01` | `0x01` | Unconnected Ping | C→S | HIGH |
| `0x02` | `0x02` | Unconnected Ping (open connections) | C→S | HIGH |
| `0x1C` | `0x1C` | Unconnected Pong | S→C | HIGH |
| `0x7B` | `0x05` | Open Connection Request 1 | C→S | MED |
| `0x7E` | `0x06` | Open Connection Reply 1 | S→C | MED |
| `0x78` | `0x07` | Open Connection Request 2 | C→S | MED |
| `0x7D` | `0x08` | Open Connection Reply 2 | S→C | MED |
| `0x09` | `0x09` | Connection Request | C→S | HIGH |
| `0x10` | `0x10` | Connection Request Accepted | S→C | HIGH |
| `0x13` | `0x13` | New Incoming Connection | C→S | HIGH |
| `0x15` | `0x15` | Disconnection Notification | both | HIGH |
| `0x11` | `0x11` | Connection Attempt Failed | S→C | HIGH |
| `0x12` | `0x12` | Already Connected | S→C | HIGH |
| `0x14` | `0x14` | No Free Incoming Connections | S→C | HIGH |
| `0x17` | `0x17` | Connection Banned | S→C | HIGH |
| `0x18` | `0x18` | Invalid Password | S→C | HIGH |
| `0x19` | `0x19` | Incompatible Protocol Version | S→C | HIGH |
| `0x00` | `0x00` | Connected Ping | both | HIGH |
| `0x03` | `0x03` | Connected Pong | both | HIGH |
| `0x51` | — | MTU/clock probe 1 | both | LOW |
| `0x52` | — | MTU/clock probe 2 | both | LOW |
| `0x53` | — | MTU/clock probe 3 | both | LOW |
| `0x54` | — | MTU/clock reply 1 | both | LOW |
| `0x55` | — | MTU/clock reply 2 | both | LOW |
| `0x56` | — | MTU/clock reply 3 | both | LOW |

The renumbering is a Roblox change, not a stock RakNet feature. `0x05`-`0x08`
are the stock IDs; the current Roblox build instead uses IDs in the stock
"reserved/user" range. A receiver MUST accept both forms when it is configured
for dual-profile operation; a sender MUST use only the profile it negotiated
or was configured with.

`0x51`-`0x56` are named `ID_MTU_PING_1`..`ID_MTU_PONG_3` by S9 and appear in
live sessions as a small number of probe datagrams (10-14 per direction in the
S15 census). Their exact bodies are OPEN. They are separate from the stock
connected ping/pong (`0x00`/`0x03`).

### 5.2 Unconnected ping and pong

`0x01` and `0x02`:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x01` or `0x02` |
| 1 | 8 | `time` | sender's millisecond timestamp, big-endian |
| 9 | 16 | `magic` | constant |
| 25 | 8 | `guid` | sender GUID, big-endian |

Total 33 bytes.

`0x1C`:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x1C` |
| 1 | 8 | `time` | echo of the ping's time field |
| 9 | 8 | `server_guid` | server GUID |
| 17 | 16 | `magic` | constant |
| 33 | 2 | `string_len` | `u16` big-endian |
| 35 | `string_len` | `server_id` | UTF-8, server-defined |

For a rustblox server the `server_id` string is local policy. For a
game-server-compatible implementation it carries the host's advertisement
string. This spec does not constrain its contents; it MUST be length-bounded
and treated as opaque text.

`0x02` is like `0x01`; a server answers only if it is accepting new
connections.

### 5.3 Open Connection Request 1

Current `0x7B`, legacy `0x05`:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x7B` or `0x05` |
| 1 | 16 | `magic` | constant |
| 17 | 1 | `protocol_version` | RakNet version; Roblox sends `5` (MED) |
| 18 | n | `padding` | zero bytes |

The padding is MTU discovery: the receiver infers the datagram's MTU as
`UDP payload length + 28` (IPv4 + UDP header overhead). A client tries
candidate MTU sizes and sends a request whose padding makes the datagram just
fit the candidate. Stock RakNet candidates are 1492, 1200 and 576 bytes; S1
documents the same trio with 1492 as the maximum. S5 describes three MTU sizes
and four sends per size by default. A Rustblox client SHOULD try, in order,
1492, 1200 and 576; the server picks the largest candidate that fits its own
maximum and replies with the negotiated value. The current Roblox deployment
has been observed negotiating 1200 (S17), and S15 observed 1160-byte probe
payloads, consistent with a 1200-byte MTU minus the transport overhead
`[INFERENCE]`.

A server MUST reject a request whose protocol version it does not support
with `0x19`, and MUST clamp the MTU to its configured maximum. A request with
a payload smaller than the minimum (576 - 28 = 548 bytes) is malformed.

### 5.4 Open Connection Reply 1

Current `0x7E`, legacy `0x06`:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x7E` or `0x06` |
| 1 | 16 | `magic` | constant |
| 17 | 8 | `server_guid` | server GUID |
| 25 | 1 | `use_security` | `0` for Roblox (S7, S8) |
| 26 | 2 | `mtu` | `u16` big-endian, negotiated MTU |

Total 28 bytes when security is off. If `use_security` is `1`, stock RakNet
follows it with a cookie and/or a 294-byte public key; Roblox's public
dissectors report the flag is always `0`, so this spec does not implement the
secure branch. A rustblox peer MUST reject `use_security = 1` with a
disconnect/`0x19`-style error rather than misparse the following bytes.

### 5.5 Open Connection Request 2

Current `0x78`, legacy `0x07`. Plain (security off) form:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x78` or `0x07` |
| 1 | 16 | `magic` | constant |
| 17 | 7/29 | `server_address` | address of the server |
| 24/46 | 2 | `mtu` | `u16` big-endian |
| 26/48 | 8 | `client_guid` | client GUID |
| 34/56 | 4 | `supported_version` | `u32` big-endian (MED; meaning OPEN) |
| 38/60 | 8 | `capabilities` | `u64` big-endian capability bitmap |

The IPv4 form is 46 bytes; the IPv6 form is 68 bytes. If Reply 1 had
`use_security = 1`, a cookie `u32` and a `u8`-length challenge precede the
address; that branch is out of scope.

Roblox's current OCR2 has an encrypted/high-entropy tail (S15). The plaintext
field order above is the legacy dissector's reading (S8). A current-profile
peer that cannot decrypt the tail cannot interoperate with a live Roblox
server; for rustblox-to-rustblox it MUST use the plaintext form and MUST NOT
pretend to have parsed an encrypted tail.

The `supported_version` and `capabilities` fields are Roblox additions; stock
RakNet's OCR2 ends after the GUID. Their presence is MED from the legacy
dissector and the 2026 capture.

### 5.6 Open Connection Reply 2

Current `0x7D`, legacy `0x08`. Plain form:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x7D` or `0x08` |
| 1 | 16 | `magic` | constant |
| 17 | 8 | `server_guid` | server GUID |
| 25 | 7/29 | `client_address` | address the server sees for the client |
| 32/54 | 2 | `mtu` | `u16` big-endian |
| 34/56 | 1 | `use_security` | `0` for Roblox |
| 35/57 | 4 | `supported_version` | `u32` big-endian |
| 39/61 | 8 | `capabilities` | `u64` big-endian |

IPv4 total 47 bytes. If `use_security = 1`, a 128-byte key follows; out of
scope.

After Reply 2, the connection is in the connected phase. The client MUST use
the negotiated MTU for every subsequent datagram. The server MUST send its
first connected message only after it has received a frame from the client, or
after a short grace period, so that a lost Reply 2 does not leave a half-open
state.

### 5.6a RUPP edge envelope (live observation, 2026-12-12)

A live game server is reached through the public `UdmuxEndpoints` relay, not
through the private `MachineAddress` also carried in the join response. Every
datagram the official client exchanges with that relay is prefixed with a
small type/length/value header. This section records what a live capture of
the official client (0.745, owned harness, black-box UDP observation) and a
live exchange of our own client show. It is the layer below RakNet.

| Field | Encoding | Confidence |
|:------|:---------|:-----------|
| marker | `01 00` | HIGH |
| `header_len` | `u16be`, the **total** header length including marker and this field | HIGH |
| TLV | `tag u8`, `length u8`, `value[length]` | HIGH |
| payload | the inner RakNet (or QUIC) datagram | HIGH |

`header_len` counts the whole header, not the TLV list: a header carrying a
19-byte token TLV and an 8-byte endpoint TLV is `01 00 00 1F` followed by 27
bytes, and the payload begins at byte 31. A decoder that treats the field as a
TLV-list length strips four payload bytes and cannot complete the handshake.
This was the first live failure our client hit.

Observed TLVs:

| Tag | Length | Value | Direction | Confidence |
|:---:|:------:|:------|:----------|:-----------|
| `0x01` | `0x11` | one version byte (`1` join, `2` server-assigned) and a 16-byte opaque token | both | HIGH |
| `0x02` | `0x06` | four IPv4 bytes and `u16be` port (the inner RCC endpoint) | client→edge; edge→client in some sessions | MED |
| other | any | unknown and must be skipped, not interpreted | — | LOW |

- The RUPP TLV1 token is the join script's `TokenValue` (16-byte standard
  base64) on **both** transports. `NetStackTokenValue` is a different 16-byte
  value used as the RbxTransport SNI/selection token, not in TLV1; putting it
  in TLV1 leaves the edge silent. HIGH for the mapping (verified by an A/B on
  fresh joins and by the RakNet OCR1 exchange).
- The endpoint TLV value is `MachineAddress` as four IPv4 bytes followed by
  `ServerPort` as `u16be`, not the relay's own address. HIGH for the live
  RakNet capture.
- The edge may answer with a **bare RakNet datagram** (no RUPP prefix) or with
  a four-byte `01 00 00 04` header. Our client received a bare
  `0x7E` Open Connection Reply 1; the official client's capture shows the
  four-byte form for the same message. A receiver must accept both; HIGH.
- The server's reply header carries a token version `2` value in TLV1. The
  official client keeps stamping its version `1` join token in every outbound
  header, before and after that reply; a wrapper must not adopt the version-2
  value as its send token. HIGH from the same capture.

The relay dial target differs by transport:

| Transport | Target | Confidence |
|:----------|:-------|:-----------|
| RakNet | `UdmuxEndpoints[0]` address and port | HIGH |
| RbxTransport (QUIC) | `UdmuxEndpoints[0]` address and `NetStackPort` | HIGH (live Retry + TLS handshake; quic-transport.md) |

`MachineAddress` is a datacenter-private address; dialling it from a client
times out even though the join response advertises it. This is why a live
RakNet join needs the RUPP wrapper; a rustblox-to-rustblox session can keep
using the bare form.

#### 5.6a.1 RakNet handshake against the live edge

The live edge answers `0x7B` Open Connection Request 1 with a bare `0x7E`
Reply 1 (negotiated MTU 1243 in one sample; 1200 in another) once the RUPP
header carries the join token.

**RUPP opt-in byte (live 2026-12-12, N1 0x102bbfabc).** OCR1's first padding
byte is not zero in the current client: it writes `0x7B ‖ magic ‖ 5 ‖ 0x01`
and the server logs `Client opt in to receiving Rupp headers` (N1 0x102bbfb55).
With that byte our probe's Reply 1 changes from a bare `7E 00 FF …` to
`01 00 00 04 7E 00 FF …`; without it the edge replies bare. `RuppTransport`
normalizes the byte on every OCR1 it frames. A **plaintext** `0x78` Open Connection
Request 2 is then silently dropped: no Reply 2 arrives, with the exact
46-byte field layout in 5.5.

The sealed form is specified in `docs/spec/join-security.md` sections 1-2
and implemented in `rbx-net`; the official-client capture now reconciles:

- the inner OCR2 is 1129 bytes for a 1160-byte RUPP datagram, i.e. the whole
  UDP payload is padded to `mtu - 40` (MTU 1200), not the inner message;
- the header after the magic is `03 | aad_len u8 | box_len u16be |
  kex_version u16be | client_pub[32] | optional blocks`; the capture's
  `03 5A 00 5D 00 05` reads as aad_len 90, box_len 93, kex 5, and the
  meaningful extent is 211 bytes;
- the sealed box starts with two `u64be` words (a capability bitmap and the
  client GUID), then `u16be` MTU, format, endpoint version 4, the endpoint
  words and an attested-echo block.

Our client sends that layout with synthetic §1.7 conformance vectors passing.
The live edge still does not answer it: the official header's aad_len is 90,
i.e. 55 fixed bytes plus a preauth block `tag 0x12 | len 0x21 | 33 bytes`,
and the 0.745 capture's box is 93 bytes = 26 field bytes + `len 33 | 33` +
`len 32 | 32`. The 0.750 builder echoes only the paired 32-byte record
(`len 32 | 32`, box 59), so the format changed between the capture and the
current build. The 33-byte header value is a chain of two 16-byte tokens
around an algorithm byte; a keyed digest under the runtime `PreAuthKey`
setting validates each token (`join-security.md` Q4). Without the token
generator and that setting a live join still stops after Reply 1: a plaintext
client and a sealed client with an empty or guessed preauth record both reach
Reply 1 and no further.

The RbxTransport path is a separate QUIC listener. Follow-up live work with
the 0.750 join (see `quic-transport.md`) completes a standard QUIC v1 + TLS 1.3
handshake with ALPN `rbx-rtcio` (native) or `h3` (WebTransport), using the
qdmux SNI grammar
`{token-hex}-{rccIp-hex}-{rccPort-hex}.{vip-hex}.qdmux.roblox.com`. Two
corrections to the earlier probe: the RUPP TLV1 token is the join's
`TokenValue`, not `NetStackTokenValue` (the latter is the SNI/transport
selector and is silently dropped in TLV1), and the RCC endpoint TLV is tag
`0x02`, length `6`. The earlier "ACK only, no ServerHello" stall was a probe
without QUIC timer-driven retransmission, not a TLS/certificate gate; the
server certificate is a self-signed X.509 leaf pinned by
`NetStackConfig.certHashes[0]` (SHA-256 of the DER cert). `NetStackConfig.caps`
is 12 bytes, not the eight-byte word inferred from the earlier write-up.

The official client's RakNet application handshake (same capture) reaches
`Connection accepted`, creates a replicator, then receives disconnect reason
`280` ("Disconnected from game, please reconnect") about 2.5 s after the
transport handshake. The server-side reason is not public; `[INFERENCE]`
it is a session/attestation verdict rather than a transport failure.

### 5.6b Game Join transport contract (live, 2026-12-12)

Which transport a live session uses is decided by two independent inputs:
what the join script makes *usable*, and a client fast flag. The Game Join
request itself has no transport capability field, so no request shape can
ask the service for RakNet-only, RbxTransport-only or a preauth-disabled
join.

#### Request schema (N1 HIGH)

The 0.750 client's request builders were read from `RobloxPlayer`
0.750.0.7502041 (addresses below). Every gamejoin route is
`POST https://gamejoin.roblox.com<path>` with
`User-Agent: Roblox/WinInet`, `Content-Type: application/json`, the session
cookie and no client-version header.

| Route | Builder | Body fields (all optional unless noted) |
|:------|:--------|:----------------------------------------|
| `/v1/join-game` | 0x105568202 | `placeId` (always), `gameJoinAttemptId` (always), `browserTrackerId`, `joinOrigin`, `eventId`, `gamerTag`, `isoContext`, `gameIdToExclude`, `partyId`, `squadId`, `dataModelRecording`, `networkDatareport`, `popUdpProbeReport`, `forcedPop` |
| `/v1/join-game-instance` | 0x1055687d2 | `placeId`, `gameId`, `isPlayTogetherGame`, `gameJoinAttemptId`, `joinOrigin`, `callId`, `cid`, `gamerTag`, `browserTrackerId` |
| `/v1/join-play-together-game` | 0x105568ccd | `placeId`, `gameJoinAttemptId`, `joinOrigin`, `conversationId`, `gamerTag`, `browserTrackerId`, `isPlayTogetherGame` |
| `/v1/play-with-user` | 0x105569186 | `userIdToFollow`, `gamerTag`, `browserTrackerId`, `placeId`, `gameJoinAttemptId`, `joinOrigin` |
| `/v1/play-with-party` | 0x1055695ab | `placeId`, `gameJoinAttemptId`, `joinOrigin`, `isPartyLeader`, `gameId`, `browserTrackerId` |
| `/v1/join-private-party` | 0x1055699b1 | `placeId`, `gameJoinAttemptId`, `joinOrigin`, `browserTrackerId` |
| `/v1/join-private-game` | 0x10556a648 | `placeId`, `gameJoinAttemptId`, `joinOrigin`, `linkCode`, `accessCode`, `gamerTag`, `browserTrackerId` |
| `/v1/join-reserved-game` | 0x10556ab00 | `placeId`, `accessCode`, `cid`, `callId`, `gameJoinAttemptId`, `joinOrigin`, `browserTrackerId` |
| `/v1/join-party-voice` | 0x10556af6e | `placeId`, `gameJoinAttemptId`, `joinOrigin`, `partyId` |
| Teleport to place (`/v1/join-game`) | 0x105565b90 | `placeId`, `isTeleport = true`, `isTrustedTeleport`, `isImmersiveAdsTeleport`, `gameIdToExclude`/`gameIdsToExclude`, `browserTrackerId`, `gameJoinAttemptId` |
| Teleport to instance (`/v1/join-game-instance`) | 0x105566e91 | `instanceId`, `placeId`, `isTeleport = true`, `gameId`, `isTrustedTeleport`, `isImmersiveAdsTeleport`, `browserTrackerId`, `gameJoinAttemptId` |
| Teleport to reserved (`/v1/join-reserved-game`) | 0x1055675ee | `placeId`, `isTeleport = true`, `reservedServerAccessCode`/`accessCode`, `isTrustedTeleport`, `isImmersiveAdsTeleport`, `browserTrackerId`, `gameJoinAttemptId` |

No builder in that table references `clientVersion`, `deviceProfile`,
`transport`, a capability list, `supportsRbxTransport` or any
RbxTransport flag; the strings do not occur in this region of the image. The
place launcher is a separate builder (0x1014d5090) that appends
`&isPlayTogetherGame=true`, `&referredByPlayerId=`, `&joinAttemptOrigin=`,
`&accessCode=`, `&linkCode=`, `&gameId=`, `&launchData=`, `&eventId=` and
`&joinAttemptId=` to `/Game/PlaceLauncher.ashx?request=` with `RequestGame`,
`RequestGameJob` or `RequestPrivateGame`, plus `&browserTrackerId=%s`. The
route is **retired**: live `www.roblox.com` answers HTTP 404
(`{"isValid":false,"data":null,"error":""}`) and `gamejoin.roblox.com`
answers `{"errors":[{"code":0,"message":""}]}` for every spelling, so it
cannot produce a join script.

#### Join response fields that decide transport (N1 HIGH, live)

- `NetStackPort` (integer), `GameFqdn` (address string) and a non-empty key
  container from `NetStackConfig.pubKey` feed the three
  `rbxTransportHasValid*` bits (0x1057be183, 0x1057be191, 0x1057be1b0).
- `NetStackTokenValue` is the RbxTransport selection/SNI value;
  `NetStackConfig` is percent-encoded JSON with `caps`, `certHashes`, `port`
  and `pubKey`.
- `TokenValue`, `UdmuxEndpoints[0]` and `MachineAddress:ServerPort` are the
  RakNet coordinates.
- The *choice* is the client flag `UseRbxTransportClient`: log site
  0x1057be251 calls getter 0x104d8e40c(0), which ORs the argument with the
  cached flag byte at 0x107754830 (flag-table entry file 0x75df8f0, name at
  0x106ca3eb6, default 1). The join script has no `useRbxTransportEnabled`
  field; the name occurs only in log formats. `canUseRbxTransport` is a
  client capability optional.

#### Request-shape matrix (live, 2026-12-12)

`crates/player/examples/join_matrix.rs` made a fresh join per row. Rows were
the baseline `{placeId, isTeleport, browserTrackerId}`; each missing client
field alone; every optional field the standard builder can add; `isTeleport`;
`browserTrackerId` absent and nonzero; `clientVersion`/`deviceProfile` in the
body; a `Roblox-Client-Version` header; WinInet and Android user agents; and
speculative `supportsRbxTransport`, `rbxTransportEnabled`,
`useRbxTransportEnabled`, `transport: "RakNet"` and
`supportedTransports: ["raknet"]`. All 22 shapes returned the identical join
shape: `NetStackPort`, `NetStackTokenValue` (16 B), `NetStackConfig`
(214-220 B), `GameFqdn`, one `UdmuxEndpoints` entry, `TokenValue` (16 B),
`EphemeralEarlyPubKey`, `ClientPublicKeyData` (188 B, only
`RakNetEarlyPublicKey` with `send = 5`, no `receive`, no `PreAuthKey`),
`TokenGenAlgorithm = 1`, a per-join `PepperId` and
`RccVersion = 0.750.0.7502040`. Seven further places and
`/v1/join-game-instance` with a fresh `gameId` produced the same pattern.
A live `join_probe` OCR2 on a fresh join still got Reply 1
(`rupp4/1243`) and silence, so the RakNet coordinates are offered on every
join and the earlier silence is not transport selection.

### 5.7 Connection Request

`0x09`, client to server:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x09` |
| 1 | 8 | `client_guid` | client GUID |
| 9 | 8 | `time` | client timestamp, milliseconds |
| 17 | 1 | `use_security` | `0` |
| 18 | n | `password` | product marker, raw remainder |

Roblox sends the password as the remainder of the datagram, without a length
byte (S8). Two observed values:

| Product | Password | Length |
|:--------|:---------|:-------|
| Studio | `5E 11` | 2 |
| Player | `37 4F 5E 11 6C 45` | 6 |

The password distinguishes Studio from the Player client. It is **not**
authentication and this spec does not treat it as one: a rustblox server MAY
accept either value, require one, or ignore it, and MUST NOT derive any
security decision beyond "which local profile did the peer claim". A peer that
sends any other byte string is accepted or rejected by local policy; the
rejection is `0x18` (Invalid Password).

Stock RakNet may prefix the password with a `u8` length. The Roblox dissector
reads the remainder directly; a dual-profile receiver can disambiguate by
trying the known lengths. This is OPEN.

### 5.8 Connection Request Accepted

`0x10`, server to client:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x10` |
| 1 | 7/29 | `client_address` | address of the client |
| 8/30 | 2 | `system_index` | `u16` big-endian; server-assigned index |
| 10/32 | 70/290 | `internal_addresses` | ten address entries |
| 80/322 | 8 | `ping_time` | echo of the Connection Request time |
| 88/330 | 8 | `pong_time` | server's current time |

IPv4 total 96 bytes. RakNet's stock code can use 10 or 20 internal addresses;
Roblox's public dissector reads 10 (S8), and the Minecraft/Bedrock write-ups
also use 10. A receiver MUST read the count from the profile, not infer it
from the datagram length. Unused entries are `04 FF FF FF FF 00 00`
(0.0.0.0:0) in the dissector's default output.

The server MAY append a connected-pong payload (`0x03` frame) after this
message; S1 describes that as an implementation variation. A receiver that
has consumed exactly `96` IPv4 bytes and sees trailing bytes SHOULD ignore
them rather than fail the handshake.

### 5.9 New Incoming Connection

`0x13`, client to server:

| Offset | Size | Field | Value |
|:------:|:----:|:------|:------|
| 0 | 1 | `id` | `0x13` |
| 1 | 7/29 | `server_address` | address of the server as the client sees it |
| 8/30 | 70/290 | `internal_addresses` | ten entries |
| 78/320 | 8 | `ping_time` | `pong_time` from Accepted |
| 86/328 | 8 | `pong_time` | client's current time |

IPv4 total 94 bytes. After this message the RakNet connection is established.
S15 observed a 9-byte ping datagram sent immediately after `0x13`; treat it
as a connected ping and do not require it.

### 5.10 Connected ping and pong

`0x00` inside a datagram frame:

| Offset | Size | Field |
|:------:|:----:|:------|
| 0 | 1 | `id = 0x00` |
| 1 | 8 | `time`, big-endian milliseconds |

`0x03`:

| Offset | Size | Field |
|:------:|:----:|:------|
| 0 | 1 | `id = 0x03` |
| 1 | 8 | `ping_time` (echo) |
| 9 | 8 | `pong_time` |

These are normally sent as unreliable frames. Stock RakNet sends a connected
ping every 5 seconds and declares a connection lost after 10 seconds without
traffic (S1, S5). Roblox runs separate ping/pong and MTU ping/pong counters
(S17), so a peer SHOULD keep the keepalive independent of the MTU probes.
Values are configurable; the 5 s / 10 s pair is the default this spec
recommends.

### 5.11 Rejections and teardown

| ID | Body | Meaning |
|:--:|:-----|:--------|
| `0x11` | none | connection attempt failed |
| `0x12` | magic + client GUID | already connected |
| `0x14` | none | no free incoming connections |
| `0x15` | `i32` reason (Roblox) | disconnect/kick |
| `0x17` | none | banned |
| `0x18` | none | invalid password |
| `0x19` | `u8` server protocol, magic, server GUID | incompatible RakNet version |

`0x15` in stock RakNet has no body. Roblox adds a 32-bit reason; S15 observed
`0x0104`, `0x0105` and `0x0114` in live sessions. The reason codes are
server-defined and OPEN beyond "non-zero means disconnect". A receiver MUST
accept both the 1-byte and 5-byte forms and MUST NOT index a reason table it
does not have.

`0x19` is offline and carries the server's protocol version, so a client can
report a useful error instead of retrying. The server GUID is the same GUID it
would have used in Reply 1.

## 6. Connected phase: datagrams, frames and reliability

### 6.1 Datagram header

Every datagram in the connected phase starts with:

| Offset | Size | Field | Notes |
|:------:|:----:|:------|:------|
| 0 | 1 | `flags` | see below |
| 1 | 3 | `sequence` | `u24` little-endian; datagram sequence number |
| 4 | n | frames or ACK/NACK records | |

Flag bits:

| Bit | Mask | Name | Meaning |
|:---:|:----:|:-----|:--------|
| 7 | `0x80` | valid | must be 1 for a connected datagram |
| 6 | `0x40` | ACK | datagram is an acknowledgement list |
| 5 | `0x20` | NAK | datagram is a negative-acknowledgement list |
| 4 | `0x10` | packet pair | congestion-control probe marker |
| 3 | `0x08` | continuous send | sender had a backlog |
| 2 | `0x04` | needs B/AS | congestion-control metadata follows |
| 1-0 | `0x03` | reserved | ignored on receive |

A frame-set datagram has `valid = 1` and both ACK and NAK clear; its flags
therefore lie in `0x80`-`0x9F` (with `0x80` the minimum). S15 observed the
value `0x81` on live client traffic, so bit 0 is not a validity bit and MUST
be ignored. ACK datagrams use `0xC0`; NAK datagrams use `0xA0`. S15 also
observed `0xD0` ACKs (valid + ACK + packet pair); a receiver MUST accept any
value with bit 7 and bit 6 set as an ACK, and any value with bit 7 and bit 5
set as a NAK, as long as the two are not both set.

If the ACK/NAK datagram has the "has B/AS" bit set (bit 5 for ACK, bit 4 for
NAK), stock RakNet inserts a 32-bit floating-point arrival statistic before
the record list. Roblox's public dissectors parse the record count directly
after the ID, which implies the bit is never set in the captures they saw
(S6, S15). A receiver SHOULD reject a set bit as unsupported rather than
misparse the count. This is OPEN.

The datagram sequence number increments by one for each frame-set datagram.
ACK and NAK datagrams do **not** consume a sequence number; S15 records this
as a bug it had to fix. The number wraps modulo 2^24.

### 6.2 Frame header

Frames are concatenated after the datagram header. A frame starts with:

| Offset | Size | Field | Present when |
|:------:|:----:|:------|:-------------|
| 0 | 1 | `flags` | always |
| 1 | 2 | `length_bits` | always; `u16` big-endian |
| 3 | 3 | `reliable_index` | reliability is reliable (2, 3, 4) |
| next | 3 | `sequencing_index` | reliability is sequenced (1, 4) |
| next | 3 | `ordering_index` | reliability is ordered or sequenced (1, 3, 4) |
| next | 1 | `ordering_channel` | same as ordering index |
| next | 4 | `split_count` | split bit set |
| next | 2 | `split_id` | split bit set |
| next | 4 | `split_index` | split bit set |
| next | ceil(`length_bits` / 8) | `payload` | always |

`flags` is `reliability << 5`, with bit 4 set when the frame is a fragment of
a split message. The low four bits are zero and MUST be ignored.

`length_bits` counts the payload only; headers are not included. The payload
occupies `ceil(length_bits / 8)` bytes. If `length_bits` is not a multiple of
8, the trailing bits of the last byte are padding and MUST be ignored. A
`length_bits` of 0 is malformed (S1 rejects it).

Frames are byte-aligned in Roblox's traffic. A receiver MAY implement a
bit-exact reader for compatibility with stock RakNet, but the current Roblox
dissectors read the fields as bytes (S7, S8, S15). This spec defines the
byte-aligned form.

### 6.3 Reliability classes and field presence

Wire reliability values:

| Value | Name | Reliable | Sequenced | Ordered | Header fields |
|:-----:|:-----|:--------:|:---------:|:-------:|:--------------|
| 0 | Unreliable | no | no | no | flags, length |
| 1 | Unreliable Sequenced | no | yes | yes | sequencing index, ordering index + channel |
| 2 | Reliable | yes | no | no | reliable index |
| 3 | Reliable Ordered | yes | no | yes | reliable index, ordering index + channel |
| 4 | Reliable Sequenced | yes | yes | yes | reliable index, sequencing index, ordering index + channel |
| 5-7 | reserved | — | — | — | malformed on the wire |

RakNet's API also defines receipt modes 5-7 (`UNRELIABLE_WITH_ACK_RECEIPT`,
`RELIABLE_WITH_ACK_RECEIPT`, `RELIABLE_ORDERED_WITH_ACK_RECEIPT`). Those are
local API modes: on the wire they are encoded as 0, 2 and 3 respectively, and
the receipt is generated by the sender's own reliability layer, not by a
different header (S3, S4). A receiver that sees 5, 6 or 7 MUST treat the frame
as malformed.

Semantics:

- **Unreliable**: sent once. May be lost, duplicated or reordered. No ACK is
  required for it, and it is never retransmitted.
- **Reliable**: retransmitted until an ACK for a datagram containing it
  arrives. Delivery is guaranteed eventually, but order is not.
- **Reliable ordered**: reliable plus per-channel ordering. A gap holds later
  messages on that channel until the missing index arrives. This is the
  default for Roblox's join and replication traffic (S7, S16).
- **Sequenced**: keep only the newest sequence index per channel. A frame with
  a sequencing index lower than the highest seen on that channel is discarded;
  a higher one is delivered and updates the highest. `ReliableSequenced` is
  reliable and sequenced; `UnreliableSequenced` is not reliable and therefore
  offers no guarantee that the newest value ever arrives.

Ordering and sequencing channels are independent. Each of the 32 channels has
its own expected ordering index, highest sequencing index and reorder buffer.

### 6.4 Split packets and reassembly

When a message is larger than the maximum frame payload for the current MTU,
the sender splits it into `N` frames. Every fragment carries:

- the split bit set;
- `split_count = N` (`u32` big-endian);
- `split_id` (`u16` big-endian) chosen by the sender, unique among in-flight
  split messages;
- `split_index` (`u32` big-endian), zero-based, `0 <= index < N`.

Rules:

1. All fragments of one message MUST use the same reliability class and the
   same `split_id`. A fragment whose reliability differs from the first
   fragment received for that `split_id` is malformed.
2. Fragments may arrive in any order and in different datagrams. The receiver
   buffers them by `(peer, split_id)` until it has indexes `0..N-1`.
3. The reassembled message is the concatenation of fragment payloads in index
   order. The first byte of fragment 0 is the message ID.
4. A split message is delivered to the application only once, after all
   fragments are present. Duplicate fragments are discarded.
5. A fragmented unreliable message is converted to a reliable class by the
   sender (S1). A receiver MUST accept any reliable class for a split message;
   it MUST NOT assume the original message was reliable.
6. If a fragment arrives with `split_index >= split_count`, or
   `split_count == 0`, the fragment is malformed. The receiver SHOULD drop the
   whole split buffer and, if a datagram sequence is available, NAK it.
7. The receiver MUST bound `split_count` and the total reassembled size. This
   spec's policy cap is 8 MiB per message (`MAX_MESSAGE_BYTES`); an
   implementation MAY choose a smaller cap but MUST document it.
8. Split buffers MUST be reaped after a timeout (recommendation: 10 seconds,
   the connection timeout). A stale `split_id` may be reused only after its
   buffer is gone.

A split message may be carried in the same datagram as other frames, but the
dissectors' captures show one fragment per datagram in practice. Senders
SHOULD put each fragment in its own datagram to keep loss recovery simple.

### 6.5 ACK and NAK

ACK (`0xC0`) and NAK (`0xA0`) share a record list:

| Offset | Size | Field |
|:------:|:----:|:------|
| 0 | 1 | `id` (`0xC0` or `0xA0`) |
| 1 | 2 | `record_count`, `u16` big-endian |
| 3 | variable | records |

Each record starts with a one-byte tag:

| Tag | Meaning | Following bytes |
|:---:|:--------|:----------------|
| `0x01` | single | `u24` little-endian sequence |
| `0x00` | range | `u24` little-endian `min`, `u24` little-endian `max` |

`min` and `max` are inclusive. `max >= min` is required; an inverted range is
malformed. A range with `min == max` is legal but wasteful; senders SHOULD use
the single tag.

The sequence numbers are **datagram sequence numbers**, not reliable-message
indices. This is the part of the protocol that most often goes wrong:

- ACK the datagram that carried the frames, even if the frame was a duplicate.
  The peer may have retransmitted because our previous ACK was lost (S15).
- Do not ACK an ACK or a NAK.
- Do not consume a datagram sequence number for an ACK/NAK (6.1).
- A receiver SHOULD send the ACK within the peer's retransmission window. S15
  observed the server retransmitting roughly every 250 ms when ACKs were
  missing, so a batching delay of 10 ms or less is safe. Stock RakNet batches
  ACKs on a 10 ms `SYN` interval (S1); immediate ACK is also legal and simpler.

A NAK means "I saw a hole at these datagram sequence numbers". A sender
SHOULD reschedule the reliable frames of a NAKed datagram immediately. A NAK
for an unreliable-only datagram is harmless and MUST NOT cause a retransmit of
unreliable data. S15's receiver emits NAKs for holes with at most four missing
IDs and at most two rounds; that is a reasonable policy but not a wire
requirement.

### 6.6 Sender model and retransmission timers

The sender keeps, per datagram sequence:

- the list of frames sent in it;
- the time it was sent;
- whether it is still outstanding.

A reliable frame is also indexed by its `reliable_index` in a retransmission
queue. The queue is a circular array of 512 entries, indexed by
`reliable_index & 511` (S1). When an ACK covers a datagram, every reliable
frame in that datagram is removed from the queue and the outstanding byte
count drops. When a NAK names a datagram, its reliable frames are marked for
immediate resend. When a frame's deadline passes without an ACK, it is
retransmitted in a new datagram with a fresh sequence number and a fresh
`reliable_index`. Reliable indexes are consumed monotonically and are not
reused within the receive window.

Timer model (from S1, the public RakNet write-up):

```
SRTT       <- first sample; then SRTT + 0.05 * (sample - SRTT)
RTTVAR     <- first sample; then RTTVAR + 0.05 * (|sample - SRTT| - RTTVAR)
RTO        <- 2 * SRTT + 4 * RTTVAR + 30 ms
RTO        <- min(RTO, 2000 ms)
```

Before the first RTT sample, the RTO is 2000 ms. A retransmission SHOULD update
`SRTT`/`RTTVAR` only from ACK samples, not from NAKs. A NAK does not prove the
datagram was lost (the ACK could have been lost), but it is a strong hint; an
implementation MAY retransmit immediately and still keep the ACK-based timer
for the copy.

The 250 ms server retransmission interval observed by S15 is not the RTO
formula; it is an implementation's aggressive retry while its window is
stalled. Implementations should not hard-code 250 ms as the only timer, but
they SHOULD ACK fast enough that a peer using that interval does not stall.

A connection is declared lost after the configured timeout (default 10 s)
without any valid datagram, or after a local close. The sender MUST stop
retransmitting and release the session state at that point.

### 6.7 Ordering and sequencing

Per channel `c` in `0..31`, the receiver keeps:

- `next_ordered[c]`: the next ordering index it can deliver;
- `highest_sequenced[c]`: the largest sequencing index it has delivered;
- a reorder buffer of frames whose ordering index is ahead of
  `next_ordered[c]`.

Ordered delivery:

1. If the frame's ordering index equals `next_ordered[c]`, deliver it and
   increment `next_ordered[c]`.
2. While the buffer contains the new `next_ordered[c]`, deliver those frames
   and increment again.
3. If the index is greater, buffer the frame keyed by ordering index. If the
   buffer is full, drop the oldest buffered frame or close the session; this
   is local policy, but a silent unbounded buffer is forbidden.
4. If the index is lower, it is a duplicate or a stale retransmission: discard
   it. Do not deliver it twice. (A reliable frame already delivered may be
   retransmitted because the ACK was lost.)

Sequenced delivery:

1. If `sequencing_index <= highest_sequenced[c]`, discard the frame.
2. Otherwise deliver it and set `highest_sequenced[c] = sequencing_index`.

A channel byte greater than 31 is malformed (S1 uses 32 ordered streams). A
receiver MUST validate the channel before touching any per-channel state.
Sequenced and ordered state on the same channel are independent: a sequenced
frame updates only the sequencing watermark, and an ordered frame updates only
the ordering index.

Splits interact with ordering: the ordering/sequencing check happens on the
frame, but the message is delivered only after all fragments are present. An
implementation SHOULD perform the ordering check after reassembly and use the
ordering index of fragment 0 (or the first fragment that arrived). Frames of a
split message all carry the same ordering index and channel; a mismatch is
malformed.

### 6.8 Windows, limits and congestion

| Parameter | Value | Confidence | Notes |
|:----------|:------|:----------:|:------|
| Ordering channels | 32 | HIGH | `0..31`; larger is malformed |
| Reliable receive window | 512 entries | HIGH | Duplicate/out-of-range check (S1) |
| Retransmission queue | 512 entries | HIGH | Circular, mask 511 (S1) |
| Frame payload limit | 8191 bytes | HIGH | Derived from `u16` bit length |
| Datagram payload limit | `MTU - 28` | HIGH | IPv4; 48 for IPv6 |
| ACK batching | 10 ms | HIGH | Stock `SYN` (S1) |
| Maximum RTO | 2000 ms | HIGH | S1 |
| Initial RTO | 2000 ms | HIGH | S1 |
| Connected ping | 5 s | MED | Stock default (S1) |
| Connection timeout | 10 s | MED | Stock default (S1, S5) |
| Join-data chunk | 80,000 compressed bytes | MED | Legacy `MaxJoinDataBytes` (S8) |
| `0x97` decompressed snapshot | observed ~256 KiB boundary | LOW | S15; not a wire field |
| Observed selected MTU | 1200 | LOW | S17 live log |
| Observed RCC retransmit | ~250 ms | LOW | S15 live observation |
| Observed receive capacity | 65536 bytes | LOW | S17 client log "netCapacity" |

The congestion window is expressed in bytes in flight. Stock RakNet's default
`SlidingWindow` starts at one datagram payload (`MTU - 28`), grows by one
payload per ACK while in slow start, and halves the slow-start threshold on a
NAK or retransmission (S1). A rustblox implementation SHOULD implement a
simple byte-window (initial one payload, additive increase, multiplicative
decrease) and MUST NOT exceed the receiver's advertised capacity. It MUST stop
sending new data while the outstanding reliable bytes exceed the window; it
MAY still send ACKs and pings.

The 65536-byte "netCapacity" in S17 is a client diagnostic, not proven to be
the RakNet window. Do not read it as a wire field.

## 7. Roblox's RakNet changes

### 7.1 Renumbered offline IDs

The current client does not use stock `0x05`/`0x06`/`0x07`/`0x08` for the open
connection exchange. It uses `0x7B` (request 1), `0x7E` (reply 1), `0x78`
(request 2) and `0x7D` (reply 2), while keeping `0x09`, `0x10`, `0x13`,
`0x15`, `0x19` and the ping/pong IDs (S15). The bodies are the same as the
stock messages; only the leading ID changes. The legacy profile still uses
`0x05`-`0x08`. This is the single most important compatibility switch in the
offline phase.

### 7.2 The application ID space

Roblox reserves fixed IDs from `0x81` upward for application messages. It
does not use stock RakNet's `USER_PACKET_ENUM` base plus an offset, and it
does not reserve `0x86` as a user base (in Roblox's table `0x86` is an
application message). The application IDs observed so far are `0x81`-`0xA9`,
with gaps (`0x80`, `0x9A`, `0x9C`-`0x9F`, `0xA5`, `0xAA`...) unassigned and
reserved by convention. `0xA0` is the transport NAK and MUST NOT be parsed as
an application message (S15). `0xA1` is a server-to-client state stream and
`0xA6` is the client input stream; both are application traffic, not
transport control.

### 7.3 Timestamp wrapper

`0x1B` wraps another message in the same frame:

```
1B | timestamp1 (u64 BE) | [timestamp2 (u64 BE)] | inner message ID + body
```

The legacy dissector reads two `u64` timestamps (S8). The current `0xA9`
wrapper documentation describes a 9-byte prefix, which is one ID byte plus a
single `u64` (S15). A decoder SHOULD read the first `u64`; if the next byte is
`0xA9` or a known application ID, treat the wrapper as one-timestamp; if the
next eight bytes look like a second timestamp and the byte after them is a
plausible inner ID, treat it as two. This is heuristic and is OPEN. Physics
packets (`0x85`) are the classic users of the timestamp wrapper (S7).

The wrapper is a message-level envelope. The timestamp fields are
milliseconds or microseconds depending on the sender; they are opaque to the
receiver beyond being echoed in diagnostic pings.

### 7.4 MTU and clock probes

`0x51`-`0x56` are Roblox-only probe IDs. S9 names them `ID_MTU_PING_1`,
`ID_MTU_PING_2`, `ID_MTU_PING_3`, `ID_MTU_PONG_1`, `ID_MTU_PONG_2`,
`ID_MTU_PONG_3`; S17's client log keeps separate "mtu ping" and "mtu pong"
counters; S15 observes a handful per session and places them alongside the
pre-join MTU pads. Their bodies are OPEN. A compatible implementation MUST
ignore them safely (not treat them as unknown application messages that close
the session) and SHOULD answer a ping with the matching pong if it implements
them. A candidate body is a `u64` timestamp followed by zero padding; this is
`[INFERENCE]` and must not be presented as fact.

The pre-join MTU pads observed by S15 are 1160-byte payloads whose first byte
is `0x00` or `0x03` (connected ping/pong) with zero padding, plus `0x51`-
`0x53` probes. The padding is sized so the datagram fits the 1200-byte MTU
candidate `[INFERENCE]`. S15 also reports that sending four pads before the
join can make a server stall the join; do not use the pads as a substitute for
the OCR1/OCR2 MTU negotiation.

### 7.5 Handshake version and capability fields

OCR2 and Reply2 carry `supported_version` (`u32`) and `capabilities`
(`u64`) after the GUID. The capability bits observed by the legacy dissector
(S8):

| Bit | Name in S8 | Meaning |
|:----|:-----------|:--------|
| `0x00000002`-`0x00000020`, `0x00000080` | `CapabilityBasic` bits | Base client capabilities; the named constant is `0xBE` (`0x3E` plus `0x80`) |
| `0x00000040` | `CapabilityServerCopiesPlayerGui3` | Server creates/replicates PlayerGui |
| `0x00000100` | `CapabilityDebugForceStreamingEnabled` | Force streaming on |
| `0x00000200` | `CapabilityUseSharedStringForScriptReplication` | Script bodies as shared strings |
| `0x00000400` | `CapabilityIHasMinDistToUnstreamed` | Unknown; streaming detail |
| `0x00000800` | `CapabilityReplicateLuau` | Luau bytecode replication |
| `0x00001000` | `CapabilityPositionBasedStreaming` | Stream around character position |
| `0x00002000` | `CapabilityVersionedIDSync` | Versioned instance-id sync |
| `0x00100000` | `CapabilityUseBlake2BHashInSharedString` | BLAKE2b shared-string hash |
| `0x00200000` | `CapabilitySystemAddressIsPeerId` | System address equals peer id |
| `0x00800000` | `CapabilityPubKeyExchange` | Public-key exchange capability |
| `0x01000000` | `CapabilityStreamingPrefetch` | Streaming prefetch |
| `0x02000000` | `CapabilityTerrainReplicationUseLargerChunks` | Larger terrain chunks |

`CapabilityRoblox` as defined by S8 is `0x002C FE` (base `0xBE` + `0x40` +
`0x400` + `0x800` + `0x2000`). `CapabilityAll` is `0x03B0 3FFE`. These names
and bits are MED: the dissector's constants are public, but their exact
semantics are not documented by Roblox.

`supported_version` is a `u32` in the same messages. The only sourced value is
`36` from the legacy ticket dissector and the current join request, not from
OCR2. Treat `36` as a candidate for the application/network protocol version,
not as a verified OCR2 value.

### 7.6 Product marker and application security

The connection password (5.7) tells the server whether the peer claims to be
Studio or Player. It is the only product-level discriminator in the plaintext
handshake. It is not a security boundary.

Current live Roblox traffic encrypts/seals application payloads after the
handshake and wraps datagrams in RUPP for its edge. Section 5.6a defines the
RUPP framing from live observation and `rbx-net` implements it in
`crates/rbx-net/src/roblox/rupp.rs`; the sealing keys and the encrypted OCR2
tail remain undefined. A rustblox peer that receives a sealed datagram it
cannot authenticate MUST treat it as unsupported and MUST NOT guess at the
plaintext. The `0x8A` ticket is likewise opaque.

## 8. Session layer

### 8.1 Join sequence

The current sequence after New Incoming Connection, as observed on the wire
(S15) and combined with the legacy dissectors (S7, S8):

| Step | Dir | Message | Meaning |
|:----:|:---:|:--------|:--------|
| 1 | C→S | `0xA7` | shared-string/script hashes or early data ping; count + hashes |
| 2 | C→S | `0x90` | client info: flags, join ticket, random seed, API token, place id |
| 3 | C→S | `0x92` | place/nonce verification |
| 4 | C→S | `0x8A` | join request: ticket, version, platform, session id |
| 5 | C→S | `0x8F` | preferred spawn name; often an empty string |
| 6 | S→C | `0x93` | network settings/FFlags: flags, count, name/value strings |
| 7 | S→C | `0x9B` | optional Luau/anti-bot challenge (out of scope) |
| 8 | C→S | `0x9B` | challenge answer (out of scope) |
| 9 | S→C | `0x81` | globals: peer id, script keys, service list |
| 10 | S→C | `0x97` | schema plus join snapshot (compressed) |
| 11 | S→C | `0x84` | marker; client replies `0x04` + `u32` |
| 12 | S→C | `0x83` | join-data batches and replication chains |
| 13 | C→S | `0x83` | client-owned replication, hydration and acknowledgements |
| 14 | C→S | `0xA6` | input stream, unreliable, once the character exists |

The order of steps 6-8 is server-dependent: S15 saw `0x93` arrive before the
join on some sessions and the `0x9B` challenge arrive one or two datagrams
after `0x93`; other sessions omit the challenge. A client MUST tolerate
`0x93` arriving before or after its own `0x8A`, and MUST tolerate `0x9B`
arriving before or after `0x81`.

The join can fail at step 4 (ticket), step 7/8 (challenge) or later (an
asynchronous auth verdict). The ticket is opaque and caller-supplied; its
carriage and size limits are in 8.9. Every known rejection response is in
8.10. A client that does not receive `0x81`/`0x97` before the join timeout
MUST report a validation timeout rather than waiting forever.

The legacy sequence used the same application IDs but a different `0x90`
encoding (AES-encrypted binary fields) and a different `0x8A` field order and
endianness. See 8.3 and 8.4.

### 8.2 Pre-join pings

"Pre-join pings" in this spec means the latency probes that run before the
first replication batch:

| Message | Dir | Purpose | Confidence |
|:--------|:---:|:--------|:-----------|
| `0x00` / `0x03` | both | connected keepalive and RTT | HIGH |
| `0x51`-`0x56` | both | MTU/clock probes | LOW |
| `0xA2` | C→S | data ping (reliable) | LOW |
| `0xA3` | S→C | data ping reply | LOW |
| `0xA4` | C→S | unreliable data ping | LOW |
| `0xA7` | C→S | script/shared-string hashes or early data ping | LOW |
| `0x9B` | both | challenge, not a ping | MED |

The Creator Hub defines **data ping** as the round-trip time of data sent
reliably through the replication system and echoed by the server, including
queueing and "TCP-like retransmissions" (S11). The `0xA2`/`0xA3` pair is the
data-ping mechanism; `0xA4` is the unreliable variant. The exact bodies are
OPEN: a candidate is a `u64` timestamp plus a `u32` send-stat field, mirroring
the `0x83/0x05` timing item, but this is `[INFERENCE]` and must not be treated
as a verified layout.

`0xA7` has two candidate identities in the public sources:

- `ID_EARLY_DATA_PING` (S9), an early data-channel ping;
- `SharedStringHashes` (S18), a `u16` count followed by 16-byte script hashes,
  sent by Studio right after the Replicator is created.

S15's current-profile captures show `[A7][u16 LE count][count x 16 bytes]`,
which favours the SharedStringHashes reading. A rustblox peer MUST treat the
body as opaque and length-bounded, and MUST NOT require it before accepting a
join. This is OPEN.

### 8.3 Join request (`0x8A`)

`0x8A` is the join-request message. It is client-to-server. Its body is
encrypted with a key derived from the ticket in live Roblox; this spec
describes the plaintext field sequence **after** decryption only so that a
reader can understand what is carried. Rustblox endpoints carry the ticket as
opaque bytes and do not derive the live key.

Legacy layout (S8, MED):

| Field | Encoding |
|:------|:---------|
| `player_id` | zigzag LEB128 `i64` (UserId) |
| `client_ticket` | varstring; opaque ticket |
| `data_model_hash` | varstring; legacy field |
| `protocol_version` | `u32` big-endian; observed 36 |
| `security_key` | varstring |
| `platform` | varstring, e.g. `Android`, `Windows` |
| `product_name` | varstring |
| `ticket_hash` | LEB128 `u64` (non-Studio only) |
| `ticket_hash_xor` | LEB128 `u64`, `ticket_hash - 0x0BADF00D` (non-Studio only) |
| `luau_response` | zigzag LEB128 `i32` (non-Studio only) |
| `crypto_hash` | varstring (non-Studio only) |
| `session_id` | varstring |
| `golden_hash` | `u32` big-endian |

Current layout (S15, LOW):

| Field | Encoding |
|:------|:---------|
| `player_id` | zigzag LEB128 `i64` |
| `client_ticket` | varstring; opaque ticket, full `ts;b64;b64;b64;17` form |
| `protocol_version` | `u32` little-endian, observed 36 |
| `security_key` | varstring, 74 bytes in the observed session |
| `platform` | varstring |
| `product_name` | varstring |
| `ticket_hash` | LEB128 `u64` |
| `ticket_hash_xor` | LEB128 `u64`, `ticket_hash - 0x0BADF00D` |
| `crypto_hash` | varstring, empty in the observed session |
| `session_id` | varstring, a JSON document |
| `magic` | `u32` little-endian `0xC001CAFE` |

The differences are material: endianness of `protocol_version`, the dropped
`data_model_hash`/`luau_response`, and the trailing magic. A dual-profile
decoder SHOULD try the current form first (check the last four bytes for
`FE CA 01 C0`), then the legacy form, and MUST fail closed if neither fits.
The ticket itself is opaque: do not parse it, do not validate its signature,
do not use it to contact Roblox. The ticket is supplied by the caller of the
transport; section 8.9 defines its wire carriage, size limits and the server's
rejection paths.

The `0x0BADF00D` relation is a self-check, not authentication: the second
value must equal the first minus `0x0BADF00D`. A rustblox peer MAY verify it
for diagnostics and MUST NOT treat it as proof of identity. The `0xC001CAFE`
trailer is likewise a format marker.

### 8.4 Client info (`0x90`) and nonce (`0x92`)

Current `0x90` (S15, LOW): a short flags list, then a LEB128 byte length, then
a UTF-8 JSON document. The JSON carries at least:

- `RandomSeed1`;
- `APIsecurityToken`;
- `__joinTicket`, an object with `SerializedClientFields` and
  `EncryptedServerFields` taken from the join reply's `joinTicket`;
- the place/universe identifiers used by the join;
- client version/build fields.

The legacy `0x90` (S8, MED) is AES-CBC encrypted with a fixed key and contains
`SchemaVersion` (`u32` big-endian), two `u8` flags, a `u16` count of requested
FFlag names (each a varstring), a `JoinData` varstring (which contains
`placeId=<n>` among other parameters), five `i32` version words, and a public
key blob. The version words' presence is conditional on bits in the first
word; the bits and their meaning are not fully documented.

For this spec, `0x90` is a **session envelope**: the transport carries it
opaquely. A rustblox peer MUST NOT depend on the JSON schema or the legacy
encryption; it MAY parse the JSON if configured for diagnostics. The join
ticket inside is opaque.

`0x92` in the current profile is a place/nonce verification: `[92]` followed
by a zigzag LEB128 `u64` derived from a random `u32` and a constant. The
legacy profile carried a `PlaceID` as an `i64` big-endian (S8). The exact
derivation is authentication-adjacent and out of scope; a rustblox server MAY
accept any well-formed nonce. S15 also observed `0x92` as a 9-byte message in
some sessions; treat the body as opaque and bounded.

### 8.5 Server join reply: `0x93`, `0x9B`, `0x81`, `0x97`, `0x84`

`0x93` (server to client): network settings and FFlag overrides.

| Field | Encoding |
|:------|:---------|
| `flags` | `u8`; bit 0 = protocol schema sync, bit 1 = API dictionary compression |
| `count` | `u16` big-endian |
| entries | `count` x (`u16` big-endian name length + UTF-8 name, `u16` big-endian value length + UTF-8 value) |

Values are text; the dissectors compare them with `"true"`/`"false"`. A
rustblox server SHOULD send an empty or small settings set; a client MUST
accept an empty set and any value text. S15 observed 51 entries in a live
session, so a client MUST NOT cap the count at a small number; bound it by the
message length.

`0x9B` (server to client challenge, client to server answer): the
server-to-client form is `[9B][u32 #1][u32 #2][u32 length][payload]`; the
client answer is `[9B][u32 #1][u32 answer]` (9 bytes). The challenge is
anti-bot and out of scope. A rustblox server does not send it; a client that
receives it MUST either answer it with a configured answer or close cleanly.
Do not implement a solver in `rbx-net`.

`0x81` (server to client): globals and peer assignment.

Legacy layout (S8, MED):

| Field | Encoding |
|:------|:---------|
| `stream_job` | `u8` bool |
| `filtering_enabled` | `u8` bool |
| `flag1`, `flag2`, `flag3` | `u8` bools |
| `character_auto_spawn` | `u8` bool |
| `peer_id` | unsigned LEB128 |
| `script_key` | `u32` big-endian (non-Studio) |
| `core_script_key` | `u32` big-endian (non-Studio) |
| `service_count` | unsigned LEB128 |
| services | `service_count` x (`object ref` + `u16` big-endian class id + `u8` watch changes + `u8` watch children) |

The current profile has been observed with a slightly longer flag prefix
(eight bytes before the peer id, with the peer id still LEB128) and an
additional trailing byte in some sessions (S15). The peer id is the
server-assigned session identity; a client MUST accept any positive value and
use it as the server scope for object references.

`0x97` (server to client): join schema and snapshot; see 9.5. It is the first
large compressed message and is normally followed by `0x83/0x16` batches and
the `0x84` marker.

`0x84` (server to client): a five-byte marker, `[84][u32 marker]`. The byte
order is big-endian in the legacy dissector (S8) and little-endian in the
current observation (S15). A client MUST read the four bytes, echo them in
`0x04`, and SHOULD try the profile's byte order; both are small integers and
the server will reject a wrong echo by stalling. The `0x04` acknowledgement is
`[04][u32 marker]`, client to server, reliable ordered.

### 8.6 Session identity

| Identity | Where | Width | Scope |
|:---------|:------|:------|:------|
| RakNet GUID | OCR1/OCR2/ConnectionRequest | `u64` | one UDP endpoint/session |
| System index | ConnectionRequestAccepted | `u16` | server's connection table |
| Peer id | `0x81` | LEB128 (legacy `u32` value) | server-scope object references |
| Player id | `0x8A` | zigzag LEB128 `i64` | account identity, opaque to transport |
| Session id | `0x8A` | varstring JSON | application session identity |
| Place id | `0x90`/`0x92` | string / i64 / nonce | which place is being joined |

The peer id is the only identity the replication layer needs. The session id
is opaque; a rustblox server SHOULD generate a fresh one per session and MUST
NOT reuse it. The RakNet GUID is chosen by the client and is not
authenticated. A server MUST NOT trust the GUID as an account identity.

### 8.7 Version negotiation and rejection

- RakNet protocol version: `5` in the OCR1 (MED). A mismatch is `0x19`.
- `supported_version` (`u32`) in OCR2/Reply2: candidate 36 (LOW). A server
  should compare it to its configured application protocol version and send
  `0x8E` (protocol mismatch) or `0x15` with a reason if incompatible.
- `0x8A` `protocol_version`: candidate 36 (MED).
- `0x90` schema/version words: schema version plus five build/platform words
  (LOW).
- `0x97` carries the schema itself, so a version mismatch can often be
  detected only after decompression; fail closed rather than applying a
  schema whose class/property counts exceed the configured caps.

`0x8E` (`ID_PROTOCOL_MISMATCH`) is the application-level version rejection.
Its body is unknown; a rustblox peer SHOULD send a plain `0x15` disconnect with
a reason when it cannot parse the peer's version, rather than inventing an
`0x8E` body. The complete rejection table is in 8.10.

### 8.8 Session timers

| Timer | Default | Notes |
|:------|:--------|:------|
| OCR1 retry | 500 ms, 12-15 attempts | Stock candidates vary (S1, S5); MTU fallback after a timeout |
| Reply2 wait | 10 s | Fail the connection |
| Connected ping | 5 s | Unreliable |
| Connection timeout | 10 s | No valid datagram |
| ACK batching | 0-10 ms | Immediate is legal |
| RTO | 2 s initial, formula in 6.6 | Per outstanding datagram |
| Split reassembly | 10 s | Reap incomplete buffers |
| Join progress | 30-60 s | Local policy; a join that has not reached `0x97` by then should be retried |
| Kick/reconnect | server code | `0x15` reason; S15 observed 0x0114 as "rejoin" |

### 8.9 Wire-level authentication and the join ticket

The transport authenticates nothing. It carries authentication material and
must not interpret it. This section defines the carriage, the length limits,
the version fields around it and the wire-visible acceptance/rejection
behaviour. Credential entry, account creation, ticket issuance and anti-bot
solving are a separate authentication spec.

The ticket is supplied by the transport's caller. A rustblox API should model
the join as `join(ticket: &[u8], version: VersionInfo)`, not as a login form.
The transport never obtains a ticket by itself and never refreshes one.

#### 8.9.1 Carriage

| Material | Message | Encoding | Observed size | Policy limit | Confidence |
|:---------|:--------|:---------|:--------------|:-------------|:-----------|
| Auth ticket | `0x8A` `client_ticket` | varstring (LEB128 length + bytes) | whole `0x8A` message 1765 B; ticket length not separately reported | 16 KiB | MED |
| Join-ticket object | `0x90` JSON `__joinTicket` | JSON strings | message 10.6-10.9 KiB | 64 KiB whole message | LOW |
| Place/nonce proof | `0x92` | zigzag LEB128 `u64` (current) or `i64` (legacy) | 5-9 B | 32 B | MED |
| Early auth | `0xA8` | opaque bytes | 103 B | 4 KiB | LOW |
| Challenge | `0x9B` S→C | `u32` fields + `u32` length + blob | 1,962 B | 16 KiB | LOW |
| Challenge answer | `0x9B` C→S | `u32`, `u32` | 9 B | exactly 9 B | MED |
| Session id | `0x8A` `session_id` | varstring, JSON text | unknown | 8 KiB | LOW |

The observed sizes are from one or two public sessions (S15); they are
examples, not wire limits. The ticket is a byte string; the fact that a live
ticket looks like `timestamp;base64;base64;base64;17` is not a licence to
parse it. A rustblox server that wants to check a local ticket compares the
whole byte string with a configured value.

#### 8.9.2 Size limits and validation

- The varstring length MUST be ≤ the configured ticket cap (default 16 KiB)
  and MUST fit in the remaining message. An empty ticket is valid only when
  local policy allows anonymous joins.
- The whole `0x8A` message SHOULD be capped at 64 KiB; `0x90` at 64 KiB;
  `0x92` at 32 bytes; `0x9B` challenge at 16 KiB; `0x9B` answer at exactly
  9 bytes. Reject an oversized field before allocating its buffer.
- The `0x90` message is large enough to be split by RakNet (about 11 KiB at a
  1200-byte MTU, observed as 11 datagrams in S15). Do not add a second
  application-level chunk layer.
- The ticket bytes MUST NOT be base64-decoded, split on `;`, JSON-parsed,
  signature-checked or used as a key by the transport. The `0x8A` self-check
  (`ticket_hash` and `ticket_hash - 0x0BADF00D`) is a format diagnostic, not
  an authentication check.
- A ticket is per-session material. Do not cache it, log it, or put it in an
  error message.

#### 8.9.3 Version fields around the ticket

| Field | Message | Encoding | Known value / candidate | Confidence |
|:------|:--------|:---------|:------------------------|:-----------|
| RakNet protocol | OCR1 | `u8` | 5 | MED |
| `supported_version` | OCR2 / Reply2 | `u32` big-endian | 36 `[INFERENCE]` (candidate; not proven from OCR2) | LOW |
| `protocol_version` | `0x8A` | `u32` big-endian legacy, little-endian current | 36 | MED |
| `security_key` | `0x8A` | varstring | opaque | MED |
| `platform` / `product_name` | `0x8A` | varstrings | e.g. `Android`, `Windows` | MED |
| `ticket_hash` / `ticket_hash - 0x0BADF00D` | `0x8A` | LEB128 `u64` | self-check values | MED |
| Schema version / version words | `0x90` legacy | `u32` + five `i32` | build/platform | LOW |
| Nonce / place id | `0x92` | LEB128 current, `i64` legacy | per-session | MED |
| Session id | `0x8A` | varstring JSON | per-session | LOW |
| Application mismatch | `0x8E` or `0x15` | unknown / `i32` | rejection | LOW |

The version fields are compatibility checks, not authentication. A server MAY
reject a mismatched version before looking at the ticket, and a client MUST
report which field it saw. The rejection responses are in 8.10.

#### 8.9.4 Acceptance and rejection model

A server can validate the ticket at two points:

- **Synchronous**: check it before sending `0x93`/`0x9B`. On failure, send
  `0x15` (reason) or `0x98` (message) and close. The client never sees
  replication.
- **Asynchronous**: accept the transport/join, send `0x93`, and kick later
  with `0x15` when the auth verdict arrives. S18 documents a live server that
  created the Replicator before the verdict and then delivered kick reason 257
  ("authentication failure"). A client MUST handle `0x15` at any point, not
  only before `0x97`.

A third observed behaviour is a **silent stall**: the server withholds
`0x9B`/`0x81`/`0x97` for a bad or stale ticket (S15). A client MUST apply the
join timeout in 8.8 and report a validation timeout rather than waiting
forever.

Rustblox server policy:

1. If the local policy requires a ticket and the field is missing, empty,
   oversized or not equal to the configured local value, send `0x15` with a
   local reason (or `0x98` with a UTF-8 message) and close. Do not send
   `0x97`.
2. If anonymous joins are allowed, skip the value check but still enforce the
   size limits.
3. Never contact Roblox and never validate a Roblox signature.
4. Do not send `0x9B` by default. If a real client is expected to connect and
   the local policy wants a challenge, send a challenge only if the server can
   validate the answer; otherwise the client will stall at the same place a
   missing challenge would.
5. `0x93` may be sent before validation (it is network settings, not auth).
   `0x81`/`0x97`/`0x84`/`0x83` MUST NOT be sent until the local validation
   policy has accepted the session.

Rustblox client policy:

1. Send the caller's ticket in `0x8A`; never synthesize one.
2. On `0x15` or `0x98`, surface the reason and stop. Do not retry
   automatically with a different ticket; retry is the caller's decision.
3. If the join does not reach `0x81`/`0x97` within the join timeout, report
   a validation timeout.
4. If `0x9B` arrives, either answer it with a configured answer or close
   cleanly. Do not implement a solver in the transport.
5. Never log the ticket, session id or challenge blob.

#### 8.9.5 What a real client expects in the join data

This is transport-visible only; the application spec owns the payload fields.

- After `0x8A`/`0x8F`, the client expects `0x93` network settings, an
  optional `0x9B` challenge, `0x81` peer/globals, `0x97` schema/snapshot,
  `0x84` marker and `0x83` batches, in that rough order (S15). If the server
  requires the challenge and omits it, the client never receives `0x97`.
- The client acknowledges the `0x84` marker with `0x04` (reliable ordered).
  A server that does not see the acknowledgement can stall the join.
- The initial snapshot is compressed (`0x97`) and can be tens of kilobytes;
  the client expects it to be schema-consistent with the class/property ids it
  will later see in `0x83`.
- Authentication-derived fields inside `0x90`/`0x97` (join ticket object,
  encrypted server fields, test/place metadata) are application-level; see
  8.9.6 and `net-application-roblox.md`. The transport only carries them.

#### 8.9.6 Auth-derived fields in the join payload

This table lists the fields a real client's join typically carries and that
have an authentication or session-validation role. The names are the
observable JSON keys from S15 (LOW); the application spec owns their
semantics. The transport must treat every value as opaque.

| Field | Where | Role | Confidence |
|:------|:------|:-----|:-----------|
| `client_ticket` | `0x8A` | Opaque ticket issued by the caller/matchmaker | MED |
| `__joinTicket.SerializedClientFields` | `0x90` JSON | Client-side ticket fields from the join reply | LOW |
| `__joinTicket.EncryptedServerFields` | `0x90` JSON | Server-side ticket fields, opaque/encrypted | LOW |
| `APIsecurityToken` | `0x90` JSON | API/session token supplied in the join script | LOW |
| `RandomSeed1` | `0x90` JSON | Per-session random seed expected by the client | LOW |
| `SessionId` | `0x8A` JSON | Session identity; must match across the join | LOW |
| `placeId`, `gameId`, `isTeleport`, `gameJoinAttemptId`, `browserTrackerId` | `0x90` JSON / join script | Join descriptor; used by the server to resolve the place | LOW |
| `security_key` | `0x8A` | Opaque per-session key material | MED |
| `ticket_hash`, `ticket_hash - 0x0BADF00D` | `0x8A` | Self-check of the ticket bytes | MED |
| nonce / place id | `0x92` | Place/nonce verification | MED |
| schema/test metadata | `0x97` decompressed | Snapshot context; application-level | LOW |

A real client expects these values to be internally consistent. A missing
`__joinTicket`, an empty `client_ticket`, a `SessionId` that does not match
the ticket, or a `RandomSeed1` that does not match the join script is a
candidate reason for a silent stall or a later `0x15` (8.10). The transport
does not verify any of them; it only enforces lengths and preserves the bytes
end to end.

### 8.10 Server rejection paths

The following table lists the wire responses that can reject a join or a
session. Reason codes are server-defined; the only auth-specific code sourced
here is 257. Do not treat an unknown `0x15` reason as an authentication
failure.

| Condition | Wire response | Body | Confidence | Notes |
|:----------|:--------------|:-----|:-----------|:------|
| RakNet version mismatch | `0x19` Incompatible Protocol Version | `u8` server version, magic, `u64` GUID | HIGH | Offline; no join starts |
| Application version/schema mismatch | `0x8E` Protocol Mismatch or `0x15` | body OPEN / `i32` reason | LOW | `0x8E` body is not public |
| Server full | `0x14` No Free Incoming Connections; sometimes `0x15` | none / `i32` | MED | `0x14` is the stock RakNet response |
| Banned | `0x17` Connection Banned; sometimes `0x15` | none / `i32` | MED | Stock response; reason code server-defined |
| Already connected | `0x12` Already Connected | magic, `u64` GUID | HIGH | Stock response |
| Invalid product password | `0x18` Invalid Password | none | HIGH | Studio/Player marker mismatch |
| Missing/empty ticket where required | `0x15` or `0x98`, or silent stall (no `0x9B`) | `i32` / string | LOW | Silent stall observed by S15; `0x98` is a candidate |
| Auth failure (expired/invalid ticket) | `0x15` reason 257, stream reset, or silent stall | `i32` / none | LOW | 257 is the only sourced auth failure (S18); whether expiry always uses it is OPEN |
| Invalid/stale ticket or mismatched session id | `0x15` 0x0104/0x0105 family, or silence | `i32` | LOW | Codes are server-defined; S15 |
| Challenge failed or not answered | `0x15` 0x0105/0x0114, or server drain | `i32` | LOW | Candidate codes from S15; not an auth API |
| Maintenance/rejoin/load-balance | `0x15` 0x0114 or 274-277 family | `i32` | LOW | S15 reports these server codes |
| HTTP join API rejection (expired cookie) | HTTP 403 before RakNet | out of band | MED | S15; this is the matchmaker, not the game server |

A client MUST treat `0x15` as terminal for the session, regardless of state.
If replication has already started, the kick is an application-level
disconnect, not a transport reset. A server SHOULD log the reason and close
the socket; it SHOULD NOT silently drop the session unless it is deliberately
mimicking the silent-stall behaviour of a live deployment.

## 9. The application frame and compression

### 9.1 `0x83` container

`0x83` is the replication container. A message whose first byte is `0x83`
contains a chain of sub-messages:

```
83 | sub-message 1 | sub-message 2 | ... | 00
```

Each sub-message starts with a one-byte type. There is no length prefix; each
type's body is self-delimiting. The chain ends with type `0x00`. A body that
runs past the end of the message, or a chain without a `0x00` terminator, is
malformed. Empty chains (`83 00`) are legal and are used as keepalives.

This framing is confirmed by the legacy dissector (S7, S8) and the current
census (S15). It is fragile: a wrong length inside one sub-message desynchronises
the rest of the chain. Implementations MUST validate every length against the
remaining message bytes and MUST fail closed.

### 9.2 Sub-message dispatch table

| ID | Legacy name | Current role | Direction | Confidence |
|:--:|:------------|:-------------|:----------|:-----------|
| `0x00` | `ID_REPLIC_END` | chain terminator | both | HIGH |
| `0x01` | `DELETE_INSTANCE` | delete/dereference instance | both | HIGH |
| `0x02` | `NEW_INSTANCE` | create instance (spawn) | both | HIGH |
| `0x03` | `PROP` | change a property | both | HIGH |
| `0x04` | `MARKER` | in-chain marker; current character-state bootstrap | both | MED |
| `0x05` | `PING` | data-channel timing | both | HIGH |
| `0x06` | `PING_BACK` | timing reply / records | both | HIGH |
| `0x07` | `EVENT` | fire a replicated event | both | HIGH |
| `0x08` | `REQUEST_CHAR` | character request | both | LOW |
| `0x09` | `ROCKY` | anti-cheat sub-protocol | both | LOW |
| `0x0A` | `CFRAME_ACK` | transform acknowledgement / id pair | both | MED |
| `0x0B` | `JOIN_DATA` | join snapshot chunk | S→C | HIGH |
| `0x0C` | `UPDATE_CLIENT_QUOTA` | streaming quota | C→S | MED |
| `0x0D` | `STREAM_DATA` | streamed region | S→C | HIGH |
| `0x0E` | `REGION_REMOVAL` | streamed region unload | S→C | HIGH |
| `0x0F` | `INSTANCE_REMOVAL` | streamed instance removal | S→C | HIGH |
| `0x10` | `TAG` | replication phase tag (12/13) | S→C | HIGH |
| `0x11` | `STATS` | developer-console stats | S→C | MED |
| `0x12` | `HASH` | memory/security hashes | C→S | MED |
| `0x13` | `ATOMIC` | atomic reparent | S→C | HIGH |
| `0x14` | `STREAM_DATA_INFO` | streaming metadata | S→C | MED |
| `0x15` | — | unobserved/reserved | — | OPEN |
| `0x16` | — | compressed batch (current) | S→C | MED |
| `0x1B` | — | small binary item (current) | both | LOW |
| `0x1C` | — | upstream replication batch (current) | C→S | LOW |
| `0x23` | — | server clock tick (current) | S→C | LOW |
| `0x25` | — | entry batch (current) | S→C | LOW |
| `0x78` | — | script bytecode bulk (current) | S→C | LOW |
| `0xB7` | — | stop marker (current) | S→C | LOW |
| `0xB9`, `0xE3`, `0xE5` | — | unassigned current items | — | LOW |

The IDs `0x00`-`0x14` are the legacy dissector's list (S8). The IDs `0x16`
and above are current observations (S15, S9); they may belong to a newer
revision of the same dispatch space rather than a separate layer. A decoder
that encounters an unknown type MUST stop the chain, count the type, and drop
the rest of that message; it MUST NOT guess a body length.

### 9.3 Body summaries for the core sub-messages

These are transport-level summaries. The detailed property/value encoding is
in `net-application-roblox.md`.

`0x01` delete:

```
object_ref
```

`0x02` new instance:

```
object_ref | u16 class_id BE | u8 delete_on_disconnect |
property_round_1 | property_round_2 | object_ref parent
```

Each property round is a sequence of `u8 property_index` + value, ended by
`0xFF`. The property index is a schema index; the value encoding depends on
the schema. A parent reference may be null for a root/service. A class id
outside the schema is malformed.

`0x03` property:

```
object_ref | u16 property_id BE | u8 has_version |
[if has_version and sender is client: zigzag LEB128 i32 version] |
value
```

A `property_id` equal to the schema's property count denotes the explicit
Parent property and is followed by an object reference instead of a value
(S8). This special case is MED.

`0x04` marker:

```
u32 marker_id
```

The legacy byte order is big-endian (S8); the current marker acknowledgement
uses little-endian (S15). There is also a current `0x83/0x04` character-state
bootstrap (S15), which is likely a different use of the same ID; treat it as
application policy, not transport.

`0x05` ping:

```
u8 packet_version | u64 timestamp BE | u32 int1 BE |
f32 fps1 | f32 fps2 | f32 fps3 | u32 send_stats BE | u32 extra_stats BE
```

The exact field presence depends on `packet_version` and a timestamp bit
(S8). This is an application timing message; the transport does not need to
parse it beyond the leading lengths.

`0x06` ping back:

```
u8 is_ping_back | u64 timestamp BE | u32 send_stats BE | u32 extra_stats BE
```

`0x07` event:

```
object_ref | u16 event_id BE | event arguments
```

The event id indexes the schema's global event table; the argument encoding is
schema-driven.

`0x09` Rocky: `u8 subtype` followed by subtype-specific fields (five `u32`
words in subtype `0x00`, etc.). This is an anti-cheat sub-protocol; implement
it as opaque bounded bytes or reject it, never as an authentication decision.

`0x0A` CFrame acknowledgement: `object_ref | u16 property_id BE |
u8 version_count | version_count x unsigned LEB128`. Used by the client to
acknowledge a transform; MED.

`0x0B` join data: see 9.4.

`0x0C` client quota: `i32 quota_diff BE | i16 max_region_radius BE`.

`0x0D` stream data: `u8 bool1 | u8 bool2 | region_info | instance_count |
instances`. `region_info` is an application structure (three `i32` words in
the dissectors); instances are new-instance records. This is application
territory.

`0x0E` region removal: `region_info | instance_count | instances` (the
instance list is optional/compressed in current traffic; S8 shows a
compressed region for the instance list).

`0x0F` instance removal: `object_ref`.

`0x10` tag: `u32 tag_id BE`. Tag 12 marks ReplicatedFirst complete; tag 13
marks initial replication complete (S7). A client MUST NOT treat tag 13 as the
end of the connection; more streaming and physics traffic follows.

`0x11` stats: `u32 version BE` plus memory, DataStore, job and script stat
arrays and several `f32` throughput values (S8). This is developer-console
telemetry; a server MAY omit it.

`0x12` hash:

```
u8 count_or_0xFF | [if 0xFF: u8 count] | u32 nonce BE |
count x u32 hash BE | [if non-0xFF: 3 x u64 token BE]
```

The `0xFF` prefix selects the "no security tokens" form. This is an
anti-cheat/consistency message; out of scope beyond a bounded opaque parse.

`0x13` atomic: `object_ref | object_ref parent`.

`0x14` stream data info: `region_info | i32 value BE`.

### 9.4 Legacy compressed region and `0x0B` join data

A **compressed region** in the legacy profile is:

| Field | Encoding |
|:------|:---------|
| `compressed_length` | `u32` big-endian |
| `uncompressed_length` | `u32` big-endian |
| `payload` | `compressed_length` bytes |

If `compressed_length == 0`, the payload is stored uncompressed and
`uncompressed_length` is its exact byte length. If it is non-zero, the payload
is either a Zstd frame (starts with `28 B5 2F FD`) or an LZ4 block. The
convention is the same as Roblox's binary file format (S14); using it for the
network is `[INFERENCE]`, supported by the network dissectors' two-length
header and their Zstd frames (S8). A decoder MUST dispatch on the magic and
MUST verify the exact uncompressed length.

`0x0B` join data:

```
u8 0x0B | u32 instance_count BE | [if count > 0: compressed_region]
```

The count is the number of instances in the compressed stream. A count of
zero means there is no stream. The legacy joiner emits multiple `0x0B`
sub-messages when the compressed buffer reaches 80,000 bytes (S8); that is a
sender chunking policy, not a wire field. A receiver MUST accept any count of
`0x0B` sub-messages in one `0x83` chain.

### 9.5 Current compressed batch (`0x16`)

The current profile carries batches as `0x83/0x16`:

```
u8 0x16 | u8 flags | u32 compressed_length LE | u32 uncompressed_length LE |
compressed_payload | u8 trailer
```

- `compressed_length` counts the compressed payload only. It does not include
  the trailer (S15).
- `uncompressed_length` is the exact size after decompression.
- `flags` selects the algorithm. The observed value is `0x00`; a candidate
  mapping is `0x00 = Zstd`, `0x01 = LZ4`, `0x02 = stored` (`[INFERENCE]`).
  The flags byte is the "compression flag" of this frame.
- `trailer` is one byte in the observed captures; its meaning is OPEN. It is
  excluded from the compressed payload and MUST NOT be fed to the
  decompressor. A decoder should accept it, record it, and not depend on it.
- The decompressed bytes are a sequence of `0x83` chain items (not including
  the `0x83` ID or the `0x00` terminator).
- S15 observes one `0x16` per `0x83` message; it does not chain with other
  `0x16` items. A receiver SHOULD accept a chain that contains one `0x16` plus
  other items, in case the sender batches differently.

Decompression rules:

1. If `flags == 0x02` (candidate "stored"), require
   `compressed_length == uncompressed_length` and copy the payload.
2. If `flags == 0x00` (observed), require the payload to start with the Zstd
   magic and decompress exactly `uncompressed_length` bytes.
3. If `flags == 0x01` (candidate), decompress as an LZ4 block to exactly
   `uncompressed_length` bytes.
4. Any other flag: fail closed for that item; do not guess.
5. Reject if `compressed_length` or `uncompressed_length` exceeds the
   configured cap (default 8 MiB) or if the decompressor produces a different
   size.

### 9.6 Join/schema frame (`0x97`)

`0x97` is server-to-client and carries the schema plus the initial join
snapshot. Two wire forms are public:

**Current form** (S15, LOW): the body starts with a two-byte codec/version
magic, then two zero bytes, then a `u32` little-endian decompressed size, then
a Zstd frame:

```
97 | magic[2] | 00 00 | u32 uncompressed_length LE | zstd_frame
```

Observed magic pairs include `A3 CF` and `C1 8D` in different places; the
pair appears to be a codec/version selector, not a constant, and its meaning
is OPEN. `[INFERENCE]` The selector is per-place or per-client-version, not a
compression flag. A decoder SHOULD accept a configured allowlist of pairs, or
verify that bytes 3-4 are zero and that the Zstd magic is at offset 9.

**Legacy form** (S8, MED): a compressed region, i.e. `u32 compressed_length
BE | u32 uncompressed_length BE | zstd_frame`.

A dual-profile decoder can distinguish them by checking bytes 1-4: if bytes
3-4 are `00 00` and bytes 5-9 are a plausible little-endian size, use the
current form; otherwise use the legacy compressed region. `[INFERENCE]` This
disambiguation is a local decoder rule; the two forms are not distinguished by
a wire field. Validate the decompressed size exactly in both cases.

The decompressed content begins with the schema (enums, classes, properties,
events, string tables) and continues with the initial instance snapshot. That
layout belongs to `net-application-roblox.md`. From the transport's point of
view, `0x97` is one application message of up to the message cap; it may be
split by the reliability layer, but it is not chunked by `0x97` itself.

S15 mentions a "256 KiB zstd boundary" observed in a live session. That is not
a wire field; it is a sender/receiver buffering limit. A decoder MUST NOT
assume the snapshot is at most 256 KiB. It SHOULD impose its own cap and fail
closed.

### 9.7 LZ4 compressed packet wrapper (`0xA9`)

`0xA9` is a server-to-client compressed application packet (S15, LOW):

```
A9 | ULEB128 decompressed_length | LZ4 block | [optional u16 hash]
```

- `decompressed_length` is the exact number of bytes the LZ4 block expands to.
- The LZ4 block is the raw block format, not the LZ4 frame format: a token
  byte with literal-length and match-length nibbles, 15-extension runs,
  little-endian 16-bit offsets and overlapping copies.
- The optional `u16` hash trailer is present only when the sender's
  `AddHashToCompressedPayload` setting is enabled. Its endianness and hash
  algorithm are OPEN. A decoder should first try to decompress the whole
  remainder to exactly `decompressed_length`; if that fails and two bytes
  remain, retry with the last two bytes removed and treat them as a hash.
- The decompressed bytes are a complete application message, starting with
  its own message ID. The wrapper replaces the outer ID; the inner ID is not
  the `0xA9`.
- The wrapper may be preceded by a `0x1B` timestamp envelope. S15 describes a
  9-byte prefix (one `u64` timestamp); the legacy dissector's `0x1B` has two
  `u64` timestamps. See 7.3 for the heuristic.
- `0xA9` does not appear in the captured live sessions used by S15; the
  layout is from the native message handler. A receiver MUST treat it as
  optional and MUST fail closed on malformed LZ4.

### 9.8 Compression algorithm rules

This section is the normative decoder for every compressed envelope in this
spec.

```
decompress(compressed_length, uncompressed_length, bytes):
    if compressed_length == 0:
        require len(bytes) == uncompressed_length
        return bytes
    require len(bytes) >= compressed_length
    body = bytes[:compressed_length]
    if body starts with 28 B5 2F FD:
        out = zstd_decompress(body)
    else:
        out = lz4_block_decompress(body)
    require len(out) == uncompressed_length
    return out
```

Zstd:

- The 4-byte magic is `28 B5 2F FD` on the wire (the little-endian constant
  `0xFD2FB528`).
- A frame may contain raw, RLE or compressed blocks; a decoder must use a
  real Zstd implementation, not a hand-rolled block parser.
- Zstd frames carry their own content size; the protocol's length field is a
  cross-check. Both must agree.
- Reject a frame whose declared content size exceeds the configured cap.

LZ4:

- Use the LZ4 **block** format for `0xA9` and for the `flags = 0x01` candidate
  in `0x16`. Do not expect the LZ4 frame magic `04 22 4D 18`.
- The output size must equal `decompressed_length` / `uncompressed_length`
  exactly. LZ4 block decoding without a known output size is unsafe; always
  pass the expected size and reject a mismatch.
- A block that ends before producing the expected size, or that produces
  extra bytes, is malformed.

### 9.9 Chunk boundaries and size limits

| Envelope | Boundary | Limit |
|:---------|:---------|:------|
| RakNet frame | `length_bits` (u16) | 8191 bytes |
| Split message | `split_count` / `split_index` | policy cap 8 MiB |
| `0x83` chain | `0x00` terminator | policy cap 8 MiB |
| `0x0B` join data | one compressed region per sub-message | 80,000 compressed bytes per legacy chunk (sender policy) |
| `0x16` batch | `compressed_length` and the Zstd frame end | compressed/uncompressed lengths must match; trailer is outside the frame |
| `0x97` join data | one Zstd frame in the message | decompressed size must match the field; policy cap |
| `0xA9` | ULEB128 decompressed size and the LZ4 block end | decompressed size exact; optional 2-byte trailer |
| Application message | one frame payload after split reassembly | policy cap 8 MiB |

A sender MUST split at the frame boundary, not inside a compressed block. An
implementation MUST validate all length fields before allocating. It SHOULD
reject a declared uncompressed length larger than the configured cap even if
the compressed bytes are tiny (a decompression bomb).

## 10. Complete message and sub-message tables

### 10.1 Transport and control messages

| ID | Name | Dir | Body summary | Confidence |
|:--:|:-----|:----|:-------------|:-----------|
| `0x00` | Connected Ping | both | `u64` time BE | HIGH |
| `0x01` | Unconnected Ping | C→S | time, magic, GUID | HIGH |
| `0x02` | Unconnected Ping (open) | C→S | time, magic, GUID | HIGH |
| `0x03` | Connected Pong | both | ping time, pong time | HIGH |
| `0x05` | OCR1 (legacy) | C→S | magic, protocol 5, zero padding | HIGH |
| `0x06` | Reply1 (legacy) | S→C | magic, GUID, security, MTU | HIGH |
| `0x07` | OCR2 (legacy) | C→S | magic, address, MTU, GUID, version, caps | MED |
| `0x08` | Reply2 (legacy) | S→C | magic, GUID, address, MTU, security, version, caps | MED |
| `0x09` | Connection Request | C→S | GUID, time, security, password | HIGH |
| `0x10` | Connection Request Accepted | S→C | address, index, 10 addresses, ping/pong | HIGH |
| `0x11` | Connection Attempt Failed | S→C | none | HIGH |
| `0x12` | Already Connected | S→C | magic, GUID | HIGH |
| `0x13` | New Incoming Connection | C→S | address, 10 addresses, ping/pong | HIGH |
| `0x14` | No Free Incoming Connections | S→C | none | HIGH |
| `0x15` | Disconnection Notification | both | `i32` reason (Roblox) or empty | MED |
| `0x17` | Connection Banned | S→C | none | HIGH |
| `0x18` | Invalid Password | S→C | none | HIGH |
| `0x19` | Incompatible Protocol Version | S→C | protocol, magic, GUID | HIGH |
| `0x1B` | Timestamp | both | one or two `u64` timestamps + inner message | MED |
| `0x1C` | Unconnected Pong | S→C | time, GUID, magic, string | HIGH |
| `0x51`-`0x53` | MTU/probe ping 1-3 | both | body OPEN; likely time + padding | LOW |
| `0x54`-`0x56` | MTU/probe pong 1-3 | both | body OPEN | LOW |
| `0x78` | OCR2 (current) | C→S | magic + encrypted/plain tail | LOW |
| `0x7B` | OCR1 (current) | C→S | magic, protocol 5, zero padding | MED |
| `0x7D` | Reply2 (current) | S→C | magic + tail | LOW |
| `0x7E` | Reply1 (current) | S→C | magic, GUID, security, MTU | MED |
| `0xA0` | NAK | both | record list | HIGH |
| `0xC0` | ACK | both | record list | HIGH |
| `0xD0` | ACK with packet-pair bit | both | record list | LOW |

### 10.2 Application messages

| ID | Name | Dir | Body summary | Confidence |
|:--:|:-----|:----|:-------------|:-----------|
| `0x04` | Marker acknowledgement | C→S | `u32` marker (LE current) | MED |
| `0x81` | Set Globals | S→C | flags, peer id LEB, keys, service list | MED |
| `0x82` | Teach Descriptor Dictionaries | S→C | dictionary data; body OPEN | LOW |
| `0x83` | ID_DATA | both | chain of sub-messages, `0x00`-terminated | HIGH |
| `0x84` | Marker | S→C | `u32` marker (BE legacy, LE current) | MED |
| `0x85` | Physics | both | timestamped; per-instance CFrame/velocity records | MED |
| `0x86` | Touches / instance-pair stream | both | legacy: pairs + bool; current: version + 11-byte records | LOW |
| `0x87` | Chat All | S→C | instance ref + message string | LOW |
| `0x88` | Chat Team | unknown | body OPEN | LOW |
| `0x89` | Report Abuse | C→S | body OPEN | LOW |
| `0x8A` | Join Request / Submit Ticket | C→S | ticket, version, platform, session id | MED |
| `0x8B` | Chat Game | unknown | body OPEN | LOW |
| `0x8C` | Chat Player | unknown | body OPEN | LOW |
| `0x8D` | Cluster / terrain | S→C | instance ref + compressed terrain chunks | LOW |
| `0x8E` | Protocol Mismatch | S→C | body OPEN | LOW |
| `0x8F` | Preferred Spawn Name | C→S | LEB string (often empty) | MED |
| `0x90` | Client Info / Protocol Sync | C→S | flags + LEB length + JSON (current); AES binary (legacy) | LOW |
| `0x91` | Schema Sync | unknown | body OPEN | LOW |
| `0x92` | Place ID Verification | C→S | place id (`i64` BE legacy) or nonce (LEB current) | MED |
| `0x93` | Dictionary Format / Network Settings | S→C | flags, `u16` count, name/value strings | HIGH |
| `0x94` | Hash Mismatch | S→C? | body OPEN | LOW |
| `0x95` | Security Key Mismatch | S→C? | body OPEN | LOW |
| `0x96` | Request Stats | C→S | `[96 00]` or `[96 01][u32 version LE]` | MED |
| `0x97` | New Schema / Join Data | S→C | compressed schema + snapshot | MED |
| `0x98` | Kick Message | S→C | string (u32 BE length legacy) | MED |
| `0x99` | Capability Report | C→S | 14 bytes; body OPEN | LOW |
| `0x9B` | Luau Challenge | S→C, C→S | challenge blob / 9-byte answer | MED |
| `0xA1` | Client State | S→C | `[A1][u32 tick][u32 records][u32 ack][u32 flags]` + records | LOW |
| `0xA2` | Data Ping | C→S | body OPEN; time/stat candidate | LOW |
| `0xA3` | Data Ping Back | S→C | body OPEN; echo candidate | LOW |
| `0xA4` | Unreliable Data Ping | C→S | body OPEN | LOW |
| `0xA6` | Input Stream | C→S | route frame + ControlState; unreliable | LOW |
| `0xA7` | Shared String Hashes / Early Data Ping | C→S | `u16` count + N x 16-byte hashes (candidate) | LOW |
| `0xA8` | Early Auth | C→S | 103-byte auth blob; out of scope | LOW |
| `0xA9` | Compressed Packet | S→C | ULEB128 size + LZ4 block + optional hash | LOW |

### 10.3 `0x83` sub-message table (detail)

| ID | Fields | Dir | Confidence |
|:--:|:-------|:----|:-----------|
| `0x00` | none; ends chain | both | HIGH |
| `0x01` | `object_ref` | both | HIGH |
| `0x02` | `object_ref`, `u16` class, `u8` delete-on-disconnect, property rounds, `object_ref` parent | both | HIGH |
| `0x03` | `object_ref`, `u16` property id, `u8` has-version, [version], value | both | HIGH |
| `0x04` | `u32` marker / character state | both | MED |
| `0x05` | `u8` version, `u64` time, `u32`, `f32` x3, `u32` send stats, `u32` extra | both | MED |
| `0x06` | `u8` is-ping-back, `u64` time, `u32` send stats, `u32` extra | both | MED |
| `0x07` | `object_ref`, `u16` event id, args | both | HIGH |
| `0x08` | body OPEN (character request) | both | LOW |
| `0x09` | `u8` subtype + subtype fields (anti-cheat) | both | LOW |
| `0x0A` | `object_ref`, `u16` property id, `u8` count, versions | both | MED |
| `0x0B` | `u32` count, compressed region | S→C | HIGH |
| `0x0C` | `i32` quota, `i16` radius | C→S | MED |
| `0x0D` | flags, region, instances | S→C | MED |
| `0x0E` | region, instances | S→C | MED |
| `0x0F` | `object_ref` | S→C | HIGH |
| `0x10` | `u32` tag | S→C | HIGH |
| `0x11` | version + memory/datastore/job/script stats + floats | S→C | LOW |
| `0x12` | count/`0xFF`, nonce, hashes, optional tokens | C→S | LOW |
| `0x13` | `object_ref`, `object_ref` parent | S→C | HIGH |
| `0x14` | region, `i32` value | S→C | LOW |
| `0x15` | unobserved | — | OPEN |
| `0x16` | `u8` flags, `u32` comp, `u32` uncomp, compressed payload, `u8` trailer | S→C | MED |
| `0x1B` | body OPEN (current small item) | both | LOW |
| `0x1C` | body OPEN (current upstream batch) | C→S | LOW |
| `0x23` | `u32` tick (increments by 4) | S→C | LOW |
| `0x25` | body OPEN (entry batch) | S→C | LOW |
| `0x78` | body OPEN (script bytecode bulk) | S→C | LOW |
| `0xB7` | stop marker | S→C | LOW |

`object_ref` is a peer id (unsigned LEB128) followed by a `u32` instance id
little-endian; peer id zero means null (S8). The peer id is the server scope
from `0x81` or the local client scope. The detailed grammar of the value
fields, schemas and events is in `net-application-roblox.md`.

### 10.4 Direction notes

- `0x83` is bidirectional. Server-to-client chains carry replication; client
  to server chains carry client-owned instances, hydration, input-related
  updates and acknowledgements.
- `0x85` physics is bidirectional but unreliable. The client sends its owned
  assemblies; the server sends the rest. It is timestamped.
- `0x86` is listed as "touches" by the legacy sources and as an
  instance-pair/version stream by S15. The two may be different revisions of
  the same ID. Do not key behaviour on the name.
- `0x8A` is client-to-server. A server never sends it.
- `0x90`, `0x92`, `0x8F` are client-to-server in the join sequence.
- `0x93`, `0x97`, `0x81`, `0x84`, `0x98`, `0x8D` are server-to-client.
- `0x96` is client-to-server; the corresponding stats response is `0x83/0x11`.
- `0x99` is client-to-server (capability report).

### 10.5 Conflicts and version drift

- The legacy dissector calls `0x8F` `ID_PLACEID_VERIFICATION` while the ID map
  and Celery call it `ID_PREFERRED_SPAWN_NAME`; `0x92` is the place-id
  verification in the map/Celery reading. This spec follows the map: `0x8F`
  spawn name, `0x92` place id.
- `0x86` is "touches" in the legacy table and an instance-pair stream in S15.
- `0x83/0x04` is a marker in the legacy table and a character-state bootstrap
  in S15.
- `0x83/0x16` is absent from the legacy table and is a compressed batch in
  S15/S9.
- `0x84` marker endianness is big-endian in the legacy dissector and
  little-endian in the current observation; `0x04` acknowledgements are
  little-endian in the current observation.
- `0x8A` and `0x90` have materially different legacy and current layouts.
- The application ID list grew from `0x81`-`0x98` to `0x81`-`0xA9`; `0xA8`
  and `0xA9` are current-only.

## 11. Test vectors

These vectors are hand-built from the rules above. They are not copied from
any capture. Every multi-byte field is big-endian unless the text says
otherwise. Lengths are UDP payload lengths unless stated.

### V1. Unconnected ping (`0x01`)

```
01 00 00 00 00 00 00 04 D2
00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78
01 23 45 67 89 AB CD EF
```

| Field | Bytes | Value |
|:------|:------|:------|
| ID | `01` | `0x01` |
| time | `00 00 00 00 00 00 04 D2` | 1234 ms |
| magic | 16 bytes | constant |
| GUID | `01 23 45 67 89 AB CD EF` | `0x0123456789ABCDEF` |

Length 33. No length prefix and no checksum.

### V2. Unconnected pong (`0x1C`)

```
1C 00 00 00 00 00 00 04 D2
0F ED CB A9 87 65 43 21
00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78
00 15
72 75 73 74 62 6C 6F 78 3B 30 3B 31 38 31 38 3B 30 3B 30 3B 30
```

The string is `rustblox;0;1818;0;0;0`, 21 bytes. Length 56. The server ID
string is opaque; this one is only an example.

### V3. Open Connection Request 1, current and legacy

Current ID `0x7B`, compact probe with eight zero bytes:

```
7B 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78 05 00 00 00 00 00 00 00 00
```

Length 26, so the inferred MTU is `26 + 28 = 54`; a real probe uses enough
padding to reach the candidate. At 1200 bytes of MTU the UDP payload is
`1200 - 28 = 1172` and the padding is `1172 - 18 = 1154` zero bytes. Legacy
form: replace `7B` with `05`; the body is unchanged.

A receiver MUST reject a datagram longer than the candidate it is probing, and
MUST clamp a reply's MTU to its own maximum.

### V4. Open Connection Reply 1, current and legacy

```
7E 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78
0F ED CB A9 87 65 43 21
00
04 B0
```

| Field | Bytes | Value |
|:------|:------|:------|
| ID | `7E` | current; legacy is `06` |
| magic | 16 | constant |
| server GUID | `0F ED CB A9 87 65 43 21` | `0x0FEDCBA987654321` |
| use_security | `00` | off |
| MTU | `04 B0` | 1200 |

Length 28. If `use_security` were `01`, the security branch would follow; this
spec does not implement it.

### V5. Open Connection Request 2, current and legacy

```
78 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78
04 3F FF FD FE D1 88
04 B0
01 23 45 67 89 AB CD EF
00 00 00 24
00 00 00 00 00 00 2C FE
```

| Field | Bytes | Value |
|:------|:------|:------|
| ID | `78` | current; legacy is `07` |
| magic | 16 | constant |
| server address | `04 3F FF FD FE D1 88` | 192.0.2.1:53640, IPv4 inverted |
| MTU | `04 B0` | 1200 |
| client GUID | `01 23 45 67 89 AB CD EF` | example |
| supported version | `00 00 00 24` | 36 (example; meaning OPEN) |
| capabilities | `00 00 00 00 00 00 2C FE` | `CapabilityRoblox` example |

Length 46. The address inversion: `192.0.2.1` is `C0 00 02 01`; XOR with `FF`
gives `3F FF FD FE`. Port 53640 is `0xD188`.

### V6. Open Connection Reply 2, current and legacy

```
7D 00 FF FF 00 FE FE FE FE FD FD FD FD 12 34 56 78
0F ED CB A9 87 65 43 21
04 3F FF FD FE D1 88
04 B0
00
00 00 00 24
00 00 00 00 00 00 2C FE
```

Length 47. Fields as in V5, plus `use_security = 00`. Legacy ID is `08`.

### V7. Connection Request (`0x09`)

```
09 01 23 45 67 89 AB CD EF
00 00 00 00 00 00 04 D2
00
5E 11
```

| Field | Bytes | Value |
|:------|:------|:------|
| ID | `09` | |
| client GUID | `01 23 45 67 89 AB CD EF` | |
| time | `00 00 00 00 00 00 04 D2` | 1234 ms |
| use_security | `00` | |
| password | `5E 11` | Studio marker |

Length 20. The Player marker is `37 4F 5E 11 6C 45`, making the message 24
bytes. There is no length byte before the password in the Roblox reading
(MED); a stock-RakNet peer may expect one, which is an OPEN compatibility
question.

### V8. Connection Request Accepted (`0x10`)

```
10
04 3F FF FD FE D1 88
00 00
04 FF FF FF FF 00 00   (ten times)
00 00 00 00 00 00 04 D2
00 00 00 00 00 00 04 D3
```

Length 96: `1 + 7 + 2 + 70 + 8 + 8`. `system_index` is 0; the ten internal
addresses are all `0.0.0.0:0`; ping time is 1234 and pong time is 1235.
A receiver reads exactly ten entries for this profile.

### V9. New Incoming Connection (`0x13`)

```
13
04 3F FF FD FE D1 88
04 FF FF FF FF 00 00   (ten times)
00 00 00 00 00 00 04 D3
00 00 00 00 00 00 04 D4
```

Length 94: `1 + 7 + 70 + 8 + 8`. The first address is the server; the ping
time echoes the Accepted's pong time (1235), and the pong time is 1236.

### V10. ACK and NAK

ACK for datagram 10:

```
C0 00 01 01 0A 00 00
```

`C0` = ACK, `00 01` = one record, `01` = single, `0A 00 00` = sequence 10 in
`u24` little-endian. Length 7.

ACK for the inclusive range 1-3:

```
C0 00 01 00 01 00 00 03 00 00
```

`00` = range, min 1, max 3. Length 10.

NAK for datagram 11:

```
A0 00 01 01 0B 00 00
```

Length 7. The record format is identical; only the ID changes.

### V11. Frame set with one reliable-ordered frame

Payload `83 00` (an empty `ID_DATA` chain):

```
80 0A 00 00
60 00 10
07 00 00
07 00 00
00
83 00
```

| Part | Bytes | Meaning |
|:-----|:------|:--------|
| datagram flags | `80` | valid, no ACK/NAK |
| datagram sequence | `0A 00 00` | 10 |
| frame flags | `60` | reliability 3, no split |
| length bits | `00 10` | 16 bits = 2 bytes |
| reliable index | `07 00 00` | 7 |
| ordering index | `07 00 00` | 7 |
| channel | `00` | 0 |
| payload | `83 00` | `ID_DATA` + end |

Length 16. The receiver should ACK datagram 10 with V10's first record after
it validates the frame.

### V12. Split message

Two datagrams carry the same two-byte payload `83 00`, split into one byte
per frame.

Datagram 1 (sequence 2):

```
80 02 00 00
70 00 08
00 00 00
00 00 00
00
00 00 00 02
00 01
00 00 00 00
83
```

Datagram 2 (sequence 3):

```
80 03 00 00
70 00 08
00 00 00
00 00 00
00
00 00 00 02
00 01
00 00 00 01
00
```

Each datagram is 25 bytes. The frame flags `70` = reliability 3 plus split.
The split count is 2, the split id is 1, and the indexes are 0 and 1. The
reassembled payload is `83 00`; the receiver must not deliver the first
fragment on its own. ACK both datagrams.

### V13. Compressed application frame: `0x83/0x16` with Zstd

Message:

```
83
16
00
0E 00 00 00
05 00 00 00
28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F
00
00
```

| Field | Bytes | Meaning |
|:------|:------|:--------|
| `0x83` | `83` | ID_DATA |
| sub-message | `16` | compressed batch |
| flags | `00` | Zstd `[INFERENCE]` (candidate) |
| compressed length | `0E 00 00 00` | 14, little-endian |
| uncompressed length | `05 00 00 00` | 5, little-endian |
| Zstd frame | 14 bytes | decodes to `hello` |
| trailer | `00` | unknown, outside the frame |
| chain end | `00` | `ID_REPLIC_END` |

Length 27.

The Zstd frame is:

```
28 B5 2F FD   magic
20            frame header descriptor: single segment, no checksum,
              no dictionary, FCS flag 0
05            frame content size = 5
29 00 00      block header: last=1, type=raw(0), size=5
68 65 6C 6C 6F  raw block "hello"
```

Decoding it with a Zstd implementation yields exactly five bytes. The
`compressed_length` counts only the 14 frame bytes, not the trailer.

A full reliable-ordered frame carrying this message (reliable index 7,
ordering index 7, channel 0):

```
80 0A 00 00
60 00 D8
07 00 00
07 00 00
00
83 16 00 0E 00 00 00 05 00 00 00 28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F 00 00
```

The frame length is `27 * 8 = 216 = 0x00D8`, so the two big-endian bytes are
`00 D8`. The complete datagram is 41 bytes.

LZ4 variant (candidate flag `01`), same five bytes (`[INFERENCE]`):

```
83 16 01 06 00 00 00 05 00 00 00 50 68 65 6C 6C 6F 00 00
```

The LZ4 block is `50 68 65 6C 6C 6F`: token `0x50` = five literals, no match,
then `hello`. It expands to five bytes.

Stored variant (candidate flag `02`), same five bytes (`[INFERENCE]`):

```
83 16 02 00 00 00 00 05 00 00 00 68 65 6C 6C 6F 00 00
```

`compressed_length = 0`, so the payload is the raw `hello`; the declared
uncompressed length is 5.

### V14. Compressed application frame: `0xA9` with LZ4

```
A9 05 50 68 65 6C 6C 6F
```

| Field | Bytes | Meaning |
|:------|:------|:--------|
| ID | `A9` | compressed packet |
| decompressed length | `05` | ULEB128 = 5 |
| LZ4 block | `50 68 65 6C 6C 6F` | literal-only block for `hello` |

Length 8. Decompress the LZ4 block to exactly five bytes. If a `u16` hash
trailer were present, the message would end with two extra bytes; the decoder
should retry with them removed if the first pass does not close exactly.

With a one-timestamp `0x1B` prefix the message would be:

```
1B 00 00 00 00 00 00 04 D2 A9 05 50 68 65 6C 6C 6F
```

Length 17. With the legacy two-timestamp prefix it would be 25 bytes. The
number of timestamps is OPEN.

### V15. Join/schema frame `0x97` with Zstd

Current form, magic `A3 CF` and `hello` as the decompressed content:

```
97 A3 CF 00 00
05 00 00 00
28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F
```

Length 23. The size field is the decompressed length (5), little-endian; the
Zstd frame follows at offset 9.

Legacy form:

```
97 00 00 00 0E 00 00 00 05
28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F
```

Length 23. The first `u32` is the compressed length (14), the second is the
uncompressed length (5), both big-endian. A dual decoder should try the
current form when bytes 3-4 are `00 00` and the size field is plausible, and
fall back to the legacy form.

### V16. Legacy `0x0B` join chunk

```
83
0B
00 00 00 01
00 00 00 0E
00 00 00 05
28 B5 2F FD 20 05 29 00 00 68 65 6C 6C 6F
00
```

| Field | Bytes | Meaning |
|:------|:------|:--------|
| `0x83` | `83` | ID_DATA |
| `0x0B` | `0B` | join data |
| instance count | `00 00 00 01` | 1 |
| compressed length | `00 00 00 0E` | 14 |
| uncompressed length | `00 00 00 05` | 5 |
| Zstd frame | 14 bytes | `hello` |
| chain end | `00` | |

Length 29: `1 + 1 + 4 + 4 + 4 + 14 + 1`. The decompressed bytes are
application data; `hello` is only a framing placeholder.

### 11.1 Decoder checklist

For every vector and every received message:

1. Check the ID against the configured profile; reject an unknown offline ID
   or an unknown transport ID.
2. Validate every length before allocating; reject a length larger than the
   remaining bytes.
3. For ACK/NAK, validate `record_count`, each tag and each range; reject
   inverted ranges.
4. For frames, validate `length_bits`, the field presence implied by the
   reliability, and the payload length.
5. For splits, validate `split_count`, `split_index`, the split id and the
   total cap.
6. For compression, validate the declared compressed/uncompressed lengths,
   dispatch on the magic/flag, and require an exact output size.
7. For `0x83`, walk the chain and stop at `0x00`; a chain that ends early or
   overshoots the message is malformed.
8. Never answer a malformed message with a guessed reply; drop the datagram
   (and optionally NAK it) or close the session if the message was reliable
   and the stream is now desynchronised.

## 12. Open questions

Each question lists the candidate answers found in the public sources. None
of these should be resolved by guessing in implementation.

1. **Current offline ID generation.** Are `0x7B`/`0x7E`/`0x78`/`0x7D` the
   permanent current IDs, or a version-specific renumbering? Do `0x7A`,
   `0x7C` and `0x7F` have meanings? Candidate: all four are the new
   OpenConnection set, with the gaps reserved. Evidence: S15 live capture;
   legacy S7/S8 use `0x05`-`0x08`.

2. **RakNet protocol version.** OCR1 carries `5` in both the legacy dissector
   and the current capture. Is `5` still the value for the current client, or
   has it changed with the renumbering? Candidate: still 5.

3. **MTU candidate set and maximum.** Stock candidates are 1492, 1200, 576.
   The current client has been observed at 1200, and S15 mentions 1160-byte
   pads. Candidate: the client tries 1492/1200/576 and the path clamps to
   1200; 1400 may be a server maximum. The exact set is unconfirmed.

4. **MTU/clock probe bodies (`0x51`-`0x56`).** Names suggest MTU ping/pong,
   but S15's census calls them clock sync. Candidate bodies: a `u64`
   timestamp plus zero padding, or an echo of the pad payload. Not confirmed.

5. **ACK/NAK optional B/AS fields.** The Roblox dissectors read the record
   count immediately after the ID, implying the "has B/AS" bit is never set.
   Stock RakNet can insert a `float` before the count. Candidate: Roblox
   disables the field. A receiver should reject the bit rather than misparse.

6. **ACK number space.** Are ACK ranges datagram sequence numbers (the
   RakNet model and the dissectors' `DatagramNumber`) or reliable-message
   indices (one S15 note about a stalled window)? The weight of evidence is
   datagram sequence numbers; S15's note may describe a different layer or a
   bug. Confirm with a capture that retransmits a reliable message under a
   new datagram id.

7. **Retransmission timer.** S1's formula (`2*SRTT + 4*RTTVAR + 30 ms`, cap
   2 s) is RakNet's model. S15 observed the server retransmitting about every
   250 ms while its window was stalled. Candidate: the 250 ms is a fast-retry
   path, not the RTO. Confirm the actual sender behaviour.

8. **Window size.** The RakNet receive window and retransmission queue are 512
   entries (S1). S17's client log shows `netCapacity 65536`, which may be a
   byte buffer in a newer transport, not the RakNet window. Candidate: 512
   reliable entries and a 64 KiB byte window.

9. **Ordering channels in use.** The protocol supports 32. Which channels does
   Roblox use beyond channel 0? Physics, terrain and input may use separate
   channels. Candidates: all application traffic on channel 0; physics on a
   second channel. Not confirmed.

10. **Reliability of each application message.** Join and replication are
    reliable ordered; physics is unreliable (S16). Is `0x85` reliability 0 or
    1? Are `0x83/0x05` timing items sent twice (reliable and unreliable, as
    S15 observed)? Is chat reliable ordered? Candidate: follow the message's
    semantic class and accept both forms on receive.

11. **Offline password framing.** Roblox's dissector reads the password as the
    raw remainder; stock RakNet may prefix a length byte. Candidate: raw
    remainder for both Roblox profiles. Confirm against a non-Studio client.

12. **Connection password values.** Studio is `5E 11`; Player is
    `37 4F 5E 11 6C 45` in the legacy dissector. Does the current client use
    a different value, and does it vary per build? Candidate: stable product
    markers.

13. **`supported_version` and capabilities.** The OCR2/Reply2 `u32` is
    unverified; the only sourced `36` comes from `0x8A`, not OCR2. Capability
    bit names come from a dissector, not from Roblox documentation. Confirm
    the OCR2 value and the current capability mask.

14. **`0x8A` layout.** Legacy versus current field order, endianness and the
    trailing `0xC001CAFE` marker. Candidate: current form is authoritative
    for 2025-2026; legacy form is for older captures. The ticket hash
    self-check and the session-id JSON schema are not transport requirements.

15. **`0x90` layout.** Current JSON form versus legacy AES binary form. What
    are the flags list and the JSON's required fields? Candidate: the JSON is
    opaque to the transport; only the length and the join ticket matter.

16. **`0x97` magic pairs.** Observed `A3 CF`, `C1 8D` and others. Do they
    identify the schema codec version, the place, or a compression variant?
    Candidate: a per-place or per-version codec selector; accept a configured
    allowlist and verify the Zstd magic.

17. **`0x16` flags and trailer.** Is `0x00` Zstd and `0x01` LZ4? What is the
    trailing byte? Candidates: flags is an algorithm selector; the trailer is
    a hash-present flag or a checksum. Confirm with a session that sends more
    than one flag value.

18. **`0xA9` hash trailer.** Which hash, which byte order, and when is it
    enabled? Candidate: a `u16` truncated checksum of the decompressed bytes,
    enabled by a server FFlag. The wrapper itself is LZ4 block.

19. **`0x1B` timestamp count.** One `u64` (S15) versus two `u64` (S8). Maybe
    the current protocol shrank the wrapper. Candidate: accept both with a
    heuristic.

20. **`0xA7` identity.** `ID_EARLY_DATA_PING` (S9) versus
    `SharedStringHashes` (S18/S15). Candidate: the current body is a `u16`
    count plus 16-byte hashes; the name drifted.

21. **Data-ping bodies (`0xA2`-`0xA4`).** No public field layout. Candidate:
    mirror `0x83/0x05`/`0x06` (timestamp + send stats) or the connected ping
    (single `u64`). Do not invent a layout until confirmed.

22. **`0x86` semantics.** Touches versus an instance-pair/version stream.
    Candidates: legacy touches (`ref_a`, `ref_b`, bool) and current
    `[86][u8 version][records]`. They may be the same ID at different
    revisions.

23. **`0x81` prefix and peer-id encoding.** Six flag bytes (legacy) versus
    seven/eight bytes (current). Is the peer id always LEB128? Does a Studio
    connection omit the script keys? Candidate: the legacy layout is a
    subset; current adds a flag byte and a trailing byte.

24. **`0x84` endianness.** Big-endian in the legacy dissector, little-endian
    in the current observation. Candidate: current is little-endian; the
    marker is small so a wrong order is visible.

25. **`0x9B` challenge.** Out of scope, but its presence changes the join
    sequence. Does a rustblox server need to send it? Candidate: no; a
    rustblox peer can accept a join without it. A client talking to a real
    server must answer it or the join stalls.

26. **Session encryption and RUPP.** Live Roblox seals application payloads
    and wraps datagrams in RUPP. Is the seal mandatory for the current
    deployment, or is it only on some edges? This spec treats both as out of
    scope; rustblox-to-rustblox uses plaintext.

27. **Size limits.** What is Roblox's maximum reliable message size, maximum
    `0x97` decompressed size, and maximum `0x16` chunk? The public sources
    show 80,000 bytes for legacy join chunks and a "256 KiB" observed
    buffering boundary, but these are not wire fields. Candidate: 8 MiB
    policy cap for rustblox, with a smaller configurable cap for constrained
    peers.

28. **Disconnect reasons.** The `i32` reason in `0x15` has known values
    (`0x0104`, `0x0105`, `0x0114`, and higher "rejoin" codes) but no complete
    public table. Candidate: treat non-zero as a disconnect and log the value.

29. **Ticket size and format.** The ticket is a varstring. Observed live
    tickets are roughly 1-2 KiB and the `0x8A` message is 1765 bytes total,
    but there is no public maximum. Candidate: 16 KiB policy cap, with a
    hard reject above the message cap. Does the current build always use a
    LEB128 length, or did the older `u32`-length form survive in some
    captures?

30. **Auth rejection codes.** The only publicly sourced auth-specific code is
    257 ("authentication failure"). Does an expired ticket always produce
    `0x15` 257, or can it produce 0x0104/0x0105 or a silent stall? Is `0x98`
    (kick message) sent in addition to `0x15`? Candidates: 257 for the
    verdict, silence for pre-verdict drops, and a separate HTTP 403 at the
    matchmaker for an expired cookie.

31. **Is `0x9B` mandatory?** Some sessions omit the challenge; S15 saw a
    rebuilt join that received `0x93` but no `0x9B`, and replication never
    started. Candidates: the challenge is required for the current place
    versions but optional for some local/Studio sessions; a rustblox server
    can omit it for rustblox clients.

32. **Join-validation fields inside `0x90`/`0x97`.** Which JSON keys and
    schema fields are authentication-derived and which are purely
    descriptive? The application spec owns the answer; the transport treats
    the whole message as opaque. Candidate: `__joinTicket`,
    `APIsecurityToken` and `RandomSeed1` are auth/session material; the rest
    are client metadata.

33. **Server full and banned responses.** Stock RakNet has `0x14` and `0x17`,
    but a live game server may instead use `0x15` with a reason or `0x98`.
    Candidates: both paths exist; a client must accept either. The exact
    reason codes are not public.

34. **Ticket expiry semantics.** Is expiry evaluated at the matchmaker, at
    the game server, or both? Is there a clock-skew allowance? This belongs
    to the separate auth spec; the transport only carries the opaque value.

## 13. Implementation notes

These are recommendations, not wire requirements.

- Keep the reliability layer independent of the application layer. A
  `ReliableEndpoint` should expose `send(message_id, reliability, channel,
  bytes)` and `receive() -> (message_id, bytes)`, with ACKs, splits, ordering
  and reassembly hidden.
- Use monotonic time for timers; never use wall-clock time for RTO.
- Validate lengths with checked arithmetic. A 32-bit length on a 32-bit
  platform is a classic overflow.
- Cap every buffer: split buffers, reorder buffers, chain items, compressed
  output and unknown application IDs. Count unknown IDs rather than closing
  the session on the first one.
- Log the profile, the negotiated MTU, the selected ID generation, the
  capability mask and the peer id at join; these are the fields that explain
  most interop failures.
- Do not log tickets, session ids, security keys or challenge responses. They
  are opaque and sensitive.
- A rustblox server should accept both `0x8F` empty and a non-empty spawn
  name; it should not require `0xA7`, `0x90` or `0x9B` to complete a local
  join. It should require `0x8A` if the local policy requires a ticket, but
  the ticket value is opaque.
- For tests, use the vectors in section 11 and the compression decoders'
  exact-size checks. A decoder that accepts a wrong-size output is a bug.

## 14. Source-to-claim map

| Claim | Sources |
|:------|:--------|
| Magic, offline layouts, address encoding | S1, S2, S3 |
| Frame header, reliability classes, ACK/NACK records | S1, S3, S6 |
| RTO formula, 512-entry windows, 32 channels | S1 |
| Reliability semantics, receipt modes | S4 |
| Connection attempts, MTU trio, password | S5 |
| Roblox UDP port/ACK IDs/u24 record numbers | S6 |
| Application IDs, directions, join sequence, physics reliability | S7, S10, S9 |
| Field lists for `0x81`, `0x8A`, `0x90`, `0x93`, `0x97`, `0x83` sub-messages, Zstd stream, 80,000-byte join chunk | S8 |
| Current application IDs `0x98`, `0x9B`, `0xA2`-`0xA4`, `0xA7`, `0x16` | S9 |
| Data ping, retransmissions | S11 |
| Replication/physics/chat authority | S12, S16 |
| RemoteEvent reliability | S13 |
| Compressed-block convention (zero length, magic sniff) | S14 |
| Current renumbering (`0x7B`/`0x7E`/`0x78`/`0x7D`), join order, `0x16`/`0x97`/`0xA9`, ACK tags, MTU pads | S15 (LOW/MED) |
| Client log MTU 1200, ping/pong and ack counters | S17 |
| `0xA7` count/hash observation | S18 (LOW) |
| Wire-level auth carriage, ticket size/limits, version fields around the ticket | S7, S8, S15, S18 |
| Rejection paths (`0x14`, `0x17`, `0x18`, `0x19`, `0x15`, `0x98`, silent stall) | S1, S3, S7, S15, S18 |
| Auth reason 257 and asynchronous validation | S18 |
| Matchmaker HTTP 403 for an expired cookie (out of band) | S15 |

## 15. Summary of the wire in one page

```
Offline:
  01/02 ping, 1C pong
  7B OCR1 (or 05) : magic, version 5, zero pad to MTU
  7E Reply1 (or 06): magic, guid, security 0, mtu
  78 OCR2 (or 07) : magic, address, mtu, guid, version, caps
  7D Reply2 (or 08): magic, guid, address, mtu, security 0, version, caps
  09 ConnectionRequest : guid, time, security 0, password
  10 Accepted : addr, index, 10 addrs, ping, pong
  13 NewIncoming : addr, 10 addrs, ping, pong

Connected datagram:
  flags(1) | sequence u24 LE | frames
  frame: flags(1) [rel<<5 | split<<4] | bits u16 BE |
         [reliable u24 LE] [sequencing u24 LE] [ordering u24 LE + channel] |
         [split count u32 BE, id u16 BE, index u32 BE] | payload

ACK/NAK:
  C0/A0 | count u16 BE | (01 | u24 LE) or (00 | u24 LE min | u24 LE max)

Join:
  A7 hashes, 90 client info, 92 nonce, 8A ticket, 8F spawn
  93 settings, [9B challenge], 81 peer, 97 snapshot, 84 marker, 04 ack
  83 chains and 83/16 compressed batches

Auth (wire only; ticket is caller-supplied and opaque):
  8A client_ticket varstring (policy cap 16 KiB), protocol_version 36,
     platform/product, ticket-hash self-check, session id
  90 __joinTicket JSON (opaque), 92 nonce/place, A8 early auth (opaque)
  9B challenge (out of scope) and 9-byte answer
  reject: 19 version, 14 full, 17 banned, 18 product password,
          15 reason (257 auth failure observed), 98 kick, or silent stall
  no credential entry, ticket issuance/validation or anti-bot solving here

Application:
  83 chain of typed sub-messages, 00 terminator
  16 compressed batch: flags, comp u32 LE, uncomp u32 LE, zstd, trailer
  97 snapshot: magic[2], 00 00, uncomp u32 LE, zstd
  A9 LZ4: ULEB128 uncompressed size, LZ4 block, [u16 hash]
```

## 16. Implementation notes: `rbx-raknet` (2026-12-11)

These notes record where the first implementation makes a choice that this
spec labels OPEN. Each choice is isolated in the named item so a later peer
capture can change it without touching the rest of the crate. The crate is
socket-free: the UDP layer, address discovery and the local clock are supplied
by the caller.

### 16.1 Profiles and sending

- The offline decoder accepts both ID generations unconditionally, because
  section 1.1 says implementations MUST accept both on receive. The
  `OfflineProfile` value only selects which IDs an encoder writes; `Current`
  is the default, `Legacy` exists for old captures, and `Dual` emits current.
- The connected message IDs are the application IDs this spec lists; the
  `0x83` chain is walked only for the transport-owning items whose body
  lengths are self-delimiting. An unknown chain id ends parsing and hands the
  remainder to the application layer, as section 9.2 requires; the decoder
  never guesses a body length.

### 16.2 Reliability-layer choices

- **ACK/NAK number space** is datagram sequence numbers (open question 6).
  ACK/NAK datagrams consume no sequence number. The implementation also
  rejects the optional stock B/AS word: bit `0x04` set on a connected datagram
  is `Error::Unsupported`, rather than being interpreted as a record count.
  Packet-pair (`0x10`) and continuous-send (`0x08`) bits are accepted and
  ignored. This lives in `datagram::DatagramFlags::validate`.
- **RTO and retries**: the first ACK sample sets `SRTT` and `RTTVAR` to the
  sample; later samples use the 0.05 smoothing, then
  `RTO = 2*SRTT + 4*RTTVAR + 30 ms` capped at `max_rto_ms` (default 2000 ms).
  Retransmission multiplies the current RTO by `2^retries`, also capped by
  `max_rto_ms`; the 250 ms fast-retry path in open question 7 is not assumed.
  This is `session::ReliabilityEndpoint::on_rtt_sample` and `backoff`.
- **Windows**: the reliable receive window is 512 reliable indices; ordering
  and sequencing use 32 channels. The congestion window is a byte window
  initialised to one datagram payload, increased by one payload per ACK and
  halved on NAK or timeout. Split and reorder buffers are bounded by `Limits`
  (default 8 MiB, 32 concurrent splits, 512 ordered frames per channel);
  exceeding a limit is a typed error, never an unbounded buffer. This lives in
  `session::ReliabilityEndpoint` and `reliable::{ReliableWindow,
  OrderingState, Reassembler}`.
- **Retransmission indices**: a retransmitted reliable frame gets a fresh
  datagram sequence and a fresh reliable index, with the original ordering and
  sequencing indices preserved, so ordered deduplication uses the ordering
  index rather than the reliable index.
- **MTU**: candidates are 1492, 1200 and 576; the default local maximum is
  1200 (the observed value). A server selects the largest candidate that fits
  both the OCR1-inferred path MTU and its configured maximum. The IPv4
  overhead is 28 bytes and IPv6 is 48, selected from the peer address. This
  lives in `offline::{select_mtu, MtuDiscovery, OpenConnectionRequest1}`.

### 16.3 Envelope choices

- **Timestamp envelope (open question 19)**: the one- or two-timestamp form is
  selected by the heuristic in section 7.3. If the byte after the first
  timestamp is a known application ID, the wrapper is one timestamp;
  otherwise, eight further bytes followed by a known ID select the legacy two
  timestamp form. Anything else is malformed. This is
  `roblox::TimestampEnvelope::decode`.
- **`0x16` flags and trailer (open questions 17)**: `0x00` is Zstd, `0x01` is
  raw LZ4 block and `0x02` is stored. The trailer is carried through but not
  interpreted. The stored flag normally requires equal compressed and
  uncompressed lengths; V13's stored vector carries a zero compressed length
  and a five-byte body, so a zero length is also interpreted as "the body is
  the uncompressed bytes", matching the legacy region convention. This is
  isolated in `roblox::CompressedBatch::decode` and the `0x16` arm of
  `measure_chain_item`.
- **`0x97` selector (open question 16)**: any two-byte prefix is accepted when
  bytes 2-3 of the body are zero and a Zstd frame starts at body offset 8.
  This is the "verify bytes 3-4 are zero and the Zstd magic is at offset 9"
  option from section 9.6, not an allowlist. A legacy compressed region is
  tried when that shape is absent. The decoder lives in
  `roblox::decode_schema_frame`.
- **`0xA9` hash trailer (open question 18)**: decompress the whole remainder
  first and require the exact declared size; if that fails and at least two
  bytes remain, retry with the last two bytes treated as an opaque hash.
  `roblox::decode_compressed_packet`.
- **Compression features**: the crate's `zstd` and `lz4` Cargo features are on
  by default. With a feature disabled, the envelope is still validated and
  dispatched, but its payload is returned as `BatchData::Compressed` for the
  caller to decompress. No decoder guesses a size.
- **`0x83` chain**: empty chains (`83 00`) are legal; an unknown id stops the
  chain with `ChainTrailer::Unknown`; a missing terminator, a body after the
  terminator, or a length past the message is an error.
- **Application dispatch**: `Session` emits `Event::Message` with opaque bytes,
  reliability and channel. It does not interpret replication grammar.
  Connected ping (`0x00`), pong (`0x03`) and `0x51`-`0x56` probes are handled
  by the transport; `0xA0` is rejected as the transport NAK id.
- **Unsupported branches**: `use_security = 1` in Reply 1/Reply 2 is rejected
  as `UnsupportedSecurity`; OCR2/Reply2 with trailing bytes are malformed,
  so no encrypted tail is ever treated as parsed. RUPP-wrapped or sealed
  datagrams fail the valid-datagram check and become typed errors.

### 16.4 Session choices

- **State machine** is collapsed to `Disconnected -> Connecting -> Connected
  -> Closing`, as section 4 permits: `Connecting` covers OCR1, OCR2, the
  Connection Request and New Incoming Connection substeps. `Connected` is
  entered when New Incoming Connection is sent (client) or received (server);
  a server also treats the first valid connected datagram as implicit proof
  when New Incoming Connection was lost.
- **MTU/clock probes** (`0x51`-`0x56`) are passed through with their bodies
  untouched; a probe in `0x51`-`0x53` is answered with the matching
  `0x54`-`0x56` id and the same body (open question 4's echo candidate). They
  never close the session and never reach the application.
- **Disconnect reason codes** are carried as an optional big-endian `i32` and
  are not indexed against a table; empty and five-byte `0x15` both decode.
- **Ticket and password**: the connection password is the raw OCR remainder;
  the default client sends the Player marker, and `ServerPolicy` can require
  an exact value. The join ticket is not interpreted by this crate; `0x8A`
  varstrings are bounded by `Limits::max_ticket_bytes`, and no ticket is
  logged or cached by the transport.
- **Rejections**: `0x11`, `0x12`, `0x14`, `0x17`, `0x18`, `0x19` and `0x15`
  are decoded; the server emits `0x18` for a wrong configured password, `0x19`
  for a RakNet version mismatch, a configured rejection at OCR1 time, and a
  `0x15` reason on local close. `0x98` and `0x8E` remain application-level and
  are dispatched opaquely.

### 16.5 Test coverage

- Section 11's V1-V16 vectors are asserted byte-for-byte for encoders and
  field-for-field for decoders, including the Zstd, LZ4 and stored `0x16`
  variants and both `0x97` forms.
- `tests/malformed.rs` sweeps every truncation of the offline, frame-set, ACK,
  chain, schema, LZ4-packet and join-data vectors, mutates every byte of them,
  and checks declaration-bomb lengths, without panics.
- A two-session test runs the full offline handshake, then delivers 200
  reliable-ordered messages through a seeded link with 10 % loss, 5 %
  duplication and latency jitter, asserting exactly-once in-order delivery.

## 17. Implementation notes: `rbx-net` session layer (2026-12-11)

These notes cover the session layer in `crates/rbx-net/src/roblox/`. It is the
crate's only protocol layer; the host integration lives in `player`.

### 17.1 Shape

- `transport`: the [`Transport`] contract, a non-blocking `UdpTransport`, and a
  `MemoryTransport` pair. The pair owns one `LossyLink` per direction, shared
  through `Rc<RefCell<...>>` so the sender writes the queue the receiver reads;
  `Impairment` sets latency, jitter, loss and duplication. Every operation
  takes an explicit `now_ms`; the UDP transport ignores it.
- `messages`: the join and post-join envelopes (`0xA7`, `0x90`, `0x92`,
  `0x8A`, `0x8F`, `0x93`, `0x9B`, `0x81`, `0x97`, `0x84`, `0x04`, `0x98`) and
  `JoinRequest`/`JoinReply` builders that return complete messages in send
  order.
- `application`: the `0x83` chain walk (delegating the self-delimited item
  boundaries to `rbx-raknet`), `0x16` decompression, recursive `0xA9`
  decompression, and the outgoing `Stored`/`Zstd`/`LZ4` batch encoder. Payloads
  reach an `ApplicationHandler` as opaque slices.
- `session`: the client and server state machines over `rbx-raknet`, with a
  shared `Wire` driver that pushes every RakNet event into a queue before the
  owning session drains it. A `send` that detects a timeout cannot lose the
  disconnect event.
- States are `Connecting -> Joining -> Joined`, with `Rejecting -> Closing ->
  Closed`. `Rejecting` is the short window in which the reliable `0x98` kick is
  retransmitted before the offline `0x15` is sent.

### 17.2 Ticket boundary

The session decodes the `0x8A` envelope only far enough to reach the claimed
player id, the protocol version and the opaque ticket bytes. It then calls a
caller-supplied `TicketVerifier` with a borrowed `TicketRequest`:

```text
SubmitTicket::decode -> TicketRequest -> TicketVerifier -> TicketVerdict
    accepted -> VerifiedIdentity (player id only)
    rejected -> JoinRejection
```

The verifier is synchronous and is the only authentication authority. The
session:

- never parses, decodes, splits, hashes for a decision, logs or caches the
  ticket; `Debug` redacts the ticket, the security key and the session id;
- never stores the ticket past the verification call; only the returned
  `VerifiedIdentity` is retained;
- rejects a `protocol_version` mismatch before calling the verifier, which
  section 8.9.3 permits;
- sends no `0x81`, `0x97`, `0x84` or `0x83` until the verifier accepts, and
  does not hand application data to a handler before acceptance;
- sends the rejection as a reliable `0x98` kick with `JoinRejection::message`
  followed, after `REJECT_LINGER_MS` (250 ms, one retransmission window), by a
  `0x15` carrying `JoinRejection::reason_code`.

An asynchronous auth backend can still use the boundary: it answers
synchronously from a verdict cache and may call `ServerSession::reject` later
while the session is still joining.

### 17.3 Choices this implementation isolates

| Choice | Where | Value and confidence |
|:-------|:------|:---------------------|
| `0x90` pre-JSON flag-list width | `CLIENT_INFO_FLAGS` | one byte (`[INFERENCE]` from "a short flags list") |
| `0x8A` self-check hash | `ticket_hash` | FNV-1a 64, used only as a diagnostic; the real hash algorithm is OPEN |
| `0x8A` current write form | `ClientConfig::ticket_message` | current plaintext layout, unencrypted on the rustblox boundary; legacy decode accepted |
| `0x97` codec selector | `SCHEMA_MAGIC` | writes `A3 CF`; the decoder delegates to `rbx-raknet`, which accepts the shape rather than a fixed pair |
| `0x84`/`0x04` byte order | `MARKER_LITTLE_ENDIAN` | little-endian (current observation); legacy big-endian is one flip away |
| `0x81` layout | `Globals` | MED six-flag Player layout, both `u32BE` script keys present, varuint service count; the current profile's longer prefix and trailing byte are OPEN and not guessed |
| `0x9B` trailing signature | `Challenge::signature` | optional on decode (32 bytes when present), absent in the shorter transport form; absent in the encoder if `None` |
| `0xA7` body | `EarlyData` | `u16LE` count + 16-byte hashes (LOW observation); optional and never required before a join |
| `0x16` trailer | `encode_batch_item` | encoded as zero, carried through and ignored on decode (open question 17) |
| Rejection reason codes | `JoinRejection::reason_code` | rustblox-local `0x0201`-`0x0209`; wire code `257` reads as `BadHash` (`rtcio-app.md` §8.7), not proof of an invalid ticket; every other non-zero code is `Other(code)` (spec 8.10 leaves these server-defined) |
| Compression encoders | `encode_batch_item` | `ruzstd` for Zstd (`0x00`), `lz4_flex` block for LZ4 (`0x01`), raw for stored (`0x02`); `rbx-raknet` remains decode-only |

The join also treats the `0x0BADF00D` relation and `0xC001CAFE` trailer as
format markers, never as identity proof (section 8.3).

### 17.4 Ordering, keepalive and rejection mapping

- The server sends `0x93` as soon as `0x90` arrives. Once the verifier accepts
  and `0x90` is present, it sends the optional `0x9B`, waits for the answer,
  then sends `0x81`, `0x97` and `0x84`. It reports `Joined` and permits
  application sends only after the client's `0x04` echo. The client reports
  `Joined` only after `0x81`, `0x97` and `0x84` and its `0x04` echo; it
  tolerates `0x93` and `0x9B` before or after its own `0x8A` (section 8.1).
- The client sends `0xA7` (when configured), `0x90`, `0x92` (when configured),
  `0x8A` and `0x8F`, in that order, on the reliable-ordered channel.
- Join timeout defaults to 30 s on both sides and produces
  `JoinRejection::Timeout`.
- Both sides send an empty `0x83` chain after 10 s of application silence as a
  keepalive; RakNet's connected ping continues underneath.
- `0x14`, `0x17`, `0x18` and `0x19` are RakNet offline paths configured
  through `rbx-raknet`'s `ServerPolicy`. The session maps them to
  `ServerFull`, `Banned`, `InvalidPassword` and `VersionMismatch`; it also maps
  remote `0x15` reason codes and a kick without a reason (`Other(0)`).
- The `0x83` chain walk stops at an id whose body length needs the application
  schema. Each delimited item and the unknown remainder are dispatched as
  opaque payloads; an empty chain (keepalive) dispatches nothing.

### 17.5 Test coverage

- Exact hex vectors for the client join (`0x90`, `0x92`, `0x8A`, `0x8F`, with
  and without `0xA7`), the server reply (`0x93`, `0x9B`, `0x81`, `0x97`,
  `0x84`), the `0x04` echo, the `0x98` kick and both `0x8A` layouts.
- A memory pair completes a join and asserts the event order on both sides;
  application payloads then cross in both directions over a seeded link with
  10 % loss, 40 ms jitter and 2 % duplication, including a Zstd `0x16` batch.
- Every typed rejection is exercised end to end: expired and invalid ticket,
  version mismatch, server full, banned, invalid product password, challenge
  failure and join timeout.
- Malformed post-join `0x81`, `0x93`, `0x83/0x16`, `0x97` and `0x98` messages
  return `Error::Decode` and leave the session usable; no decoder panics.
- Keepalive runs for 45 s of virtual idle time without a disconnect.
- `udp_loopback_joins` is `#[ignore]`d and binds real sockets on 127.0.0.1.

### 17.6 Remaining `[INFERENCE]`-level fields

The table in 17.3 is the authoritative list. In one line: the `0x90` flag
width, the `0x8A` ticket-hash algorithm, the `0x97` selector meaning, the
`0x84` byte order, the current `0x81` prefix, the `0x9B` signature presence,
the `0xA7` meaning, the `0x16` trailer, and the rejection reason codes are
inferences or local policy. Every one is isolated so a capture can replace it
without touching the state machines. The Rust wire shapes that are not
inferences (`0x8A` current field order, `0x93` `u16` lengths, `0x9B` field
order, `0x83` framing, `0x16` length layout) follow the MED/current tables in
sections 8 and 9.

## 18. Implementation notes: RUPP envelope (2026-12-12)

`rbx-net`'s `roblox::rupp` module implements section 5.6a:

- `RuppHeader::phase1` builds `01 00 | u16be total_len | token TLV | endpoint
  TLV`; `RuppHeader::decode` accepts a header whose token TLV version is 1 or
  2, preserves TLV `0x02` as the endpoint, and keeps unknown TLVs in
  `extra`.
- `RuppTransport` wraps another `Transport`: it appends the header to every
  outgoing datagram, strips a received header, records the newest TLV `0x02`
  as the endpoint echo, and records a version-2 TLV1 in `server_token`
  without ever adopting it as the send token. A received datagram without
  the marker is passed through unchanged, so a rustblox server and the live
  edge share one transport path.
- Live client wiring (`crates/player/src/engine/live.rs::live_endpoint`)
  prefers `UdmuxEndpoints[0]` plus `TokenValue` when both are present and
  otherwise dials the first advertised address directly. The inner endpoint
  TLV is `MachineAddress:ServerPort`.
- Synthetic vectors cover the 31-byte phase-1 header, the token-only header,
  version-2 tokens, unknown TLVs, payload preservation, every truncation and
  a memory-pair round trip.

The OCR2 tail, the handshake boxes and the steady AEAD now live in
`crates/rbx-net/src/roblox/join_security/` (`aead`, `keys`, `session_crypto`,
`secure_transport`), specified by `docs/spec/join-security.md` sections 1-2:

- `LiveSessionCrypto` generates the X25519 keypair, derives
  `K_a`/`K_b` from `SHA-512(DH ‖ client_pub ‖ server_pub)`, seals OCR2 and
  opens Reply 2; the Reply 2 session key re-derives the steady pair with the
  opposite (`DH ‖ server_session_pub ‖ client_pub`) transcript.
- `SecureTransport` sits inside the RUPP wrapper: it replaces `rbx-raknet`'s
  plaintext OCR2 with the sealed message (padded to the RUPP-aware
  `mtu - 40` budget measured from the capture), synthesizes the plaintext
  Reply 2 that `rbx-raknet` parses, and seals/opens every later datagram as
  `ct ‖ u16 counter_hint ‖ tag16` with the ±0x8000 counter reconstruction.
- The cipher is ChaCha20-Poly1305 with the original 8-byte nonce and 64-bit
  block counter, built from the audited `chacha20`/`poly1305` primitives;
  keys are zeroizing and never printed.
- Synthetic vectors cover the KDF, handshake box, steady framing, a
  spec-following server opening the OCR2 box, tamper rejection, counter
  reordering and the RUPP total-length rules.

What remains open is the live preauthentication token chain: the official
header carries `tag 0x12 | 33-byte chain` and the box echoes both the chain
and a 32-byte paired value, and the edge drops a message without a valid
chain. Generating it needs the Rupp token processor's inputs (`TokenValue`,
`PepperId`, `TokenGenAlgorithm`, `RandomSeed1`) and the runtime `PreAuthKey`
setting; see section 5.6a.1 and `join-security.md` Q4. The QUIC path and the
`0x9B` solver are also still open (Q6).
