# OCR2 preauthentication token chain

> **Verdict (live experiments, 2026-12-12): (b).** RakNet live join is
> mechanically viable only if we possess the issuer's KeyRing `PreAuthKey`
> values. The join response supplies no pair and no `PreAuthKey` application
> (§9.3), so the echo form (a) has no input. A chain that fails validation and
> the absent form are indistinguishable on the wire (§9.2), and the live
> edge advertises `kex_version = 5` (the official capture sends it), the value
> that turns the gate on.
> With no legitimate KeyRing source in hand, the RakNet path is blocked by key
> material; QUIC/WebTransport (`join-security.md` §6) is the only transport we
> can ship today. Do not guess, fake or hard-code a chain. §9 records the
> experiments and their limits.
>
> **Update (2026-12-12, later).** The verdict mechanics were re-read and one
> point in the table below is now known to be too strong: `Failover` (a
> well-formed record with a wrong or unavailable key) **continues** into the
> kex gate and the box open, exactly like `Pass`; only `Fail` (malformed
> length, or the gate-on absent record) returns before decryption. A live
> 40-row matrix using mismatching 33/50-byte chains therefore did open the box
> stage for the first time, and was still silent, which points at the peer's
> four-key key material rather than at the chain. See
> `join-security.md` §8.4 and §2.4 step 5. Everything else below stands.
>
> **Update (2026-12-12, §9.5).** A 13-row live matrix that varied the endpoint,
> every key the join supplies, `kex = 0` with the four built-in keys, the
> MTU/padding target, the capability word, the connection id, the RUPP framing
> and the header/box version bytes produced Reply 1 and silence for every row.
> The 0.750 client's two-key OCR2 builder reads the KeyRing application
> `RakNetEarlyPublicKey` (N1 0x102ba21b6); the server's four-key derive reads
> `RakNetEarlyPublicKey` **and** `RakNetEarlySecretKey` (N1 0x102ba22b6). The
> official client on this host joined the same RCC build over RbxTransport
> (QUIC), so it provides no RakNet counter-example. The preauth gate remains
> the only identified rejection point we cannot satisfy from join data; the
> probe harness now mints the 33/32 form when given `--preauth-key`.

Status: behavioural/algorithmic spec (owner-authorised reversal, 2026-12-12),
pinned to `RobloxPlayer` 0.750.0.7502041. This document specifies the record
the joining client may place in `Open Connection Request 2` (message `0x78`)
and the rule the receiving peer uses to accept it. It is written for an
implementer who will write our own Rust from this document and never reads
disassembly.

Clean-room: no Roblox code is reproduced. Algorithms are named, data layouts
and byte strings are recorded, and every claim carries an evidence address in
the pinned binary or an explicit OPEN label. The implementation must be our
own code.

Sources:

| Key | Source |
|:---:|:-------|
| N1 | `RobloxPlayer` 0.750.0.7502041 (macOS x86_64, 127,835,808 bytes), biara/objdump analysis; addresses in this document |
| JS | `docs/spec/join-security.md` §1–§2 (the enclosing handshake and OCR2 layout) |
| AT | `docs/spec/auth-ticket.md` §join-script fields |
| KR | KeyRing loader, parser and lookup in N1 (§1.1) |

Confidence labels: **HIGH** = the code path, constant or data layout was read
directly out of N1 and is internally consistent; **MED** = one code path or a
live observation, not verified end to end; **LOW** = inference from field
names or a single observation; **OPEN** = no reliable answer, the implementer
must measure.

Notation: `u8/u16/u32/u64` are little-endian unless marked `BE`; `‖` is
concatenation; `HMAC-SHA-512(K, M)[:n]` is RFC 2104 HMAC with SHA-512,
truncated to its first `n` bytes; `prefix` always means the first 16 bytes of
a token string.

## Scope

In scope: the byte layout of the preauthentication record carried in
`Open Connection Request 2`, its header and box framing, the KeyRing key
lookup that validates it, the token digest rule, the receiver's verdicts, and
the conditions under which the 0.750 client emits a record. Out of scope: the
transport crypto that seals the record (JS §1), the rest of OCR2 (JS §2), the
server's post-validation use of the record, and the 66-byte key-attestation
routine mentioned as OPEN in §4.4.

---

## 0. Summary

1. The preauth data is a **record** with two byte strings: `string0` (the
   header token, usually 33 bytes) and `string1` (the box echo, usually 32
   bytes), plus a one-byte outer tag `A` (N1 0x102bc5d26 writer,
   0x102bbb24e reader). The OCR2 header carries `A`, the 8-bit length of
   `string0`, then `string0`; the sealed box carries the 8-bit length of
   `string1`, then `string1` (JS §2.2 is now corrected by this document).
2. `string0` is a **token chain**: a 16-byte `prefix`, then one or two
   `[tag(1) ‖ token(16)]` records. `string1` is the paired value:
   `prefix(16) ‖ token(16)`, whose token is bound to the fixed tag `6`.
3. A record token is **`HMAC-SHA-512(key, prefix ‖ pepper)[:16]`**, where
   `key` comes from a KeyRing application named `PreAuthKey`, selected by the
   record tag, optionally mixed with the join's `pepper` string (§3).
4. The receiving peer returns one of four verdicts: `0 Fail`, `1 Pass`,
   `2 Failover`, `3 Dupe`; `Pass` requires every record's token to match, and
   a digest seen before produces `Dupe` (N1 0x102bc69d4, 0x102be23f6,
   dispatch 0x102bbc64c).
5. **This 0.750 image has no live code path that populates the record.**
   No writer of the peer's record pointer (`conn+0x8e8`) exists beyond
   construction, and the record setters are dead (§4.1). For a client built
   from this image the static prediction is the **absent** form (`A=0`,
   `len=0` in the header and one zero byte in the box), which the peer treats
   as `Pass` while its per-connection gate is off. The gate is the same byte
   the parser compares with `(kex_version != 0)`, so this prediction must be
   checked together with the captured `kex_version` (§2.1, §8). The 0.745 capture
   (`A=0x12`, 33-byte `string0`, 32-byte `string1`) fits the 33/32 form
   below; which version the live edge currently requires is §8.
6. The join-script names `PepperId` and `TokenGenAlgorithm` **do not occur**
   in the 0.750 binary, and the client never reads them. Their values may
   still be used by the service that mints the record; the client-side names
   for the same inputs are `SetTokenGenAlgo` / `SetTokenPepper` in the
   PlayerConfigurer field schema (§4.3).

Implication for our live join: preauth is **not** the first thing to change.
Our current empty record matches the 0.750 client. A server that requires a
token will answer the OCR2 with either silence or a RakNet rejection; a
server that does not require one accepts the empty form. §8 gives the
one-packet experiment that separates the two. If the edge does require a
token and neither the join data nor a user-supplied KeyRing provides the
`PreAuthKey` values, RakNet is blocked by key material rather than by our
code; the decision then is to echo a supplied pair if one exists, or to take
the other transport (`join-security.md` §6) — see §7.

---

## 1. Data model

### 1.1 The KeyRing (N1 HIGH)

`PreAuthKey` is an **application name in the client KeyRing**, not a
hard-coded secret. The KeyRing is a JSON document parsed by
`RBX::Security::KeyRing` (class name/strings around 0x10662b54b; parser and
loaders around 0x10256c398–0x10256e008). Its schema, recovered from the parser's
known-key checks and log strings (0x106af8d00–0x106af966a):

```json
{
  "creationTime": "<opaque string>",
  "applications": {
    "<application name>": {
      "versions": [
        { "id": <integer>, "value": "<base64 key>", "allowed": true,
          "hashJobId": "<optional string>" }
      ],
      "send": <version id>,
      "revert": <version id>
    }
  },
  "consumption": { ... }
}
```

- `value` is base64 and decodes to the application key bytes.
- `id` is the integer used to select a version. On the wire the selector is
  an **unsigned byte** (the record tag); ids above 255 cannot be addressed by
  this chain.
- `allowed` must be true (or a debug flag must short-circuit the check) for a
  version to be returned (N1 0x10256bb88-0x10256bb95).
- The loader tolerates unknown JSON keys and reports them through
  `[DFLog::KeyRing] … unknown key` messages. It reads the document from a
  config path (`Cannot open KeyRing config at: %s`) and can update it at
  runtime (`updateFromFile`, `initConfigLoop`, `KeyRingUpdated`).

The KeyRing application-name string `KeyRing` is at 0x10662b54b; the lookup
used by the preauth chain is N1 0x10256bb22. Its contract is: given the ring,
an application name, a version id and the pepper, it finds the named
application, selects the version whose `id` equals the tag byte, rejects
disallowed versions, and returns either

- the raw stored key bytes when `pepper_string` is empty, or
- `HMAC-SHA-512(stored_key, pepper_string)[:32]` when it is non-empty
  (HMAC call N1 0x102df0f76 with output length 0x20).

A missing application, a missing version id, an empty key or a disallowed
version yields an **empty** result, which the chain treats as `Fail` (§2.4).

The KeyRing also carries applications for other join steps; the same
mechanism is visible for `RakNetEarlyPublicKey`,
`RbxTransportEphemeralEarlyPublicKey` and `PartyDataKey`. Only the `PreAuthKey` application is used by
the token chain.

### 1.2 The per-join pepper (N1 MED)

The second lookup argument is a byte string owned by the connection:
`conn+0x858` (std::string) on the receiving peer, and a string field in the
client-side preauth state (`+0x11a8` in the dead consumer, §4.1). The setter
for the connection field is N1 0x102bc8146; it has **no callers** in this
build, and the string is zero-initialised by the connection constructor
(0x102bac204). The live 0.750 value is therefore empty unless an out-of-band
mechanism sets it. Whether a real join ever carries a non-empty pepper is
§8.

The same string is appended to the message that the token authenticates, so
it acts as a per-join salt: with a pepper present the effective key is
`HMAC(key, pepper)[:32]`, and the signed message is `prefix ‖ pepper`.

### 1.3 The record object (N1 HIGH for layout)

A preauth record is a 0x38-byte object:

| Offset | Size | Field |
|-------:|-----:|-------|
| `0x00` | 24 | `string0` (std::string; usually 33 bytes) |
| `0x18` | 24 | `string1` (std::string; usually 32 bytes) |
| `0x30` | 1 | outer tag `A` (opaque to the verifier) |
| `0x31` | 7 | padding |

The peer object holds a shared pointer to this object at `conn+0x8e8`
(reader in the OCR2 writer 0x102bc60b4; constructor zeroing at 0x102bac231;
destructor reset at 0x102bacc3f). A null pointer means "no record".

A second holder exists on the receiving side: the peer-crypto object
(`RBX::Security::RakPeerCrypto`, allocated and constructed by the OCR2 parser
at 0x102bbb993-0x102bbb9bd) stores the received pair in a shared pointer at
its own `+0x30` (assign at 0x102bbbd71). "Join security" §1.1 described that
field as 16 zero bytes; it is in fact this record pointer.

### 1.4 Token chain framing (N1 HIGH)

`string0` is:

```
prefix(16) ‖ [ tag(u8) ‖ token(16) ] × N
```

- `N = 1` for a 33-byte `string0`.
- `N = 2` for a 50-byte `string0`; both records share the prefix and are
  verified independently.
- A legacy 32-byte form is `prefix(16) ‖ token(16)` with the **implicit tag
  6** and no tag byte. It is accepted only while a runtime flag is clear
  (N1 0x102be2453-0x102be2462 read a byte in `__DATA` and invert it).

`string1` is the paired value:

```
prefix(16) ‖ token(16)
```

and its token is defined under the implicit tag 6 (N1 constant at
0x102be24d0/0x102be2632 region), which is how a minter must compute it and
how the dead consumer checks it. The prefix in `string1` is expected to equal
the prefix of `string0`; the verifier does not check that binding itself
(§3.4), but a minting service must emit the same prefix in both.

### 1.5 OCR2 carriage (N1 HIGH)

Header, inside the AAD, after the 32-byte client public key and the optional
debug string (JS §2.2):

```
A(u8) ‖ len0(u8) ‖ string0[len0]
```

- `len0` is the byte length, not a bit length; maximum 255.
- When there is no record the writer emits exactly two zero bytes
  (`A=0`, `len0=0`). The parser reads the same pair and then `len0` bytes
  (N1 0x102bbb4ae-0x102bbb5dd).
- `A` is read into the record at `+0x30` and is **not** passed to the token
  verifier; in the 0.745 capture it was `0x12`, but its meaning is OPEN
  (candidate: a record kind/version selector). Do not invent a value when
  echoing a received record: copy it.

Box plaintext, after the endpoint words and the optional alternate block:

```
len1(u8) ‖ string1[len1]
```

- When there is no record the writer emits a single zero byte
  (`len1=0`), per JS §2.2. Otherwise `len1` is the byte length of
  `string1` (usually 32).
- The parser reads the echo and stores it; it does **not** run the token
  verifier on it and does not compare it with `string0` (N1 0x102bbb24e
  contains exactly one call to the verifier, 0x102bbb5dd, on the header
  string). Storing the echo is for later use/telemetry (purpose OPEN);
  acceptance of a join is decided by the header token.

Because both records live inside the sealed structure, they are covered by
the handshake AEAD: the header token is in the AAD, the echo is inside the
box. The chain is an application-layer check on top of the transport crypto,
not a replacement for it.

---

## 2. The verifier's contract (N1 HIGH)

The public contract is the function at N1 0x102be23f6 (wrapper
0x102bc69d4). The OCR2 parser calls the wrapper after parsing the header
record. An older consumer (0x10597391e) calls the raw function while reading a
record from a byte stream, but that consumer is unreferenced in 0.750; only
the parser path is live.

### 2.1 Inputs

The live path supplies the record bytes, the per-connection pepper, the
process KeyRing and a per-connection gate byte:

| Input | Source |
|-------|--------|
| `records` | `string0` and its 8-bit length, parsed from the OCR2 header |
| `prefix_source` | the first 16 bytes of `string0` |
| `pepper` | `conn+0x858` (empty in 0.750 unless set out of band) |
| `key_ring` | the process KeyRing singleton (N1 0x10256e376) |
| `enabled_byte` | `conn+0x8c0`; if it is not exactly 1 the wrapper returns `Pass` immediately without inspecting the record (N1 0x102bc69e9) |
| `mode_flag` | a process-wide runtime flag that disables the legacy 32-byte form |

**Coupling to the key-exchange field (HIGH for the check, OPEN for the live
value).** The gate byte is the same byte the parser compares against
`(kex_version != 0)` at 0x102bbb9ce: a peer that expects a nonzero key
exchange version has this byte set, and the preauth chain is enforced on that
connection. If a live OCR2 carries `kex_version = 5` and the edge enforces
preauth, an absent record cannot pass and the record must come from the join
payload. The live capture in §8 must record `kex_version` together with the
preauth block for exactly this reason.

### 2.2 Acceptance rules for `string0`

Let `n = len(string0)`.

The live wrapper applies the length gate before the chain walk:

1. If `n = 32`: accepted only while the legacy flag is clear; see §2.3.
2. If `n = 33`: one record at offset 16.
3. If `n = 50`: two records at offsets 16 and 33.
4. Any other `n` yields `Fail` (0), except that the wrapper returns `Pass`
   first when the per-connection gate is off.

(The raw chain function has no length check of its own; a direct call with a
handful of trailing bytes can ignore them. Only the wrapper is reachable in
the OCR2 path, so implement the gate.)

For each record `i` at tag offset `t` (16, or 16 then 33):

```
tag_i          = string0[t]
token_i        = string0[t+1 .. t+17]
message        = string0[0..16] ‖ pepper
key_i          = lookup(key_ring, "PreAuthKey", tag_i, pepper)
expected_i     = HMAC-SHA-512(key_i, message)[:16]
record_i_ok    = (expected_i == token_i)
```

The chain is valid iff every `record_i_ok` is true. The returned digest is
the `expected` value of the last record (the wrapper copies it out; it is 16
bytes). `string1` is not part of this function.

### 2.3 The legacy 32-byte form

When `string0` is 32 bytes, the verifier uses the fixed tag 6 and the same
message:

```
token   = string0[16..32]
expected= HMAC-SHA-512(lookup(ring, "PreAuthKey", 6, pepper),
                       string0[0..16] ‖ pepper)[:16]
```

This form is only taken while the process flag read at 0x102be245a is 0. When
the flag is 1, a 32-byte string is rejected as `Fail`. New code should mint
the 33-byte form and treat 32 as a legacy input.

### 2.4 Verdicts (N1 HIGH)

The wrapper maps the outcome to a four-value enum; the OCR2 parser dispatches
on it through the table at 0x102bbc64c to the strings at
0x106b44f17–0x106b4503e:

| Value | String | Meaning in the parser |
|------:|--------|-----------------------|
| 0 | `Preauth-Fail` | malformed length (not 32/33/50, or a 32-byte form while the legacy flag is set) or the gate-on absent record; the attempt **returns before decryption** |
| 1 | `Preauth-Pass` | all records matched; proceed |
| 2 | `Preauth-Failover` | record well-formed, digest mismatch **or no key material for the tag**; the parser **proceeds to the kex gate and the box open** |
| 3 | `Preauth-Dupe` | the computed digest was already in the connection's recent-digest set; the parser also proceeds, after logging `mac was previously used but did not create active rss` |

Notes:

- The gate byte at `conn+0x8c0` short-circuits to `Pass` when it is not 1.
  A server that does not enable preauth therefore accepts an empty record.
- The length gate precedes the chain walk: `33`/`50` are always walked, `32`
  only while the legacy flag at `0x10771ccb8` is clear, anything else is
  `Fail`. A *missing* KeyRing version does **not** return `Fail`: the walk
  records "no match" and the wrapper maps that to `Failover`.
- `Fail` is the only verdict that returns early. `Pass`, `Failover` and
  `Dupe` all continue into the key-exchange gate and the sealed box. The
  `Preauth-Failover` handler (N1 0x102bbb675) builds the verdict string, logs
  it, and falls through to the same continuation as `Preauth-Pass`
  (0x102bbb64d → 0x102bbb6b0); `Preauth-Dupe` jumps there directly. So a
  mismatching record is **not** equivalent to the absent form, and it is a
  legitimate (if blunt) probe of the box stage — see
  `join-security.md` §8.4, where every mismatching row was still silent,
  which is what moved the remaining suspicion to the peer's four-key key
  setup. It is still not a success path: nothing about `Failover` makes the
  peer accept the join, and our client must never mint one as a pass.
- On success the wrapper inserts the 16-byte digest into a set at
  `conn+0x8a8`; a second identical digest returns `Dupe`. This is an
  anti-replay check scoped to one connection object.
- The "duplicate" key is the *computed digest*, so replaying a captured
  `string0` on the same connection yields `Dupe` even though the token
  matches.

### 2.5 What the verifier does not do

- It does not look at `A` (the record's `+0x30` byte).
- It does not look at `string1`, and the OCR2 parser does not validate the
  echo (§1.5).
- It does not check that `string0` and `string1` share a prefix.
- It does not combine the token with the connection id, MTU or any other
  OCR2 field.

---

## 3. Minting: the inverse law

A service that wants a peer to accept a record chooses the KeyRing version
keys, a per-join pepper, a prefix and tags, and computes:

```
X          = prefix (16 bytes, arbitrary; see §4 for candidate sources)
P          = pepper (byte string; may be empty)
tag0       = inner tag for the header record (KeyRing version id, u8)
key(k)     = lookup(ring, "PreAuthKey", k, P)          # raw or HMAC(key,P)[:32]
digest(k)  = HMAC-SHA-512(key(k), X ‖ P)[:16]
string0    = X ‖ tag0 ‖ digest(tag0)                  # 33 bytes
string1    = X ‖ digest(6)                            # 32 bytes
A          = outer tag (opaque; observed 0x12)
```

For the 50-byte form, `string0 = X ‖ tag0 ‖ digest(tag0) ‖ tag1 ‖ digest(tag1)`
(50 bytes) and both records must match. A 32-byte legacy `string0` is
`X ‖ digest(6)` and is only accepted while the receiver's legacy flag is
clear.

This law is exactly the verifier's contract in §2; it is written in the
minting direction so a backend implementer can produce records without
reading the client.

### 3.1 Worked vector V1 — pepper present

Synthetic inputs (all keys are test values, not Roblox material):

```
X (prefix / input token) = 8899aabbccddeeff0011223344556677
P (pepper)               = "rbx-preauth-vector-pepper"
tag0                     = 0x12
KeyRing application "PreAuthKey":
  version 0x12 value K18 = 000102030405060708090a0b0c0d0e0f
  version 0x06 value K6  = 101112131415161718191a1b1c1d1e1f
  version 0x13 value K13 = 202122232425262728292a2b2c2d2e2f
```

Intermediate values:

```
Kd(0x12) = HMAC-SHA-512(K18, P)[:32]
         = 9376e357802456f9e23f2f5f39b844c3376260bd35e01df58b043f8511f7d59c
Kd(0x06) = HMAC-SHA-512(K6,  P)[:32]
         = af8b14f781f25d5c0ad07e31d3eb6e55e5471d683f72e7f61edf0f94dd3ebcc7
message  = X ‖ P
         = 8899aabbccddeeff0011223344556677
           7262782d707265617574682d766563746f722d706570706572
digest(0x12) = HMAC-SHA-512(Kd(0x12), message)[:16]
             = 2c46f67ebabfbf8b57a305865724ac29
digest(0x06) = HMAC-SHA-512(Kd(0x06), message)[:16]
             = 998332a5383a3b150547a8e1dcece0c7
```

(The first publication of this vector carried arithmetic errors in `Kd` and
both digests. The values above are recomputed with RFC 2104 HMAC-SHA-512 and
are asserted by `crates/player/examples/join_probe.rs`'s unit test.)

Outputs:

```
string0 = 8899aabbccddeeff0011223344556677 12 2c46f67ebabfbf8b57a305865724ac29   (33 bytes)
string1 = 8899aabbccddeeff0011223344556677 998332a5383a3b150547a8e1dcece0c7     (32 bytes)
record blob (A=0x12) =
  12 21 8899aabbccddeeff0011223344556677122c46f67ebabfbf8b57a305865724ac29
  20 8899aabbccddeeff0011223344556677998332a5383a3b150547a8e1dcece0c7
```

(`12 21` = `A=0x12`, `len0=33`; `20` = `len1=32`; the blob is the logical
record, not a wire datagram with the AEAD wrapper.) `A` was chosen as `0x12`
only to mirror the 0.745 capture: it is independent of `tag0`, is not part of
the digest, and the same strings verify under any `A`.

### 3.2 Worked vector V2 — no pepper (0.750 default)

With the same keys and prefix and `P = ""` the lookup returns the raw keys,
so:

```
digest(0x12) = HMAC-SHA-512(K18, X)[:16] = 47d8d5773d7d63096fd9053f11465034
digest(0x06) = HMAC-SHA-512(K6,  X)[:16] = af87aaef37e4ed291f6fee416fcbdf4c
string0 = 8899aabbccddeeff0011223344556677 12 47d8d5773d7d63096fd9053f11465034   (33 bytes)
string1 = 8899aabbccddeeff0011223344556677 af87aaef37e4ed291f6fee416fcbdf4c     (32 bytes)
```

This is the form to test against a peer that runs with an empty pepper.

### 3.3 Worked vector V3 — 50-byte chain

With `tag0 = 0x12`, `tag1 = 0x13`, the same prefix and pepper:

```
Kd(0x13) = HMAC-SHA-512(K13, P)[:32]
         = 68019103e1e607dd6f72afafb7787d27b45f6c6e4fac081d7d7c7c0209e44f1a
digest(0x13) = HMAC-SHA-512(Kd(0x13), message)[:16]
             = 9ca772dd38f9b51ee12a59e094b4b01b
string0(50)  = 8899aabbccddeeff0011223344556677 12 78c48dd9dd872678728cbc518e085539
               13 9ca772dd38f9b51ee12a59e094b4b01b
```

The verifier checks both records with the same message; either mismatch is
`Failover`.

### 3.4 Negative expectations

| Input | Verdict |
|-------|---------|
| `len0 = 33`, one byte of `digest(0x12)` changed | 2 (`Failover`) |
| `len0 = 33`, correct token, replayed on the same connection | 3 (`Dupe`) |
| `len0 = 0` (absent form) with the gate off | 1 (`Pass`) |
| `len0 = 0` with the gate on | 0 (`Fail`) |
| `len0 = 34`, or any length other than 32/33/50 | 0 (`Fail`) |
| `len0 = 32` with the legacy flag set | 0 (`Fail`) |
| tag present in no allowed KeyRing version | 2 (`Failover`) — the key lookup returns empty and the walk records "no match"; the wrapper maps that to `Failover`, not `Fail` (§2.4) |
| `string0` valid but `string1` absent | header still passes; the echo is not verified |

Only the header token affects acceptance; the `string1` rows are included so
an implementer does not accidentally make the pair mandatory.

### 3.5 Capture-derived vector (template)

The 0.745 observation available to this document is shape-only, so it cannot
be turned into a full vector here. When the unredacted pair is available,
fill this table and it becomes a fourth vector; redact each secret to its
first four bytes in the committed document.

| Item | Value |
|------|-------|
| client version | 0.745.x |
| `kex_version` (header offset 21) | ? |
| `A` | `0x12` |
| `len0` / `len1` | 33 / 32 |
| `string0[0..16]` | ? (redact to first 4) |
| `string0[16]` (inner tag) | ? |
| `string1[0..16]` | must equal `string0[0..16]` |
| pepper provenance | none / `RandomSeed1` / other |
| KeyRing `PreAuthKey` version used | must match `string0[16]` |

Checks: (1) `string1[0..16] == string0[0..16]`; (2) `string0[17..33]` equals
`HMAC-SHA-512(lookup(ring, "PreAuthKey", string0[16], pepper),
string0[0..16] ‖ pepper)[:16]`; (3) the same with tag 6 reproduces
`string1[16..32]`. A pair that passes all three is a true instance of this
law and pins the pepper and KeyRing version.

---

## 4. Where the inputs come from (partly OPEN)

### 4.1 No client-side generator in this image (HIGH for the call graph; live OPEN)

Only three writes to a preauth-record holder exist in N1:

1. the peer constructor zeroes `conn+0x8e8` (0x102bac231),
2. the peer destructor resets it (0x102bacc3f),
3. the **OCR2 parser** stores the received pair into the peer-crypto object's
   `+0x30` slot (0x102bbb993-0x102bbb9bd constructs the object; 0x102bbbd71 →
   shared-pointer assign 0x102bc6d44). That is a different holder from the
   peer's `+0x8e8` that the OCR2 writer reads, and no code copies between
   them. Nothing writes `conn+0x8e8` after construction.

The small setters that would populate it on the sending side
(0x102bc8122 for the record, 0x102bc8134 for a related string,
0x102bc8146 for the pepper) have **no call sites** anywhere in the image
(direct-call scan of all `call rel32`, jmp scan, and dyld rebase-table scan).
The only consumer that would read a delivered record from a byte stream
(0x10597391e) is likewise unreferenced. Static conclusion for **this image**:
a joining client built from it sends the **absent** record. If a live 0.750
client is observed sending `A=0x12` with a 33-byte string, that value comes
from a code path outside this call graph (join payload, Lua layer, or a
different build); capture it and treat it as opaque input to echo (§5). The
kex/gate coupling in §2.1 is the first thing to check, because a peer that
expects a nonzero key-exchange version also enforces this chain.

### 4.2 The 0.745 observation (MED)

The captured 0.745 shape has `A=0x12`, a 33-byte `string0`, and a 32-byte
`string1` in the box. That is exactly the 33/32 form of §2–§3. Two checks
settle whether it is a genuine pair:

- `string1[0..16] == string0[0..16]` (shared prefix), and
- `string0[16]` is the tag whose KeyRing key produces `string0[17..33]`
  under the recipient's pepper.

Neither check was possible from the capture as recorded (tokens redacted).
§8 lists the capture that closes this.

### 4.3 Join-script field mapping (HIGH for client reads, OPEN for roles)

The 0.750 player configurer reads these join-script fields (string addresses
in N1, readers around 0x1058b2a24):

| Field | Shape | Client use | Role in the chain |
|-------|-------|-----------|-------------------|
| `TokenValue` | base64 → 16 bytes | read at 0x1058b2a24; converted to a 17-byte `[tag=1 ‖ token]` record by 0x102c3785e | candidate `prefix` source; UNCONFIRMED |
| `NetStackTokenValue` | base64 → 16 bytes | read at 0x1058b2c16 for the RbxTransport path | same shape as `TokenValue`; not used by the RakNet chain |
| `ClientPublicKeyData` | KeyRing-format JSON (template at 0x1069a3a90) | parsed (0x105a5ffac reads `EphemeralEarlyPubKey` / `ClientPublicKeyData`) | candidate carrier of the `PreAuthKey` application; OPEN |
| `PepperId` | integer per AT | **name absent from N1**; no reader | likely selects/mints the pepper or the KeyRing version upstream |
| `TokenGenAlgorithm` | integer per AT | **name absent from N1**; no reader | same; the client-side schema names are `SetTokenGenAlgo` / `SetTokenPepper` (0x106d183b6, 0x106d183c6) |
| `RandomSeed1` | base64 → 64 bytes | read through the reflection path around 0x1058af9xx; base64-decoded | candidate for the per-join `pepper` or prefix seed; OPEN |

The absence of `PepperId` and `TokenGenAlgorithm` as literals is a
byte-level fact (`grep` over the 127,835,808-byte image finds no occurrence).
Either the current join JSON does not carry them, or the client does not read
them and they are consumed by the service that mints the record. The
PlayerConfigurer field table lists `SetTokenGenAlgo` and `SetTokenPepper` as
settable properties, which is consistent with a backend or Lua layer feeding
them, but no live setter call was found in the native code.

The KeyRing path is the strongest candidate: `ClientPublicKeyData` is
literally a KeyRing document, and the KeyRing parser knows multi-application
documents. If a live join's `ClientPublicKeyData` contains an application
named `PreAuthKey`, the client has everything it needs to verify a received
pair offline, and a backend can mint with the same document.

### 4.4 The second preauth-like routine (OPEN)

N1 0x102be26fe parses records of 66 bytes (`tag(1) ‖ 0x01 ‖ 64 bytes`) and
compares key material against the KeyRing before producing a 32-byte value.
It is a separate construct from the 17-byte token chain and has no
references in this image. Record it as an unexplained key-attestation/chain routine;
do not implement it without a capture that uses it.

---

## 5. What the client must do for a live join

1. If the join data supplies a preauth record (outer tag, `string0`,
   `string1`), store it verbatim and emit the §1.5 framing. Do not re-mint:
   the outer tag `A` and the inner tags are already chosen by the minter.
2. If no record is supplied, emit the absent form (`A=0,len0=0` in the
   header, `len1=0` in the box). This is what the 0.750 client sends.
3. Do not verify the peer's record before echoing it; verification requires
   the KeyRing `PreAuthKey` application, which a clean-room client may not
   have. Echoing is safe because the record is covered by the AEAD and the
   peer's own gate decides acceptance.
4. Log the peer's verdict indirectly: the OCR2 reply path exposes only
   Reply 2 versus silence/rejection, so treat a missing Reply 2 after a
   correct box as a possible preauth rejection (§8's experiment separates
   the causes).
5. Never send `Preauth-Pass`/`Fail` as the header string. Those are internal
   verdict labels the receiving peer logs, not wire values (this corrects
   JS §2.4 item 3).

---

## 6. Confidence summary

Per-step confidence for the verification contract:

| Step | Confidence |
|------|------------|
| Length gate (32/33/50) and absent record | HIGH |
| 17-byte record walk and shared prefix | HIGH |
| Message = `prefix ‖ pepper` | HIGH |
| KeyRing `PreAuthKey` lookup by tag, allowed-only | HIGH |
| Pepper mixing `HMAC(key, pepper)[:32]` | HIGH |
| HMAC-SHA-512 primitive and byte truncation | HIGH |
| All-records-must-match rule | HIGH |
| Verdict mapping 0/1/2/3 and the duplicate set | HIGH |
| Paired tag 6 for `string1` (law) | HIGH |
| Echo `string1` being checked by a peer | OPEN |
| Origin of the pair and the live absence at 0.750 | HIGH for this image, MED for the live build (§4.1) |

Claim-by-claim evidence:

| Claim | Confidence | Evidence |
|-------|------------|----------|
| Record object layout (`string0`, `string1`, `A`) | HIGH | 0x102bc5d26 writer, 0x102bbb24e reader, 0x102bc6d44 assign |
| Header framing `A,len0,string0`; absent `0,0` | HIGH | 0x102bc60b4-0x102bc6173; parser 0x102bbb4ae |
| Box framing `len1,string1`; absent one zero | HIGH | 0x102bc6429-0x102bc64aa |
| 33/50/32 length acceptance and 17-byte record walk | HIGH | wrapper 0x102bc69d4 gate; 0x102be23f6 fast/slow paths |
| Token = `HMAC-SHA-512(key, prefix‖pepper)[:16]` | HIGH | 0x102df0f76 → 0x1018eba9d → 0x1018eb86c (SHA-512 IVs at 0x1064fcd10), finalize truncation 0x1018eb703 |
| Key = KeyRing `PreAuthKey` by tag; pepper mixes with `HMAC(key,pepper)[:32]` | HIGH | 0x10256bb22, 0x10256bd21-0x10256bd7b |
| Paired tag is 6 | HIGH | 0x102be24d0/0x102be2632 |
| Verdict values and dispatch strings | HIGH | 0x102bc69d4, table 0x102bbc64c, strings 0x106b44f17+ |
| Verdict strings are internal, not header values | HIGH | parser dispatch; no string comparison on the header |
| Gate byte `conn+0x8c0` short-circuits to Pass | HIGH | 0x102bc69e9 |
| 0.750 joining client sends the absent record | HIGH for this image; MED for the live build | exhaustive writer scan; dead setters |
| 0.745 pair uses the 33/32 form | MED | capture shape only; prefix equality not checked |
| Prefix is the join `TokenValue` | LOW | field shape and 17-byte record builder; no link to the record |
| Pepper source/selectors (`PepperId`, `TokenGenAlgorithm`) | OPEN | names absent from N1 |
| `PreAuthKey` comes from `ClientPublicKeyData` | MED | KeyRing format + parser; not observed live |
| Echo `string1` is used beyond storage | OPEN | no verifier call or comparison in the parser |
| 66-byte key-attestation routine | OPEN | 0x102be26fe, uncalled by the OCR2 path |

---

## 7. Interop checklist

- [ ] Represent the record as `(A: u8, string0: bytes, string1: bytes)`;
      keep all three opaque when echoing.
- [ ] Header: write `A`, then `u8 len(string0)`, then `string0`; absent =
      `00 00`. Box: write `u8 len(string1)`, then `string1`; absent = `00`.
- [ ] If minting, implement `HMAC-SHA-512` exactly as RFC 2104 defines it
      with SHA-512, and truncate by taking the first N bytes; the derived key
      uses N=32, the token uses N=16.
- [ ] Look up `PreAuthKey` by version id exactly as the tag byte (0–255);
      require an allowed version; decode `value` from base64.
- [ ] With a non-empty pepper, derive `HMAC(stored_key, pepper)[:32]` and
      sign `prefix ‖ pepper`; with an empty pepper, sign `prefix`.
- [ ] Build 33-byte `string0` = `prefix ‖ tag ‖ digest(tag)` and 32-byte
      `string1` = `prefix ‖ digest(6)`; never emit a bare 32-byte header
      record unless interoperating with a legacy peer.
- [ ] Verify all records of a 50-byte chain; accept only if every digest
      matches.
- [ ] Treat `Failover` as not-passed and `Dupe` as replay; never map either
      to success in our own code.
- [ ] Reproduce vectors V1 and V2 exactly before sending anything to a live
      edge; V3 checks the two-record walk.
- [ ] Establish where the `PreAuthKey` version values come from **before**
      committing to this chain. They are Roblox-issued KeyRing material: a
      join-supplied KeyRing document (`ClientPublicKeyData`), a local KeyRing
      config the user supplies, or nothing. If no legitimate source provides
      them, an independent client **cannot mint a valid chain**, and that is
      a key-material limitation, not an implementation gap. Do not extract
      keys from the binary, a running client, or its memory; the clean-room
      policy forbids it and no proof of possession is possible without the
      issuer's value.
- [ ] If the peer enforces preauth (the gate is on) and no legitimate key
      source exists, the only interoperable RakNet behaviour is to echo a
      pair supplied by the join data. If none is supplied either, RakNet is
      blocked by key material and the fallback is the other transport
      (`join-security.md` §6). Record this decision explicitly; do not fake a
      token or send a verdict string.

The provenance rule is the practical limit of this spec: the *algorithm* is
fully implementable from §2–§3, but minting additionally requires the
issuer's KeyRing values. The document deliberately records no key material;
the vectors in §3 are synthetic.

---

## 8. What still needs a live capture

The static picture is complete for framing and verification; these are the
measurements that settle the live path. Capture on the pinned client version
and keep tokens redacted to their first four bytes in the repository.

1. **The official 0.750 omission.** Capture the OCR2 header and box of a
   real join, including the `kex_version` u16 at header offset 21. Expected
   by this document: header `A=0, len0=0`, box `len1=0`. If `A=0x12` /
   33 / 32 appears, the live build differs from the static call graph; record
   the exact 33/32 bytes, `kex_version` and the client version. The kex value
   decides whether the gate byte (and therefore the chain check) is on.
2. **Prefix equality.** In a captured pair check `string0[0..16] ==
   string1[0..16]` and record `string0[16]`. This distinguishes the chain
   form from a random blob.
3. **KeyRing contents.** From the same client, locate the KeyRing config
   (the loader logs `[DFLog::KeyRing] Parsed KeyRing config at: %s`) and
   record whether application `PreAuthKey` exists, its version ids, the
   `send`/`revert` values and whether `value` decodes to 16 or 32 bytes.
   Also check the join response's `ClientPublicKeyData` for the same
   application; if present, a clean-room client can verify/mint with no
   local file. **Join-response half measured 2026-12-12 (§9.3): no
   `PreAuthKey` application is present**; only `RakNetEarlyPublicKey` (send 5)
   is. The local-config half stays OPEN.
4. **Pepper.** The binary has no live setter for `conn+0x858`, so the
   static default is empty. Test it from the capture: a token that verifies
   against `PreAuthKey` with an empty pepper is conclusive. If it only
   verifies under a non-empty pepper, derive the pepper from the join fields
   (`RandomSeed1` is the leading candidate) and add it to this document.
5. **Gate behaviour.** Send an OCR2 with the absent record and a correct box,
   once with `kex_version = 0` and once with the join's advertised nonzero
   value (5). The parser checks `gate == (kex_version != 0)` before the box
   is opened, and the same gate enables the chain check, so only one of the
   two variants can be the edge's expectation. A Reply 2 with `kex_version=0`
   and an absent record proves the edge does not require preauth and removes
   this item from the live-join blocker list. Silence in both variants,
   followed by Reply 2 when a valid captured pair is echoed at the advertised
   `kex_version`, proves the edge requires the pair. **Measured 2026-12-12
   (§9.2):** kex 0 and kex 5 with the absent form, and a 33-byte invalid
   chain at kex 5, all get Reply 1 then silence; the edge does not reveal
   which check rejected. The gate-on reading comes from the join's advertised
   kex 5 and the official capture, not from the silence.
6. **Echo usage.** If a server accepts a header token but the box echo is
   altered, does the join still complete? This measures whether `string1` is
   used beyond storage.
7. **Outer tag `A`.** Capture several joins and check whether `A` is constant
   per server/version. Until then treat `0x12` as observed-only and copy it
   when echoing.

---

## 9. Decisive experiments (live, 2026-12-12)

Three experiments settle the §8 questions that decide whether RakNet live join
can work without the issuer's keys. Raw datagrams were recorded outside the
repository; the tables keep every field that decides acceptance and redact
session material. No key material, join token or RUPP token is recorded here.

### 9.1 Our OCR2 against the 0.745 capture

Built by `crates/rbx-net` (`LiveSessionCrypto::seal_ocr2` plus the RUPP
phase-1 header) with a fixed client secret, relay 192.0.2.1:53640, MTU 1200
and the live 71-byte overhead (native 40 plus the 31-byte RUPP header).
Reproduce with `cargo run -p rbx-net --example ocr2_dump`; the example prints
the header, the record, the RUPP header and the inner SHA-256.

| Field | Our absent form | Our 33-byte chain | 0.745 capture (JS §5.6a.1) | Difference |
|:------|:----------------|:------------------|:---------------------------|:-----------|
| `id` + magic + `version` (0..18) | `78` + magic + `03` | same | same | none |
| `aad_len` (18) | 57 (`0x39`) | 90 (`0x5a`) | 90 (`0x5a`) | the absent block is 33 bytes shorter |
| `box_len` (19..21, BE) | 27 (`001b`) | 59 (`003b`) | 93 (`005d`) | 0.750 echoes one record; 0.745 echoed both |
| `kex_version` (21..23, BE) | 5 (`0005`), or 0 in experiment A | 5 (`0005`) | 5 (`0005`) | none for the live variant |
| `client_pub` (23..55) | 32 B, per session | same | same | material differs, shape does not |
| preauth `A,len0,string0` (55..) | `00 00` | `12 21` + 33 B | `12 21` + 33 B | absent vs present; our token is synthetic |
| box fields (first 26 B) | caps u64be, GUID u64be, mtu u16be, format 1, version 4, endpoint u32be, u16be | same | same | none |
| box echo | `00` | `20` + 32 B | `21` + 33 B + `20` + 32 B | the 0.750 writer echoes only the paired record (N1 0x102bc6429) |
| nonce12 | `UniqueNu` + `mber` | same | not retained | the suffix is outside ChaCha's 8-byte input |
| true extent `aad_len+box_len+28` | 112 | 177 | 211 | follows the record |
| padding target | 1129 inner / 1160 UDP | same | same | none |
| bytes after the tag | zero | zero | zero | none |

Exact headers (the 32-byte client key is per-session and shown as `<pub32>`):

```
absent:  7800ffff00fefefefefdfdfdfd12345678 03 39 001b 0005 <pub32> 0000
chain:   7800ffff00fefefefefdfdfdfd12345678 03 5a 003b 0005 <pub32>
         12 21 a0a1a2a3a4a5a6a7a8a9aaabacadaeaf 12 b0b1b2b3b4b5b6b7b8b9babbbcbdbebf
capture: 7800ffff00fefefefefdfdfdfd12345678 03 5a 005d 0005 <pub32> 12 21 <s0:33>
```

The RUPP header is identical in shape in both builds: `01 00 00 1f`, token TLV
`01 11 01` plus 16 opaque bytes (redacted), endpoint TLV `02 06` plus six
bytes; the payload starts at byte 31 and the whole UDP payload is 1160 bytes
(inner 1129), zero-filled after the tag. Apart from the record-dependent
lengths (`aad_len`, `box_len`, `true extent`) and per-session material, no
field differs: the RUPP framing and the 1160-byte padding target are the same.

Two cross-document corrections follow from this comparison:

- The capture's `00 5d` / `00 05` prove `box_len` and `kex_version` are
  **big-endian**. The synthetic block in `join-security.md` §1.7 still prints
  `1300` / `0500` (little-endian) with a 19-byte box; that block is stale
  relative to this encoder and the capture. The AEAD unit vector in `aead.rs`
  uses the big-endian form, so the implementation and the wire agree; an
  implementer copying §1.7's hex would build an unparseable AAD.
- The current encoder spells the handshake nonce suffix `mber`, while §1.7's
  vector prints `mbeR` for the same epoch. Only the first eight nonce bytes
  enter ChaCha20-Poly1305, so ciphertext, tag and acceptance are unchanged;
  this is a documentation mismatch only.

### 9.2 Kex/gate matrix

Five live attempts against place `920587237` through the UDMUX relay, each a
fresh join ticket, each stopped cleanly after the handshake timeout. `A` and
`B` are the two absent-form variants, `C` is the 0.745-shaped but invalid
chain, and `D`/`E` repeat `B`/`C` at the MTU Reply 1 actually negotiated
(1243 instead of the client's 1200 cap) to remove the padding size as a
variable.

| Run | `kex` | Preauth | MTU (UDP size) | `aad_len` / `box_len` | inner / wire | SHA-256(inner) |
|:----|------:|:--------|:---------------|:----------------------|:-------------|:---------------|
| A | 0 | absent | 1200 (1160) | 57 / 27 | 1129 / 1160 | `be9cc5bd…c821ab` |
| B | 5 | absent | 1200 (1160) | 57 / 27 | 1129 / 1160 | `c8c53fc4…9224c2` |
| C | 5 | invalid 33/32 | 1200 (1160) | 90 / 59 | 1129 / 1160 | `ff2db080…388487` |
| D | 5 | absent | 1243 (1203) | 57 / 27 | 1172 / 1203 | `35c3d8de…2c7b92` |
| E | 5 | invalid 33/32 | 1243 (1203) | 90 / 59 | 1172 / 1203 | `5f397e4f…9e0999` |

Full inner hashes, for matching a re-run:

```
A be9cc5bdbd059c55a2cd5139689c3477c3820e1b24e99a74bb630a828bc821ab
B c8c53fc47eea6cd237cb8c0d1ca76294ab262e9d39f084452ba21f1e899224c2
C ff2db080cb39a41c16947d10b3ead8317b812653239075f66675a48634388487
D 35c3d8de244bb08cf953a20865190e987bc2f559346850bea5a9d3a8d32c7b92
E 5f397e4f48acc796ceb7e8babfa2ab4e5d9077f2ceda1ef20d8ea054059e0999
```

Headers sent (exact, `<pub32>` is the run's public ephemeral key; RUPP header
31 bytes, token redacted):

```
A: 7800ffff00fefefefefdfdfdfd12345678 03 39 001b 0000 <pub32> 0000
B: 7800ffff00fefefefefdfdfdfd12345678 03 39 001b 0005 <pub32> 0000
C: 7800ffff00fefefefefdfdfdfd12345678 03 5a 003b 0005 <pub32>
   12 21 a0a1a2a3a4a5a6a7a8a9aaabacadaeaf 12 b0b1b2b3b4b5b6b7b8b9babbbcbdbebf
D: same header as B, inner padded to 1172 / wire 1203
E: same header as C, inner padded to 1172 / wire 1203
```

What the edge did after every OCR2 in all five runs:

- One bare `0x7E` Open Connection Reply 1 (28 bytes, no RUPP prefix,
  `use_security = 0`, MTU 1243) answered the OCR1 probe:
  `7e 00ffff00fefefefefdfdfdfd12345678 <server_guid:8> 00 04db`. (The GUID
  is the edge's, not session material; it changed between runs C and A/B.)
- After the OCR2: **nothing**. No Reply 2, no `0x81` rejection, no `0x7D`,
  no `0x8A`, no `0x9B`; the receive probe logged no ICMP/`ECONNREFUSED` error,
  so the silence is absence of datagrams, not a reset.
- The client sent the same OCR2 20 times at 500 ms intervals (10 s), each
  with a fresh handshake nonce (`556e…72`, `566e…72`, …), then failed with
  `HandshakeFailed("no open connection reply 2")`.

Interpretation and limits:

- A rejected chain is **not distinguishable** from the absent form at this
  layer: both produce the same silence, with no RakNet-level rejection. That
  is consistent with the gate-on path, but silence alone is also what a box
  that never decrypts produces. The gate-on conclusion therefore rests on
  three independent facts, not on the silence: the join script advertises
  `kex_version = 5` (§9.3), the official 0.745 capture sends `kex_version = 5`
  with a 33/32 chain to the live edge, and N1 derives the gate byte from
  exactly that field (`gate == (kex_version != 0)`). A server that accepts the
  nonzero form has the gate set; the chain is enforced on it.
- Run A is the only variant that would pass a gate-off (legacy) edge. It was
  silent too, but this edge's own join data says it is a `kex 5` server, so
  kex 0 is not its expectation.
- Runs D/E rule out the padding/MTU mismatch: even when the sealed OCR2
  matches Reply 1's 1243-byte MTU, the edge stays silent.
- The experiment cannot prove that our box decrypts on the live edge. If a
  legitimate KeyRing appears, the next test is a valid minted 33/32 chain at
  kex 5: Reply 2 confirms the chain was the sole blocker; continued silence
  moves suspicion to the box/KDF, not the chain.

### 9.3 Join-script provenance

One fresh Game Join v1 response for place `920587237` (`status = 2`,
`RccVersion = 0.750.0.7502040`, `PlaceVersion = 1838`) was inspected on
2026-12-12. Values are lengths and roles only; every 16/32/64-byte value is
redacted.

| Field | Encoding / decoded | Consumer | Usable as a preauth pair? |
|:------|:-------------------|:---------|:--------------------------|
| `ClientPublicKeyData` | JSON, 188 chars; keys `applications`, `creationTime`; applications = `{RakNetEarlyPublicKey}` only; `send = revert = 5`; version `id = 5`, `allowed`, 32-byte value | OCR2 `kex_version` and fallback server key | no; no `PreAuthKey` application |
| `EphemeralEarlyPubKey` | percent-encoded base64, 46 chars → 32 B | OCR2 handshake KDF peer key | no; public key |
| `TokenValue` | base64, 24 chars → 16 B | RUPP token TLV | no; 16-byte session token |
| `NetStackTokenValue` | base64, 24 chars → 16 B | RbxTransport token TLV | no; other transport |
| `RandomSeed1` | base64, 88 chars → 64 B | candidate per-join pepper (§1.2) | pepper only, not a key |
| `PepperId` | integer `1797099846` | upstream selector | no data |
| `TokenGenAlgorithm` | integer `1` | upstream selector | no data |

Whole-response scan: the literal `PreAuthKey` occurs **0** times; the only
KeyRing application is `RakNetEarlyPublicKey`; the field named
`ClientPublicKey` (as opposed to `ClientPublicKeyData`) is absent; no base64
field decodes to 33 or 50 bytes; the 16/32/64-byte blobs are `TokenValue`,
`NetStackTokenValue`, `EphemeralEarlyPubKey`, the `RakNetEarlyPublicKey`
value, `NetStackConfig.pubKey`, `certHashes[0]` and `RandomSeed1`, and no two
of them share a 16-byte prefix. The echo form needs a `(string0, string1)`
pair; the join response contains neither, and minting needs the `PreAuthKey`
value, which it does not contain either. The client's own reader agrees:
`auth.rs` parses `PepperId`/`TokenGenAlgorithm` but never feeds them to the
chain.

### 9.4 What the experiments establish

| Question | Answer |
|:---------|:-------|
| Is our OCR2 framed correctly? | Yes, byte-exact against the 0.745 capture in every field except the two record-dependent rows the 0.750 writer changed (§9.1) |
| Does a rejected chain look different from the absent form? | No; both are silent after Reply 1 (§9.2) |
| Is the live gate on? | Inferred on for `kex 5`: the join advertises 5, the official capture sends 5 with a chain, and the gate byte is that field's nonzero test (§9.2, §9.3) |
| Does the join supply a pair to echo? | No: no 33/50-byte blob, no 32-byte token pair, no `PreAuthKey` (§9.3) |
| Can we mint without the KeyRing? | No; §3 needs the issuer's `PreAuthKey` value, and the HMAC cannot be inverted |

**Answer: (b).** RakNet is not impossible; it is key-blocked. The chain
algorithm is fully implementable, but every live success requires a token
minted with the issuer's KeyRing `PreAuthKey`. The join data does not carry
that material. If the owner can supply a KeyRing config containing
`PreAuthKey` (the source §7 permits), test it with the worked vector first and
then a minted 33/32 chain at `kex 5`; until then the RakNet path cannot be
completed by our code alone, and the QUIC/WebTransport transport is the only
one we can ship. Never extract the key from the binary, a running client or
its memory; that is the one road this project does not take.

### 9.5 Live OCR2 matrix and the KeyRing applications (2026-12-12)

The dev-only harness (`crates/player/examples/join_probe.rs`) fetched a fresh
Game Join response per row, sent OCR1 with the RUPP opt-in byte
(`join-security.md` §2.0), then one sealed OCR2 and drained for 3 s. Thirteen
rows covered: the Ephemeral and both document key selections, relay vs
`MachineAddress` address words, the Reply-1 MTU and the `mtu-40` inner pad,
the base capability word, a zero connection id, bare and four-byte RUPP
framing, `kex = 0`, and header/box version 4/3. Every row received Reply 1
(`01 00 00 04` envelope, MTU 1243) and nothing after OCR2. Throwaway rows also
tried all four built-in early keys at `kex = 0`, the base64 **text** of both
join keys truncated to 32 bytes, a relay-valued RUPP endpoint TLV, and an
unconnected ping after OCR1; all silent.

Static detail that narrows the key question: the client KeyRing application
names exist as five lazy-built static strings —
`RakNetEarlyPublicKey`, `RakNetEarlySecretKey`,
`RakNetEphemeralEarlyPublicKey`, `RakNetEphemeralEarlySecretKey` and
`RbxTransportEphemeralEarlyPublicKey` (N1 0x106d022ea, 0x106d022ff,
0x106d0231d, 0x106d0233b). The two-key OCR2 builder reads only
`RakNetEarlyPublicKey` (0x102ba21b6); the server-side four-key derive reads
`RakNetEarlyPublicKey` and `RakNetEarlySecretKey` (0x102ba22b6), padding each
value to 32 bytes. The join supplies public values only; the secret application
never appears in the join response. That is consistent with the server minting
a per-join keypair and the client receiving its public half, but it does not
supply the `PreAuthKey` version values the gate needs.

The decisive gate fact stands: with the gate byte at 1 (the value implied by
the join's `send = 5` and the parser's `(kex_version != 0)` comparison), an
absent record returns `Fail` before decryption, and every failure mode is
silent. The harness now accepts `--preauth-key <tag>=<64-hex>` and
`--pepper <hex>`, mints the 33/32 form by §3, and embeds it in the header and
box; that is the next experiment once a legitimate KeyRing value is supplied.
