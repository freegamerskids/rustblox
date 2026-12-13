# Live join security handshake

Status: behavioural/algorithmic spec (owner-authorised reversal, 2026-12-12). It
describes the protected steps of a live Roblox join: the encrypted
`Open Connection Request 2` tail, the sealed `0x8A` join message, the `0x9B`
challenge and the spawn gate, plus the QUIC/RbxTransport alternative. It is
written for an implementer who will write our own Rust from this document and
never reads disassembly.

Implementation readiness: §1 (session crypto), §2 (OCR2/Reply 2) and the
`0x8A` layout in §3 are implementable from this document, with synthetic
conformance vectors in §1.7. The `0x8A` body key derivation (§3.2), the `0x9B`
answer (§4) and the spawn verdict id (§5) remain OPEN and are called out in §8;
do not pretend they are solved.

Clean-room: no Roblox code is reproduced here. Algorithms are named, data
layouts and wire formats are recorded, and every claim carries either an
evidence address in the pinned client binary or a source key. The implementation
must be our own code; where this document gives equations, it gives the
*observable contract*, not a transcription.

Sources (keys are used in §7):

| Key | Source |
|:---:|:-------|
| N1 | `RobloxPlayer` 0.750.0.7502041 (macOS, 127,835,808 bytes), biara/objdump analysis, addresses in §7 |
| S1 | `docs/spec/net-transport-roblox.md` (our transport spec) |
| S2 | `docs/spec/net-application-roblox.md` (our application spec) |
| S3 | `docs/spec/auth-ticket.md` (ticket carriage) |
| S4 | `topologyorgboi/Roblox-RakNet-Decompilation-Project` (`README.md`, `docs/WEB_JOIN_FLOW.md`), an independent public capture decoder |
| S5 | Public GameJoin v1 schema and Roblox server reimplementations, as cited by S4 |

**Do not date `N1` from strings alone.** The desktop binary carries two date stamps that are
third-party and unrelated to the Roblox build:

| String | What it actually is |
|---|---|
| `2026-10-16 14:45:20 555e07ef…` | the SQLite library's `SQLITE_SOURCE_ID`, stored among the other SQLite error strings |
| `2026-08-31T04:07:47` | the WebRTC source stamp, next to `RtxReceiveStream` |

The build is identified by client version `0.750.0.7502041`: the file mtime records the
download (2026-12-07), and the tracker commit `4b5c98b9…` for that version is dated
2026-12-08 (`reflection.md` §2.1). The Mach-O carries no `LC_BUILD_VERSION`, so there is no
in-band build timestamp; the crash-reporter block beside the version string
(`GitHash d494cdc4…`) is the build identity, not a date.

Confidence labels: **HIGH** = reproduced from the binary or an independent
capture, with the code path or wire bytes recorded; **MED** = one strong
source plus consistent binary structure, not yet verified end to end;
**LOW** = single-source inference or public report; **OPEN** = no reliable
answer, implementer must measure.

Notation: `u8/u16/u32/u64` are little-endian unless marked `BE`; `varint` is
unsigned LEB128, `varsint` is zigzag LEB128; `‖` is concatenation; `X25519(a,B)`
is the Curve25519 scalar multiplication of private key `a` with public key `B`.

## 1. Session crypto: primitives, key schedule, wire envelope

This layer protects the offline handshake tail and, after the handshake, every
RakNet datagram payload. The client implementation is `RBX::Security::RakPeerCrypto`
(N1 RTTI 0x106706fac, vtable 0x1074c2140, constructor 0x102be198c) which owns a
`RBX::Security::SessionCrypto` (N1 RTTI 0x106706fd0, 0x160-byte object allocated
by 0x102be19fc).

### 1.1 Object model (N1 HIGH for layout, MED for naming)

`RakPeerCrypto` (0x80 bytes):

| Offset | Meaning |
|-------:|---------|
| `0x00` | vtable (0x1074c2140) |
| `0x08` | handshake-epoch counter (64-bit, starts 0; nonce = base + value, increment after use) |
| `0x10` | next steady **send** nonce value, seeded with `0x754E657571696E55` (`"UniqueNu"`), incremented by one per packet; the nonce is this value directly |
| `0x18` | last steady **receive** nonce value, seeded with the same constant; advanced from the wire hint |
| `0x20` | pointer to the `SessionCrypto` |
| `0x26` | small fields/flags, zero-initialised |
| `0x30` | 16 zero bytes |

`SessionCrypto` (`0x160` bytes, zero-initialised by 0x102be1864):

| Offset | Meaning |
|-------:|---------|
| `0x00` | our ephemeral X25519 **public** key (32 bytes) |
| `0x20` | our ephemeral X25519 **private** key (32 bytes) |
| `0x40`, `0x60` | steady-session keys (direction pair), filled after Reply 2 |
| `0x80`, `0xA0` | second steady key pair, used by the four-key constructor |
| `0xC0`, `0xE0` | handshake-box keys, filled from the join script's server key |
| `0x100`, `0x120` | alternate handshake key pair (four-key path) |
| `0x140` | peer public key copy (four-key path) |
| `0x28` | key-mode byte: 0 = two-key derivation, 1 = four-key derivation |
| `0x29` | keys are installed |
| `0x2A` | steady keys are installed (steady seal refuses to run until set) |
| `0x2B` | failed/poisoned |
| `0x2C` | alternate-pair selector (four-key path) |
| `0x2D` | cipher flags: bit 1 set = AES-256-GCM, clear = ChaCha20-Poly1305 |

On construction the session generates a fresh keypair: 32 random bytes into
`+0x20` then the public key into `+0x00` (0x1018edcd6 calls RAND_bytes +
X25519 public-from-private; 0x1018f1989/0x1018f3143). This public key is the
32-byte value the client sends in the handshake (see §2). Nothing in the join
script supplies the client's private key; the client generates it.

There are two derivation entry points that matter for a client:

* `0x102ba1dd2` (`derive2`, two-key): takes a 32-byte **peer public key**,
  copies it to `+0x40`, computes the shared secret, stores the two derived
  keys at `+0xC0`/`+0xE0`, sets `+0x29`. Used to seal/open the offline
  handshake box against the join script's server key.
* `0x102ba1e74` (`derive1`, two-key): same derivation with the peer key from
  the reply, stores the pair at `+0x40`/`+0x60`, sets `+0x2A`. Used for the
  steady session after `Open Connection Reply 2`.

`0x102ba1ed2` and `0x102ba1cf4` are the four-key variants (explicit keys, used
by the server side and by alternate paths); a client talking to a live server
only needs `derive2` and `derive1`.

### 1.2 Key derivation (N1 HIGH for primitive and transcript order)

For peer public key `P` (32 bytes) and our keypair `(s, S)`:

```
DH     = X25519(s, P)                       # 32 bytes
digest = SHA-512(transcript)                # 64 bytes
K_a    = digest[0..32]                      # server → client
K_b    = digest[32..64]                     # client → server
```

The transcript order depends on the epoch. The client has two derivation
functions, one per epoch, and they hash the two public keys in **opposite**
orders:

| Epoch | Client function | Transcript | Where used |
|-------|-----------------|------------|------------|
| join-script handshake (OCR2 / Reply 2) | 0x1018edcff | `DH ‖ client_pub ‖ server_pub` | `derive2` (0x102ba1dd2) against `EphemeralEarlyPubKey` |
| session (after Reply 2) | 0x1018ede48 | `DH ‖ server_pub ‖ client_pub` | `derive1` (0x102ba1e74) against the Reply 2 session key |

Evidence: both functions perform one X25519 (0x1018f1993 → 0x1018f30fb, which
returns failure for the all-zero shared secret) and a SHA-512 with three
32-byte updates, splitting the 64-byte digest into two 32-byte keys
(0x1018e9559/0x1018e9563/0x1018e956d, SHA-512 IV at 0x1018e96d1). In
0x1018edcff the updates are `DH`, then `rdx` (our public key), then `r8` (the
peer); in 0x1018ede48 they are `DH`, then `r8` (the peer), then `rdx` (our
public key) — see the update calls at 0x1018eddcf-0x1018edddc and
0x1018edef6-0x1018edf13. Both functions write `digest[0..32]` to their first
output and `digest[32..64]` to their second.

`derive2` passes `s = SessionCrypto+0x20`, `S = SessionCrypto+0x00`, `P` = the
supplied key, and names the outputs `+0xE0 = K_a`, `+0xC0 = K_b`
(N1 0x102ba1dd2). `derive1` passes the same keypair and the Reply 2 key, and
names `+0x60 = K_a`, `+0x40 = K_b` (N1 0x102ba1e74). The two functions are
role mirrors: a peer using the other role's function hashes the same bytes in
the same order, so the transcript is always *client public key first, server
public key second* for the handshake and *server key first, client key second*
for the session.

Role of the two halves on the wire (N1 HIGH from the call sites):

| Direction | Key used by the client | Offset |
|-----------|------------------------|-------:|
| client → server (seal) | `K_b` = digest[32..64] | `+0xC0` handshake, `+0x40` steady (mode 0) |
| server → client (open) | `K_a` = digest[0..32] | `+0xE0` handshake, `+0x60` steady (mode 1) |

This asymmetry is the one ordering the implementation must not smooth over:
the handshake hashes `own ‖ peer`, the session hashes `peer ‖ own`. It is
recorded as the first live-test assertion in §8.

### 1.3 Nonce law (N1 HIGH, independently confirmed by S4)

There is one nonce buffer of 12 bytes, built as:

```
nonce12 = LE64(0x754E657571696E55 + counter) ‖ "mbeR"      # "UniqueNu" + counter, then "mbeR"
```

`counter` is a 64-bit per-direction packet counter that starts at 0. Evidence:
the constant is written by the `RakPeerCrypto` constructor (N1 0x102be198c),
and every seal/open path stores `base + counter` followed by `0x5265626d`
(`"mbeR"`, N1 0x102be1c9a-0x102be1cb3, 0x102be2191-0x102be219e,
0x102be2238-0x102be2245). The low 16 bits are the on-wire *counter hint* for
steady packets (S4).

Cipher-specific nonce use (N1 HIGH):

* **ChaCha20-Poly1305**: the cipher is the original 64-bit-nonce construction
  (RFC 7539 §2.3 layout with a 64-bit counter). It consumes the **first 8
  bytes** of `nonce12` as the 64-bit nonce and uses counter 0 for the Poly1305
  key block and counter 1 for the data. The `"mbeR"` suffix is not fed to
  ChaCha20 (N1 0x1018f512d: state words 12..13 are the 64-bit counter, words
  14..15 are `[nonce]`, i.e. the first 8 bytes).
* **AES-256-GCM**: consumes all 12 bytes of `nonce12` (N1 0x10190953c loads
  8 bytes and 4 bytes from the nonce pointer) and a 16-byte tag.

The tag is always 16 bytes (`0x10`, N1 0x1018de379, 0x1018ee02c).

### 1.4 Cipher selection (N1 HIGH for the mechanism, MED for the live default)

`SessionCrypto+0x2D` bit 1 selects AES-256-GCM (N1 0x102be21bc tests
`byte [rdi+0x2d] & 2` and selects 0x10190953c) and clear selects
ChaCha20-Poly1305 (N1 0x1018de230). The handshake box is **always**
ChaCha20-Poly1305 in this build: the offline seal path (0x102ba1fde →
0x102be1c18) calls 0x1018de230 unconditionally.

The handshake advertises the sender's steady cipher as a format byte
(`type+1`, so 1 = ChaCha20-Poly1305, 2 = AES-256-GCM; N1 0x102bc5e58
`sub_102be1a5c` = "AES-GCM available", `inc al`, written at 0x102bc62d3).
An implementation SHOULD start with ChaCha20-Poly1305 for everything and only
switch to AES-GCM if a server-reply format byte demands it. The OCR2 box's
`format` byte is the **sender's** choice for the steady phase (the official
client advertises 2 when the host has AES-GCM), so a client that implements
only ChaCha advertises `1` and keeps using ChaCha for its own sends; the
peer's format governs the peer's sends, so a client must still be able to
**receive** AES-256-GCM steady packets if the server advertises 2 in Reply 2.
Do not advertise 2 unless AES-GCM steady sealing is implemented.

### 1.5 Offline handshake box wire format (N1 HIGH for layout)

A handshake message (OCR2 or Reply 2) consists of a **plaintext header**
(AAD) followed by a **sealed box**:

```
header:  u8 message_id ‖ 16-byte RakNet magic ‖ u8 version(=3) ‖ u8 aad_len
         ‖ [u16 box_len] ‖ [other header fields] ‖ [optional blocks]
box:     ciphertext(box_len) ‖ nonce12 ‖ tag16
padding: zero bytes to the MTU budget (OCR2 only; see below)
```

* `aad_len` counts the header bytes from `message_id` up to and including the
  last header field; it is patched after the header is complete (N1
  0x102bc61a4 computes `write_offset - base`, 0x102bc64fd patches the field,
  0x102bc6583 passes it to the seal).
* `box_len` is the **ciphertext length only** (it excludes nonce and tag). It
  is computed at N1 0x102bc64aa-0x102bc64cd as
  `written_bytes - base - aad_len` and patched at 0x102bc64e5. The receiver
  therefore recovers the true message extent as

  ```
  true_len = aad_len + box_len + 28
  ```

  even when the datagram carries trailing padding (28 = 12-byte nonce + 16-byte
  tag). N1 0x102bbb7a2-0x102bbb7f4 performs exactly this sum to validate a
  received OCR2; the decryptor is then handed `true_len`, not the datagram
  length (N1 0x102bbba9b-0x102bbbac4).
* The ciphertext is the same region encrypted in place. The full 12-byte nonce
  is carried on the wire because this is the first packet in the epoch.
* **OCR2 padding**: after sealing, the client extends the message to exactly
  `MTU - 40` bytes with zeros (N1 0x102bc65a4 calls the grow-and-zero helper
  0x102ba3b5e with `mtu-40`; that helper never truncates). The padding is
  therefore after the tag and is ignored by `true_len`. The `40` is the
  RakNet/UDP overhead budget the sender reserves; an implementer should pad
  the same way for MTU discovery parity, but a receiver must not require it.
  **Reply 2 is not padded** by the client's reader; if a peer pads it, trim
  with `true_len`.
* The tag authenticates `AAD ‖ pad16(AAD) ‖ ciphertext ‖ pad16(ciphertext) ‖
  LE64(aad_len) ‖ LE64(ciphertext_len)` with Poly1305 under the ChaCha block-0
  key (N1 0x1018de230 hashes exactly those fields in that order; 0x1018de5d2
  verifies the same layout before decrypting).

Seal (client) and open (server) are 0x102ba1fde/0x102be1c18 and
0x102ba205e/0x102be1d02 respectively. The handshake counter is
`RakPeerCrypto+0x08`; the first box in an epoch uses counter 0, so its nonce is
`LE64("UniqueNu") ‖ "mbeR"` = `55 6e 69 71 75 65 4e 75 6d 62 65 52`.

### 1.6 Steady packet wire format (N1 HIGH, S4 HIGH)

After the session keys are installed, every RakNet datagram payload
(including the connected-phase RakNet header) is replaced by:

```
ciphertext ‖ u16 counter_hint ‖ tag16
```

* AAD is empty.
* `counter_hint` = low 16 bits of the per-direction counter, little-endian.
  The receiver reconstructs the full counter from its last accepted value
  using a signed 16-bit difference (N1 0x102be2191-0x102be21b9 writes the
  64-bit counter at `end-18` and then the tag over `end-16`, leaving exactly
  the low two bytes visible; S4 documents the wrap rule and a ±0x8000 window).
* Key selection: the mode byte `SessionCrypto+0x28` picks the **send** key
  `+0x40 + (mode << 5)`; the **receive** key is the other half,
  `+0x40 + ((mode ^ 1) << 5)`. For a client with mode 0 that is `+0x40` = K_b
  for sending and `+0x60` = K_a for receiving (N1 0x102be217e/0x102be21d2
  for seal, 0x102be22ee-0x102be22f5 for open).
* The send nonce value is `RakPeerCrypto+0x10` (increment-and-return-old,
  seeded with the base constant, so the first packet's nonce is exactly the
  base). The receive value is `RakPeerCrypto+0x18` (last accepted); it is
  reconstructed from the 16-bit hint with a signed difference and a ±0x8000
  window (N1 0x102be2339-0x102be23c9). Seal is 0x102be2210 (0x102be214e is a
  variant), open is 0x102be22b6. Because the handshake counter starts at 0 and
  the steady value starts at the base, both epochs' nonces form the same
  sequence `LE64(base), LE64(base+1), …`; an implementation can keep one
  64-bit counter starting at 0 and always add the base.
* Cipher selection is as §1.4. Replay protection is the counter window plus
  the AEAD tag; there is no explicit sequence field.

The payload that gets sealed is the *entire* RakNet datagram after the RUPP
header is stripped (S1 §5.6a), i.e. seal/verify happens above the RUPP layer
and below RakNet framing.

### 1.7 Reference vectors (synthetic, no Roblox material)

These let an implementer check X25519, the KDF, the nonce law and the AEAD
without a live server. Keys are synthetic and public.

```
client private 202122...3f            (bytes 0x20..0x3f)
server private 808182...9f            (bytes 0x80..0x9f)
client public  358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254
server public  493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531d
DH             223eaa14a6925106c0467db49daf16acdcb6a433682a2dd2b30de7168352e341
SHA-512(DH‖S‖P)
               743cce19817e5a2bbf5ca82e6ab8d8146d3a529e82eb7829bcda012eb541524d
               482f2266db06cddfa3044b878b1383faddf3b9c81c1e9577b1b5a582a514b698
K_a = digest[0..32] 743cce19817e5a2bbf5ca82e6ab8d8146d3a529e82eb7829bcda012eb541524d
K_b = digest[32..64] 482f2266db06cddfa3044b878b1383faddf3b9c81c1e9577b1b5a582a514b698
```

Handshake box vector (ChaCha20-Poly1305, K = K_b, counter 0). This is a
complete OCR2 header plus a complete box plaintext (19 bytes: the two
endpoint words and the absent header-preauth block (two zero bytes) are included):

```
AAD (57 bytes, aad_len = 0x39; box_len = 0x13 = 19):
78 00ffff00fefefefefdfdfdfd12345678 03 39 1300 0500
358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254 0000
   (the trailing 0000 is the absent header preauth record: A=0, len=0)
plaintext (19 bytes), endpoint 192.0.2.1:53640:
8877665544332211 db04 01 04 3ffffdfe d188 00
   LE64(connection_id)=0x1122334455667788
   LE16(mtu)=1243, u8(format)=1, u8(box_version)=4
   LE32(addr_complement)=0xFEFDFF3F      # ~LE32(192.0.2.1)
   LE16(addr_word)=0x88D1                # bswap16(53640)
   u8(no preauth echo)=0
ciphertext (19 bytes):
7052936fb201405886997864674c8fd68c8e44
nonce12:  556e697175654e756d626552
tag:      35391d00204cc8c70618ae44c6f58e1b
wire:
7800ffff00fefefefefdfdfdfd12345678033913000500
358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254
0000
7052936fb201405886997864674c8fd68c8e44
556e697175654e756d626552
35391d00204cc8c70618ae44c6f58e1b
true_len = 57 + 19 + 28 = 104; a live OCR2 pads after the tag to mtu-40
(104 is also below the receiver's 107-byte wire floor, so padding is
mandatory for a message this small)
```

This vector is reproduced by pycryptodome's `ChaCha20_Poly1305.new(key=K_b,
nonce=nonce8)`, `update(AAD)`, `encrypt_and_digest(plaintext)` — i.e. the
standard original-ChaCha20-Poly1305 construction. If an implementation's
ciphertext matches but its tag does not, the usual causes are (a) computing the
block-0 Poly1305 key with the 12-byte nonce instead of the 8-byte one, (b)
passing a non-NULL `nsec`/mis-shifted arguments to libsodium's legacy API, or
(c) using 4-byte instead of 8-byte LE lengths.

Steady vector (K = K_b, counter 0, plaintext `83 00`):

```
nonce8          556e697175654e75          # LE64("UniqueNu"), 8-byte ChaCha nonce
ciphertext      7b25
counter hint    0000                      # low 16 bits of counter 0, LE
tag             19961abf4ae2767f56d282b370687957
wire            7b25000019961abf4ae2767f56d282b370687957
```

A second packet uses counter 1: nonce8 = `566e697175654e75`, hint `0100`, and a
fresh tag. Treat the handshake vector as the primary conformance test and the
steady one as the framing check.

### 1.8 Reference pseudocode (our own implementation target)

```
derive(pub, epoch):                     # epoch: HANDSHAKE or SESSION
    dh = x25519(our_priv, pub)
    transcript = (dh ‖ our_pub ‖ pub) if epoch == HANDSHAKE
                 else (dh ‖ pub ‖ our_pub)          # session: peer first
    d = sha512(transcript)
    return (d[0..32], d[32..64])        # (K_a server→client, K_b client→server)

seal_handshake(msg_id, magic, header_prefix, box_plaintext, session):
    header = msg_id ‖ magic ‖ 0x03 ‖ <aad_len placeholder> ‖ header_prefix
    aad_len = len(header)               # includes pubkey and preauth block
    header[18] = aad_len
    nonce12 = LE64(0x754E657571696E55 + session.handshake_counter) ‖ "mbeR"
    ct = chacha20poly1305_8byte_nonce_seal(key = session.K_cs,
                                           nonce8 = nonce12[0:8],
                                           aad = header, pt = box_plaintext)
    session.handshake_counter += 1
    return header ‖ ct ‖ nonce12 ‖ tag   # then pad to mtu-40 with zeros

seal_steady(datagram, session):
    nonce8 = LE64(0x754E657571696E55 + session.send_counter)
    ct = chacha20poly1305_8byte_nonce_seal(key = session.K_cs, nonce8 = nonce8,
                                           aad = empty, pt = datagram)
    session.send_counter += 1
    return ct ‖ LE16(session.send_counter - 1) ‖ tag
```

`chacha20poly1305_8byte_nonce_seal` is RFC 8439 with an 8-byte nonce and a
64-bit block counter: Poly1305 key = block(key, nonce, counter=0)[0:32],
ciphertext = XOR(plaintext, blocks 1..), tag = Poly1305(polykey, aad ‖ pad16 ‖
ct ‖ pad16 ‖ LE64(aad_len) ‖ LE64(ct_len)). The AES-256-GCM alternative uses
the same key and a 12-byte nonce (the full `nonce12` above) with an empty AAD
for steady packets.

## 2. `Open Connection Request 2` and `Open Connection Reply 2`

### 2.0 The RUPP opt-in byte in OCR1 (N1 HIGH, live HIGH)

Before any sealed OCR2 is considered, the client's plaintext `Open Connection
Request 1` (`0x7B`) opts in to RUPP reply headers. The 0.750 client's OCR1
builder (N1 0x102bbfabc) writes:

```
0x7B ‖ magic(16) ‖ protocol_version(5) ‖ 0x01 ‖ zero padding to the MTU probe
```

The `0x01` immediately after the protocol version is not padding: the
server-side handler reads it, logs `Client opt in to receiving Rupp headers`
(N1 0x102bbfb55) and the reply then carries a RUPP header. Without the byte
the edge answers with a bare RakNet datagram (live: bare `0x7E`); with it the
reply is `01 00 00 04 ‖ 0x7E ‖ ...` (live: the four-byte RUPP envelope).
`RuppTransport` now normalizes this byte on every OCR1 it frames
(`rbx-net/src/roblox/rupp.rs`, `OCR1_OPT_IN`).

The opt-in changes only reply framing; it does not by itself make a sealed
OCR2 acceptable (see §8.2).

### 2.1 Where the keys come from (N1 HIGH for the join-script fields)

The join script (GameJoin `joinScript`) carries the server's per-join X25519
public key in one of two fields, in this precedence (N1 0x105a5ffac):

1. `EphemeralEarlyPubKey` — a base64 string decoding to exactly 32 bytes.
2. `ClientPublicKeyData` — a JSON document; the value
   `applications.RakNetEarlyPublicKey.versions[id == send].value` (base64,
   32 bytes) is used when field 1 is absent. The shipped JSON template names
   key-exchange version **5** and marks it `allowed: true`, `send: 5`,
   `revert: 5` (N1 0x1069a3a90).

S2/S4 call the same fields "the server's early public key" and "the client's
public key"; the binary settles it: `EphemeralEarlyPubKey` is the peer key the
client derives against, i.e. **the server's** key (N1 0x105a6078e reads it and
passes it to the derivation). The client's own public key is generated locally
(§1.1) and sent in the OCR2 header.

If neither field is present the client falls back to a built-in 32-byte
constant key (N1 0x102ba21b6 mode 0 loads four 32-byte constants at
0x106706dd2..0x106706e52; the bytes are deliberately not reproduced here).
That fallback is only for local/Studio sessions; a live join always carries
`EphemeralEarlyPubKey`.

### 2.2 OCR2 layout (N1 HIGH for the client's writer)

`Open Connection Request 2` is message id `0x78` in the current profile
(legacy `0x07`, S1 §5.1). It is built by 0x102bc5d26 and its writer/parser pair
is symmetric (writer N1 0x102bc5d26, parser N1 0x102bbb24e). The RUPP header
(S1 §5.6a) is *outside* the RakNet message and is not part of the AAD.

Plaintext header (AAD), all fields byte-aligned except where noted:

| Offset | Size | Field | Value / meaning |
|-------:|-----:|-------|-----------------|
| 0 | 1 | `id` | `0x78` |
| 1 | 16 | `magic` | RakNet offline magic (constant) |
| 17 | 1 | `version` | `3` (handshake/box version; N1 writes literal 3 at 0x102bc5d90) |
| 18 | 1 | `aad_len` | header length, patched last |
| 19 | 2 | `box_len` | ciphertext length, patched after sealing (N1 0x102bc64cd, 0x102bc6502) |
| 21 | 2 | `kex_version` | u16 key-exchange version; `5` for the current join (`send` id from `ClientPublicKeyData`; N1 `[conn+0x178]` written at 0x102bc5fe1) |
| 23 | 32 | `client_pub` | our ephemeral X25519 public key (N1 `sub_102ba1e52` returns `SessionCrypto+0x00`, 32 bytes) |
| 55 | 1+n | `debug_len` + bytes | present only when two debug FFlags are on (`0x10771bee0` and `0x10771bef8`); a UTF-8 tag string, otherwise omitted. With it absent the header is 55 bytes before the preauth block, i.e. 57 bytes with `A=0,len=0`. |
| … | 2+n | `preauth_a` + `preauth_len` + bytes | two 8-bit values and an 8-bit-length string from the connection's preauth record (`conn+0x8e8`: byte A at `+0x30`, string at `+0`). When the record is absent the writer emits **two** zero bytes (`A=0`, `len=0`), so the header grows by 2 bytes (N1 0x102bc60eb-0x102bc61a4). The string is a preauthentication token chain, not one of the verdict labels; its format and validation are in `preauth-tokens.md`. |

The parser (N1 0x102bbb24e) reads the same sequence: skip 17 bytes
(`IgnoreBytes(id+magic)`), read `version`, read `aad_len`, read two u16s, read
32 bytes of public key, optional debug string, then the preauth record, and
finally asserts `aad_len == current_byte_offset`. A decoder that miscounts the
optional strings fails exactly at that assertion (log
`RbxOpenRequest2 unexpected aad size %d`).

Sealed box plaintext (written after the header, before the nonce/tag):

| Field | Encoding | Meaning |
|-------|----------|---------|
| `connection_id` | u64 | per-connection random value produced by 0x102baa27f and written by 0x102bc689b; the server uses it to find the pre-registered connection and to detect duplicates (N1 0x102bc61fd, 0x102bba8a2; log "mac was previously used but did not create active rss") |
| `mtu` | u16 | the MTU negotiated by Reply 1 |
| `format` | u8 | cipher format for steady traffic: 1 = ChaCha20-Poly1305, 2 = AES-256-GCM (`sub_102be1a5c() + 1`) |
| `box_version` | u8 | literal `4` (N1 0x102bc62f0) |
| `addr_complement` | u32 | bitwise NOT of the endpoint address word at bytes 4..8 of a BSD-style `sockaddr_in` (N1 0x102bc631a-0x102bc633a reads `[conn+4]`; `conn+0..0x1f` is the copy made by 0x102baab28). For an IPv4 endpoint those four bytes are the address octets in network order, read as a little-endian u32, so the register value is `~LE32(a.b.c.d)`. The writer stores that value in native (little-endian) memory and the byte-aligned write path reverses it (`0x102ba4124`, §2.2.1), so the **wire bytes are `LE32(~LE32(a.b.c.d))`**: 192.0.2.1 gives register `FEFDFF3F` and wire `FE FD FF 3F`. |
| `addr_word` | u16 | the `sin_port` field at bytes 2..4 of the same `sockaddr_in`, read as a native u16 (N1 0x102baafb8 loads `[conn+2]`; 0x102bab564 stores `rol16(port,8)` there). The write path then reverses the two bytes, so the **wire bytes are the network-order port**: port 53640 (`0xD188`) gives the register value `0x88D1` and wire `88 D1`. |
| `alt_block` | 4+2 | present only under a second feature flag (`0x10771bf10`): the same two words computed from a second endpoint/config blob (N1 0x102bc6368-0x102bc6413). Send nothing unless that flag is known to be on. |
| `preauth_echo` | 1+n | the 8-bit length of the paired preauth string and its bytes; otherwise a single zero byte. The string is `string1` from `preauth-tokens.md` (usually 32 bytes) and the parser does not re-run the chain check on it. |

Then nonce12 and tag16 as in §1.5, and finally zero padding to `mtu-40`
bytes, all before the RUPP wrapper is added. `box_len` excludes the nonce/tag
and the padding; the receiver uses `aad_len + box_len + 28` (N1 0x102bc65a4
grows the stream to `mtu-40`, 0x102bbb7a2 validates the declared extent).

### 2.2.1 Multi-byte field order in the OCR2 writer (N1 HIGH)

The writer's bit stream has two write paths at every multi-byte integer
(0x102ba34aa): a byte-aligned fast path that `memcpy`s the source buffer
whenever the bit position and length are multiples of eight, and a
bit-at-a-time path otherwise. Every call site in the OCR2 writer selects the
source buffer through `0x102ba4124`, which is a **byte-reverse copy**
(`dst[i] = src[len-1-i]`); the branch that writes the unreversed buffer is
guarded by a flag whose getter (`0x102ba411c`) is a stub returning 0. The
effect is that the native little-endian register value is reversed before the
memcpy, so every multi-byte field on the wire is big-endian:

| Field | Wire order |
|-------|------------|
| header `box_len` (u16, offset 19) | big-endian |
| header `kex_version` (u16, offset 21) | big-endian |
| box capability word (u64) | big-endian |
| box connection id (u64) | big-endian |
| box `mtu` (u16) | big-endian |
| box `addr_complement` / `addr_word` | as §2.2 |
| nonce (8-byte counter), tag, public key, strings | raw bytes, never reversed |

The first box u64 is the capability word built by `0x102baa27f` (base
`0x4000B00800` plus flag-selected bits; the 0.745 capture carries
`0x4000B80880`). The second u64 is a per-connection value obtained from a
virtual call at `vtable+0x1D0`; random per connection reproduces the observable
shape. The 0.745 capture's 33/32 preauth record and the 0.750 absent form both
fit this layout; §8.2 records the live variants.

### 2.3 Reply 2 (N1 HIGH for the client's reader)

Reply 2 is id `0x7D` (legacy `0x08`, S1 §5.6). The client's reader is
0x102bbc65c. Unlike OCR2, its header is short and carries **no public key and
no preauth record**:

```
0x7D ‖ magic(16) ‖ version(1) ‖ aad_len(1) ‖ box_len(u16)
```

The client opens the box with the handshake pair (`+0xE0` = server→client, see
§1.2), then skips `0x15` (21) bytes — exactly `1+16+1+1+2`, i.e. `aad_len` in
practice — and reads a **32-byte server session public key as the first field
of the box plaintext** (N1 0x102bbc904-0x102bbc921). It then derives the steady
keys from that key with the same KDF (`derive1`, N1 0x102bbcb7e region) and
installs them: `+0x60 = K_a` (server→client), `+0x40 = K_b` (client→server).
Steady sealing becomes legal only after `+0x2A` is set.

So for client→live-server work the key extraction is simply: decrypt Reply 2's
box, take plaintext bytes `0..32`. The reader tolerates a longer header only if
`aad_len` matches; a server that pads Reply 2 must be trimmed with
`aad_len + box_len + 28` first.

This is how the handshake key epoch (join-script key) is separated from the
session epoch (reply key).

### 2.4 Server validation (N1 HIGH, re-read 2026-12-12; S1 §8.9.4 LOW for codes)

The server-side parser (N1 0x102bbb24e) checks, in this order. The order below
is the *observable* one: every step that rejects returns without sending a
datagram, which is why the edge is silent for all of them. The step numbering
that matters for an implementer is the sequence, not the code layout.

1. The received datagram (padding included) must be at least 107 bytes, and
   `aad_len + box_len + 0x1C` must not exceed it
   (N1 0x102bbb2ac-0x102bbb2c7, 0x102bbb6b0-0x102bbb7f9). The 107-byte floor
   is on the wire length, so a minimal 102-byte message must be padded (the
   official client pads to `mtu-40` anyway).
2. Header parses and `aad_len` equals the observed header byte offset; else
   `RbxOpenRequest2 unexpected aad size %d`.
3. The header's preauth string is a 32/33/50-byte token chain, checked by
   `preauth-tokens.md`; the validator's four outcomes are mapped through the
   strings `Preauth-Fail`, `Preauth-Pass`, `Preauth-Failover`, `Preauth-Dupe`
   (N1 strings 0x106b44f17..0x106b4503e, dispatch table 0x102bbc64c). `Fail`
   and `Dupe-Drop` tear the attempt down; `Pass`/`Failover` proceed; `Dupe`
   checks for a live recent connection and logs `mac was previously used but
   did not create active rss` otherwise. Those strings are internal verdict
   labels, never values carried on the wire.
4. **Key-exchange gate (bool, not an exact version).** The parser computes
   `kex_nonzero = (kex_version != 0)` and compares it with the connection's
   gate byte at `conn+0x8c0`; a mismatch rejects with
   `RbxOpenRequest2 key exchange version incorrect for connecting to %s server`
   (N1 0x102bbb9c2-0x102bbb9d7). Only the zero/non-zero distinction is
   tested: `kex_version` 1..255 are indistinguishable at this check, so a
   "wrong version id" can only be a wrong *category*, never a wrong id.
5. **Key setup for a fresh connection (N1 HIGH, corrected).** The peer does
   not use the two-key client derivation. It allocates a `RakPeerCrypto`,
   then builds four 32-byte keys from its KeyRing
   (0x102ba22b6): `RakNetEarlyPublicKey` and `RakNetEarlySecretKey` at
   version `kex_version`, plus `RakNetEphemeralEarlyPublicKey` and
   `RakNetEphemeralEarlySecretKey` at the hardcoded version **1**. With
   `kex_version = 0` it uses four built-in 32-byte constants instead
   (`0x106706dd2`..`0x106706e52`). It then installs four-key mode and derives
   two pairs with the session KDF against the *client public key from the
   header* (0x102ba1cf4/0x102ba1ed2): pair 1 from the static ring keys into
   `SC+0xC0/+0xE0`, pair 2 from the ephemeral ring keys into
   `SC+0x100/+0x120`. **The handshake box is opened with `SC+0x100`**
   (0x102be1d02's four-key branch), i.e. with the *ephemeral* pair's
   `digest[32..64]`, while the two-key client seals with its own
   `digest[32..64]`. The two derivations agree because the session KDF
   assigns its 64-byte digest to the destination halves in the opposite order
   to the handshake KDF (0x1018ede48's loop writes `arg1 = digest[0..32]`
   where 0x1018edcff writes `arg0 = digest[0..32]`). Consequence: the client's
   peer key must be the public half of the pair the receiver opens with — the
   **ephemeral** ring key (deployment value published as the join's
   `EphemeralEarlyPubKey`) — not the document's `RakNetEarlyPublicKey`.
   This corrects the earlier reading that the join key is the peer key in
   general; see §8.4 for the live matrix.
6. The box decrypts/verifies with that key; on failure
   `RbxOpenRequest2 decrypt failed for %s` and the attempt returns silently
   (N1 0x102bbbcea).
7. The box plaintext is read as `caps u64BE ‖ connection_id u64BE ‖ mtu u16BE
   ‖ format u8 ‖ box_version u8 ‖ addr_complement u32BE ‖ addr_word u16BE`,
   then the optional alternate block and the preauth echo (N1 reads the
   caps word at 0x102bbbaf6, the connection id at 0x102bbbb6c, the MTU at
   0x102bbbb7f, the format byte at 0x102bbbb92; N1 0x102bc6c57 /
   0x102bb7940 read 64 bits, 0x102bc2068 16 bits).
8. `mtu > 0x23f` (575) else `RbxOpenRequest2 invalide mtu %d`; the capability
   word is intersected with the peer's own word and logged as
   `NegotiatedCapabilityBit` / `RakNetCapabilityBitNegotiated`
   (0x102bbbda1, 0x102bbbe4f); the connection-id object is used to look up an
   existing connection (0x102bb744e) and a fresh one is created only then.
   Rejections `0x12` (already connected) and `0x14` (no free incoming
   connections) are *sent* from this point (0x102bbc0aa, 0x102bc53d6), so
   their absence proves the attempt never reached here.
9. A good OCR2 is answered with Reply 2. A bad one is silence: the live edge
   never sent a RakNet-level rejection for a failed size, aad, preauth, gate
   or decrypt check (live matrix, §8.4).

### 2.5 Which key each message uses (summary)

| Message | Cipher | Key | Nonce/counter source |
|---------|--------|-----|----------------------|
| OCR2 box (C→S) | ChaCha20-Poly1305 | `K_b` of `X25519(client_priv, join_server_key)`; the peer opens with the ephemeral ring pair's `digest[32..64]`, which equals this for `join_server_key == EphemeralEarlyPubKey` (§2.4 step 5) | handshake counter (`RPC+0x08`) |
| Reply 2 box (S→C) | ChaCha20-Poly1305 | `K_a` of the same shared secret | server's handshake counter |
| Steady C→S | ChaCha or AES-GCM | `K_b` of `SHA-512(DH2 ‖ reply_key ‖ client_pub)` (`+0x40`) | steady counter (`SC+0x10`) |
| Steady S→C | ChaCha or AES-GCM | `K_a` of the same (`+0x60`) | peer's steady counter |

## 3. `0x8A` join message sealing

### 3.1 Plaintext (N1 HIGH; consistent with S1 §8.3, S3 §7.3)

The builder is N1 0x1057c3ef4. It writes, in order:

```
u8 0x8A
varsint64 player_id                         # UserId claim, from [client+0x200]
varstring client_ticket                     # place ticket, opaque, from [client+0x208]
u32       protocol_version (LE)             # [client+0x138]; 36 in current builds
varstring security_key (46 bytes)           # engine key blob, copied from a runtime global
varstring platform                          # e.g. "Windows"
varstring product_name
varuint   ticket_hash                       # 32-bit hash of the ticket bytes
varuint   ticket_hash - 0x0BADF00D          # self-check (N1 0x1057c40dd: add 0xF4520FF3)
varstring crypto_hash                       # ticket-derived, from a runtime global
varstring session_id                        # JSON document string, from [client+0xEF8]
u32       0xC001CAFE (LE)                   # format marker
```

Field order and widths are read from the writer's calls
(0x1057c3f52-0x1057c4174); the 32-bit ticket hash and its complement are
computed by 0x1031edf13/0x1057c4400 and written as varints. This supersedes the
candidate "64-bit hash" reading in S1: the value and its complement are
32-bit in this build.

### 3.2 Body encryption (N1 HIGH for mechanism, MED for cipher mode)

The whole body after the message id is encrypted, not a tail region. The wire
is:

```
u8 0x8A ‖ block_cipher(plaintext_body_with_padding)
```

Evidence: the seal step is called with the message's own bitstream
(N1 0x1057c41ef), computes the current length, keeps its first byte clear,
and encrypts the other `len-1` bytes in place (N1 0x105893eec:
`r15 = len-1`, `SetNumberOfBytes(len + pad)`, cipher with
`out=ptr+1, in=ptr+1, in_len=len-1`).

* Padding: `pad = ((len + 0x14) & ~0xF) + 1 - len`, so the encrypted region
  length `(len-1)+pad` is a multiple of 16 and at least five padding bytes are
  added (N1 0x105893f3c-0x105893f65). The 0xC001CAFE marker is inside the
  encrypted region, as are all the §3.1 fields.
* The transform is a 16-byte-key, 16-byte-block cipher. Its context holds two
  16-byte key schedules and a 16-byte IV/counter state
  (N1 0x105aa27fc initialises schedules at `+0x000` and `+0x120` from the
  key, then `0x10418652f(+0x240, 1, 0)`; 0x105aa2860 runs the block loop over
  the 16-byte state seeded from constants `0xCE6DD971`/`0x58BF`). Two
  schedules (encrypt **and** decrypt) rule out a pure stream/CTR mode, so the
  candidate is AES-128-CBC with a deterministic IV; ECB would not need the
  same state setup. The mode and IV derivation are **OPEN**.
* The key is per-session at `[network object+0x158]` (16 bytes). S2 §5.2.1 and
  public client emulators describe the derivation as a function of the place
  id and three version words, and this build's key length matches AES-128. The
  formula is not reproduced here; treat it as the first thing to measure
  (§8 Q3). The 46-byte `security_key` and `crypto_hash` fields are inputs an
  implementer must copy from the join script/engine, not invent.
* There is no nonce/MAC of its own: integrity comes from the deterministic
  key and the following steady AEAD. A wrong key shows up as an immediate
  rejection or a garbage decrypt, not as a tag mismatch.
* Layering: by the time `0x92`/`0x8A` are sent, the RakNet connection and the
  steady AEAD are active, so `0x8A` travels inside the §1.6 envelope as well.
  The body encryption is the application-level layer the server's auth
  component unwraps after the transport has already authenticated the
  datagram. An implementation must apply both, in that order (body first,
  then steady seal).

### 3.3 Adjacent message: `0x90` join info

`ID_PROTOCOL_SYNC` (`0x90`) is sent just before `0x8A` and carries the join
ticket object and the API token. The pinned client builds its document from
`__joinTicket`, `SerializedClientFields`, `EncryptedServerFields` and
`APIsecurityToken` (N1 strings 0x106d28c5a, 0x106d21543, 0x106d2155a,
0x106ccc881; producers 0x10583f08a, 0x10583b7dc, 0x1058ac470). S1 §8.4
describes the current wire form as a flag list + LEB128 length + JSON, which is
a candidate but not proven for this build; the values are opaque and must be
copied from the join script, never synthesised. If a live join passes OCR2 and
`0x8A` but stalls before `0x93`/`0x81`, the `0x90` encoding is the next suspect
after the `0x8A` key.

### 3.4 Replay/state

`0x8A` is sent once per join attempt over the reliable ordered channel. There
is no counter or nonce of its own; replay protection for the session comes from
the steady AEAD (§1.6). A second `0x8A` on an established connection is a
protocol error in our implementation (S1 §8.9.4 policy).

## 4. `0x9B` challenge

### 4.1 Wire formats (HIGH, two captured pairs)

Server → client, **little-endian** (captured over RbxTransport on 2026-12-13;
the 0x93 feature reply is little-endian too, `rtcio-app.md` §8.14):

```
u8 0x9B
u32LE first_word      # observed non-zero "int1"
u32LE challenge_id
u32LE script_len
u8[script_len] program
```

No trailing 32-byte signature in either capture: `1 + 4 + 4 + 4 + script_len`
equals the captured length exactly (`2030` and `2039` bytes). Earlier
summaries' `u32BE`/signature form is superseded.

Captured pair: message `9b 1f7eb040 c4372cd0 ea070000` + 2026 program bytes —
first word `0x40B07E1F`, id `0xD02C37C4`.

Client → server: `u8 0x9B ‖ u32LE challenge_id ‖ u32LE answer` (exactly 9
bytes). The capture answered that message with
`9b c4372cd0 982a816e` — id `0xD02C37C4`, answer `0x6E812A98`. A second pair
(id `0x93C9AC09`, first word `0x24816132`, 2026-byte program) answered
`0x0A03F61E`.

**The program bytes are not yet captured intact** (OPEN). An `LD_PRELOAD`
`memcpy` probe only sees the challenge as separate chunks: the four-byte
frame prefix, then the first 1152 bytes, then further pieces with unrelated
allocations interleaved. Concatenating everything the probe logged after the
prefix produced a buffer that contains the neighbouring `0x97` schema
(`28 b5 2f fd` at offset 1237), i.e. it is not a valid program, so **no
digest test against these pairs has been run on real program bytes**. Treat
the answer derivation as untested: nothing is ruled out yet.

Capture plan that would settle it: hook the RtcIo stream reader (the code that
concatenates framed messages) or log `(stream_id, offset, payload)` per QUIC
stream frame, so the 2039-byte message is reassembled by offset rather than by
allocation order.

Two cheaper captures were tried on 2026-12-13 and are recorded so they are not
repeated:

* **Exact-size `memcpy`.** No copy of 2026, 2029, 2030, 2039 or 2040 bytes was
  observed in any official run. The message is assembled from ~1152-byte read
  buffers in a loop, so the program never appears as one `memcpy`.
* **Heap memory scan.** An `LD_PRELOAD` thread scanned every read-write map
  (up to 800 MB, eight passes at ~4 s intervals) for a framed message
  (`80 00 len len 9b`) and for a bare `9b` body with a plausible length. The
  framed scan found only two false positives (`len 3982`, garbage fields) and
  never the real 2039-byte frame; the bare scan produced thousands of false
  positives (machine code such as `9b 07 00 00 48 85 …`) and no `len == 2026`
  candidate. The message is consumed and freed long before a coarse scan.

A working capture must therefore hold the receive path: either the
`recv_stream_data` callback (`(stream_id, offset, payload)` per frame) or the
frame-assembly loop, sampled per message rather than per second.

### 4.2 What the program is (LOW — public reports only)

Public research (S4 and the write-ups it cites) reports that the program is
**remapped Luau bytecode**: the blob is transformed (XOR + xxh32 + zstd), the
opcodes are permuted relative to stock Luau, the resulting chunk runs in a
sandbox with Roblox globals and a bespoke PCG `Random`, and the answer must be
returned within a short window. We have not reproduced this.

What the pinned binary supports:

* It contains the full Luau VM, bytecode reader/encoder and JIT
  (`Luau::BytecodeBuilder`, `Luau::BytecodeEncoder`, `LuauBytecodeLoadbSkip`,
  N1 strings), so a remapped bytecode program could be executed in-process.
  This is consistent with the report but not proof of the challenge VM.
* The shipped client's own Luau modules use a known opcode remap,
  `stored = (opcode * 227) mod 256` (our `luau-bytecode-v14.md` §5, HIGH for
  the CoreScripts packs; `rbx-bytecode` already inverts it). If the challenge
  program is remapped Luau, the same family of transform is the first thing to
  try: decode the outer blob, check for a stock Luau header (`\x1bLua` plus
  the bytecode version), and test the 227/203 opcode multiplier. A
  per-challenge multiplier or a second permutation is possible.
* No handler named for `ID_LUAU_CHALLENGE` survives: exhaustive string/RTTI
  search for `LuauChallenge`, `challenge` near `Network`, and 0x9B does not
  find one (N1 strings census). The only `*Challenge*` service is
  `GenericChallengeService`, a Lua-exposed webview challenge unrelated to the
  join. Either the challenge is not sent to this client build, or its handler
  is compiled without the strings that would identify it; this is why §4.3
  says to capture before building anything.

### 4.3 What an implementer must do

Treat the challenge as a **runtime capability probe**, not a spec'd algorithm:

1. Join far enough to receive `0x9B`. If it never arrives, the implementation
   needs no solver; S1 §8.9.4 permits a client to close cleanly on a challenge
   it cannot answer, and some sessions omit it entirely.
2. If it arrives, capture `(first_word, challenge_id, program, signature)` and
   stop. Do not ship a guessed VM.
3. Only after a captured blob exists, decide between (a) a deobfuscation +
   remapped-Luau interpreter built on `rbx-bytecode`, and (b) treating the
   challenge as a hard live-join blocker (surface it as `ChallengeRequired`
   and keep the rest of the client functional). Note that `rbx-bytecode`
   currently parses only to the instruction array (header, type info, code);
   executing the program needs constants, upvalues and a VM, so option (a) is
   a substantial project, not just an opcode rewrite.

The message layout is settled enough to parse; the answer derivation is **OPEN**
and is the single largest unknown in this document.

## 5. Spawn attestation

### 5.1 What the client does (N1 MED)

The client gates character spawn on a server verdict for the place it believes
it joined. The observable sequence (strings at 0x106d1b584, 0x106d1b5c6,
0x106d1b5e4; logic in 0x1057d74c4 and 0x1057d9810):

1. The client sends `ID_PLACEID_VERIFICATION` (`0x92`) with a **random 64-bit
   nonce**, not the place id: the writer at 0x1057c593e emits id `0x92` then a
   `varsint64` built as `(X << 32) | (Y ^ X)` from two RNG calls
   (0x102e1aa90, 0x105aa0fbf; N1 0x1057c59e6-0x1057c5a07). The place id is
   asserted through the join data and the sealed join payload instead. This
   supersedes the "place id in 0x92" reading of S1 §8.4/S2 §5.2.3 for the
   current build.
2. It then logs `Waiting for server to authenticate the placeID before
   spawning...` and does not spawn (N1 0x1057d7cd4).
3. On success it spawns normally; on failure it logs `Place ID verification
   failed.` and reports `PlaceIdFailedVerification` (a kick/error path;
   N1 0x1057d7efa, 0x1057d7f76).

The same send routine shows the real client's order: it writes `0x92` with the
nonce, hands the packet to the transport, then builds and sends `0x8A` in the
same function (N1 0x1057c593e: `0x92` writer at 0x1057c59b5, `0x8A` builder
call at 0x1057c5ab9). So on the current profile `0x92` precedes `0x8A`; this
contradicts S1 §8.1 step 3-4, which lists `0x8A` before `0x92`. A server must
accept either order; our client should follow the binary (0x92 first).

A second, independent report (S4/S2 §16.5) claims the server only spawns the
local character for a "session-bound attestation" that only the genuine client
produces. The pinned binary shows a place-id challenge/response gate and no
separate ticket-hash attestation on the spawn path; the two claims may describe
the same gate at different observation points.

### 5.2 What is attested, and what the server accepts (OPEN)

* Attested: the place the server serves (through the join data and the sealed
  join payload), the session keys, and the ticket carried by `0x8A`. The
  `0x92` nonce is a freshness value the server can bind to the connection; it
  attests nothing by itself. No ticket hash, spawn point or account assertion
  was found in the `0x92` path.
* Request/response: `0x92` out, then an application-level verdict gates the
  spawn. The response message id is **not identified**. The failure carriers
  are `0x95` (`ID_SECURITYKEY_MISMATCH`), `0x98` (kick message) or `0x15`
  (S1 §8.10); the success signal is the server's character-creation records
  arriving on `0x83` (`Player.Character`), which is observable.
* What the server accepts: a join whose place context is authenticated and
  whose ticket/session are valid. A rustblox client MUST treat "replication
  flowing but no character" as this gate failing, not as a replication bug.

Implementer call: send `0x92` with a random `varsint64` (fresh per join), keep
the value for logs, and wait for the character; if none appears within the
join timeout, surface `PlaceIdFailedVerification` rather than retrying blindly.
Do not send the place id in `0x92`.

## 6. The QUIC / qdmux alternative

### 6.1 What the official client can do (N1 HIGH for existence, MED for details)

The client ships two transports: RakNet over UDP and `RbxTransport`, a
QUIC + HTTP/3 + WebTransport stack (`N3RBX12RbxTransport...` classes,
`WebTransport`/`HTTP/3` strings, `RtcIo WebTransport`). The join script makes
RbxTransport *usable* (`NetStackPort`, `GameFqdn`, `NetStackConfig.pubKey` and
`NetStackTokenValue`) and RakNet usable (`TokenValue`, `UdmuxEndpoints`,
`MachineAddress:ServerPort`); the transport *choice* is the client flag
`UseRbxTransportClient` (N1 HIGH; §8.3), not a join field. Both
transports then put `TokenValue` in the RUPP envelope; `NetStackTokenValue`
is the RbxTransport SNI/selection value (`quic-transport.md` §7.3). The relay
target is `UdmuxEndpoints[0]` with `NetStackPort`; the inner endpoint is
`MachineAddress:ServerPort` (S1 §5.6a).

The live probe recorded in S1 §5.6a.1 reached a QUIC **Retry**. Follow-up
0.750 work (`quic-transport.md`) corrects two details and completes the
handshake: the RUPP TLV1 token is the join's `TokenValue` (not
`NetStackTokenValue`), the RCC endpoint is TLV tag `2` length `6`, and a stock
QUIC v1 client with ALPN `rbx-rtcio` (or `h3` for WebTransport) completes TLS
1.3 with the qdmux SNI grammar
`{token-hex}-{rccIp-hex}-{rccPort-hex}.{vip-hex}.qdmux.roblox.com`. The
earlier "ACK only, no ServerHello" stall was lack of QUIC timer
retransmission in the probe, not a certificate or fingerprint gate. The live
leaf is a self-signed X.509 certificate pinned by `NetStackConfig.certHashes`
(SHA-256 of the DER leaf).

Relevant client flags found in the binary (N1 strings): `DebugRbxTransportClientUseWt`,
`DebugRbxTransportCertOverride`, `DebugRbxTransportWtCertHash`,
`DebugRbxTransportTlsUseX25519MlKem768`, `DebugRbxTransportQdmuxVip`,
`DebugDisableCompressionInRbxTransportOnly`, `NetStackConfig` (percent-encoded
JSON with `pubKey`, `port`, `caps`, `certHashes`), and a WebTransport CONNECT
handshake that carries session metadata and "capabilities"
(`RbxTransportRnaExpConnection` logs).

Above HTTP/3 the client speaks its own RtcIo application protocol. The named
control messages survive as strings (N1):

```
RbxTransport/RtcIo/Remote/Handshake        RbxTransport/RtcIo/Remote/AcceptH3
RbxTransport/RtcIo/Remote/AcceptWtSession  RbxTransport/RtcIo/Remote/AcceptConnection
RbxTransport/RtcIo/Remote/NewAppConnection RbxTransport/RtcIo/Remote/OpenUnreliableChannel
RbxTransport/RtcIo/Remote/Rx / Ack / Loss  RbxTransport/RtcIo/Remote/FlowControl
RbxTransport/RtcIo/Remote/AppControl / AppFin / StreamAccepted / StreamClose / ConnClose
```

So even a successful standard WebTransport CONNECT lands on a proprietary
RtcIo handshake (`Remote/Handshake`) whose defence is a second, separate
`RBX::Security::QuicSessionCrypto` (N1 RTTI), not the RakNet `SessionCrypto`
of §1.

### 6.2 Is there a standard-only path? (MED — implementer judgement)

Three layers decide whether a standard-only client can join:

1. **QUIC/TLS.** RESOLVED for the live 0.750 edge. A stock QUIC v1 client
   completes TLS 1.3 with ALPN `rbx-rtcio` or `h3` when it sends the RUPP
   envelope with the join's `TokenValue` and TLV2 endpoint, and pins the
   server certificate by SHA-256 against `NetStackConfig.certHashes`. No
   client certificate is required and no X25519MLKEM768 custom extension was
   needed. Standard QUIC libraries can pass this layer.
2. **WebTransport session.** HTTP/3 CONNECT with session metadata and
   "capabilities" in the response (`RbxTransportRnaExpConnection` logs); the
   server's `AcceptWtSession` control message names the same step. A generic
   WebTransport client may complete this if the path/header/caps encoding is
   right; our stock CONNECT attempt got no response, so this remains OPEN.
   The native `rbx-rtcio` mode avoids this layer.
3. **RtcIo handshake and session crypto.** After QUIC/TLS, the client speaks
   Roblox's RtcIo multiplexing, runs `Remote/Handshake`, and installs
   `QuicSessionCrypto` keys exported from TLS. This is Roblox's own protocol;
   nothing standard replaces it. The transport TLS layer itself does not use
   the RakNet OCR2 chain or `PreAuthKey`.

Conclusion: the QUIC transport is standard through TLS and proprietary above
it (RtcIo), but the proprietary layer is an application multiplexing protocol,
not a transport key gate. A rustblox client can complete the transport
handshake without the RakNet KeyRing. The practical ordering is now QUIC /
RtcIo first (send the application join over it), with RakNet + OCR2 kept as
the fallback that still needs the owner-supplied `PreAuthKey`.

### 6.3 Confidence summary for this section

| Claim | Confidence |
|-------|------------|
| `RbxTransport` is QUIC + HTTP/3 + WebTransport | HIGH (N1 classes/strings) |
| RbxTransport availability from the join's `NetStack*` fields | HIGH (S1 live probe + N1 0x1057be164) |
| Transport choice is the client flag `UseRbxTransportClient` | HIGH (N1 0x104d8e40c, 0x107754830; §8.3) |
| qdmux SNI grammar | HIGH (live DNS + SNI handshake) |
| Post-Retry silence cause | RESOLVED: probe lacked QUIC timers; handshake completes |
| Standard QUIC/TLS transport path | HIGH (live handshake, certificate pin) |
| Full join over RtcIo (first app bytes, `0x8A`) | OPEN (not yet captured) |

## 7. Evidence index

### 7.1 Session crypto

| Address | What it proves |
|---------|----------------|
| 0x102be198c | `RakPeerCrypto` constructor: vtable, nonce base `"UniqueNu"`, counter fields |
| 0x102be19fc | allocates `SessionCrypto` 0x160, zeroes it, generates the X25519 keypair |
| 0x1018edcd6, 0x1018f1989, 0x1018f3143 | X25519 keypair generation (RAND_bytes + public-from-private) |
| 0x102ba1dd2 | two-key derivation against the join-script server key |
| 0x102ba1e74 | two-key steady derivation against the Reply 2 server key |
| 0x102ba1cf4, 0x102ba1ed2 | four-key derivations (server/alternate paths) |
| 0x1018edcff | handshake KDF: X25519 + SHA-512(shared ‖ our_pub ‖ peer_pub), two 32-byte outputs |
| 0x1018ede48 | session KDF: X25519 + SHA-512(shared ‖ peer_pub ‖ our_pub), two 32-byte outputs |
| 0x1018e9559/0x1018e9563/0x1018e956d, IV 0x1018e96d1 | SHA-512 init/update/final used by the KDF |
| 0x1018de230, 0x1018de5d2 | ChaCha20-Poly1305 seal/open with the RFC 8439 layout (aad, ct, lengths) |
| 0x1018f512d | original 64-bit-nonce ChaCha20 state layout |
| 0x102be1c18, 0x102be1d02 | handshake box attach/verify; nonce+tag placement; key offsets |
| 0x102be2210, 0x102be214e | steady seal; `ct ‖ hint16 ‖ tag`; send counter `SessionCrypto+0x10` |
| 0x102be22b6 | steady open; receive counter `SessionCrypto+0x18`, ±0x8000 hint reconstruction |
| 0x102be21bc | cipher selection `[+0x2d] & 2` → AES-256-GCM |
| 0x10190953c | AES-256-GCM seal with 12-byte nonce |
| 0x102be1a5c, 0x102ba411c | cipher availability and feature gate |

### 7.2 Join data and handshake

| Address | What it proves |
|---------|----------------|
| 0x105a5ffac | join-script parser: `MachineAddress`, `UdmuxEndpoints`, `TokenValue`, `NetStackTokenValue`, `EphemeralEarlyPubKey`, `ClientPublicKeyData`, `SessionId`-adjacent fields |
| 0x1069a3a90 | `ClientPublicKeyData` JSON template: `RakNetEarlyPublicKey`, version 5 |
| 0x102bc5d26 | OCR2 writer: header fields, pubkey, box fields, seal call |
| 0x102bbb24e | OCR2 parser: ordering, aad check, preauth verdict, duplicate/MTU checks |
| 0x102bbae2e | Reply 1 handler → OCR2 build call |
| 0x102bbc65c | Reply 2 reader: header, open, server key, steady derivation |
| 0x102baf6ca | per-server connection setup: keypair object, fallback key constants, config |
| 0x102ba21b6 | default (non-join) key constants at 0x106706dd2 (bytes not reproduced) |
| 0x102bc4ff2 | lookup of the per-server connection state |
| 0x1057c3ef4 | `0x8A` builder: field order, ticket hash pair, `0xC001CAFE` |
| 0x105893eec | `0x8A` sealed region: padding and per-session key |
| 0x105aa27fc, 0x105aa2860 | 16-byte-key block transform used by the `0x8A` region |
| 0x106d1b584, 0x1057d74c4, 0x1057d9810 | place-ID spawn gate and its failure path |
| 0x1057c593e | real join send order: `0x92` (random varsint64) then `0x8A` |
| 0x106b44f17..0x106b4503e | preauth verdict strings |
| 0x106b44e67, 0x106b44f42, 0x106b44f81, 0x106b450b2, 0x106b45050 | OCR2 failure logs used to name the checks |

### 7.3 Experiments run for this document

| Experiment | Result |
|------------|--------|
| Binary string/RTTI census for challenge and attestation names | no `LuauChallenge`/attestation symbol survived (N1); place-ID gate found instead |
| Synthetic KDF/AEAD reference (Python) | reproduces the vector in §1.7 and the ChaCha20 zero-key test vector |
| Live transport probe (S1 §5.6a.1, prior work) | Reply 1 reached; plaintext OCR2 dropped; QUIC Retry only |
| Full live join with our client | blocked at OCR2; no 0x9B or spawn traffic observed |
| OCR2 variant matrix (§8.2, 2026-12-12) | 13 variants, all silent after Reply 1 |
| OCR2 falsification matrix v2 (§8.4, 2026-12-12) | 47 rows in one process plus 8 `--key` rows: controls, plaintext profile, preauth ladder (Failover reaches the box), kex category, built-in keys, both peer keys and both digest halves, post-open variables; all silent except a second OCR1, which is answered |
| Game Join request-shape matrix (§8.3, 2026-12-12) | 22 shapes, seven places and the instance endpoint: identical dual-transport join, no request-controlled transport or gate field |
| Legacy place launcher (§8.3, 2026-12-12) | HTTP 404 on `www.roblox.com` and `gamejoin.roblox.com`; route retired |
| Official client transport flag (§8.3, 2026-12-12) | selected RbxTransport because `UseRbxTransportClient` is on; the join still carries the RakNet coordinates |
| Official-client log on this host (2026-12-12) | joined the same RCC build over RbxTransport (QUIC), not RakNet |

## 8. Open questions and judgement calls

Each item names the owner-facing decision and the cheapest measurement.

1. **KDF transcript order / key halves (resolved for the handshake).** The
   two-key derivation is confirmed from N1: `derive2` (0x102ba1dd2) hashes
   `DH ‖ own_pub ‖ peer_pub`, seals with `+0xC0 = digest[32..64]` and opens
   with `+0xE0 = digest[0..32]`; the writer's seal call selects `+0xC0` in
   the two-key mode (§1.2, §2.2.1). The live matrix in §8.2 used exactly this
   derivation. Remaining uncertainty is the *steady* epoch: the two-key
   `derive1` (0x102ba1e74) reuses the own-first transcript, while our
   `derive_session` hashes peer-first per §1.2's four-key path. That is
   Q9-adjacent and cannot be observed until Reply 2 arrives.
2. **`kex_version` and the Reply 2 header shape (MED).** OCR2's header is 23
   bytes before the optional strings (including the 32-byte public key), with
   `box_len` at 19 and `kex_version` at 21. Reply 2's reader skips only 21
   bytes after opening, so its header is `id+magic+version+aad+box_len` with
   no public key and no `kex_version`; its box starts with the 32-byte session
   key. If a live Reply 2 fails to open, the first thing to try is a 23-byte
   header with `kex_version`. If OCR2 is rejected with "key exchange version
   incorrect", try the `versions[].id` from `ClientPublicKeyData` (1, 2 or 5)
   before touching the layout.
3. **`0x8A` body cipher, key and the 46-byte `security_key` (blocking live
   join acceptance).** The binary gives a 16-byte-key block transform with a
   per-session key at `+0x158`; the derivation from place id/version words is
   not reproduced. Measure from a live join: capture the `0x8A` bytes, run the
   public emulator key derivation (S2 §5.2.1) and test AES-128 in CBC (zero
   and derived IVs) and ECB with and without the 0x14 padding rule. Separately,
   the `security_key` (46 bytes) and `crypto_hash` values come from runtime
   globals (0x107ae5fa0, 0x107ae6000), not from the join script; find their
   producer or copy the values the engine derives. This is the second-largest
   unknown after the challenge.
4. **The preauth record (HIGH for the verdicts; not the live blocker).**
   `preauth-tokens.md` gives the record layout, the 33/32/50-byte token chain,
   the KeyRing `PreAuthKey` lookup, the HMAC-SHA-512 construction and the
   validator's four verdicts. The verifier wrapper (0x102bc69d4) returns
   `Pass` immediately when the per-connection gate byte is not 1; with the
   gate on, only a record whose length is not 32/33/50 returns `Fail`, and
   `Fail` returns before decryption. An *absent* record (length 0) is exactly
   that case, but a **well-formed 33/50-byte record with a wrong token returns
   `Failover`, and the `Preauth-Failover` handler falls through into the same
   continuation as `Preauth-Pass`** (N1 0x102bbb675-0x102bbb6b0). So a
   mismatching chain is not the same as the absent form: it reaches the kex
   gate and the box open. §8.4 used exactly that to open the box for the first
   time; every such row is still silent, which moves the remaining rejection
   to the peer's four-key key setup (§2.4 step 5) and the box decrypt. The
   gate is the same byte the parser compares with `(kex_version != 0)`
   (0x102bbb9ce), and the kex-0 rows (built-in constants) are silent, so this
   edge's gate is 1. A `--preauth-key` KeyRing is no longer the *only* way to
   probe the box; it is the way to test a *valid* chain. Do not send a verdict
   string, and do not extract the key from the client: a user-supplied KeyRing
   config is the sanctioned source (`preauth-tokens.md` §7).
5. **`addr_complement` / `addr_word` in the OCR2 box (MED).** They are the
   register value `~LE32(ipv4 octets)` and the native u16 of the port, each
   byte-reversed by the writer, i.e. wire bytes `LE32(~LE32(a.b.c.d))` and the
   network-order port (§2.2, §2.2.1): 192.0.2.1:53640 → `FE FD FF 3F`,
   `88 D1`. Live, both the RUPP relay address and the RCC
   `MachineAddress:ServerPort` were tried (§8.2) and neither changed the
   outcome. The optional `alt_block` should be omitted.
6. **`0x9B` challenge (blocker).** §4. Whether our join even receives one is
   unknown. Do not build a solver speculatively; capture first.
7. **Spawn gate response id (OPEN).** `0x92`'s response is unidentified. If
   replication flows without a character, log the last server messages and
   compare against `0x95`/`0x98`/`0x15` before assuming a replication bug.
8. **`0x2B`/`0x2C` semantics (LOW).** The failed flag and alternate-pair
   selector are only exercised by paths we do not need; they are isolated so a
   live failure can be mapped without touching the happy path.
9. **Steady-epoch rotation (LOW).** S4 reports a 16-byte epoch tag and a
   counter reset on re-key; the binary has the counter and key offsets but no
   re-key path was identified. Treat rotation as unsupported until observed.
10. **QUIC standard-only path (OPEN).** §6.2. Do not block the RakNet path on
    it.

### 8.1 Symptom-to-cause table for a live attempt

| Symptom | First suspect | Evidence to collect |
|---------|---------------|---------------------|
| No Reply 1 to OCR1 | RUPP token or endpoint TLV wrong (S1 §5.6a), or MTU probe too large | datagram hex, token source field (`TokenValue`), endpoint source (`MachineAddress:ServerPort`) |
| Reply 1, then silence to OCR2 | OCR2 header/box malformed, wrong KDF, or the datagram is below the 107-byte floor | our own §1.7 vector passes; compare AAD/box_len/true_len, then the KDF ladder (Q1) |
| Reply 2 arrives, box will not open | `K_a`/`K_b` swapped, transcript order, nonce8 vs nonce12, or the 21-byte Reply 2 header (Q2) | tag mismatch vs ciphertext mismatch: a ciphertext match means only the MAC/AAD is wrong |
| Reply 2 opens, steady datagrams fail | steady key pair (send vs receive), format byte (AES vs ChaCha), counter hint wrap | try mode/key swap, then force `format=1` on both sides if possible |
| Connected, no `0x93`/`0x81` | `0x8A` body cipher/key or the `0x90` join-info encoding (§3.3, Q3) | capture the outgoing `0x8A`, check the server's rejection code (`0x15`/`0x98`) |
| Replication flows, no character | place-ID spawn gate (§5) | `0x92` sent with a fresh nonce; look for `0x95`/`0x98`/`0x15`, and for `Player.Character` records on `0x83` |
| `0x9B` received | challenge required (§4) | capture the program; do not answer with a guess |

### 8.2 Live OCR2 matrix (2026-12-12)

Harness: `crates/player/examples/join_probe.rs` (dev-only example). It
fetches a fresh Game Join response per row, sends OCR1 with the RUPP opt-in
byte, records Reply 1, then sends one sealed OCR2 under the row's parameters
and drains the socket for 3 s. Place `920587237`, RCC build
`0.750.0.7502040`, UDMUX relay `128.116.x.y`, join `send=5`. Every row got
Reply 1 (`rupp4/1243`: the `01 00 00 04` envelope and MTU 1243) and **no
datagram after OCR2**.

| Row | Peer key | kex | addr words | MTU / inner pad | other | Reply |
|-----|----------|----:|------------|-----------------|-------|-------|
| baseline-ephemeral | `EphemeralEarlyPubKey` | 5 | relay | 1200 / 1129 | — | none |
| document-key | `ClientPublicKeyData` id 5 | 5 | relay | 1200 / 1129 | — | none |
| document-first | first document version | 5 | relay | 1200 / 1129 | — | none |
| document-inner-addr | document | 5 | `MachineAddress` | 1200 / 1129 | — | none |
| document-reply-mtu | document | 5 | relay | 1243 / 1172 | — | none |
| document-pad40 | document | 5 | relay | 1200 / 1160 | inner pad `mtu-40` | none |
| document-caps-base | document | 5 | relay | 1200 / 1129 | caps `0x4000B00800` | none |
| document-connid-zero | document | 5 | relay | 1200 / 1129 | second u64 = 0 | none |
| document-bare | document | 5 | relay | 1200 / 1129 | OCR2 without RUPP | none |
| document-empty-rupp | document | 5 | relay | 1200 / 1129 | four-byte RUPP header | none |
| document-kex0 | document | 0 | relay | 1200 / 1129 | gate-off probe | none |
| document-header4 | document | 5 | relay | 1200 / 1129 | header version 4 | none |
| document-box3 | document | 5 | relay | 1200 / 1129 | box version 3 | none |

Additional rows outside the committed matrix (throwaway probes, same
protocol): all four built-in early keys at `kex = 0`; the percent-decoded
base64 **text** of both join keys truncated to 32 bytes; the RUPP endpoint TLV
set to the relay address; an unconnected ping after OCR1 (no answer). All
silent. KDF alternatives with the document key — the opposite transcript
(`DH ‖ peer ‖ own`), `SHA-512(DH)` only, and sealing with `K_a` — were also
silent. Endpoint enumeration is complete: the UDMUX address on `NetStackPort`,
the UDMUX port with `NetStackTokenValue`, and the private
`MachineAddress:ServerPort` dialled bare all fail before Reply 1; only
`UdmuxEndpoints[0]` with `TokenValue` reaches the RakNet offline handler.

What the matrix rules out as *sufficient* causes: the endpoint (relay vs
inner), the peer-key source among everything the join supplies, `kex = 0`
with the built-in keys, the MTU/padding target, the capability word, the
connection id, RUPP framing on the OCR2, and the header/box version bytes.
What it cannot rule out is a malformed *sealed* box that the server drops
before any log: the server emits no rejection datagram for a failed decrypt,
a failed kex check, or a failed preauth verdict, so all three look identical
from our socket.

The decisive static input is the preauth gate: with the gate on (the value
the join's `send=5` implies), an absent record returns `Fail` before the box
is even opened, and `Fail` produces silence. §8.4 supersedes this paragraph's
conclusion: a well-formed *mismatching* chain returns `Failover`, which does
reach the box, so the absent form is the only reason this matrix could not
see the box stage. The official client observed on
this host (Sober, client 2.748, same RCC build) selected RbxTransport/QUIC
(`Transport selection: useRbxTransportEnabled=true`) and never opened a RakNet
OCR2, so it provides no counter-example; the 0.745 capture used RakNet with a
33/32 chain. Conclusion: the remaining candidate is a valid preauth chain
minted with the issuer's KeyRing `PreAuthKey`; the harness supports that test
via `--preauth-key` and `--pepper` without carrying keys in the tree.

### 8.3 The Game Join transport contract (live, 2026-12-12)

Question: can *Game Join* be asked to return a RakNet-only or a gate-off join
so that the RakNet edge is exercised without preauth? Answer: no. Transport
selection is not a request property; every request shape returns the same
dual-transport join, and the preauth selectors are server deployment policy
that no request field changes.

**Request schema (N1 HIGH).** The standard `POST /v1/join-game` body builder
(N1 0x105568202) writes `placeId` and `gameJoinAttemptId` unconditionally and
copies the remaining join parameters when set: `browserTrackerId`,
`joinOrigin`, `eventId`, `gamerTag`, `isoContext`, `gameIdToExclude`,
`partyId`, `squadId`, `dataModelRecording`, `networkDatareport`,
`popUdpProbeReport` and `forcedPop`. The body contains **no** `clientVersion`,
`deviceProfile`, `transport`, capability list or RbxTransport flag;
`isTeleport` is not in the standard body at all. The teleport builders add
`isTeleport = true`, `isTrustedTeleport`, `isImmersiveAdsTeleport`,
`gameId`/`instanceId` (`0x105566e91`), `accessCode`/
`reservedServerAccessCode` (`0x1055675ee`), `gameIdToExclude`/
`gameIdsToExclude` (`0x105565b90`) and a fixed `browserTrackerId` +
`gameJoinAttemptId`; the instance (`0x1055687d2`), play-together
(`0x105568ccd`), follow-user (`0x105569186`), party (`0x1055695ab`),
private-party (`0x1055699b1`), private-server (`0x10556a648`), reserved
(`0x10556ab00`) and party-voice (`0x10556af6e`) builders add only identity
fields (`gameId`, `conversationId`, `userIdToFollow`, `isPartyLeader`,
`partyId`, `accessCode`, `linkCode`, `cid`, `callId`). The client sends
`User-Agent: Roblox/WinInet`, `Content-Type: application/json`, the cookie
and no client-version header; the transport-relevant inputs are response
fields only.

**Matrix (22 rows, one fresh join each, place 920587237).** Rows: baseline;
`gameJoinAttemptId`; `joinAttemptOrigin`; `joinOrigin`; `isPlayTogetherGame`;
`channelName`; a `Roblox-Client-Version: 0.750.0.7502041` header; WinInet and
`Roblox/Android/2.748.0.1527` user agents; `forcedPop`; an empty
`popUdpProbeReport`; `gameJoinContext`; `isTeamTest`; `isolationContext`;
`isTeleport = true`; `browserTrackerId = 1234567890`; `browserTrackerId`
absent; `isTeleport` absent; both absent; `clientVersion = 0.745.0.7451137`
plus `deviceProfile = "PC"`; and speculative `supportsRbxTransport = false`,
`rbxTransportEnabled = false`, `useRbxTransportEnabled = false`,
`transport = "RakNet"`, `supportedTransports = ["raknet"]`. Every row returned
the identical join shape:

| Join field | Every row |
|:-----------|:----------|
| `NetStackPort` | present, same value within a run |
| `NetStackTokenValue` | 16 bytes |
| `NetStackConfig` | percent-encoded JSON, 214-220 B: `caps`, `certHashes`, `port`, `pubKey` |
| `GameFqdn` | present |
| `UdmuxEndpoints` | one entry |
| `TokenValue` | 16 bytes |
| `EphemeralEarlyPubKey` | present (48-52 encoded chars) |
| `ClientPublicKeyData` | 188 B, only `applications.RakNetEarlyPublicKey` (`send=5`, `receive` absent, version `id=5, allowed=true`) |
| `TokenGenAlgorithm` | `1` |
| `PepperId` | present, per join |
| `RccVersion` | `0.750.0.7502040` |
| `PreAuthKey` application | never |

The same shape held for seven further places (all `RccVersion`
0.750.0.7502040) and for `POST /v1/join-game-instance` with a fresh `gameId`
(identical fields, ports and `PepperId` as the standard join that produced
it).

**The legacy place launcher is retired.** `GET
www.roblox.com/game/PlaceLauncher.ashx?request=RequestGame&placeId=...`
(and the `Game` spelling) answers HTTP 404
`{"isValid":false,"data":null,"error":""}`; `gamejoin.roblox.com` answers
`{"errors":[{"code":0,"message":""}]}`. No launcher request can produce a
join script either. N1 still carries the builder (0x1014d5090) and its
templates, but the service no longer serves the route.

**Why the boolean looked like a server field.** `useRbxTransportEnabled` is
the client fast flag `UseRbxTransportClient`. The log site 0x1057be251 calls
the getter 0x104d8e40c with 0; the getter ORs that argument with the cached
byte at 0x107754830, whose flag-table entry (file 0x75df8f0, name at
0x106ca3eb6) is `UseRbxTransportClient` with default 1. The three validity
bits computed at 0x1057be183, 0x1057be191 and 0x1057be1b0 read the join's
`NetStackPort` (integer), an address string (`GameFqdn`, `[INFERENCE]`), and
a non-empty key container (`NetStackConfig.pubKey`); `canUseRbxTransport` is
a client capability optional. A join can only make RbxTransport *unusable* by
dropping those fields, and the live service never does.

**Verdict.** The RakNet endpoint is offered on every join and the edge
answers OCR1, so the earlier silence was not transport selection. A gate-off
join is not obtainable: `TokenGenAlgorithm = 1` and
`ClientPublicKeyData.send = 5` are set by the deployment, no request field
changes either, and no `PreAuthKey` is ever supplied. A live rerun of
`join_probe --variant baseline-ephemeral` on a fresh join again received
Reply 1 (`rupp4/1243`) and no datagram after OCR2. The harness for this
matrix is `crates/player/examples/join_matrix.rs`.

### 8.4 Falsification matrix v2 (2026-12-12)

Harness: `cargo run -p player --example join_probe -- --matrix --place
920587237 --credential-file <.roblosecurity>`. Every row fetches a **fresh**
Game Join, sends OCR1 with the RUPP opt-in byte, records Reply 1, then sends
one datagram in the OCR2 phase and drains the socket for 3 s. The table below
summarizes four runs (rows added as the ladder narrowed; the final sweep is
47 rows in one process, 46 silent and one positive control). The eight
built-in-key rows were run separately with `--key <64-hex>`. Every row got
Reply 1 (`rupp4/1243`, `use_security = 0`, server GUID stable within a run and
changing across runs) and **no datagram after the OCR2-phase datagram** except
the control row marked below. No value in this table is session material.

| Group | Rows (one variable each) | OCR2-phase datagram | Reply |
|:--|:--|:--|:--|
| Controls | `matrix-baseline` (sealed, absent record, document key, kex 5) | 1129 B inner | none |
| Controls | `ocr1-repeat` (a **second OCR1** instead of an OCR2) | 1172 B inner | **Reply 1 again** — same RUPP framing, same GUID |
| Controls | `ocr1-badver-4`, `ocr1-badver-6` (OCR1 with an unsupported protocol version) | 1172 B inner | none; the edge does **not** send `0x19` |
| Controls | `garbage-datagram` (160 random bytes, id `0x42`) | 160 B | none |
| Plaintext profile | `plaintext-current` (`0x78` + magic + address + mtu + guid + u32 + u64) | 46 B | none |
| Plaintext profile | `plaintext-current-padded` (same, padded to 1129) | 1129 B | none |
| Plaintext profile | `plaintext-legacy` (id `0x07`), `plaintext-current-bare` (no RUPP) | 46 B | none |
| Preauth ladder | `chain-tag{0,1,2,3,4,5,6,7,8,0x11,0x12,0x13}`: well-formed 33-byte chain, random token | 1129 B | none |
| Preauth ladder | `chain50-tag12-13` (two-record 50-byte chain), `chain-legacy32` | 1129 B | none |
| Preauth ladder | `chain-tag12-{kex0,kex1,pad40}`, `chain-tag5-kex1`, `chain-tag12-kex1` | 1129–1160 B | none |
| Preauth ladder | `echo745-tag12`, `echo745-tag5` (the 0.745 two-record echo), `box-noecho` | 1129 B | none |
| Gate category | `kex{1,2,3,4}-absent` (sealed, absent record) | 1129 B | none |
| Built-in key path | `kex0-builtin-{kb,ka}` × the four built-in constants (8 rows, `--key`) | 1129 B | none |
| Peer key | `chain-eph-tag12`, `-ka`, `-tag5` (`EphemeralEarlyPubKey` + a Failover chain) | 1129 B | none |
| Peer key | `chain-tag12-{dockey,dockey-ka,docfirst,ka}` (`ClientPublicKeyData` v5) | 1129 B | none |
| Post-open | `chain-eph-{inner,mtu,capsbase}` (endpoint words, Reply-1 MTU, base caps) | 1129–1160 B | none |
| Minted | `chain-minted` without `--preauth-key` (degrades to absent) | 1129 B | none |

Evidence about the join's key fields (public values only, recorded as
`SHA-256[:8]` of the 32-byte key):

| Field | Stability | Value |
|:--|:--|:--|
| `EphemeralEarlyPubKey` | stable across joins inside a run, **rotates between runs** | e.g. `2f7b5f5a`, earlier `9603b2ce`, `f3a1212f`… |
| `ClientPublicKeyData.RakNetEarlyPublicKey` v5 | stable across joins and runs | `7a2bc4ba` |
| Equal? | no | the two fields are distinct 32-byte keys |

The companion test added to the same harness prints these (`--keys`) so a
future rotation is visible instead of being mistaken for a per-join value.

**What the matrix establishes.**

1. The edge is reachable and answers offline messages *after* the OCR2 phase:
   a second OCR1 gets a second Reply 1 on the same socket and token
   (`ocr1-repeat`). Silence after an OCR2 is therefore a property of the OCR2
   handler, not of the socket, the relay mapping or the token.
2. The edge does not implement stock RakNet rejections. An unsupported OCR1
   protocol version produces no `0x19`; the offline handler answers only the
   exact message it knows. This removes "a RakNet rejection would have told
   us" as an option: every pre-decrypt rejection (size, `aad_len`, preauth,
   kex gate, decrypt) is silent by design (§2.4).
3. The sealed profile is the only OCR2 shape with a handler in 0.750; the
   plaintext layout has none, and neither `0x78` nor the legacy `0x07` is
   answered in plaintext form.
4. The preauth *verdict* is not the blocker for a well-formed record: the
   gate-on path returns `Pass` or `Failover` for a 33/50-byte record, and both
   continue into the kex check and the box open (§2.4 step 3, and the
   `Preauth-Failover` handler falls through to the same continuation as
   `Preauth-Pass`). Only an absent or malformed-length record returns `Fail`,
   which returns before decryption. The matrix rows with a 33-byte chain are
   therefore the first rows that ever reached the box.
5. The kex gate is a *category* test (`kex != 0` vs `conn+0x8c0`), so the
   `kex = 1..4` rows are not distinct experiments at that check. The kex-0
   rows are **not** evidence about the gate either way: the four built-in
   constants (`0x106706dd2`..`0x106706e52`) do not contain a usable
   `(public, private)` pair in the slots the four-key derivation consumes.
   Of the twelve ordered pairs, exactly one is an X25519 relation
   (`X25519_base(constant 3) == constant 2`), and the derivation's two
   `(own_public, own_private)` argument pairs never receive those two
   constants together. So a client that knows the constants still cannot
   compute the derivation the peer would compute, and the kex-0 silence is
   expected on a gate-on *and* a gate-off peer. Treat kex 0 as a local /
   Studio-only path, not as a gate-off probe.
6. Both keys the join exposes — the ephemeral key (including its between-run
   rotation) and the document's static key — fail in both digest halves, with
   a Failover chain and with the post-open variables varied. Since the wire
   layout and AEAD inputs are pinned by the parser (§2.4 steps 7-8) and the
   KDF transcript agrees byte for byte with the two-key client derivation
   (§2.4 step 5), the remaining rejection is the peer's four-key key setup:
   either its KeyRing has no usable
   `RakNetEphemeralEarlyPublicKey`/`SecretKey` v1 pair, or the pair's secret
   is not the counterpart of the join's published ephemeral key.

**What would move this forward (in order of cost).**

1. A KeyRing configuration with the four applications (the sanctioned
   user-supplied source, `preauth-tokens.md` §7). Then `join_probe --matrix
   --preauth-key <tag>=<hex> --pepper <hex>` tests the chain and the box
   together: a Reply 2 proves the chain was the only remaining gate; silence
   with a *valid* chain moves suspicion to the ephemeral pair.
2. A capture of a genuine 0.750 RakNet OCR2 (client → edge) for one join:
   with the join's ephemeral key known, recompute the seal and compare the
   ciphertext, nonce and tag. That is the only way to distinguish "our seal"
   from "the peer's key setup" without server logs; no such capture exists on
   this host because the official client selected RbxTransport (§8.3).
3. A server-side log line for one attempt (`RbxOpenRequest2 decrypt failed`
   vs `key exchange version incorrect` vs silence) settles it immediately;
   we have no access to it.

## 9. Implementation hand-off checklist

The minimum a client must do to advance past the current wall:

1. Parse the join script; take `EphemeralEarlyPubKey`, `ClientTicket`,
   `SessionId`, place id and the security-key blob.
2. Generate an X25519 keypair; derive `K_a/K_b` (§1.2).
3. Wrap OCR2 in RUPP (already implemented, S1 §18), opt in on OCR1 (§2.0),
   and send the §2.2 layout with the box sealed by §1.5. A gate-on RCC also
   needs the §2.2 preauth block; absent, it is dropped before decryption
   (§8.2).
4. On Reply 2, open the box, take the server session key, derive the steady
   pair, and switch to §1.6 sealing for every datagram.
5. Send `0x92` with a fresh random `varsint64` nonce (not the place id),
   then build `0x8A` per §3.1 with the §3.2 body encryption and send it; if the
   server does not accept, measure §8 Q3 before anything else.
6. Send the `0x90` join info with the join ticket object and API token
   (§3.3); copy the values, never synthesise them.
7. Wait for spawn; a replication stream without a character is the place-ID
   gate (§5), not a replication bug.
8. Log every failure against the §7.2 strings so a live session names the
   check that failed instead of timing out.

### 8.5 Why no official-client RakNet reference capture exists (2026-12-12)

We tried to force the official client onto RakNet so its sealed OCR2 could be
diffed against the 46 silent matrix rows. It is not obtainable through any
supported configuration, and the attempt must not be pushed further:

1. **The transport flag cannot be overridden on the client.** Since
   2025-09-29 the Player honours only an 18-flag allowlist for local
   `ClientAppSettings.json` / Sober `fflags`; every other flag is silently
   ignored. `UseRbxTransportClient` and `ClientRakNetDisabled` are not on the
   allowlist. Verified live: with both names set in Sober's config and in
   `appData/ClientSettings/ClientAppSettings.json`, the engine still logged
   `useRbxTransportEnabled=true ... selectedTransport=RbxTransport` and
   `nativeInitializeNativeFlags: flagCount = 0`.
2. **Bypassing the allowlist is not a legitimate experiment.** Public
   guidance from the client-flags community is explicit that bypassing it
   trips Hyperion's anti-tamper and risks an account ban. We do not do that.
3. **The join offers both transports, but nothing selects RakNet.** 22 fresh
   joins across 8 places all carry the RakNet coordinates; the choice is the
   client flag (§8.3), which we cannot change on an official client.
4. **The Android build contains the code path** (`ClientRakNetDisabled`,
   `selectedTransport=RakNet`, `Transport selection rejected:
   rakNetDisabled=true`) but no reachable configuration exposes it.

Consequence: a genuine 0.750 RakNet OCR2 cannot be captured from the official
client, so the remaining OCR2 unknown (peer four-key material, §8.4) can only
be settled by a server-side observation we do not have. RakNet stays supported
for local and emulated sessions; live RakNet joins are documented as
unobtainable rather than merely unimplemented.
