# QUIC / RbxTransport game transport

Status: first live-complete draft. Binary pin `0.750.0.7502041`; every
observed join reported `RccVersion = 0.750.0.7502040`.
Scope: the transport the 0.750 join scripts advertise through `NetStackPort` /
`NetStackTokenValue` / `NetStackConfig`: QUIC v1 over UDP, TLS 1.3, and
Roblox's RtcIo multiplexing above it. This document supersedes the RbxTransport
notes in `net-transport-roblox.md` §5.6a.1 and `join-security.md` §6 where they
disagree; see §9 for the corrections.

Sources: public protocol documentation (QUIC v1, TLS 1.3, HTTP/3, WebTransport)
and black-box live probes against a real join. The client-side facts were
recovered from the pinned binary as behaviour only (string/RTTI references and
wire layouts; no pseudocode is reproduced). Every value that is session
material (join tokens, server Retry tokens, TLS secrets) is redacted.

Confidence labels: **HIGH** = observed live and/or directly recoverable from
the wire/loader data; **MED** = one strong source or indirect evidence;
**LOW/OPEN** = untested or ambiguous. “Live” means a read-only probe against a
fresh Game Join response in this study.

## 1. Verdict

A stock QUIC v1 client can reach the live RbxTransport edge and complete a TLS
1.3 handshake with only two join-script values: the RakNet/edge token
`TokenValue` and the advertised endpoint. The edge answers a correctly wrapped
QUIC Initial with a QUIC **Retry**, then completes TLS with a self-signed
certificate whose SHA-256 matches `NetStackConfig.certHashes[0]`.

The transport does **not** use the RakNet OCR2 preauthentication chain. No
`PreAuthKey`, KeyRing material, echo pair or `kex_version` box appears in the
QUIC/TLS handshake. The transport authenticates with:

1. the RUPP edge token (`TokenValue`) in every UDP datagram,
2. TLS 1.3 to a certificate pinned by `NetStackConfig.certHashes`, and
3. 32-byte directional keys exported from the TLS session
   (`EXPORTER-RBX-session-crypto-c2s` / `-s2c`) for the RtcIo layer.

**Go/no-go: GO for a transport implementation, conditional on the application
handshake.** We have not yet sent the game join (`0x8A`) over RtcIo or observed
the first application bytes the official client sends. Everything up to and
including the TLS handshake is proven live; the RtcIo app handshake and
`0x8A` carriage are the remaining implementation risk. There is no evidence
that this path needs key material we do not have.

| Claim | Confidence |
|---|---|
| Game transport is QUIC v1 + TLS 1.3 over UDP | HIGH (live handshake) |
| Edge target is `UdmuxEndpoints[0]` + `NetStackPort` | HIGH (live Retry/handshake from that target) |
| QUIC datagrams must be RUPP-wrapped | HIGH (bare Initial is silently dropped) |
| RUPP token 1 is the join's `TokenValue`, not `NetStackTokenValue` | HIGH (A/B live, both transports) |
| TLS server cert is pinned by `certHashes[0]` = SHA-256(DER) | HIGH (live cert capture and join comparison) |
| Native ALPN is `rbx-rtcio` | HIGH (live handshake; binary string) |
| WebTransport ALPN is `h3`; `webtransport-h3`/`h3-29` are not accepted | HIGH (live ALPN probes) |
| RtcIo reliable channel header is 7 bytes, magic 6 | HIGH (binary parser + init) but not yet live-observed |
| No OCR2/KeyRing material is used by the QUIC transport | MED–HIGH (handshake completes without it; no code path found) |
| WebTransport CONNECT is accepted with a stock client | OPEN (TLS completes; CONNECT got no response) |
| `0x8A` is carried over RtcIo and is accepted by a live server | OPEN (not yet observed) |

## 2. Endpoint discovery

### 2.1 Join-script fields

A fresh Game Join v1 response for place `920587237` (`status = 2`,
`RccVersion = 0.750.0.7502040`, `PlaceVersion = 1838`) carries the fields below.
Values in angle brackets are session material and are not reproduced.

| Field | Shape | Role | Confidence |
|---|---|---|---|
| `MachineAddress` | dotted IPv4 string | inner RCC address, private (e.g. `10.206.17.140`); never dialled | HIGH |
| `ServerPort` | integer | inner RCC RakNet port | HIGH |
| `UdmuxEndpoints` | array of `{Address, Port}` | public edge VIP; `Port` equals `ServerPort` in all samples | HIGH |
| `NetStackPort` | integer | UDP port of the QUIC edge listener | HIGH |
| `NetStackTokenValue` | base64, 24 chars → 16 bytes | transport selector; SNI token (not the RUPP token) | HIGH for shape; MED for exact use |
| `TokenValue` | base64, 24 chars → 16 bytes | RUPP edge token; **required in RUPP TLV1** | HIGH (live A/B) |
| `NetStackConfig` | percent-encoded JSON string | TLS/RtcIo parameters; see 2.2 | HIGH |
| `GameFqdn` / `gameFqdn` | string or null | optional precomputed qdmux hostname; null in every 0.750 sample | HIGH |
| `RccVersion` | string | RCC build (`0.750.0.7502040`); not an endpoint | HIGH |
| `PlaceVersion` | integer | place version; not an endpoint | HIGH |
| `ClientPublicKeyData`, `EphemeralEarlyPubKey`, `PepperId`, `TokenGenAlgorithm`, `RandomSeed1` | — | RakNet OCR2/pepper material; not used by this transport | HIGH (no use observed) |

### 2.2 `NetStackConfig`

Percent-decoding yields one JSON object, observed length 158 bytes:

```json
{
  "pubKey":     "<base64, 32 bytes>",
  "port":       59042,
  "caps":       "<base64, 12 bytes>",
  "certHashes": ["<base64, 32 bytes>"]
}
```

* `port` equals `NetStackPort` in every sample. HIGH.
* `certHashes[i]` are SHA-256 hashes of the DER server certificate. The first
  hash matched the live TLS leaf certificate byte-for-byte in every capture
  where it was checked. HIGH. A rotating server may present more than one.
* `pubKey` is a 32-byte key, not the certificate's SPKI, raw P-256 point, or
  `certHashes[0]`. It is consistent with the binary's RPK identity mode
  (`TlsContext::initServerWithRpk`, `QuicCryptoRpkClientContext`). In the live
  deployment the server used X.509, so `pubKey` was not exercised. MED for RPK
  pin; exact semantics OPEN.
* `caps` is 12 opaque bytes (96 bits). It is the capability value carried to
  the edge and used by the WebTransport path. HIGH for shape; semantics OPEN.

### 2.3 Hostname and target

The official client generates a qdmux hostname when the join carries no
`GameFqdn` (binary format string
`{}-{}-{}.{}.qdmux.roblox.com`, 0x106b47ee7; builder 0x102be36ac). The four
fields are:

```
{token_hex}-{rcc_ipv4_hex}-{rcc_port_hex}.{udmux_ipv4_hex}.qdmux.roblox.com
```

* `token_hex`: 16-byte token, lowercase hex (32 chars). The transport token
  field is `NetStackTokenValue` by role; the live edge also accepted `TokenValue`
  in this label, so the label is not itself an authentication check. MED.
* `rcc_ipv4_hex`: `MachineAddress` bytes, 8 hex chars.
* `rcc_port_hex`: `ServerPort` as big-endian u16, 4 hex chars.
* `udmux_ipv4_hex`: `UdmuxEndpoints[0].Address` bytes, 8 hex chars.

Live DNS check: the generated name resolves to the `UdmuxEndpoints[0].Address`
VIP. Randomizing the first three labels still resolves (DNS only maps the last
label to the VIP); the edge/SNI parser is the authority for routing. HIGH that
the name resolves; MED for which fields the edge validates.

Dial target and port:

| Item | Value | Confidence |
|---|---|---|
| UDP target | `UdmuxEndpoints[0].Address` : `NetStackPort` | HIGH (live Retry and handshake) |
| Inner endpoint | `MachineAddress` : `ServerPort`, carried in RUPP TLV2 | HIGH |
| `NetStackConfig.port` | equals `NetStackPort`; use it if `NetStackPort` is absent | HIGH |
| `UdmuxEndpoints[0].Port` | equals `ServerPort`; **not** the QUIC port | HIGH |
| `MachineAddress:ServerPort` as UDP target | private/undialable; do not connect | HIGH |

Endpoint observations (six of many joins; all place `920587237` unless noted):

| Machine:ServerPort | Udmux VIP:Port | NetStackPort | `GameFqdn` |
|---|---|---|---|
| `10.206.17.140:52256` | `128.116.5.33:52256` | 59042 | null |
| `10.9.10.33:61607` | `128.116.44.33:61607` | 51484 | null |
| `10.9.4.133:62396` | `128.116.44.33:62396` | 64376 | null |
| `10.9.6.221:53864` | `128.116.44.33:53864` | 50619 | null |
| `10.206.15.162:53480` (place `2753915549`) | `128.116.5.33:53480` | 57651 | null |
| `10.34.5.197:63288` (place `1818`) | `128.116.31.33:63288` | 59109 | null |

The VIP, inner RCC and both ports change per join/job. Endpoint selection is
per-RCC, not per-place. HIGH.

## 3. UDP envelope: RUPP

Every UDP datagram to/from the edge is wrapped in the same RUPP prefix used by
the RakNet edge path. The prefix precedes the entire QUIC datagram (including
coalesced QUIC packets).

```
byte 0      : 0x01        prefix version/marker (accepted values 0x01, 0x03, 0x04)
byte 1      : 0x00        flags
bytes 2..3  : u16 BE      header length = total prefix length (>= 4), payload follows
bytes 4..   : TLVs        tag u8, length u8, value[length]
```

TLVs observed and exercised live:

| Tag | Length | Value | Direction | Confidence |
|---|---|---|---|---|
| `0x01` | `0x11` | token version byte + 16-byte token | both | HIGH |
| `0x02` | `0x06` | IPv4 `MachineAddress` (4 bytes) + `ServerPort` (u16 BE) | client→edge | HIGH (required) |
| other | any | ignored/skipped by the edge's parser; may include trace id, VIP, reverse endpoint, reply metadata | both | LOW |

Rules proven live:

* The client token in TLV1 is the join's **`TokenValue`**, with version byte
  `0x01`. Putting `NetStackTokenValue` in TLV1 leaves the edge silent on both
  the RakNet and QUIC ports. HIGH (A/B on fresh joins).
* TLV2 with tag `0x02`, length `6` is required for the edge to accept the
  packet; using tag `0x06` (a valid tag elsewhere in the parser) is silently
  dropped. HIGH.
* The server's Retry carries TLV1 with version byte `0x02` and a new 16-byte
  server token, and no TLV2. The client keeps its own join `TokenValue`
  (version `0x01`) in subsequent datagrams. Token-adoption matrix (2026-12-12,
  re-run after fixing the GRO-coalescing receive bug in `rbx-rtcio`, which had
  dropped all but the first datagram of a coalesced receive):
  - **Keep the join token** (every run): Retry, TLS 1.3, exporter and RtcIo
    channels complete.
  - **Adopt the server token immediately / before the first server packet**
    (`AdoptServerToken`): after the Retry the edge stops answering; no server
    Initial, client PTO, connect timeout. HIGH (unchanged by the receive fix).
  - **Adopt after the first server packet**
    (`AdoptServerTokenAfterFirstServerPacket`): previously recorded as a
    20-server-Initial PTO loop; that run was measured through the dropping
    adapter. After the fix one probe run completed TLS/ALPN/exporter/channels
    (11 server Initials), while one live-join run still stalled in Handshake
    PTO. MED and variable; not a hard rejection.
  **Official-client capture (2026-12-12):** the client adopts the server's
  `kind 0x02` token from the third Initial onward and the edge keeps
  answering; see `rtcio-prefix.md` §6. Treat "keep the join token until the
  server's first reply" as HIGH; immediate adoption as HIGH-negative; later
  adoption as MED.
* Every QUIC reply observed from the edge was RUPP-wrapped. A receiver should
  still accept a bare QUIC packet defensively, but no such reply was seen on
  this transport. HIGH for the observed direction; the bare form is only a
  robustness allowance.

Canonical client datagram:

```
01 00 00 1f
01 11 01 <16-byte TokenValue>
02 06 <MachineAddress 4> <ServerPort u16be>
<QUIC datagram>
```

Header length is 31 (`0x001f`); a 1200-byte QUIC Initial becomes a 1231-byte
UDP payload. The edge's Retry datagram:

```
01 00 00 17
01 11 02 <16-byte server token>
<QUIC Retry (113 bytes)>
```

Header length is 23 (`0x0017`); total 136 bytes. Token bytes are redacted.

## 4. QUIC and TLS

### 4.1 QUIC

* Version: QUIC v1 (`0x00000001`), UDP. HIGH (live packets).
* Port: the advertised `NetStackPort`. UDP port 443 and the Udmux
  `ServerPort` were both silent in direct probes; the server is not on a
  fixed 443 listener. HIGH (live).
* Client Initial: 1200 bytes (padded), SA len 1200, carrying a TLS ClientHello.
  A bare (non-RUPP) Initial is silently dropped. HIGH.
* The edge answers with a QUIC **Retry** (server SCID 20 bytes; Retry token in
  the QUIC packet). In many runs the client receives a second Retry after its
  post-Retry Initial; each Retry may carry a new SCID/token. Implement standard
  QUIC Retry processing and retransmission/timers. HIGH that Retry is required;
  MED for why two are sent (edge/backend layering).
* A client without timer-driven retransmission sees an ACK-only server Initial
  and no progress. Implement `handle_timer`/PTO retransmission. HIGH
  (probe-observed; not a server rejection). **Capture caveat (2026-12-12):**
  earlier flight traces were taken through `rbx-rtcio`'s GRO-coalescing bug,
  which kept only the first datagram of a coalesced receive. With the fixed
  adapter the keep-join-token run processes the server's single 1200-byte
  Initial datagram (Initial + Handshake CRYPTO coalesced) in full and
  completes TLS; the earlier "server Initial then nothing" observation does
  not reproduce for that mode. Immediate token adoption still stalls.
* After the handshake the server opens its own app-0 and app-4 control
  streams on server-initiated unidirectional streams: a 7-byte RtcIo header
  (app, channel slot `0x20`), then `80 00 00 02 00 00` (4-byte size prefix
  length 2, payload `00 00`). A keep-token join then closes with
  `APPLICATION_CLOSE` error code 0 (empty reason) 11 ms after the client's
  first join data; adopt-immediate stays silent; adopt-after is variable.

### 4.2 ALPN

| ALPN | Result | Confidence |
|---|---|---|
| `rbx-rtcio` | TLS 1.3 handshake completes; native RtcIo mode | HIGH |
| `h3` | TLS 1.3 handshake completes; HTTP/3/WebTransport mode | HIGH |
| `webtransport-h3` | no handshake | HIGH |
| `h3-29` | no common ALPN (QUIC error 376) | HIGH |

The native client's primary mode is `rbx-rtcio`. `h3` exists for the
WebTransport variant (`DebugRbxTransportClientUseWt` flag). Implement
`rbx-rtcio` first.

### 4.3 SNI

TLS SNI is the generated qdmux hostname from §2.3. DNS is not the routing
authority; the SNI is. A client must send the full name, not the VIP.
The binary validates the SNI and has an `Invalid QUIC SNI` rejection path.
HIGH for the name form; MED for which labels the edge enforces.

### 4.4 Server certificate and pinning

Observed live leaf:

| Property | Value |
|---|---|
| Version | X.509 v3 |
| Subject / Issuer | `CN=Roblox RtcIo WebTransport` (self-signed) |
| Key | ECDSA P-256 |
| Signature | ecdsa-with-SHA256 |
| SAN | none |
| BasicConstraints | critical, `CA:FALSE` |
| Validity | about 12 days (e.g. 2026-12-12 17:01:37Z → 2026-12-24 17:01:36Z) |
| DER size | 336–338 bytes |
| SHA-256(DER) | equals `NetStackConfig.certHashes[0]` (verified on multiple sessions) |

The certificate rotates: eight captured sessions presented four distinct
SHA-256 values, and each captured certificate matched a `certHashes` entry in
at least one join for the same edge. Rotation interval and pin-list lifetime
are OPEN; a client must re-read `certHashes` for every join.

Policy:

* A client must **not** use standard chain/hostname verification. The leaf is
  self-signed, has no SAN, and is not issued by a public CA. Stock verification
  fails with `Certificate does not contain any subjectAltName`.
* A client must compute SHA-256 over the DER leaf and require it to equal one
  of `NetStackConfig.certHashes`. This is the pin. HIGH.
* `pubKey` is a separate 32-byte RPK-mode pin, not used by the live X.509
  deployment. Do not compare it with the X.509 key. MED.
* Our stock probe configured and sent no client certificate, and the handshake
  completed; the live server therefore does not require mutual TLS. A
  `CLIENT_CERT` pin was not exercised and the official client's client-cert
  behaviour is not observed. HIGH for the live deployment; OPEN for any
  optional client certificate.
* TLS 1.3, observed cipher `TLS_AES_256_GCM_SHA384`. Do not assume it is the
  only accepted cipher; offer a normal TLS 1.3 suite set. MED.

### 4.5 TLS exporter keys

After the handshake the client derives two 32-byte keys with the TLS exporter
(RFC 8446 §7.5), empty context:

```
c2s = TLS-Exporter("EXPORTER-RBX-session-crypto-c2s", "", 32)
s2c = TLS-Exporter("EXPORTER-RBX-session-crypto-s2c", "", 32)
```

Binary evidence: label strings at 0x106765f40 / 0x106765f60, length 0x20,
empty context, in the function at 0x1031a0b2c. The transport carries an
`RBX::Security::QuicSessionCrypto` class, separate from the RakNet
`SessionCrypto`, and the exporter is the only keying operation in that path
(the string `exportKeyingMaterial returned nullopt on a live connection` is
from this code). HIGH for labels/length; MED for the exact wiring into
`QuicSessionCrypto` and for how the RtcIo layer applies the keys (per-direction
AEAD nonce/record format not yet captured).

### 4.6 Client configuration requirements (live, 2026-12-12)

A stock rustls 0.23.48 client must override the ring provider's default key
exchange order. `rustls::crypto::ring::default_provider()` lists
`ALL_KX_GROUPS = [SECP384R1, X25519, SECP256R1]`
(`rustls-0.23.48/src/crypto/ring/mod.rs`), and TLS 1.3 sends a key share only
for the first group. The edge then answers a TLS 1.3 **HelloRetryRequest**
selecting x25519; the client sends its second ClientHello (Initial CRYPTO
offset equal to the first ClientHello length) and the edge ignores it, so the
handshake stalls after the HRR even though the QUIC Initial keys are correct
(the server's Initial decrypts with the Retry-SCID seed). HIGH (live trace:
server Initial plaintext is a 56-byte HRR, rustls logs
`Got HRR HelloRetryRequest ... key_share: X25519`, the edge retransmits its
Initial and never answers CH2).

The official client's first ClientHello carries an x25519 key share and no
HelloRetryRequest is observed (`rtcio-prefix.md` §4). Configure the provider
explicitly:

```
kx_groups = [X25519, SECP256R1, SECP384R1]
```

With that order the first ClientHello carries an x25519 share; the live
handshake then completes (ServerHello, certificate pinned by `certHashes`,
TLS exporter, RtcIo channel open, first application bytes) in about 45 ms to
the server's ServerHello. HIGH.

Roblox's private ClientHello extensions `0xff00` and `0xff02`
(`rtcio-prefix.md` §4) are **not required** for the handshake: a ClientHello
without them still completes TLS and reaches the first RtcIo application
bytes once the x25519 share is present. HIGH for the observed live edge.

The SNI in the successful live ClientHello is the edge address string
(`rtcio-prefix.md` §4); the qdmux hostname form remains a fallback. The
successful ClientHello offers TLS 1.3 suites `0x1302`, `0x1301`, `0x1303`.

## 5. WebTransport mode (`h3`)

The binary also implements WebTransport over HTTP/3 (ALPN `h3`). This is a
separate mode from native `rbx-rtcio`; the native client is expected to use
`rbx-rtcio` unless the `DebugRbxTransportClientUseWt` flag selects WebTransport.

Observed/recovered request shape:

* HTTP/3 CONNECT on a client bidirectional stream:
  * `:method = CONNECT`
  * `:protocol = webtransport`
  * `:scheme = https`
  * `:authority = <qdmux hostname>`
  * `:path = /wt?X-Rbx-Capabilities=<caps>`
  * `X-Rbx-Capabilities: <caps>`
* The path begins with `/wt?` (binary string 0x106b80208); the header name is
  `X-Rbx-Capabilities` (0x106762720). The query value is built from the same
  capability value; whether the client percent-encodes it was not visible in
  the live CONNECT attempt, so a client should try both raw and
  percent-encoded forms.
* The response must contain **session metadata** and **valid capabilities**;
  the client logs and rejects responses that lack either. A close capsule may
  carry `X-Rbx-Close-Reason: utf8-v1`. MED (binary) / OPEN (wire names of the
  metadata field).
* `caps` encoding was tried as the join's base64 string; hex/raw variants were
  not accepted by our probes. The exact `caps` encoding and the required
  capability bits are OPEN.
* Live result: TLS 1.3 and ALPN `h3` complete; a stock aioquic WebTransport
  CONNECT to `/wt?X-Rbx-Capabilities=<base64 caps>` with the same header
  produced no response in repeated runs. Native `rbx-rtcio` is the proven path.
  Do not block the native implementation on WT.

## 6. RtcIo application protocol

Above QUIC the client speaks Roblox's own RtcIo multiplexing. It is not
WebTransport streams with Roblox messages inside; for the native ALPN it is
QUIC streams and QUIC DATAGRAM frames with an RtcIo channel header.

### 6.1 Reliable channels (QUIC streams)

Each reliable channel is a QUIC bidirectional stream. The first 7 bytes of the
stream are a channel header; the channel payload follows immediately.

```
byte 0 : 0x06        channel-header magic (runtime constant; see 6.2)
byte 1 : 0x01        channel-header version
byte 2 : app         application id, 0..8 accepted by the parser
bytes 3..6 : u32 BE  channel id
```

Confidence: HIGH for the parser layout (binary parser at 0x103134836; magic
initializer returns `6`), MED until live-observed on a real channel. Whether
the first channel is opened immediately or after a control message is OPEN; a
server-side receiver in our probes did not send channel data before the client
did.

### 6.2 Application ids and control messages

Recovered application names (strings at 0x106b823b2 onward):

```
RbxTransport_Control
RbxTransport_Reserved1..3
DummyService
StudioRemoteDebug
TeamTestCoordinator
UnknownApplication
```

The numeric mapping is only partly known. The parser accepts app bytes 0..8.
App 0 with channel id `0xffffffff` takes a special connection-initialisation
path in the binary (MED). `RbxTransport_Control` is the likely control app, but
its numeric id and the game-replication app id are OPEN.

Control-event names (registered event names, not wire strings):

```
RbxTransport/RtcIo/Remote/Handshake
RbxTransport/RtcIo/Remote/AcceptConnection
RbxTransport/RtcIo/Remote/AcceptH3
RbxTransport/RtcIo/Remote/AcceptWtSession
RbxTransport/RtcIo/Remote/NewAppConnection
RbxTransport/RtcIo/Remote/StreamAccepted
RbxTransport/RtcIo/Remote/StreamClose
RbxTransport/RtcIo/Remote/Ack
RbxTransport/RtcIo/Remote/Loss
RbxTransport/RtcIo/Remote/FlowControl
RbxTransport/RtcIo/Remote/ConnClose
RbxTransport/RtcIo/Remote/AppControl
RbxTransport/RtcIo/Remote/AppFin
RbxTransport/RtcIo/Remote/OpenUnreliableChannel
```

These are application-level events/log names; their wire encoding is not yet
captured.

### 6.3 Unreliable channels (QUIC DATAGRAM)

Unreliable channels use QUIC DATAGRAM frames. The binary parses a
`wireChannelId` from each received datagram before dispatching to a channel;
the exact prefix (one byte? varint?) and the `OpenUnreliableChannel` control
payload are not yet captured. OPEN.

### 6.4 Application handshake

`Remote/Handshake` is the first application event. The binary flag
`RtcIoTransportConnApi` and its `HandshakeCIDDiagnostics` variant indicate the
handshake carries the QUIC connection identifiers / connection metadata. The
transport is already authenticated by TLS and the RUPP token; no ticket or
preauth record is visible in the TLS/QUIC handshake. The exact first payload,
which app/channel carries it, and whether it carries the join ticket are OPEN.
A live capture of the official client's first RtcIo bytes is the single most
valuable missing experiment.

Ordering: QUIC handshake → TLS 1.3 → RtcIo channel/handshake → application
join. The `0x8A` join message is not part of the QUIC/TLS handshake and must
not be sent before the RtcIo connection is established. MED.

## 7. Authentication and the join message

### 7.1 What the transport authenticates

* RUPP TLV1: the join's `TokenValue`. It is checked by the edge before QUIC is
  processed; an absent or wrong token produces silence, not an error.
* TLS: pinned server certificate (`certHashes`) and TLS 1.3 exporter keys.
* RtcIo: `QuicSessionCrypto` from the exporter labels in §4.5.

None of these derive from `ClientPublicKeyData`, `EphemeralEarlyPubKey`,
`PepperId`, `TokenGenAlgorithm`, `RandomSeed1`, OCR2 `kex_version`, or the
RakNet `PreAuthKey`. The QUIC handshake completed with a join that carries no
usable preauth pair. HIGH for the observed handshake; MED–HIGH for the claim
that no later application step uses the KeyRing.

### 7.2 Is `0x8A` still used?

The higher-level game join is still Roblox's application protocol. The `0x8A`
join message is built by the same join/replication code that the RakNet path
uses (builder 0x1057c3ef4), and the game server still needs the join ticket and
place context. The transport handshake does not carry `0x8A`; it must be sent
after the RtcIo connection is established.

What is not yet known:

* which app id/channel carries the join (`RbxTransport_Control` or a game
  replication app),
* whether the RtcIo `Remote/Handshake` must complete first,
* whether the `0x8A` payload is sent as one stream message, split across
  RtcIo flow-control frames, or re-framed with an RtcIo envelope.

The `0x8A` seal itself uses the join-derived session crypto, not the KeyRing.
Therefore the RakNet OCR2 blocker (missing `PreAuthKey`) does **not**
automatically reappear here. The remaining gate is the RtcIo/application
handshake, not a key we lack. MED.

### 7.3 `NetStackTokenValue` vs `TokenValue`

This is the most important correction to earlier notes:

| Field | Used as | Evidence |
|---|---|---|
| `TokenValue` | RUPP TLV1 token on both transports | live A/B: only this token produced Retry/handshake |
| `NetStackTokenValue` | qdmux SNI token / transport selector | join name and RbxTransport role; edge tolerated either in SNI |

A client that puts `NetStackTokenValue` in RUPP TLV1 is silently dropped. HIGH.

## 8. Live experiments

All probes were read-only UDP/TLS probes against one fresh join per attempt;
no authentication was bypassed and no game join was sent. Tokens are redacted.
The probe programs are development tools and are not part of this repository.

| # | Experiment | Result |
|---|---|---|
| E1 | Generate qdmux FQDN from join; resolve DNS | Resolves to `UdmuxEndpoints[0].Address`; random labels still resolve, so DNS only maps the VIP label |
| E2 | Bare QUIC v1 Initial to VIP:`NetStackPort` | No reply; the edge requires RUPP |
| E3 | RUPP TLV1 with `NetStackTokenValue` | No reply |
| E4 | RUPP TLV1 with `TokenValue`, TLV2 tag 2 len 6 | QUIC Retry (136-byte RUPP datagram, header 23) |
| E5 | Repeat E4 after Retry, standard QUIC client | Second Retry, then server Initial; TLS 1.3 handshake completes |
| E6 | ALPN probes | `rbx-rtcio` and `h3` complete; `webtransport-h3` and `h3-29` fail |
| E7 | Certificate capture + pin comparison | Leaf SHA-256 equals `certHashes[0]`; stock verification fails (no SAN) |
| E8 | WebTransport CONNECT (`/wt?...`, `X-Rbx-Capabilities`) | No response; OPEN |
| E9 | Post-handshake native traffic (re-captured with the GRO fix) | Server-initiated uni streams for app 0 and app 4 (channel slot `0x20`), each header + `80 00 00 02 00 00`; keep-token joins then receive `APPLICATION_CLOSE` code 0 ~11 ms after the first client data. Earlier 42-byte/ACK-only traces were measured through the dropping adapter |
| E10 | Fresh-join OCR1 on the RakNet port with the same RUPP/TLV2 | Reply 1 (`0x7E`), confirming the envelope/token format independently |
| E11 | rustls CH1 with only a secp384r1 key share | Edge sends an HRR for x25519; the client's CH2 is ignored; handshake stalls |
| E12 | Same client with `kx_groups = [X25519, SECP256R1, SECP384R1]` | ServerHello, pinned certificate, exporter, RtcIo channels and first application bytes complete live |

Exact retry datagram shape (token redacted):

```
client: 01 00 00 1f | 01 11 01 <TokenValue> | 02 06 <MachineAddress> <ServerPort be16> | <1200B QUIC Initial>
server: 01 00 00 17 | 01 11 02 <server token> | <113B QUIC Retry>
```

Handshake variance: earlier runs recorded an ACK-only server Initial and a
stall. Those captures were taken through an adapter that dropped every
coalesced receive segment except the first; with the GRO fix the
keep-join-token run reads the server Initial + Handshake CRYPTO from one
1200-byte datagram and completes TLS. Timer-driven retransmission is still
required (PTO occurs on lossy flights). Immediate server-token adoption
(`AdoptServerToken`) remains a genuine silence, not a capture artifact. MED–HIGH.

## 9. Corrections to earlier specs

1. `net-transport-roblox.md` §5.6a.1 says the RbxTransport token in RUPP TLV1
   is `NetStackTokenValue` and the endpoint is TLV2. For `0.750`, the token is
   the join's `TokenValue`; `NetStackTokenValue` in TLV1 is dropped. TLV2
   (tag 2, length 6) is correct for the endpoint.
2. `join-security.md` §6.2 says the QUIC path is standard only up to HTTP/3
   and that a generic client cannot pass. For the native `rbx-rtcio` path, a
   stock QUIC/TLS client does complete the TLS handshake and receives 1-RTT
   traffic; the unknown is the RtcIo application handshake, not the TLS edge.
3. The certificate policy is a SHA-256 DER pin from `certHashes`, not a
   standard PKI/SAN check. `pubKey` is a separate 32-byte RPK-mode pin.
4. The join token selection rule is transport-specific: RUPP uses
   `TokenValue`; `NetStackTokenValue` is SNI/transport metadata.

## 10. Interop checklist

Start here; the first seven items are proven enough to implement today.

- [ ] Parse `MachineAddress`, `ServerPort`, `UdmuxEndpoints[0]`, `NetStackPort`,
      `TokenValue`, `NetStackTokenValue`, `NetStackConfig`, `GameFqdn/gameFqdn`
      from the join script.
- [ ] Require `NetStackPort` (or `NetStackConfig.port`) and a `UdmuxEndpoints`
      entry; reject the join if absent.
- [ ] Build the qdmux hostname (§2.3); use `NetStackTokenValue` for the first
      label; send it as TLS SNI.
- [ ] Dial `UdmuxEndpoints[0].Address:NetStackPort` over UDP; do not dial
      `MachineAddress`.
- [ ] Wrap every QUIC datagram in RUPP: marker `01 00`, BE header length,
      TLV1 token version 1 + `TokenValue`, TLV2 tag 2 len 6 with
      `MachineAddress` + `ServerPort`.
- [ ] Implement QUIC v1 with standard Retry handling (multiple Retries, new
      SCIDs) and PTO/timer retransmission; pad Initials to 1200 bytes.
- [ ] ALPN `rbx-rtcio`; TLS 1.3; custom verifier that checks SHA-256(DER leaf)
      against `certHashes` and ignores SAN/PKI; no client certificate.
- [ ] Derive c2s/s2c 32-byte keys with the two exporter labels; install them
      as the RtcIo session crypto.
- [ ] Capture the official client's first RtcIo stream/datagram and the
      `Remote/Handshake` payload; then open the control app channel
      (`06 01 <app> <channelId be32>`) and reproduce it.
- [ ] Determine the app id/channel that carries the game join and send the
      existing `0x8A` builder output over it; test whether the server accepts
      it before any ticket-specific RtcIo message.
- [ ] Determine unreliable-channel DATAGRAM prefix and `OpenUnreliableChannel`
      payload.
- [ ] Optional WebTransport mode: exact CONNECT `caps` encoding, response
      session-metadata header/value, and `X-Rbx-Close-Reason` capsule handling.
      Do not block native `rbx-rtcio` on it.
- [ ] Observe rate limits: repeated connections from one IP should be paced;
      the edge may stop answering after bursts.

## 11. What still needs a live capture

1. First bytes the official client sends on the first RtcIo stream (channel
   header, app id, channel id) and its first datagram.
2. `Remote/Handshake` wire payload and whether it includes the QUIC CID,
   the join ticket, or only session metadata.
3. The app/channel mapping for game replication and the carriage of `0x8A`.
4. Whether a server accepts a synthetic `0x8A` over RtcIo (the go/no-go
   milestone for a real join).
5. WebTransport CONNECT response headers/body (`session metadata`, valid
   capabilities) and the exact `caps` encoding.
6. `NetStackConfig.pubKey` RPK-mode behaviour and whether the client must
   support both X.509 and RPK identities.
7. Certificate rotation policy: pin list length, validity, and whether a
   long-lived client must refresh `certHashes` per join.
8. RtcIo session-crypto record format (nonce, AAD, tag, direction), if `0x8A`
   or game replication is encrypted above TLS.
9. Rate-limit/backoff behaviour of the edge (observed stalls under repeated
   probes).
10. Whether `GameFqdn` is ever populated by the Game Join API for this version;
    all current samples are null.

## 12. References

* RFC 9000 (QUIC v1), RFC 9001 (TLS over QUIC), RFC 8446 (TLS 1.3),
  RFC 9114 (HTTP/3), draft-ietf-webtrans-http3 (draft-07-era WebTransport).
* `docs/spec/auth-ticket.md` for the Game Join response and join-script fields.
* `docs/spec/net-transport-roblox.md` for the RakNet transport and RUPP
  envelope; this document records where the RbxTransport variant differs.
* `docs/spec/join-security.md` for the RakNet OCR2 chain that this transport
  does not use.
* `docs/spec/preauth-tokens.md` for the KeyRing verdict that motivates this
  path.

## 13. Evidence index (pinned binary)

Addresses are file-backed virtual addresses in the pinned `0.750` client.
Only behavioural facts are recorded.

| Address | Fact |
|---|---|
| 0x106b47ee7 | qdmux hostname format `{}-{}-{}.{}.qdmux.roblox.com` |
| 0x102be36ac | qdmux hostname builder (uses a 16-byte token and an IPv4+port address) |
| 0x106b4b6c4/0x6cb/0x6d0 | NetStackConfig JSON keys `pubKey`, `caps`, `certHashes` |
| 0x102c31b20 | NetStackConfig JSON parser (reads the four fields) |
| 0x102c33c7a | RUPP deserializer: marker/header length and TLV dispatch |
| 0x102c37a1a | RUPP TLV1 token parser (17 bytes: version + 16-byte token) |
| 0x102c374e8 | RUPP 6-byte IPv4+port endpoint value parser (live endpoint TLV tag 2) |
| 0x106b8274b | ALPN string `rbx-rtcio` |
| 0x106b80208 | WebTransport path prefix `/wt?` |
| 0x106762720 | WebTransport header `X-Rbx-Capabilities` |
| 0x106b81693 | `X-Rbx-Close-Reason` |
| 0x106b7e1ec | certificate CN string `Roblox RtcIo WebTransport` |
| 0x106765f40/0x60 | TLS exporter labels `EXPORTER-RBX-session-crypto-c2s` / `-s2c` |
| 0x1031a0b2c | exporter call site: 32-byte outputs, empty context |
| 0x106765f40 area | QuicSessionCrypto key installation |
| 0x103134836 | RtcIo channel header parser (7 bytes; magic, version 1, app, BE channel id) |
| 0x1031a4a3c | channel-header magic initializer (returns 6) |
| 0x1031069a2 | received channel-header state machine (7-byte accumulation) |
| 0x106b823b2.. | application enum names (`RbxTransport_Control`, reserved, DummyService, StudioRemoteDebug, TeamTestCoordinator) |
| 0x106b81d48.. | RtcIo remote event names (`Handshake`, `AcceptConnection`, `NewAppConnection`, `OpenUnreliableChannel`, ...) |
| 0x106b81bd0/0x106b81bfc/0x106b81bbf | QUIC CID generator and `Invalid QUIC SNI` paths |
