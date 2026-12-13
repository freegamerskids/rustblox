# RtcIo datagram prefix (RtcIoClientPrefixProcessor / RtcIoServerPrefixProcessor)

Status: binary + live-capture draft. Binary pin: the Android x86_64 client
`libroblox.so` extracted from the Sober split APK, client version
`0.750.0.7502041` (the same pin as `quic-transport.md`).
Scope: what `RBX::RbxTransport::Impl::RtcIoClientPrefixProcessor` and
`RtcIoServerPrefixProcessor` do to a UDP datagram, and how the wrapped packet
relates to the QUIC v1 packet inside it.

Sources: black-box capture of the official client joining place `920587237`
(`tcpdump`, 29 388 datagrams to/from the Udmux edge `128.116.44.33:52701`),
RTTI/vtable facts recovered from the pinned binary, and public QUIC v1 /
TLS 1.3 specifications. No Roblox code or pseudocode is reproduced here.

Confidence labels: **HIGH** = directly observed on the wire and/or validated
byte-for-byte; **MED** = one strong source or indirect evidence;
**LOW/OPEN** = untested, ambiguous, or needs runtime state.

## 1. Verdict

The RtcIo "prefix processor" is exactly that: a prefix processor. On transmit
it prepends the RUPP header (the same 4-byte + TLV envelope already specified
in `quic-transport.md` §3); on receive it validates and removes it. That
insert/strip is the datagram-level operation these two classes perform; it
lies entirely outside QUIC's header protection and AEAD.

There is **no XOR / rotate / add mask and no payload transform** on the QUIC
bytes in the paths inspected. Two limits on that statement:

* The first client Initial is *proven* untouched: it decrypts byte-for-byte
  with the stock QUIC v1 salt, the standard HKDF labels and the wire DCID,
  yielding a TLS 1.3 ClientHello (§4).
* The post-Retry key schedule is also standard. Initial secrets are derived
  from the raw Retry SCID (the Source Connection ID of the Retry, which
  becomes the client's post-Retry DCID), not from the server Initial's wire
  DCID; the server direction uses label `server in`, the client direction
  `client in`. Verified on 22 controlled server Initials across three live
  attempts and on the earlier capture (§5). There is no connection-ID
  replacement and no extra protection layer.

Evidence for "no mask / payload transform":

* The very first client Initial decrypts, byte-for-byte, with the stock QUIC
  v1 Initial salt and the standard HKDF labels, using the wire DCID. Its
  plaintext is a TLS 1.3 ClientHello (§4). No unmasking step precedes QUIC.
* All three Initial-shaped packets parse as QUIC v1 long headers once the
  Length field is read as the 4-byte QUIC varint that it is
  (`0x80 00 04 3e` = 1086, not a 2-byte varint). The server Initial's Length
  and the coalesced packet boundaries behind it (122 → Handshake 456 → 1-RTT)
  align exactly, which they would not if the header had been masked.
* The prefix-processor code paths inspected only serialise/parse the RUPP
  header. The only byte of the QUIC packet either class looks at is byte 0:
  the server transmit path tests bit `0x40` to distinguish a short header
  (1-RTT) from a long header (`0x3221adc`). No loop in these methods loads and
  rewrites QUIC packet bytes, and no extra layer is needed: the standard
  RFC 9001 v1 schedule verifies every post-Retry server Initial once the
  Initial secret is taken from the raw Retry SCID and the AAD uses the
  HP-unmasked first byte (§5).
* The RUPP token is an opaque routing / anti-spoof token (TLV1). It is echoed
  back by the server and adopted by the client (§3.2); it is not used as a
  cipher key by either prefix processor.

What did look like a transform, and what it really is:

* The three "Initial-shaped" client packets in the capture have first bytes
  `c3`, `c9`, `c8` and version `00000001`, 20-byte DCIDs, 20-byte SCIDs.
  Parsed with a stock 2-byte varint for Length, the fields after the SCID look
  like garbage (`token length 128/16054`, `length 4/9163`). They are not: the
  client Initial after a Retry carries the 62-byte QUIC Retry token, then a
  **4-byte** QUIC varint Length, then the packet number. See §5.
* The first Initial (before Retry) decrypts with its wire DCID; the
  post-Retry Initials decrypt with the Retry SCID. In both cases the headers
  parse and the AEAD verifies with the stock RFC 9001 v1 schedule. Earlier
  offline tools reported `InvalidTag` for the post-Retry packets because
  they authenticated the header-protection-protected first byte instead of
  the unmasked one; that is an AAD-construction trap, not a Roblox transform.

## 2. The two classes and where they sit

RTTI (mangled names, rodata) identifies the hierarchy:

| RTTI name | Role |
|---|---|
| `N3RBX12RbxTransport8Protocol25QuicPacketPrefixProcessorE` | base class, common prefix interface |
| `N3RBX12RbxTransport4Impl26RtcIoClientPrefixProcessorE` | client side |
| `N3RBX12RbxTransport4Impl26RtcIoServerPrefixProcessorE` | server side |

The vtables are in `.data.rel.ro` (typeinfo for the client at `0x6b73a88`,
server at `0x6b73aa0`; address points `0x6b73918` and `0x6b739d0`). The
server constructor that installs `0x6b739d0` is at `0x32217e2`; the client
constructor installs `0x6b73918` at `0x3224208`/`0x322424c`.

What the methods do, as behaviour (not pseudocode):

* Client transmit: `0x322140a` computes `4 + Σ(2 + TLV value length)` from the
  current prefix attributes and serialises the RUPP header; `0x32215f4` is a
  second transmit/parse path used with the same attribute block; `0x322172c`
  is `setGameServiceToken` (validates a 16-byte token through the client Rupp
  generator and logs that "the header still carries the previous one" when
  the generator rejects the new value).
* Server transmit: `0x3221adc` copies the packet's first 28 bytes into the
  prefix attributes, reads byte 0, and stores `(byte0 & 0x40) >> 6` in the
  state at `+0x164` — i.e. "short header or long header". It then serialises
  the server RUPP header (token TLV only). The header assembly itself verifies
  that the RUPP header is present (`Invalid RUPP header` when it is not).
* Server receive: `0x3222ca0` parses the RUPP header/TLVs, runs the Rupp
  initialisation for a long-header (Initial) datagram, and on failure drops
  it with the log
  `RtcIoServerPrefixProcessor: dropped Initial from {}: Rupp init failed`
  (`0x34b9c0`). The token carried in TLV1 is what Rupp init validates.
* The base class name and the observed data flow show the design: the prefix
  is metadata about *where the datagram came from* (edge token, reverse
  endpoint), not packet protection.

Pipeline position:

```
UDP datagram
  [ RUPP header (4 + TLVs) ] [ QUIC datagram (one or more coalesced QUIC packets) ]
  └──── added after QUIC encryption / removed before QUIC parsing ────┘
```

The RUPP header is not covered by QUIC header protection, not part of any QUIC
AEAD AAD, and not counted by any QUIC Length field. QUIC sees only the bytes
after the prefix.

## 3. Wire format

### 3.1 Common header

```
offset 0  : u8   0x01        RUPP version/marker
offset 1  : u8   0x00        flags
offset 2  : u16be            total prefix length, including these 4 bytes
offset 4  : TLV[0..n]         tag u8, length u8, value[length]
```

The total prefix length is what a receiver must consume before the QUIC
datagram starts. `quic-transport.md` §3 also records accepted marker values
`0x03`/`0x04`; this capture only exercises `0x01`.

### 3.2 TLVs seen in this capture

| Tag | Length | Value | Direction | Confidence |
|---|---|---|---|---|
| `0x01` | `0x11` | 1-byte token kind + 16-byte token | both | HIGH |
| `0x02` | `0x06` | IPv4 `MachineAddress` (4) + `ServerPort` (u16 BE) | client→edge | HIGH |

Tag 2 is the inner RCC/game-server endpoint, not the UDP 5-tuple seen by the
capture host: in the worked example the client sends `10.9.9.157:52605` while
the actual socket is `192.168.50.10:39374 → 128.116.44.33:52701`. This matches
`quic-transport.md` §3's "inner endpoint" reading of TLV2.

The token kind byte:

* `0x01` — the client-generated/join token. Observed in the first two client
  Initials.
* `0x02` — the server-issued token. Observed in every server datagram and,
  from the client's third Initial onward, in the client's own datagrams.

This capture contradicts the earlier A/B note in `quic-transport.md` §3 that
adopting the server token makes the edge stop answering: the official client
here starts sending `0x02 <server token>` at the third Initial (after the
Retry) and the edge keeps answering with Initial, Handshake and 1-RTT
packets. Treat the token as "echo the latest valid value you were given" and
re-validate on the server, not as a fixed join-only value. (The A/B may have
differed in token kind/timing or used a token from a different join.)

### 3.3 Sizes observed

* Client Initial: 31-byte prefix + 1200-byte padded QUIC Initial = 1231-byte
  UDP payload.
* Server Retry: 23-byte prefix + 125-byte QUIC Retry = 148-byte payload.
* Server first flight: 23-byte prefix + 1200-byte QUIC datagram = 1223-byte
  payload. The 1200 bytes contain a 122-byte Initial, a 456-byte Handshake
  packet, and a 519-byte 1-RTT short-header packet, coalesced.

The prefix length therefore must not be derived from the UDP length; it is
read from bytes 2–3 of the prefix. QUIC Length fields count only the QUIC
bytes after themselves, never the prefix.

## 4. Worked example: first Initial, before and after the prefix

Captured at t=1797103149.500488, `192.168.50.10:39374 → 128.116.44.33:52701`,
UDP payload 1231 bytes. The 16-byte token is redacted to `<token>`; every
other byte is exact.

Before (UDP payload, first 64 bytes):

```
01 00 00 1f 01 11 01 <16-byte token> 02 06 0a 09 09 9d cd dd
c3 00 00 00 01 14 22 02 60 a9 da 67 95 17 a5 46 68 f8
54 38 2d 86 ea 4c 69 c5 14 78 a2 8a 2c cf 0f
```

After stripping 31 (`0x1f`) bytes (QUIC datagram, first 64 bytes):

```
c3 00 00 00 01 14 22 02 60 a9 da 67 95 17 a5 46 68 f8
54 38 2d 86 ea 4c 69 c5 14 78 a2 8a 2c cf 0f d1 d8 2e
6d 59 a7 e2 a0 b8 6d 24 74 2f 60 00 80 00 04 7c 6b 7c
bf e5 46 48 89 4b 88 d1 14 3f
```

Field-by-field (QUIC-relative offsets):

| Offset | Value | Meaning |
|---|---|---|
| 0 | `c3` | long header, fixed bit, type 00 (Initial), 4-byte PN (protected) |
| 1–4 | `00 00 00 01` | QUIC v1 |
| 5 | `14` | DCID length 20 |
| 6–25 | `220260a9…4c69c5` | DCID |
| 26 | `14` | SCID length 20 |
| 27–46 | `78a28a2c…2f60` | client SCID |
| 47 | `00` | Token Length 0 |
| 48–51 | `80 00 04 7c` | Length = 1148 (4-byte varint; the whole rest of the datagram) |
| 52–55 | `d1 d8 2e 6d` | protected PN |
| 56–1200 | … | AEAD ciphertext |

Decryption (`HIGH`): standard RFC 9001 v1 schedule.

```
salt                = 38762cf7f55934b34d179ae6a4c80cadccbb7f0a
initial_secret      = HKDF-Extract(salt, DCID = 220260a9…4c69c5)
client_initial      = HKDF-Expand-Label(initial_secret, "client in", "", 32)
key / iv / hp       = HKDF-Expand-Label(client_initial, "quic key"/"quic iv"/"quic hp", …)
```

Header protection is AES-ECB over the 16-byte sample at PN offset + 4; PN
length 4; PN `0x3efa6e51`; AAD is the header through the unprotected PN. The
plaintext starts `01 06 40 6c 0d …` (PING, then CRYPTO frames). Reassembling
the CRYPTO offsets 0…374 yields a 375-byte TLS 1.3 ClientHello:

* handshake type 1, length 371, legacy_version `0x0303`, 32-byte random;
* cipher suites `0x1302` (AES-128-GCM-SHA256) and `0x1303`
  (ChaCha20-Poly1305-SHA256);
* SNI = `128.116.44.33` (the edge address, not a hostname);
* ALPN = `rbx-rtcio` (single protocol);
* key_share = x25519 (`0024 001d 0020 …`), supported_versions = TLS 1.3;
* QUIC transport parameters (extension `0x0039`) including
  `initial_source_connection_id` = the client SCID `78a28a2c…2f60`;
* two Roblox-specific extensions, `0xff00` (8 bytes) and `0xff02`
  (58 bytes), which begin with the same 8-byte value (redacted; it varies
  per connection).

This is a stock QUIC v1 + TLS 1.3 stack; no Roblox transform was applied to
this datagram before QUIC.

The server Retry is likewise stock: first byte `f0`, version 1, DCID = client
SCID, new SCID, 62-byte Retry token, and a 16-byte Retry Integrity Tag that
verifies with the RFC 9001 v1 Retry key and the ODCID above.

## 5. Post-Retry Initial keys: the Retry SCID

After a Retry the QUIC stack derives the new Initial secrets from the
**Retry SCID**: the Source Connection ID of the Retry packet, which the client
also installs as its post-Retry DCID. The server Initial's wire DCID is the
peer's connection ID (our SCID) and plays no part in the key schedule. This is
stock RFC 9001 §5.2 with the new DCID substituted for the original one.

Controlled experiment: 22 server Initials captured across three live attempts
(1 + 20 + 1; the second attempt is a PTO-retransmission series). For every
file we tried 80 derivations: five inputs {pre-Retry DCID, Retry SCID, our
SCID, server SCID, 62-byte Retry token} × eight forms {raw, `01||`, u8 len,
u8 len+1, u16be len, u16be len+2, u32be len, u32be len+4} × two labels
{`server in`, `client in`}. Only one combination verified the AEAD tag, on
all 22 files:

```
candidate = Retry SCID, raw bytes, no length prefix
label     = "server in"
secret    = HKDF-Expand-Label(
                HKDF-Extract(QUIC v1 salt, candidate), "server in", "", 32)
```

Candidate table (22 server Initials; each cell counts files that
AEAD-verified):

| input | raw | 01‖ | u8 len | u8 len+1 | u16 len | u16 len+2 | u32 len | u32 len+4 |
|---|---|---|---|---|---|---|---|---|
| pre-Retry DCID | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Retry SCID | **22** | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| our SCID | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| server SCID | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Retry token (62 B) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |

The raw Retry SCID is the only IKM; length-prefix bytes must not be added.
All misses used the same AAD, PN and header-protection code as the hits.
The RUPP server token (with or without the `02` kind byte) was not present in
the inner-QUIC capture files (the RUPP prefix is stripped), so those two forms
could not be tested there; in the older official-client capture the RUPP
server token also misses. It is not needed, because the raw Retry SCID
already verifies.

Controls on the same files: the first (pre-Retry) client Initial
AEAD-verifies with its pre-Retry DCID and label `client in`; the Retry
Integrity Tag verifies with the RFC 9001 v1 Retry key and ODCID = pre-Retry
DCID. The earlier official-client capture behaves identically: server Initial
→ Retry SCID / `server in`; the client's post-Retry Initial → Retry SCID /
`client in`; the pre-Retry Initial → its own DCID / `client in`.

Exact wire fields of the controlled server Initial (attempt 2, first file;
attempts 1 and 3 differ only in the CID values):

| Field | Value |
|---|---|
| version | `00000001` |
| DCID length | 8 |
| DCID | our SCID (8 B; redacted) |
| SCID length | 20 |
| SCID | server CID (20 B; redacted) |
| Token Length | 0 |
| Length | 1160 (4-byte varint `80 00 04 88`) |
| packet number offset | 40 |
| packet end | 1200 (single packet, no coalescing) |
| first byte on wire | protected (`c9`, `cf`, … per file) |
| first byte after HP | `c3` (Initial, 4-byte PN) |
| PN | 4 bytes; e.g. `6eeb42e5` … `6eeb42f8` in the retransmission series |

SCID length is exactly 20, the QUIC maximum, so a malformed-SCID rejection is
not the cause: quinn-proto's `ConnectionId::decode_long` accepts lengths
`<= 20`. The server Initial's DCID is an exact match for the client SCID
(`our_scid`) in every controlled attempt, so a DCID-ownership check should
also pass.

CID framing check against the sidecar (all three attempts):

| Capture | server Initial DCID | `our_scid` | match | server Initial SCID | = `retry_scid`? | = Retry token? | Token Length |
|---|---|---|---|---|---|---|---|
| attempt 1 | 8 B, `b385…b683` | 8 B, same | yes | 20 B, `8627…0000` | no | no | 0 |
| attempt 2 | 8 B, `109e…380e` | 8 B, same | yes | 20 B, `5aa5…0000` | no | no | 0 |
| attempt 3 | 8 B, `2ecd…1d77` | 8 B, same | yes | 20 B, `6ad4…0000` | no | no | 0 |

The server Initial's SCID is a fresh 20-byte value, not the Retry SCID and not
the Retry token. In all three attempts its last three bytes are `01 00 00`
(last four: `18 01 00 00`, `19 01 00 00`, `1b 01 00 00`), but it does not
decode as a length-prefixed CID: reading the first byte as a u8 length gives
135/91/107 (not 19), and the u16be/u32be prefixes are far larger than the
20-byte field. Its substrings also do not decrypt the server Initial; the
Initial-key internal CID is the Retry SCID, which is on the wire as the Retry
packet's SCID. The client should install the fresh SCID as the new remote CID
for subsequent packets, but it is not an Initial-key input.

The decrypted payload is a TLS 1.3 **HelloRetryRequest**, which is why a
correct client answers with a second ClientHello rather than treating this as
a key failure:

* CRYPTO frame offset 0, length 56; handshake type 2, handshake length 52.
* random = the standard HRR magic `cf21ad74…c8a8339c`; legacy_version `0303`;
  session id empty.
* cipher suite `0x1302` (AES-128-GCM-SHA256); supported_versions `0304`.
* key_share selected_group `0x001d` (x25519); no cookie and no Roblox
  extensions `0xff00`/`0xff02`.
* ACK frame before it: largest_ack 1, no ranges; the rest of the 1200-byte
  packet is padding.

The client's first ClientHello offered cipher suites 1302/1301/1303 and
supported_groups secp384r1/x25519/secp256r1, but only a secp384r1 key share,
so the x25519 HRR is legitimate. Resolution (confirmed live): rustls 0.23.48
with the ring provider orders key-exchange groups
`[SECP384R1, X25519, SECP256R1]` and sends a key share only for the first
group, so CH1 lacks an x25519 share. Setting the provider's `kx_groups` to
`[X25519, SECP256R1, SECP384R1]` makes CH1 carry an x25519 share, the HRR
disappears, a normal ServerHello arrives, and the full handshake completes.
This is a client rustls provider setting, not a transport or CID issue.

Important AAD detail: the AEAD authenticates the header **after** header
protection is removed, i.e. the first byte in the AAD is the unmasked `0xc3`,
not the wire byte. An offline decoder that uses the wire first byte gets
`InvalidTag` even with the correct key. This was the error in the first
version of this section; it is not a Roblox datagram layer.

Open: in the older official-client capture the client's third Initial (the
one that follows the server's Initial, with the server's SCID as its wire
DCID) does not verify with either the Retry SCID or the server SCID under the
standard schedule. The immediate server-Initial interop fix (above) is
settled; the third-packet case is tracked in §7.

Confidence summary:

| Claim | Confidence |
|---|---|
| RtcIo prefix = RUPP header, prepended/removed; no QUIC-byte mask | HIGH (first Initial decrypts; prefix code only serialises/parses RUPP) |
| Client prefix 31 B (token + inner endpoint); server prefix 23 B (token only) | HIGH |
| Token is echoed/validated, not used as a cipher key by the prefix processor | MED–HIGH |
| Prefix lies outside QUIC header protection and AEAD | HIGH |
| First Initial decrypts with stock QUIC v1 salt/DCID and carries a TLS ClientHello with ALPN `rbx-rtcio` | HIGH |
| The ClientHello's `server_name` extension is present only when the configured SNI is a DNS name; an IPv4 literal yields no extension (RFC 6066, rustls) | HIGH (decrypted our own Initials both ways) |
| Server Initials after the Retry: the `server in` header-protection key from the raw Retry SCID unmasks every one to `0xc3`, but the payload never passes AEAD under any of {original DCID, wire DCID, Retry SCID} × {client in, server in} × PN 0..65535 | OPEN |
| Post-Retry Initial keys derive from the raw Retry SCID; `server in` for the server's Initial, `client in` for the client's | HIGH (22/22 controlled server Initials + earlier capture) |
| The server Initial's wire DCID (our SCID) is not the Initial-key input | HIGH |
| AEAD AAD must contain the HP-unmasked first byte, not the wire byte | HIGH (reproduces the earlier `InvalidTag`) |
| Server Initial SCID length 20, so malformed-SCID rejection is not the cause | HIGH |
| Server Initial DCID matches `our_scid` exactly; SCID is a fresh 20-byte CID, not the Retry SCID or Retry token | HIGH (3/3 controlled attempts) |
| Server Initial SCID does not decode as a length-prefixed internal CID | HIGH (u8/u16/u32 checks fail) |
| Decrypted server Initial is a TLS 1.3 HelloRetryRequest, cipher `0x1302`, key_share x25519 | HIGH |
| HRR was caused by rustls ring key-share ordering (SECP384R1 first); X25519 first removes it and completes the handshake | HIGH (live) |
| Official client adopts the server token (`kind 0x02`) after Retry | HIGH in this capture |

## 6. Interop checklist

Transmit (client → edge):

1. Build the QUIC datagram first (Initial, Handshake, or 1-RTT). Pad an
   Initial datagram to at least 1200 QUIC bytes as usual.
2. Read the current token: `0x01 + 16-byte join/edge token` before any server
   token is known, then the server-issued `0x02 + 16-byte token` once one has
   been received. Do not assume the token is secret key material; do validate
   it before use.
3. Serialise TLVs: TLV1 = tag `0x01`, length `0x11`, value = kind byte + token;
   TLV2 = tag `0x02`, length `0x06`, value = inner `MachineAddress` (4 bytes,
   network order) + `ServerPort` (u16 BE).
4. Prefix = `01 00` + u16be(4 + Σ(2 + len)) + TLVs. In this capture the client
   prefix is 31 bytes; the server prefix is 23 bytes with TLV1 only.
5. Send prefix || QUIC datagram as one UDP payload. Do not fold the prefix
   into any QUIC length, AAD, or header-protection sample.

Receive (edge → client):

1. Read `prefix_len` from bytes 2–3; require `>= 4` and `<= datagram length`.
2. Walk TLVs to `prefix_len`; validate the token kind/value with the server
   Rupp generator (server) or accept the server token (client). Unknown TLVs
   are skipped by length.
3. Hand exactly `datagram[prefix_len:]` to the QUIC stack. There is no
   unmasking step. QUIC then applies normal v1 header protection and AEAD.
4. On a long-header Initial whose Rupp init fails, the server drops it
   (`dropped Initial … Rupp init failed`). A receiver that cannot validate a
   token must not forward the QUIC packet.

QUIC/TLS requirements this implies:

* QUIC v1 (`00000001`), 20-byte DCID and 20-byte SCID in this capture.
  Length is an ordinary QUIC varint, but this stack reserves the 4-byte form
  (`0x80 00 04 7c`) even for values that would fit in 2 bytes; parse the
  varint generically and do not assume a 2-byte Length.
* Standard RFC 9001 v1 Initial salt, HKDF labels and AES-128-GCM header
  protection; TLS 1.3 with ALPN `rbx-rtcio` and SNI = edge address in this
  capture.
* Standard QUIC Retry handling (the edge sends one; the Retry Integrity Tag
  verifies with the RFC 9001 v1 Retry key and the original DCID). The client's
  post-Retry Initial carries the Retry token in the QUIC Token field. After
  the Retry, derive Initial keys from the **raw Retry SCID** (the new DCID),
  not from the server Initial's wire DCID; use `client in` for the client's
  Initials and `server in` for the server's. The AEAD AAD uses the
  HP-unmasked first byte.
* The RUPP prefix is per datagram; a coalesced QUIC datagram (Initial +
  Handshake + 1-RTT) shares one prefix and one prefix length.

## 7. Open items

* The client's third Initial after the server's first flight (older capture)
  does not verify with the Retry SCID or the server SCID under the standard
  schedule. It is not needed for the server-Initial interop fix, but it means
  there is one more key-state transition to recover for full client parity.
  Candidate space to try next: a new DCID introduced after the server Initial,
  a re-derivation triggered by the server's transport parameters, or a
  post-handshake Initial key update.
* Resolved: the HelloRetryRequest seen in the controlled capture was caused
  by rustls's ring provider ordering SECP384R1 first, so CH1 carried only a
  secp384r1 key share. Putting X25519 first removes the HRR and completes the
  live handshake (see §5).
* Why the official client keeps the new server token in its header
  (kind `0x02`) while `quic-transport.md` §3's A/B observed silence after
  adoption. Re-run the A/B with a token captured from a live server Retry and
  check whether the edge distinguishes token kind, value, or TLV ordering.
* Whether `0x03`/`0x04` prefix markers change the TLV set; not exercised by
  this capture.
* Whether the IPv4 reverse-endpoint TLV (`0x02`) is ever sent by the server in
  a non-edge deployment (WebTransport/listener paths); the client sends it in
  every datagram here.

## References

* `docs/spec/quic-transport.md` §3 (RUPP envelope, TLV table, canonical
  datagram) and §4 (QUIC/TLS).
* RFC 9000 (QUIC transport), RFC 9001 §5.2 (Initial secrets, header
  protection, Retry integrity), RFC 8446 (TLS 1.3 ALPN/SNI).
* Capture: `/tmp/sober-201800.pcap` (not committed), Sober Android x86_64
  client joining place `920587237`; packets quoted above are UDP payloads,
  not Ethernet frames.
* Controlled probe capture: `/tmp/rtcio-live/20261212T200045Z-*`,
  `/tmp/rtcio-live/20261212T200100Z-*`, `/tmp/rtcio-live/20261212T200115Z-*`
  (not committed), raw RUPP-stripped inner QUIC datagrams with a
  `rtcio-live-capture-v1` JSON sidecar. Triple-checked candidate matrix in
  §5.
* Successful live probe captures: `/tmp/rtcio-live-ok/` (not committed),
  attempt 1 (keep token) and attempt 2 (adopt-after-first-server-packet),
  including client Initials 1–3 and the real ServerHello. Full handshake and
  first app bytes complete after the rustls key-share order fix.
