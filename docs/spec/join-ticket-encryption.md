# Join ticket encryption and the RtcIo security key

Status: binary-recovered behavioural/algorithmic spec. Pins: desktop
`RobloxPlayer` 0.750.0.7502041 (127,835,808 bytes, Mach-O x86_64) and the
Android `libroblox.so` from `com.roblox.client` 2.748.0.1527
(`/tmp/apkx/lib/x86_64/libroblox.so`, 118,268,784 bytes), plus two fresh live
Game Join responses captured 2026-12-12. The desktop image is the reference
unless a row says Android; every claim carries an address, a wire observation
or a labelled inference. No pseudocode is reproduced; layouts, algorithms and
constants only.

Scope: the top-level `joinTicket` object in the Game Join response, how the
client turns it into session material (a decrypted JSON of server fields), what
that plaintext contains, and where the `0x8A` join message's `security_key`,
`crypto_hash` and body encryption come from on the RakNet and RtcIo paths. It
supersedes `join-security.md` §3.1/§3.2 where they differ, and answers the
question left open there: **over RtcIo the `0x8A` body is not encrypted.**

Confidence labels: **HIGH** = read out of the image and/or observed on the wire;
**MED** = one strong path, not observed end to end; **LOW/OPEN** = inferred or
unresolved. "Live" means a fresh join response fetched in this study (values are
described, never copied).

## 1. Verdict

1. The join response's `joinTicket` is
   `{ SerializedClientFields, EncryptedServerFields }`; it has **no** top-level
   signature field. `EncryptedServerFields` is
   `{ ephPubKey, nonce, ciphertext, tag }` (HIGH: live response and
   `joinTicket` consumers at desktop `0x10583b7dc`).
2. `SerializedClientFields` is standard base64 of a JSON document of the join's
   client-side fields (it contains `ClientPublicKeyData`, `EphemeralEarlyPubKey`,
   `NetStackConfig`, `SessionId`, `UserId`, …) (HIGH: base64-decoded live value;
   desktop producer `0x10583b7dc`, consumer `0x10555d33b`).
3. `EncryptedServerFields` is decrypted with
   **ECDH on NIST P-256 → HKDF-SHA256 (salt = 32 zero bytes, info =
   `"ServerFields"`) → AES-256-GCM** (nonce 12 B, tag 16 B, no AAD). The plaintext
   is a JSON document of server fields (`Timestamp`, `SessionId`,
   `APIsecurityToken`, `UserId`, …) (HIGH for mechanism; the live `ephPubKey` is a
   valid P-256 point; synthetic vector in §9.1).
4. The client's ephemeral P-256 **private scalar** is a base64 32-byte String
   held in the network peer's join settings (desktop `[peer+0x5b50]+0x1090`,
   Android `[peer+0x5af8]+0x1090`) and is consumed only when the `0x90` join
   info is built (HIGH for the call chain). **Its provenance is the open
   question** (§5): it is not any of the six KeyRing applications and it is not
   sent in the standard join body. It must reach the join service by a channel
   outside the standard body or be derivable from a shared per-join value; §5.4
   lists the experiments that decide it. The static/emulation result in §5.5
   rules out derivation from the join response and leaves local key material
   (per-run keygen or the client KeyRing) plus an out-of-band public-key
   registration channel as the leading shape.
5. **On RtcIo the `0x8A` body is plaintext.** The body cipher call is guarded by
   the same "is RbxTransport" predicate as the transport selection, and is
   skipped when the client uses `UseRbxTransportClient`
   (desktop `0x1057c41c9`–`0x1057c41f4`). The `security_key` and `crypto_hash`
   fields are still written, from build constants and from a hash of the join
   ticket (§6).
6. The `0x8A` `security_key` is a **build constant** derived at send time from a
   40-byte literal, not join material, and is exactly 58 bytes on the pinned
   build (§6.4). The `crypto_hash` field is an **empty varstring** in this
   build: the 32-byte mixer output is the keystream seed for an empty base
   String (§6.5).
7. The ticket is processed when the client builds the `0x90` join info, in this
   order: parse → key present → decrypt → timestamp window → signature →
   duplicate suppression. The decrypted fields are merged into the join data
   (`0x10583e877`), so later consumers (`0x8A`'s `SessionId`, `UserId`) see the
   server-supplied values (HIGH for the merge; MED for which fields the `0x8A`
   reads after the merge).

## 2. The object in the join response

Live shape, two fresh joins (2026-12-12):

| Field | Encoding | Decoded size | Notes |
|---|---|---:|---|
| `joinTicket.SerializedClientFields` | base64, 3,784–3,792 chars | 2,838–2,844 B | JSON; keys include `ClientPublicKeyData`, `EphemeralEarlyPubKey`, `NetStackConfig`, `NetStackPort`, `TokenValue`, `SessionId`, `UserId`, `PlaceId`, `GameId`, `UniverseId` |
| `joinTicket.EncryptedServerFields.ephPubKey` | base64, 88 chars | **64 B** | raw P-256 `X‖Y`, no `0x04`; validated on-curve live |
| `…nonce` | base64, 16 chars | **12 B** | GCM nonce |
| `…ciphertext` | base64, 3,500–3,512 chars | 2,624–2,634 B | GCM ciphertext, length = plaintext |
| `…tag` | base64, 24 chars | **16 B** | GCM tag |

The client's extractor (desktop `0x10583b7dc`, called from the `0x90` builder)
reads exactly: `SerializedClientFields`, `EncryptedServerFields`, then
`ephPubKey`, `nonce`, `ciphertext`, `tag`, and requires every one to be a
non-empty string (`SerializedClientFields` only gates the parse). The struct it
returns is five 24-byte strings (`SerializedClientFields`, `ephPubKey`, `nonce`,
`ciphertext`, `tag`) plus a success byte at `+0x78`; a sibling consumer uses the
same fields for interstitial-ad eligibility (desktop `0x10555ce28`).

`SerializedClientFields` is not a container: it is the client-field JSON that
the join service serialised and signed. Its byte string (not its parsed JSON) is
the message the signature covers (§4.7).

## 3. Where the client processes it

The `0x90` builder desktop `0x10583f08a` (Android `0x6163436`) is the only path
that consumes `__joinTicket`. Return statuses and the corresponding
`JoinTicketV2_*` telemetry names:

| Status | Telemetry event | Cause (address) |
|---:|---|---|
| 0 | `JoinTicketV2_Success` | all checks passed (`0x10583fb84`) |
| 1 | `JoinTicketV2_NotPresent` | no `__joinTicket` or empty (`0x10583f13f`, `0x10583f1a5`) |
| 2 | `JoinTicketV2_Attempted` / `NotEnrolled` | `UserId` missing (`0x10583f354`) or ≤ 0 (`0x10583f32a`) |
| 3 | `JoinTicketV2_ParseError` | extractor failed, e.g. a missing subfield (`0x10583f45c`) |
| 4 | `JoinTicketV2_KeyMissing` | base64 ephemeral-scalar argument empty (`0x10583f9ef`) |
| 5 | `JoinTicketV2_DecryptError` | ECDH/HKDF/GCM open failed (`0x10583f7ff`) |
| 6 | `JoinTicketV2_TimestampExpired` | `Timestamp` outside ±tolerance (`0x10583f8da`; check `0x10583e73e`) |
| 7 | `JoinTicketV2_SignatureInvalid` | ECDSA verify failed (`0x10583fc0d`) |
| 8 | `JoinTicketV2_Duplicate` | signature/ticket already seen (`0x10583fc40`) |

The telemetry table is at `0x10764af08`; the builder references its entries
directly (`0x10583f3e9`, `0x10583f475`, `0x10583f7b0`, `0x10583f880`, …). The
tolerance used by the timestamp check is the flag
`JoinTicketV2TimestampToleranceSec` (VMA `0x106d215cb`, read through
`0x1077733e0`); the check accepts `now - timestamp` within ±that many seconds
(`0x10583e7fe`–`0x10583e824`).

## 4. Decryption

### 4.1 Inputs

The decrypt call (desktop `0x105a5e70a`; Android `0x63336bf`) takes five
arguments, in this order:

```
arg1 = ciphertext  (bytes, arbitrary length)
arg2 = ephPubKey   (bytes; 64 = raw X‖Y, otherwise used verbatim)
arg3 = nonce       (must be 12 bytes)
arg4 = tag         (must be 16 bytes)
arg5 = client private scalar (must be 32 bytes, base64-decoded by the caller)
```

The length checks are at `0x105a5e72f`–`0x105a5e74e`: nonce `== 0xc`, tag
`== 0x10`, scalar `== 0x20`. A wrong length returns an empty result, never an
exception.

### 4.2 P-256 key reconstruction (HIGH)

The two keys are built with OpenSSL 3's provider API, both with
`group = "prime256v1"`:

* Client private: `BN_bin2bn(arg5, 32)` → `EVP_PKEY_fromdata(priv=BN)`
  (desktop `0x105a5e7bb`, `0x102107350`; strings `"priv"` `0x106ac2b39`,
  `"prime256v1"` `0x106ac9966`).
* Server public: if `len(ephPubKey) == 64`, prepend `0x04` (uncompressed point)
  and use 65 bytes; otherwise pass the bytes unchanged (so a 33-byte compressed
  point would also work) (`0x105a5f75f`, checks `0x105a5f788`).
* Shared secret: `EVP_PKEY_derive` (default EC KDF), 32-byte X coordinate
  (`0x1021a00f0` set-peer, `0x1021a0100` derive).

Live confirmation: the 64-byte `ephPubKey` of a fresh join satisfies the P-256
curve equation (checked offline), and the sizes match the checks.

### 4.3 KDF (HIGH)

```
IKM  = shared secret (32 bytes)
salt = 32 bytes of 0x00   (constant block at 0x1069a7c90, length 0x20)
info = "ServerFields"     (12 bytes, 0x1069a7c77)
PRF  = HKDF, digest SHA256 (EVP_KDF_fetch("HKDF"), params "digest","key","salt","info")
L    = 32 bytes           → AES key
```

Evidence: `"HKDF"` `0x106acd117`, `"digest"`, `"SHA256"` `0x1069a7c70`, `"key"`,
`"salt"` with length 0x20, `"info"` with `"ServerFields"` and length 0xc
(desktop `0x105a5ed0e`–`0x105a5ee3a`; Android `0x6333d0a`–`0x6333e31`).

### 4.4 AEAD (HIGH for AES-GCM, MED for the exact key size)

The cipher is `AES-GCM` (the cipher object's implementation strings are
`aesni_gcm_init_key` and `aes_gcm_tls_cipher` in `crypto/evp/e_aes.c`, desktop
`0x10218a3f0`, `0x10218a560`). Setup: `EVP_CIPHER_CTX_new`, init with the
32-byte HKDF key, `SET_IVLEN(12)`, `SET_TAG(tag,16)`, one `DecryptUpdate` with
the ciphertext, `DecryptFinal`. There is **no AAD update call** — the AAD is
empty. The cipher object's key-length field is `0x20` and its IV-length field
is `0x0c` (struct at `0x10742c970`, offsets +8 and +0xc), so this is
AES-256-GCM with a 12-byte nonce (HIGH).

### 4.4b `SerializedClientFields` is plaintext base64 JSON (2026-12-13)

Measured on a live Game Join for place 1818: `joinTicket.SerializedClientFields`
is base64 over a **JSON object** (2,795 bytes) with 39 keys, not an opaque
blob. Decoded keys:

`AccountAge AnalyticsSessionId ChatStyle ClientPort ClientPublicKeyData
CookieStoreEnabled CookieStoreFirstTimePlayKey CookieStoreFiveMinutePlayKey
CountryCode CreatorId CreatorTypeEnum DataCenterId DirectServerReturn
EphemeralEarlyPubKey GameId GameLocale HasVerifiedBadge
ImageTranslationContentVariantType MachineAddress MembershipType NetStackConfig
NetStackPort NetStackTokenValue PingInterval PingUrl PlaceId PlaceVersion
SeleniumTestMode ServerConnections ServerDMRecording ServerPort SessionId
ShowRobloxTranslations TokenValue TranslationDisplayMode UdmuxEndpoints
UgcLocale UniverseId UserId`

The object is exactly the set the server serialized and signed
(`SerializedClientFieldsSignature` covers these bytes). Two consequences:

* `SessionId` (a 1,093-character JSON-in-a-string) is **identical** in
  `joinScript.SessionId` and in `SerializedClientFields.SessionId` on the same
  join. A session-id mismatch is therefore **ruled out** as the cause of the
  `0x8A` `DisconnectBadhash` rejection; both sources agree byte for byte.
* Everything outside `EncryptedServerFields` is readable without the ECDH key,
  so field-level comparisons against the official builder need no decryption.

Fast measurement loop: `POST https://gamejoin.roblox.com/v1/join-game` with
`{"placeId":<id>,"isTeleport":false,"browserTrackerId":0}` and the session
cookie returns the whole join script in **1.8 s**, no CSRF handshake needed
with the `Roblox/WinInet` user agent. That is the cheapest oracle for join-data
experiments; the live client join costs ~10 s.

### 4.5 Plaintext JSON (HIGH for the key set; MED for types)

The decrypted bytes are a JSON object. The client parses it at desktop
`0x10583d18d` and merges it into the join data at `0x10583e877`. Keys read by
the parser (addresses of the name literals in brackets):

| Key | Type | Key | Type |
|---|---|---|---|
| `Timestamp` | string (parsed clock value) | `SerializedClientFieldsSignature` | string (base64 64-byte ECDSA sig) |
| `UserId` | int | `UserName` | string |
| `DisplayName` | string | `HasVerifiedBadge` | bool |
| `DomainUserId` | int | `UserIdMode` | int |
| `GameLocale` | string | `UgcLocaleId` | string |
| `SuperSafeChat` | bool | `CharacterAppearance` | string |
| `MembershipType` | string | `HasRobloxSubscription` | bool |
| `AgeChecked` | int | `AccountAge` | int |
| `IsUnder13` | bool | `GameChatType` | string |
| `WhoCanWhisperChatWithMeInExperiences` | string | `SessionId` | string |
| `FollowUserId` | int | `CharacterAppearanceId` | int |
| `CountryCode` | string | `AlternateName` | string |
| `VerifiedAMP` | bool | `PrivateServerID` | string |
| `PrivateServerOwnerID` | int | `PartyId` | string |
| `MatchmakingAttributes` | string | `GameInstanceIsolationTag` | string |
| `PlaceVersion` | int | `ServerClaimedTime` | int |
| `APIsecurityToken` | string | `Rm3Tier0CadenceSeconds` | int (flag-gated) |
| `BotScore` | number (optional) | `EventId` | string |

The client's internal struct offsets (for evidence only): `UserId +0x68`,
`UserName +0x30`, `DisplayName +0x48`, `HasVerifiedBadge +0x60`,
`DomainUserId +0x70`, `UserIdMode +0x78`, `LocaleId +0x80`,
`SuperSafeChat +0xa0`, `CharacterAppearance +0xa8`, `MembershipType +0xc0`,
`HasRobloxSubscription +0xd8`, `AgeChecked +0xdc`, `AccountAge +0xe0`,
`IsUnder13 +0xe4`, `GameChatType +0xe8`, `WhoCanWhisper… +0x100`,
`SessionId +0x118`, `FollowUserId +0x130`, `CharacterAppearanceId +0x138`,
`CountryCode +0x140`, `AlternateName +0x158`, `VerifiedAMP +0x170`,
`PrivateServerOwnerID +0x178`, `PrivateServerID +0x180`, `PartyId +0x1b0`,
`MatchmakingAttributes +0x1c8`, `GameInstanceIsolationTag +0x1e0`,
`PlaceVersion +0x1e4` (flag `+0x1e8`), `ServerClaimedTime +0x1f0`,
`APIsecurityToken +0x1f8`, `Rm3Tier0CadenceSeconds +0x210`, `BotScore +0x218`
(flag `+0x220`). The struct is not part of the wire contract: an implementer
parses JSON.

### 4.6 What the client does with it

`0x10583e877` takes the parsed struct and writes each field into the join-data
object under the same key (`0x10583fe80` for integers, `0x10357ce86` for
strings, `0x10359e70c` for bools). This is why the server can rely on
`UserId`, `SessionId` and `APIsecurityToken` even though they are encrypted:
the client adopts them into its own join data. The merge happens inside the
`0x90` builder, so a later `0x8A` (built by `0x1057c3ef4`) reads the merged
`[peer+0x200]` UserId / `[peer+0xef8]` SessionId.

### 4.7 Signature and timestamp

The plaintext carries `SerializedClientFieldsSignature` (string) and
`Timestamp`. The signature value is base64-decoded by the builder (desktop
`0x10583f957`/`0x10583fa9b`) and verified with ECDSA P-256 over the
`SerializedClientFields` bytes by `0x105a5f58c`: a 64-byte signature, a P-256
public key built from a 64-byte value (with `0x04` prefix, `0x105a5f75f`), then
`EVP_PKEY_verify` (MED; the verifying key comes from the join settings'
second String at `+0x10a8`, base64). A different KeyRing application
`TicketPublicKey` also exists (`0x102be26fe`) with a 32-byte key and a
64-byte signature and a certificate chain of `0x42`-byte records; its role is a
different signature (LOW; probably the preauth/ticket chain, not this one).
The timestamp check is `now - Timestamp ∈ [-T, +T]` with `T` from
`JoinTicketV2TimestampToleranceSec` (`0x10583e73e`).

## 5. Where the client's P-256 scalar comes from

### 5.1 The call chain (HIGH)

The ticket builder is called from the peer/network join code:

```
desktop 0x10598e64e:  r8  = [this+0x5b50]          ; join settings object
                      rdx = r8 + 0x1090            ; arg3 = client scalar (base64 String)
                      rcx = r8 + 0x10a8            ; arg4 = signature key (base64 String)
                      r8  = r8 + 0x1130            ; arg5 = duplicate-ticket set
                      call 0x10583f08a
Android 0x6285995:    rdx = [r8+0x1090]; rcx = [r8+0x10a8]; r8 += 0x1130;
                      call 0x6163436
```

Inside the builder the third argument is required non-empty (status 4 otherwise)
and is base64-decoded; the decoded bytes must be 32 (`0x10583f4f6`, length check
in the callee). So the client holds one 32-byte P-256 scalar per join settings
object, base64-encoded, alongside a separate base64 signature key.

### 5.2 What it is not (HIGH for these exclusions)

The KeyRing applications that could plausibly carry the scalar are consumed by
exactly two functions, neither of which is the ticket path:

| Application name | Only non-initialiser consumer |
|---|---|
| `RakNetEarlyPublicKey`, `RakNetEarlySecretKey`, `RakNetEphemeralEarlyPublicKey`, `RakNetEphemeralEarlySecretKey` | `0x102ba22b6` (the four-key RakNet setup; builds two pairs from public+secret entries) |
| `RbxTransportEphemeralEarlyPublicKey`, `RbxTransportEphemeralEarlySecretKey` | `0x102ba28a6` (returns the pair, or four built-in constants when the flag argument is set) |

Method: all `RIP`-relative references to the six app-name static Strings were
collected; the app-name literals themselves are initialised by 101 duplicated
lazy-init stubs, and every real consumer is a function larger than 0x100 bytes.
Results are above. Therefore the ticket scalar is **not** any KeyRing entry
that the client reads for the RakNet or RbxTransport handshakes.

The standard Game Join request body (desktop builder `0x105568202`) writes
`placeId`, `gameJoinAttemptId`, `browserTrackerId`, `joinOrigin`, `eventId`,
`gamerTag`, `isoContext`, `gameIdToExclude`, `partyId`, `squadId`,
`dataModelRecording`, `networkDatareport`, `popUdpProbeReport`, `forcedPop`
(plus the teleport/party variants' fields). No client key, key document or
public key appears; a search for key-bearing header names over the image finds
none.

### 5.3 Live falsification of the obvious candidates (HIGH for the test)

With the algorithm of §4, the following 32-byte values from a fresh join were
tried as the client scalar against the live `EncryptedServerFields`:
`EphemeralEarlyPubKey`, `NetStackConfig.pubKey`, `ClientPublicKeyData`'s
`RakNetEarlyPublicKey` value, `TokenValue`, `NetStackTokenValue`, `UdmuxToken`,
 and a sweep of 77 derivations (raw/prefix/`SHA-256`/`SHA-512` halves and byte
 reversal of every string field of the join script and ticket). Every attempt
 fails the GCM tag. The test also confirms the rest of the pipeline: if the
 wrong scalar is used the failure is `InvalidTag`, not a length or point error.

 A later pass added the decoded `RandomSeed1` (64 bytes) and its halves, its
 `SHA-256`/`SHA-512` outputs, HKDF-SHA256 with zero/seed salts and the infos
 `""`, `ServerFields`, `Ticket`, `ClientTicket`, `Roblox`, `rbx`,
 `PlayerTicket`, `Encryption`, and HMAC-SHA256 with those labels. All fail the
 GCM tag. Consequently the scalar is not derivable from the returned join
 material by those functions. It is generated/held outside the standard join
 body.

### 5.4 Hypotheses and the deciding experiments (OPEN)

H1 — **Per-run keypair registered with the join service before the response.**
The client generates a P-256 pair per run and sends the public key in a channel
that is not the standard body (a header, a query parameter, an auth-ticket
request, or a pre-join call). The join service encrypts to it.
H2 — **Shared-secret derivation.** Both sides derive the pair from a per-join
value the server generated and only the client receives (`TokenValue`,
`RandomSeed1`, `EphemeralEarlyPubKey`, …) or from a fixed build secret plus the
join nonce. The client would store the derived scalar at
`[settings+0x1090]`.

Experiments, in cost order:

* **E1 (cheap, decisive for H1).** Capture the official client's
  `POST /v1/join-game` request (body and headers) for one place with the same
  account/cookie as a captured response. The request's field/header set either
  contains a base64-encoded 64-byte P-256 public key, or it does not. Repeat with the
  client's `NetStackConfig.pubKey`/`EphemeralEarlyPubKey` hashes to see whether
  either is echoed.
* **E2 (medium, decisive for H1 vs H2).** On a live join, break on desktop
  `0x105a5e70a` (arg5 = scalar) and on the setter of `[peer+0x5b50]+0x1090`;
  dump the String and compare it with the KeyRing file, the join script and the
  ticket fields. This reads a session secret only to classify its source; do not
  store it.
* **E3 (medium, H2).** If the scalar is a KDF output, the join config must be
  built from a value in the join script. Search the peer-settings constructor
  for the field write (the call that stores the String at `+0x1090`); a
  breakpoint on the store gives the source in one run.
* **E4 (independent).** Ask the join service for a join with our own client
  public key embedded in the suspected channel (header/query/body) and see
  whether its `EncryptedServerFields.ephPubKey` changes to a point whose ECDH
  with our private scalar opens the tag. This is the end-to-end acceptance
  test, not a source proof. **Run 2026-12-13, negative:** §5.8 tests body
  (`ClientPublicKeyData`, `clientPublicKeyData`), header and query with P-256
  and X25519 values; the returned account document never changed and
  `ephPubKey` stayed a server-generated P-256 point.

 ### 5.5 Static provenance result (HIGH for the negative; MED for the source class)

Static analysis and emulation of the pinned image resolve the *negative* half
of Q1: the scalar is neither in the join response nor derived from it by the
join-script parser.

Evidence:

* An exhaustive base64 scan of a fresh `joinScript` and its
  `SerializedClientFields` finds only these key-sized values: `RandomSeed1`
  (88 chars, 64 bytes), `ClientPublicKeyData`'s `RakNetEarlyPublicKey` and
  `NetStackConfig.pubKey` (44 chars, 32 bytes each, public halves), and
  `EphemeralEarlyPubKey` (the server's per-join X25519 key). No field is a
  32-byte private scalar or a 64-byte P-256 public key.
* The join configurer reads `RandomSeed1` only to test presence: JSON getter
  `0x10475a276` into a local, emptiness test, then free
  (`0x1058afb2c`–`0x1058afb20`). It performs no KDF over the value, and the
  three references to the `RandomSeed1` name in the image are all in that
  validation block.
* The standard Game Join body builder `0x105568202` and its eleven variants in
  `GameJoinUtil::joinGame` (`0x10556c800`) write no key material; the field-name
  set is exactly the one in §5.2.
* `ClientPublicKeyData` is a **client-generated** document: templates
  `0x1069a3a92` (RakNet) and `0x1069a3b33` (RbxTransport) format a public key
  into JSON, and the parser at `0x1058ace40`/`0x102569066` reads the echoed
  document back into the KeyRing, not a private scalar into the peer settings.
* The Network::Server object's two ticket Strings at `+0x1090`/`+0x10a8` are
  written by a two-source String setter at `0x105977704` (a `String::assign` to
  each field, `0x105f0182a`). The setter has no direct call, jump-thunk, vtable
  slot or data-pointer reference in the image; the pair is supplied through
  the object's configuration path, not by a join-script field parser. (The §5.2
  exclusion of the six RakNet/RbxTransport KeyRing apps therefore does not
  identify the source; the ticket pair is a separate P-256 pair.)
* The only P-256 key-generation path in the image is the RtcIo WebTransport
  certificate keygen (`0x1031a33c6`,
  `EVP_PKEY_Q_keygen(NULL, NULL, "EC", "prime256v1")`, called from
  `0x1030f956f`). It produces a local keypair and consumes no join-script
  value.

Consequence: the official client's `EncryptedServerFields` cannot be decrypted
from the join response alone. The private scalar is local key material — a
per-run generated pair or a KeyRing/deployment secret — and the server must
learn the public half through a channel outside the Game Join body (an HTTP
header, a pre-join call, or the client key document). H2's simple-KDF form is
rejected; H1 remains the leading shape, with the KeyRing variant unresolved.
The exact registration channel and the KeyRing-vs-keygen choice are still OPEN;
a from-scratch client can proceed only by generating its own pair and finding
that channel (E1/E4).

## 6. `0x8A` sealing, `security_key`, `crypto_hash`

### 6.1 Builder and plaintext (HIGH; complements `join-security.md` §3.1)

`0x1057c3ef4` writes, in order: `0x8A`, `varsint64` UserId (`[peer+0x200]`),
`varstring` client ticket (`[peer+0x208]`), `u32` protocol version
(`[peer+0x138]`), `varstring` security key, `varstring` platform name,
`varstring` product name, `varuint` ticket hash, `varuint` ticket hash ^
`0xF4520FF3` (self-check), `varstring` crypto hash, `varstring` SessionId
(`[peer+0xef8]`), `u32 0xC001CAFE`.

### 6.2 The RtcIo branch: no body cipher (HIGH)

Two predicates decide the transport shape:

* `0x1057c3e86(net)` = "RbxTransport in use": calls the `UseRbxTransportClient`
  flag getter (`0x104d8e40c(0)`, flag table `0x107754830`) OR the global at
  `0x107772a60`, then reads the peer's transport object. TRUE = RtcIo.
* Before writing `0x8A`, when the predicate is TRUE (RtcIo), the builder calls
  vtable `+0x40` on the security object at `[peer+0xee8]`/`[peer+0xef0]`
  (`0x1057c3f2b`–`0x1057c3f50`). When it is FALSE (RakNet), it instead invokes
  peer vtable `+0x2d8` with `(peer, 0x1000, 16 bytes at [peer+0x1e0], 16 bytes
  at [peer+0x1f0])` (`0x1057c3f6c`–`0x1057c3fa1`). The roles of both calls are
  unresolved (MED: security pre-join steps performed before `0x8A`).

After the fields are written, the body-cipher call is guarded by the same
predicate:

```
0x1057c41c9  call 0x1057c3e86 (is RbxTransport)
0x1057c41d3  jne  0x1057c41f4      ; TRUE → skip the cipher entirely
0x1057c41e5  call 0x105893eec       ; FALSE → encrypt body with AES-128
```

So a live RtcIo `0x8A` is the **plaintext** layout above (inside RtcIo's own
framing and TLS); the "body first, then steady AEAD" rule in
`join-security.md` §3.2 applies only to the RakNet datagram path.

### 6.3 RakNet-only body cipher (MED)

`0x105893eec` seals bytes `1..len-1` with a block cipher: 16-byte key, two
16-byte schedules and a seeded counter state. The key is built just before the
call as the first 16 characters of
`sprintf("%d%d%d%d", …)` (`0x1057c4188`–`0x1057c41c4`), whose arguments in
wire order are:

* 1st = the integer at `[0x103ceb8b4(net)+0x380]` (place-scoped value),
* 2nd = the constant at `0x1069aab4c` (`0xC2FDF7B3` at this pin),
* 3rd = `0x105aa0fab()` = `mix(0x10777a510 * 0x763a05dd)`,
* 4th = `0x105aa0f65()` = `0x10777a518`,

then `String::resize(16)` keeps the first 16 characters.

The exact mode/IV and the runtime values of the three words remain OPEN
(`join-security.md` §8 Q3); this section only fixes the key material and its
composition.

### 6.4 `security_key` (HIGH for mechanism and exact bytes)

The field is built by `0x105aa12dc(out, &global, 0x2e)`:

* source = the Roblox String at `0x107ae5fa0`, which the static initialiser
  `0x105aa2197` fills from the 40-byte ASCII literal at `0x106d48734`:
  `p85ns4s719soo715rr06p50s11nq32628rq3pp91`;
* the builder appends the byte `0x21` (`'!'`) from `0x106b31f6e`, then, for
  `k = 0,8,16,24` (four rounds, little-endian byte order), the bytes
  `(0xC2FDF7B3 >> k)`, `(0xEBFF54BE >> k)`, `(0xB76A7F4F >> k)` and
  `(0x0BD2C540 >> k)`, then the character passed in `edx` = `0x2e` (`'.'`)
  (`0x105aa1351`–`0x105aa14e7`).

The two mixed words come from the desktop table mixer `0x105aa0dc9`; the
argument words are the build constants at `0x10777a510`–`0x10777a518`:

| argument | expression | `mix` result |
|---|---|---|
| `0xEAFBDF7F` | `u32[0x10777a510] * 0x763A05DD` | `0xB76A7F4F` |
| `0xFB927EA9` | `u32[0x10777a510] * u32[0x10777a514] * 0x763A05DD` | `0x0BD2C540` |

with `u32[0x10777a510] = 0x752FAB0B`, `u32[0x10777a514] = 0x557BB5D7` and
`u32[0x10777a518] = 0xEBFF54BE`. The third word is itself
`mix(0x557BB5D7 * 0x763A05DD)`, so the three words are self-consistent with the
setter pair `0x105aa0da0`/`0x105aa0dac`, which has no caller in the image.

Emulating the mixer (it reads only `__TEXT` tables and makes no calls) and
following the builder's append order gives the exact 58-byte field (HIGH;
checked by executing `0x105aa0dc9` on the image, not by a wire capture):

```
hex: 7038356e733473373139736f6f373135727230367035307331316e7133323632387271337070393121
     b3be4f40f7547fc5fdff6ad2c2ebb70b2e
ascii: p85ns4s719soo715rr06p50s11nq32628rq3pp91!
       <16 bytes b3 be 4f 40 f7 54 7f c5 fd ff 6a d2 c2 eb b7 0b>
       .
```

Consequences:

* the key is deterministic per build and **not** join material; it is the same
  for every join of this client build;
* the field is 58 bytes: the 40-byte literal, `!`, 16 mixed bytes and `.`. The
  `0x2e` in the builder is the appended character, **not** a 46-byte copy
  length; the earlier 46/58-byte ambiguity in `join-security.md` §3.1 is
  resolved in favour of 58;
* a search of the Android `libroblox.so` 2.748.0.1527 image for the 40-byte
  literal finds no match, so that build's key cannot be cross-checked from the
  available image. The key is per build; only the pinned desktop
  `0.750.0.7502041` value is recorded here.
* no secrets are involved: every client of the build sends the same bytes.

### 6.5 `crypto_hash` (HIGH)

Written after the two ticket hashes:

1. `h1 = XXH32(client_ticket_bytes, seed = 1)` (`0x1031edf13` is standard
   XXH32: primes `0x9E3779B1`, `0x85EBCA77`, `0xC2B2AE3D`, `0x27D4EB2F`,
   `0x165667B1`; the writer passes `edx = 1` at `0x1057c40bd`).
2. `h2 = mix32(h1)` (`0x1057c4400`). The mixer reads
   `C1 = u32[0x10777a514] = 0x557BB5D7` and
   `C2 = u32[0x10777a510] = 0x752FAB0B`, computes
   `r14 = (C1 + 0x763A05DD) * C2 = 0xDF3C4CBC`, and selects constants and
   rotation amounts from `r14`'s bits and two SIMD mask tables
   (`0x1069a0d80`, `0x1069a0d90`). For this build the selected path reduces to
   (32-bit wrapping, `rol` = rotate left):

   ```
   a = (C1 + h1) rol 25
   a -= C2
   b = (C2 * a) rol 13
   c = (C1 ^ (C2 - b)) rol 17
   d = (-C1 - C2 + c) rol 23
   e = C2 + (-d)
   h2 = -(((e + C1) rol 3) ^ C2)
   ```

   checked against the image on 200 random inputs.
3. The two `varuint`s are `h2` and `(h2 + 0xF4520FF3) mod 2^32`
   (`0x1057c40d8`; the constant `0x0BADF00D` in `join-security.md` §3.1 is the
   same value seen from the other side: `h2 - 0x0BADF00D ≡ h2 + 0xF4520FF3`).
4. `0x105aa1860` builds a 32-byte buffer from `(A, B) = (h2, h1)` — the builder
   passes `esi = h2`, `edx = h1` at `0x1057c4124`–`0x1057c412a`, so the earlier
   note had the two arguments swapped. For `i = 0..15` write
   `buf[2i] = low8(A)`, `buf[2i+1] = low8(B)`, then `A = (A >> 8) + B`,
   `B = (B << 8) + A` (all 32-bit wrapping); the recurrence is at
   `0x105aa1881`–`0x105aa18a5`.
5. That buffer is the **keystream seed**, not the wire field. `0x105aa1860`
   decodes the String passed in `rdi` — a copy of the global String at
   `0x107ae6000` — and calls `0x102d725cb(data, len, seed, A‖B)`; that routine
   XORs the String's bytes in place with a keyed keystream whose first 32 key
   bytes are the seed. If `len == 0` it returns before touching anything
   (`0x102d725ee`).
6. The global String at `0x107ae6000` is zero-initialised by the static
   initialiser `0x105aa2197` and has no other writer: the only references to
   it in the image are the builder's copy and the initialiser's stores and
   destructor registration. It is therefore empty, and the `crypto_hash` field
   this build writes is an **empty varstring**. The 32-byte seed does not reach
   the wire in this build; it is recorded in §9.2 for future builds.

The first hash is a standard XXH32 and can be verified offline (§9.2). The
mixer and the byte recurrence are now emulated; `h2` is the exact value the
wire carries in both varuints (the second with the offset applied).

## 7. Ordering and acceptance over RtcIo

The RtcIo layer itself has no application handshake (`rtcio-app.md` §1). What a
client sends, in order:

1. a reliable stream whose first 7 bytes are `06 01 <app> <channelId be32>`;
2. for the control channel (`0x6374726c`, "ctrl"), channel-open control
   messages (`rtcio-app.md` §4);
3. game packets in app 4 on data channels `0x00..0x1f`; the classic RakNet
   packets (`0x8A`, `0x90`, …) are the message payload, unchanged.

The join order in the client is `0x90` then `0x8A` (`join-security.md` §3.3;
the `0x90` builder is `0x10583f08a`, the `0x8A` builder `0x1057c3ef4`). The
`0x8A` builder additionally performs the transport-specific peer call described
in §6.2 before appending the packet id; that call is the only `0x8A`-adjacent
action that differs on RtcIo.

What the live edge did in this study: after app-0 and app-4 unidirectional
streams were opened and a 7-byte header plus 6-byte message was sent on each, it
closed the QUIC connection with `CONNECTION_CLOSE(Application(error_code=0,
reason=""))` and sent no `0x93`, `0x81` or `0x97`. That is not evidence about
`0x8A` acceptance; it happened before any game packet could be observed.

Acceptance requirements that are still OPEN:

* whether the 6-byte server unidirectional messages (the server's control
  writes) must be read/acknowledged before a data channel will carry `0x8A`;
* whether app 4 channel 0 must be opened *after* the control channel handshake
  completes;
* whether the security-object vtable `+0x40` pre-call (the RtcIo branch,
  §6.2) corresponds to an app-layer pre-join message that the edge requires.

Experiment: replay the proven transport handshake, open app-0 and app-4 exactly
as the official client's first writes do (capture its first 64-byte messages),
then send `0x8A`; vary only the order (control first vs data first) and the
channel id.

## 8. Rejection surface

`Application(error_code=0, reason="")` is a QUIC application close. QUIC gives
application error codes no universal meaning; the RtcIo client classifies the
reason (`reasonClass`, `reasonCode`, strings at `0x106…`:
`ConnectionClosedNonePoints…`, `ConnectionClosedPerReasonClassEvents`,
`rbxTransportReasonCode`) and, for a transport failure, logs
`[DFLog::NetworkClient] RbxTransport connection closed, falling back to RakNet.
Reason: {}` and retries over RakNet (`0x106d…`), or
`RakNet connection closed, attempted fallback to RbxTransport, but it also
failed` in the other direction. Error code 0 is therefore "closed with no
reason" — neither success nor a named security rejection. The named
`SecurityKeyMismatch`/`SecurityKeyRejected`/`NewSecurityKeyMismatch` strings
belong to the RakNet disconnect enumeration and the RakNet close path
(the `ConnectionError`/`DisconnectErrors` string tables; `SecurityKeyRejected` at `0x106d19b1c` is the
RakNet password-rejected text), not to the RtcIo application close. A silent
application close is consistent with an edge-side policy drop; no diagnostic
byte is sent.

## 9. Test vectors

### 9.1 Synthetic join-ticket decryption

Values are synthetic; they are not from a Roblox session.

```
curve          = P-256 (prime256v1)
client scalar  = 6a3f19f2c1d84b7e5a09c3d2e1f40b8877665544332211ffeeddccbbaa998877
client pub (X‖Y)= 627942347c5049a8c2c0649b909c465ceeee1110794065bada148f87b7f3abba
                  67cb831a242c47f0a4bf3af5c2e25d5d7aea200331f7cca9e1d0c72b55f1c919
server scalar  = 1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff001
ephPubKey(X‖Y) = 4efed899b0f6e9c38fbbb040db51935580957df0a481255a2b0788afccee3e79
                  1a539925516341a28f402c65f0f24b7673b9b9718bd8b95007a86e72f6d51aa0
ECDH secret    = 8a1724f8a010d290682d2757b0affa523a5f2e8cd58a171228b1af04e5f30a44
HKDF key       = 4aff722f3445c73485eccd2dcd4a2afd1611fc5d6e92297fb54268a6ce365067
                 (salt = 32×0x00, info = "ServerFields", L = 32, SHA-256)
nonce          = 000102030405060708090a0b
plaintext      = {"Timestamp":1700000000,"SessionId":"synthetic-session",
                  "UserId":1234,"APIsecurityToken":"synthetic-token"}
ciphertext     = 8dad439b715821feb6d3869e1a7a1c0ea32b33a7a2ab94dec7880bce292db142
                  25535a5b0ae059df0e64742dc08b92102c704c80612cc55c670bd106aea5a102
                  88efbb63e6836a603343130a3028043de88acf34a30d104d09d0cb2e76667039
                  7eaec34ea4c9331d283a50
tag            = 5eb6d05b193b4688178c04ceabaffe42
ciphertext len = 107 (plaintext length)
```

Expected: decrypt succeeds only with the scalar above; any other scalar fails
GCM authentication. AAD is empty. The client builds the public key as
`0x04‖X‖Y` before ECDH.

### 9.2 Ticket hash and crypto-hash vectors

`h1 = XXH32(data, seed=1)`, `h2 = mix32(h1)` (`0x1057c4400`):

| data | `h1` | `h2` | `(h2 + 0xF4520FF3) mod 2^32` |
|---|---|---|---|
| empty | `0x0B2CB792` | `0x18E19A5F` | `0x0D33AA52` |
| `synthetic-ticket-bytes` | `0x727EF769` | `0x98A45A76` | `0x8CF66A69` |
| `join-ticket-test-vector` | `0x5BE07840` | `0x8ACB89B7` | `0x7F1D99AA` |
| `TICKET` | `0x75B26FB7` | `0xF1BF114E` | `0xE6112141` |

Check: `XXH32("", 0) = 0x02CC5D05` (standard reference). The `0x8A` writer uses
seed 1. The 32-byte seed built by `0x105aa1860` from `(A, B) = (h2, h1)` with
the §6.5 recurrence:

```
empty                   5f922c2cc5c53535dadaafaff7f72a2a9b9bcece101023232e2e3636a8a82b2b
synthetic-ticket-bytes  7669c3c35e5e7a7adbdb13132121aeae8787a2a28282747497977f7f54547777
join-ticket-test-vector b740c9c90c0cfbfbf2f2f6f6cfcf5d5d4343a3a3d0d0d4d46b6bf8f83d3db2b2
TICKET                  4eb7c8c8f6f67f7f5b5bc7c7dbdbf4f4040427278383e1e16161d8d85656e9e9
```

The `0x8A` `crypto_hash` varstring is empty for all four rows in this build
(§6.5 step 6); the seeds are the mixer output only.

### 9.3 Ticket parsing vectors

* No `__joinTicket` (or an empty one) → status 1 (NotPresent); an existing
  ticket whose `SerializedClientFields` is empty → status 3 (ParseError).
* Missing `EncryptedServerFields.nonce` → status 3 (ParseError).
* Empty key argument → status 4 (KeyMissing) before any ECDH.
* A 12-byte nonce and a 16-byte tag are mandatory; a 13-byte nonce is a parse
  error, not a decrypt attempt.
* `ephPubKey` of 64 bytes is `X‖Y`; of any other length it is used verbatim as
  an encoded point (33-byte compressed points work).

### 9.4 Constants recorded by this spec

| Name | Value / address |
|---|---|
| HKDF info | `ServerFields` (`0x1069a7c77`, 12 bytes) |
| HKDF salt | 32 × `0x00` (`0x1069a7c90`, length 0x20) |
| `security_key` base | `p85ns4s719soo715rr06p50s11nq32628rq3pp91` (`0x106d48734`, 40 bytes) |
| `security_key` (exact, 58 bytes) | `7038356e…b2e` (§6.4; tail `21 b3be4f40 f7547fc5 fdff6ad2 c2ebb70b 2e`) |
| `security_key` `mix` words | `0xB76A7F4F` (`mix(0xEAFBDF7F)`) and `0x0BD2C540` (`mix(0xFB927EA9)`) |
| `security_key` appended char | `0x2e` (`'.'`) |
| `security_key` extra byte | `0x21` (`'!'`, `0x106b31f6e`) |
| `crypto_hash` wire field | empty varstring (base String `0x107ae6000` is empty) |
| `crypto_hash` seed | `mix32bytes(h2, h1)` per §6.5; not on the wire |
| ticket hash words | `h2`, `(h2 + 0xF4520FF3) mod 2^32`; `mix32` constants `C1 = 0x557BB5D7`, `C2 = 0x752FAB0B`, `r14 = 0xDF3C4CBC` |
| self-check mask | `0xF4520FF3` (complement of `0x0BADF00D`) |
| `0x8A` marker | `0xC001CAFE` |
| ticket-hash seed | 1 |
| `UseRbxTransportClient` flag table | `0x107754830`, default 1 |

## 10. Open questions

Resolved in this revision:

* **Exact `security_key` bytes (Q2).** §6.4 records the 58 bytes; they are a
  build constant and are implemented in `rbx-net`.
* **`0x1057c4400` mixer output (Q3).** §6.5 records the reduced mixer and the
  `h2` vectors; the wire `crypto_hash` is empty in this build.
* **`0x92` nonce (Q7).** The official writer (`0x1057c772e`) sends
  `(random32 << 32) | (random32 ^ 0xB04E784F)` as a zigzag varint, where
  `0xB04E784F = mix(0x0867D029) ^ ((mix(0xEAFBDF7F) & 0xFFFF) | 0xF7B30000)`
  and `mix` is the table mixer at `0x105aa0dc9` (checked by executing the
  function from a relocated image). The implementation sent the place id
  before this revision; it now sends a fresh random word in the official
  shape. A live run with the corrected nonce still receives code `257`
  (BadHash) after the edge's 520/74-byte app packets, so the nonce is not the
  rejection trigger (`rtcio-app.md` §8.8).

Still open:

1. **Client scalar provenance (Q1).** §5.4 E1–E4, §5.7, §5.8. §5.5 rules out
   derivation from the join response, and §5.7 rules out the join body and the
   TCP/TLS client-certificate channel; the only P-256 keygen is the RtcIo
   WebTransport certificate, which is not installed in the ticket settings.
   The 930-recipe sweep (including the nested `RandomSeed2` and the session
   cookie) still fails the tag. The scalar is therefore issuer-provisioned
   account material or generated and registered through a channel outside our
   captures; either way a from-scratch client without that material cannot
   open the envelope. The envelope pipeline is implemented and tested
   (`rbx-net::roblox::join_ticket`), and the player accepts a caller-supplied
   scalar via `--join-ticket-key-file`; the provisioning channel is still the
   open item. §5.8 closes the `ClientPublicKeyData` lead as a negative (the
   template consumes server keys; body/header/query publication is ignored by
   the join service) and re-tests the curve: 21/21 live `ephPubKey` values are
   64-byte P-256 points.
2. **RtcIo acceptance ordering (Q4).** §7: whether the server's control
   messages, channel ids, or the security-object `+0x40` pre-call are
   prerequisites.
3. **Whether the RCC validates `security_key`/`crypto_hash` on RtcIo (Q5).** The
   body is plaintext on that path; the pinned build sends the derived
   `security_key` and an empty `crypto_hash`. **Measured 2026-12-12:** the live
   probe sent `0x90`, `0x92`, `0x8A` and `0x8F` with the exact 58-byte key and
   the derived hash pair (and, in a second run, the join script's
   `Platform`/`ProductName` values), then received
   `CONNECTION_CLOSE(Application(error_code=0, reason=""))` with no `0x93`,
   `0x81` or `0x97`. The key/hash bytes alone therefore do not explain the
   close; the remaining candidates are the Q1 session material and fields
   outside §6.4–6.5.
4. **Signature key source (Q6).** The verifier key (`+0x10a8`, base64 64-byte
   P-256) is not any KeyRing application examined; likely issued per join. Same
   experiments as Q1 apply to the settings object.

## 11. Evidence index

| Fact | Evidence |
|---|---|
| Join ticket schema and sizes | live join responses; extractor `0x10583b7dc`; Android `0x6163436` |
| Five-field extractor layout | `0x10583b7dc` (slots at +0, +0x18, +0x30, +0x48, +0x60; success at +0x78) |
| P-256 reconstruction | `0x105a5f75f` (`group`/`prime256v1`/`pub`, `0x04` prefix at 64 B); `0x105a5e7bb` (`priv`, 32 B) |
| HKDF and AES-GCM | `0x105a5ed0e`–`0x105a5ee3a`; `0x10218a3f0` (`aesni_gcm_init_key`); `0x1021952e0` (`EVP_CIPHER_CTX_new`) |
| Nonce/tag/scalar length checks | `0x105a5e72f`–`0x105a5e74e` |
| Plaintext parser and merge | `0x10583d18d`, `0x10583e877` |
| Status/telemetry mapping | `0x10583f08a`; table `0x10764af08` |
| Timestamp check | `0x10583e73e`; flag `0x106d215cb`, tolerance `0x1077733e0` |
| Signature verify | `0x105a5f58c`; key arg from `[settings+0x10a8]` |
| Client scalar argument and call chain | desktop `0x10598e64e`/`0x10583f08a`; Android `0x6285995`/`0x6163436`; settings field `+0x1090` |
| KeyRing consumers | `0x102ba22b6` (four RakNet apps), `0x102ba28a6` (two RbxTransport apps) |
| RtcIo body-seal guard | `0x1057c3e86`, `0x1057c41c9`–`0x1057c41f4` |
| Transport pre-call | RtcIo `0x1057c3f2b`–`0x1057c3f50` (security vtable +0x40); RakNet `0x1057c3f6c`–`0x1057c3fa1` (peer vtable +0x2d8, 0x1000, `+0x1e0`/`+0x1f0`) |
| RakNet body key | `0x1057c4188`–`0x1057c41c4` (`%d%d%d%d`, resize 16); constants `0x10777a510/514/518`, `0x1069aab4c` |
| `security_key` builder | `0x105aa12dc`; literal `0x106d48734`; byte `0x106b31f6e`; mixer `0x105aa0dc9` invoked on `0xEAFBDF7F`/`0xFB927EA9`; exact value §6.4 |
| Ticket hash pair | XXH32 `0x1031edf13` seed 1; `mix32` `0x1057c4400` (`C1`/`C2`/`r14` above); varuints at `0x1057c40d6`/`0x1057c40e0`; vectors §9.2 |
| `crypto_hash` | mixer seed `0x105aa1860` (args `esi = h2`, `edx = h1`); in-place keystream `0x102d725cb`; base String `0x107ae6000` empty via `0x105aa2197`; early return `0x102d725ee`; field empty |
| Mixer verification | `0x105aa0dc9` and `0x1057c4400` executed natively from a relocated image; `mix32` checked on 200 random inputs; XXH32 checked on the §9.2 vectors |
| Scalar provenance (negative) | §5.5: no key-sized private field in `joinScript`/`SerializedClientFields`; `RandomSeed1` presence-only (`0x1058afb2c`); Game Join body field list (`0x105568202`/`0x10556c800`); `ClientPublicKeyData` template `0x1069a3a92` and parser `0x1058ace40`/`0x102569066`; two-String setter `0x105977704`; WebTransport P-256 keygen `0x1031a33c6`/`0x1030f956f` |
| `0x92` nonce build word | writer `0x1057c772e`, random generator `0x102e1aa90`, constant `0x105aa0fbf` over mixer `0x105aa0dc9`; value `0xB04E784F` (executed from the relocated image); §10 Q7 |
| `RandomSeed2` | nested in the join script's `SessionId` JSON, 64-byte base64; §5.7 |
| Join publication negative | Game Join body `0x105568202`/`0x10556c800`; no TLS client-certificate request on `gamejoin.roblox.com:443`; only P-256 keygen `0x1030f94c2`/`0x1031a33c6` (RtcIo WebTransport); §5.7 |
| Close/fallback strings | `0x106d…` cluster (`ConnectionClosed*`, `rbxTransportReasonCode`, RakNet fallback log) |
| Android cross-check | same decrypt shape: `0x63336bf` (checks), `0x6333d0a` (HKDF), `0x6333e93` (derive), `0x6333f06` (AES-GCM), `0x6333fed` (plaintext); the 40-byte `security_key` literal is absent from the 2.748.0.1527 image, so only the desktop value is recorded |

### 5.6 Embedded-key hypothesis tested (negative, 2026-12-12)

If the ticket scalar were a build constant it would be a shared client key and
would open every join's `EncryptedServerFields`. Tested exhaustively against a
live tag (ECDH P-256 → HKDF-SHA256 `ServerFields` → AES-256-GCM):

| Source | Candidates tested | Result |
|---|---|---|
| Desktop `RobloxPlayer` (Mach-O x86_64, 127.8 MB) | 9,398 text-encoded 32-byte values (43/44-char base64, 64-char hex) + all 131,041 raw 32-byte windows in the 64 KiB around the single `EncryptedServerFields` string | 0 open the tag |
| Android `libroblox.so` (2.748.0.1527) | 30,837 base64/hex 32-byte values; PEM/DER EC private keys absent (`BEGIN EC PRIVATE KEY` = 0, SEC1 `30 77 02 01 01 04 20` = 0); `prime256v1` appears once, only as a libcrypto curve name | 0 |
| Sober data directory | every base64 32-byte value in 43 small files (4.3 MiB) as an X25519 private key whose public is the join's `RakNetEarlyPublicKey` | 0 |

Conclusions (HIGH for the tested forms): the scalar is **not** a plain embedded
constant in either client, not a DER/PEM key, and not stored beside the
`EncryptedServerFields` parser. It is either derived at runtime by code, or
generated per run and published through a channel none of our captures show.
The `ClientPublicKeyData` in the join response is a stable account value
(`creationTime` 2022, identical across fresh joins) and is an X25519 KeyRing,
not the P-256 scalar. Sending P-256 public keys in `rbxTransportEphemeralEarlyPubKey`,
`raknetClientPublicKeyData`, `clientPublicKeyData` or `ephemeralEarlyPublicKey`
(64-byte raw, 65-byte `0x04` form) does not make the server encrypt to our key
(8 joins, all status 2, none decryptable).

### 5.7 Join-request publication check, `RandomSeed2`, and the implemented envelope (2026-12-13)

This revision closes the remaining *publication* questions in §5.5 and adds a
KDF source that the earlier scans missed. The scalar itself is still not
recovered; the section records exactly why.

**The Game Join request carries no P-256 point (HIGH for the checked paths).**

* The standard body builder's field set is unchanged (§5.2 and the fresh live
  responses): `placeId`, `gameJoinAttemptId`, `browserTrackerId`,
  `joinOrigin`, `eventId`, `gamerTag`, `isoContext`, `gameIdToExclude`,
  `partyId`, `squadId`, `dataModelRecording`, `networkDatareport`,
  `popUdpProbeReport`, `forcedPop`, plus the teleport/party variants. No field
  is a key, point or certificate.
* The join service does **not** request a TLS client certificate. A TLS 1.3
  probe against `gamejoin.roblox.com:443` with a self-signed P-256 client
  certificate reported `No client certificate CA names sent`; the server sent
  no `CertificateRequest`, so the connection cannot carry a client point to
  the join service. A Game Join response fetched with that certificate in the
  client keystore returned status 2, and its fresh `EncryptedServerFields` did
  not open with the certificate key (`InvalidTag`). HTTP/2/TCP mTLS is
  therefore ruled out; HTTP/3 client certificates are not exercised by this
  build's join path and would still have to be requested by the service.
* The only P-256 key-generation path in the desktop image is the RtcIo
  WebTransport certificate generator: `0x1031a33c6`
  (`EVP_PKEY_Q_keygen(NULL, NULL, "EC", "prime256v1")`) called from
  `0x1030f956f` inside `0x1030f94c2`, with the subject literal
  `Roblox RtcIo WebTransport` (`0x106b7e1ec`) and the certificate
  validity/rotation JSON (`0x106b7e0c0`). Its output struct is installed in
  the transport configuration (`0x1030f9123`/`0x1030f9e98`), not in the
  `Network::Server` ticket settings.
* The ticket settings setter `0x105977704` remains dead in this image: no
  direct call, no RIP-relative or data-pointer reference to its address, and
  no vtable slot contains it. The pair at `[server+0x1090]`/`[server+0x10a8]`
  is therefore filled through the object's description/configuration path,
  which is not a join-script field parser and is not reached from the Game
  Join body.

**`RandomSeed2` is a new, previously missed server value (HIGH).** The join
script's top-level `SessionId` is not a UUID; it is a JSON document of about
1.1 KB. Its `RandomSeed2` member is 64 bytes of standard base64 (88 chars).
Earlier base64 sweeps over the join script did not recurse into `SessionId` and
so missed it. A fresh join therefore exposes two 64-byte seeds (`RandomSeed1`
top-level and `RandomSeed2` nested) that are legitimate inputs both sides
hold.

**The KDF sweep still fails (HIGH for the tested forms).** Using a fresh live
join, 930 distinct 32-byte candidates were tested as the P-256 scalar against
the same `EncryptedServerFields` tag with the §4 pipeline:
raw first/last halves, XOR of halves, SHA-256, SHA-512 halves, HMAC-SHA256
with 17 labels, HKDF-SHA256 with zero/seed salts and those labels, and
pairwise mixes of `RandomSeed1`/`RandomSeed2` (XOR, `SHA-256(r1‖r2)`, both HMAC
directions, both HKDF salt directions). Bases included `RandomSeed1`,
`RandomSeed2`, the whole `SessionId` document, its inner UUID, `ClientTicket`,
`SerializedClientFields`, `APIsecurityToken`, `ClientPublicKeyData`,
`EphemeralEarlyPubKey`, `NetStackConfig`, `TokenValue`, `NetStackTokenValue`
and the session cookie. None opened the tag. This extends §5.4's 77-recipe
sweep; the scalar is not a simple KDF over the values the client legitimately
receives.

**What the source must be.** The two remaining shapes are (a) issuer-
provisioned per-account material delivered outside the join response (the
launcher/KeyRing/config channel) and (b) a client-generated key registered
with the service in a request that is not the standard body and not covered by
our captures. The static negative in §5.5/§5.6 and the publication negative
above leave no third shape. A from-scratch client that does not possess the
account's material cannot open the envelope; that is a key-provisioning
blocker, not a framing or algorithm bug.

**Implemented seam.** `rbx-net::roblox::join_ticket` now implements the whole
envelope: P-256 ECDH, HKDF-SHA256 with salt `32×0x00` and info
`ServerFields`, and AES-256-GCM with no AAD. It is tested against the §9.1
synthetic vector (64-byte and 65-byte server points, wrong scalar, wrong
lengths) and exposes `public_point_for_scalar` for a client that generates its
own pair. `player` parses the envelope, merges the plaintext fields into
`PlaceJoin` (`SessionId`, `UserId`, `APIsecurityToken`, identity/profile) and
into the `0x90` document, and lets the `0x8A` use the server-supplied session
id; the scalar is supplied only through `--join-ticket-key-file` (base64 or
hex, held in memory) until the provisioning channel above is identified.

### 5.8 `ClientPublicKeyData` publication channel falsified; live publish test (2026-12-13)

This revision answers §5.4's E1/E4 directly: the `ClientPublicKeyData`
template is a **consumer of server-supplied keys**, not a client key
publication channel, and a self-generated key sent in the Game Join request is
not echoed.

**Who fills the template (HIGH).** The RakNet template `0x1069a3a90` is
formatted at `0x1058acf32` inside `RBX::PlayerConfigurer::configure`
(`0x1058ac470`). The `%s` argument is not generated there: the function first
reads the map entry named by the string at `0x106d28781`
(`EphemeralEarlyPubKey`) through the config getter `0x10475a276`, copies it,
and formats it into the template; the resulting document is parsed at
`0x102569066` into the configuration object passed as the fifth argument and
logged under the `DFLog::KeyRing` category (the format string
`KeyRingClient%s` at `0x106d28796`). The official client's own log shows the
pair of documents as `[DFLog::KeyRing] Parsed config created at: 11:59
4/1/2024.` / `11:59 8/18/2025.` — the two template `creationTime` constants
(`0x1069a3a90`, `0x1069a3b30`). The RbxTransport template `0x1069a3b30` is
formatted at `0x1058ad1e4` from `NetStackConfig.ephemeralEarlyPublicKey`. Both
inputs are join-script/server values; neither template is formatted from a
locally generated key, and the parsed documents become *peer* KeyRing entries
for the RakNet/OCR2 and RtcIo handshakes.

**The Game Join request carries no key (HIGH).** The body builder
`0x105568202` writes only `placeId`, `gameJoinAttemptId`, `joinOrigin`,
`eventId`, `gamerTag`, `browserTrackerId`, `isoContext` and
`gameIdToExclude` (plus the teleport/party variants), and the wrapper chain at
`0x10556c800` appends no key field, header or query parameter: a
RIP-relative string inventory of the whole wrapper (`0x10556c800`–`0x105571800`)
finds no key name, and neither template address nor the
`ClientPublicKeyData` literal (`0x1069a7e70`) is referenced anywhere in the
join request path. The literals are referenced only by the PlayerConfigurer
consumer (`0x1058acf32`, `0x1058ace46`) and by the ticket/KeyRing readers
(`0x105a607dc`, `0x105a608d0`, `0x10583c80e`, `0x105ba40b0`).

**Live falsification (HIGH).** Across five captured joins
(2026-12-12/13) and sixteen fresh probe joins:

* `joinScript.ClientPublicKeyData` is byte-identical every time:
  `creationTime` `11:55 12/6/2022`, one `RakNetEarlyPublicKey` version
  `id=5`, value 44 base64 chars (32 bytes), value fingerprint `d3c55b11`.
  It is an account/deployment value, not a per-join one.
* `joinScript.EphemeralEarlyPubKey` changes on **every** join (44
  percent-encoded base64 chars, 32 bytes), i.e. the per-join key is generated
  by the service, not supplied by the client.

**Publish test (HIGH for the tested channels).** A fresh P-256 key pair was
generated per request, its public point rendered into the `0x1069a3a90`
template shape, and offered to the join service in four ordinary channels:
body field `ClientPublicKeyData` (P-256 64-byte `X‖Y` and X25519 32-byte
values), body field `clientPublicKeyData`, request header
`ClientPublicKeyData`, and query parameter `?clientPublicKeyData=`. Every
request returned `status=2` with the unchanged account document (`creationTime`
`11:55 12/6/2022`, value fingerprint `d3c55b11`); the offered document's
fingerprint never appeared and `EphemeralEarlyPubKey` remained a fresh server
value. The service ignores all four channels.

**Curve re-test (HIGH).** The earlier "on-curve for P-256" check used one
sample; a random 64-byte value satisfies the curve equation with probability
≈1/2, so that was not decisive. Twenty-one live `ephPubKey` samples (5
captures + 16 fresh joins) are **all** exactly 64 bytes and satisfy the P-256
curve equation (`rbx-net::roblox::join_ticket::is_p256_point`); under the
random-64-byte null that is p ≈ 2⁻²¹. Neither 32-byte half equals
`EphemeralEarlyPubKey`, `NetStackConfig.pubKey` or the account key, so the
value is a single P-256 point, not two concatenated X25519 keys. An X25519
key is 32 bytes and cannot occupy this 64-byte field. The decrypt path's
`prime256v1` is therefore the right curve; an X25519 implementation is not
needed and is not added. (Which curve *opens the tag* still cannot be tested
directly: that requires the client scalar, which §5.7 shows is not available.)

**Consequence.** The join ticket's client scalar is not published through
`ClientPublicKeyData`; the template lead is closed as a negative. The
remaining shape is issuer-provisioned account material (the scalar and the
`+0x10a8` verification key arrive through a configuration path that the Game
Join request and response do not carry). A from-scratch client that does not
possess that material cannot open `EncryptedServerFields`; the envelope
implementation and the `--join-ticket-key-file` seam remain the interop path.

**Probe.** `crates/player/examples/join_matrix.rs` now exposes
`--publish-key x25519|p256`, `--publish-field`, `--publish-header`,
`--publish-query` and prints the returned document's `creationTime`, version
ids and value fingerprint (`ours`/`other`), so the negative can be re-run
without a rebuild.
