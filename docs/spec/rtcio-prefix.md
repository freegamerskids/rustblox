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
* The post-Retry Initials do not decrypt with any wire-derived key material.
  If the cause is a QUIC connection-ID replacement (an internal CID different
  from the wire DCID), that is a same-position *replace*, not a mask: the
  visible Length, token and SCID stay exactly where they are and their values
  stay self-consistent. It would have to happen outside, or at the boundary
  of, the code inspected here. §5 states what dump distinguishes the two
  remaining hypotheses.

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
  rewrites QUIC packet bytes. If a transform does exist elsewhere in the
  stack, the only operations consistent with the post-Retry observations are
  a same-position replacement of the QUIC DCID field or an extra encryption
  layer over the AEAD ciphertext; a mask of the visible header, token or
  Length is ruled out because those fields parse and their lengths are
  self-consistent (§5).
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
* The first Initial (before the Retry) already decrypts; the two post-Retry
  client Initials and the server's Initial do **not** decrypt with the
  standard initial-secret derivation from any CID visible on the wire. That
  is a key-material/state question, not evidence of a datagram mask: their
  headers parse and their coalescing is self-consistent, so the AEAD input is
  structurally intact. §5 records the one runtime value that is still missing
  and exactly how to obtain it.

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

## 5. Post-Retry Initials and the one missing runtime value

After the Retry the client sends two more long-header Initials, and the
server sends one:

| Packet | Prefix | QUIC header | QUIC Length | Outcome |
|---|---|---|---|---|
| client Initial #2 | 31 B, token kind `0x01` | `c9`, DCID = Retry SCID `9106a14f…a15d`, SCID `78a2…2f60`, Token Length 62 = Retry token | 1086 | header parses; standard Initial decrypt fails |
| client Initial #3 | 31 B, token kind `0x02` | `c8`, DCID = server SCID `0e9fda07…000000`, same SCID, same 62-byte token | 29, then a coalesced Handshake packet at offset 143 | header and coalescing parse; standard Initial decrypt fails |
| server Initial | 23 B, token kind `0x02` | `ce`, DCID = `78a2…2f60`, SCID = `0e9f…000000`, Token Length 0 | 122, then Handshake 456 at offset 174, then 1-RTT at 681 | header and coalescing parse; standard Initial decrypt fails |

Client Initial #2, first 64 QUIC bytes (token redacted):

```
c9 00 00 00 01 14 91 06 a1 4f 68 00 d3 0d e0 ad
af e8 85 6f 49 e6 9e c2 a1 5d 14 78 a2 8a 2c cf
0f d1 d8 2e 6d 59 a7 e2 a0 b8 6d 24 74 2f 60 3e
<62-byte Retry token> 80 00 04 3e …
```

`3e` is the QUIC Token Length (62), not a Rupp length. The Retry token is the
same 62-byte value the edge put in its Retry packet. `80 00 04 3e` is the
4-byte varint Length 1086, which equals every byte after it. The packet number
starts at QUIC offset 114. Client Initial #3 is identical through the token,
but its Length is 29 (`80 00 00 1d`) and a second, coalesced Handshake packet
starts at offset 143 (`e8 00 00 00 01 14 …`). The server Initial's Length is
122 (`80 00 00 7a`) and its coalesced Handshake at offset 174 has Length 456
(`80 00 01 c8`).

What was tried for the AEAD keys (all with both `client in` and `server in`
labels, all four PN lengths, standard and reconstructed AADs):

* every connection ID visible in the capture: ODCID `2202…c5`, Retry SCID
  `9106…5d`, client SCID `78a2…60`, server SCID `0e9f…0000`;
* the 62-byte QUIC Retry token, its first/last 20 bytes, and hashes of it;
* the 16-byte RUPP tokens (`fe7b…b5`, `5cf4…5f`) and their combinations with
  the CIDs; length-prefixed variants; HKDF contexts containing them;
* swapped labels, alternate salts built from the tokens, and re-inserting or
  removing the QUIC token from the AEAD AAD.

None verified. This is not a header-parsing mistake: the Length values equal
the remaining QUIC bytes, and the server datagram's 122/456/519 split lands
exactly on three valid long/short headers.

Two hypotheses remain, and they are distinguishable with one runtime dump:

1. **Internal-CID mismatch (leading).** The QUIC stack derives the Initial
   secrets from a length-prefixed CID it holds internally, and after the Retry
   that CID is not the one placed in the wire header. In that case the wire
   DCID may be a routing value, and the AEAD AAD uses the internal value. The
   header would then also have been rewritten by the prefix layer as a
   *replace* operation (not a mask), which matches the intact Length and
   coalescing.
2. **Extra protection layer (not supported by the code).** The RUPP token
   keys an additional obfuscation of the AEAD ciphertext or DCID. No such code
   was found in either prefix processor; the token is validated/echoed and is
   not fed into any cipher in those classes.

The binary shows the one input that is not on the wire. The Hkdf/Initial
setup routine used by this stack (at `0x2b40cc0` in this build) reads a
**length-prefixed connection ID**: it takes a byte `L` from the supplied
buffer and passes `L` and the following `L` bytes as the HKDF-Extract IKM.
One call site (`0x2b2942b`) passes the CID stored inside the ngtcp2 connection
object at `conn + 0x4b7` (the same object's other CID fields are at `+0x4a2`,
`+0x4a3`, `+0x478`, `+0x479`, `+0x4e1`). The client callback path
(`0x2ad3fde` / `0x2ad45e7`) passes a CID out of a freshly built connection
object. After a Retry the value in that slot is **not any CID printed on the
wire** — that is why every wire-derived candidate fails while the packet
structure is intact.

To close this, hook `libroblox.so + 0x2b40cc0` on a live client (Sober on
Android via lldb/gdb, or frida) while joining any place, and dump, for each
call, the byte at `[rdx]` and the following `[rdx+1 … rdx+1+*rdx]` bytes plus
the direction flag (`ecx`). That is the missing initial-secret IKM for both
directions. Equivalently, read the length-prefixed CID at ngtcp2
`conn + 0x4b7` for the connection after it processes the Retry. With that
value, the standard schedule in §4 must decrypt the three post-Retry Initials;
if it does not, an additional Roblox datagram layer keyed by the RUPP token
would have to be reconsidered — but none was found in the prefix-processor
code, and the intact QUIC Length/coalescing boundaries argue against one
(MED for that negative, pending the runtime dump).

A second dump to take at the same breakpoint: the header bytes of the packet
being processed and the wire DCID. If the internal CID differs from the wire
DCID, hypothesis 1 is confirmed and the exact replace operation (which bytes,
which side) is visible. If they are equal, the keys themselves must use
additional material not visible in the capture, and hypothesis 2 comes back.

Confidence summary:

| Claim | Confidence |
|---|---|
| RtcIo prefix = RUPP header, prepended/removed; no QUIC-byte mask | HIGH for the first Initial and the code paths; MED for "never under any session state" |
| Client prefix 31 B (token + inner endpoint); server 23 B (token only) | HIGH |
| Token is echoed/validated, not used as a cipher key by the prefix processor | MED–HIGH |
| Prefix lies outside QUIC header protection and AEAD | HIGH |
| First Initial decrypts with stock QUIC v1 salt/DCID and carries a TLS ClientHello with ALPN `rbx-rtcio` | HIGH |
| Post-Retry Initial keys need the ngtcp2 internal CID at `conn+0x4b7` (or equivalent), not the wire CID | MED–HIGH that a non-wire value is used; OPEN for its value |
| No XOR/rotate mask of the QUIC header, token, or Length | HIGH (fields parse and lengths are self-consistent) |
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

* The internal length-prefixed CID used for post-Retry Initial key derivation
  (§5). This is the only blocker to decrypting the second/third client
  Initials and the server Initial; the datagram format itself is complete.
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
