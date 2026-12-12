# Authentication tickets and the place join credential

> **Status: target spec.** This is the authentication boundary for the live
> join path. `docs/spec/net-transport-roblox.md` owns the wire that carries
> the ticket and `docs/spec/net-application-roblox.md` owns the application
> payload around it; this document owns how a caller-supplied web session
> credential becomes the **place ticket** that rides in `0x8A`, what identity
> fields may be derived from it, and the privacy rules around both.
>
> The document is a black-box specification. It contains no decompiled or
> disassembled code, no pseudocode derived from client binaries, and no source
> copied from an existing implementation. Sources are public API references,
> archived public API documentation, published client-log captures and
> community write-ups. Every endpoint shape and field is labelled with a
> confidence; disagreements stay visible as candidates.

## 1. Scope

This spec covers:

- the caller-supplied **web session credential** (the `.ROBLOSECURITY`
  cookie) as the only authentication input;
- the **account authentication ticket** request against
  `auth.roblox.com`, including the client-assertion body, the CSRF exchange,
  the response header and its error statuses;
- the **place ticket** request against the Game Join API and, as a legacy
  alternative, the `PlaceLauncher.ashx` → `Join.ashx` launch flow;
- the place ticket's opaque form, size bounds, freshness, expiry and refresh
  policy;
- the typed error model for unauthenticated, forbidden, rate-limited,
  malformed and place-refusal results;
- how the place ticket is carried in the `0x8A` join handshake, cross-
  referenced to `docs/spec/net-transport-roblox.md` sections 8.3, 8.9 and
  8.10 and `docs/spec/net-application-roblox.md` sections 5.2.1 and 5.2.2;
- which join-data fields are derived from the authenticated join response,
  and what a server may echo back or replicate;
- privacy and storage: no cookie or ticket in logs, files, caches, URLs,
  arguments, error text, join data or replicated properties;
- a testable boundary: a `TicketProvider` trait, a live implementation with
  an injectable HTTP exchange, and fake implementations, so no test opens a
  socket.

Out of scope:

- **password entry, account creation, sign-up, login, two-step
  verification, CAPTCHA/anti-bot challenges or any bypass of them.** The
  caller already holds a valid cookie. If it is rejected, the correct result
  is a typed `Unauthenticated` failure, not a login form and not an attempt
  to obtain a new cookie;
- **cookie issuance or refresh.** rustblox never logs in, never creates an
  account and never calls a login or sign-up endpoint;
- **ticket redemption for direct joins and the ticket commands.**
  `POST /v1/authentication-ticket/redeem` converts an authentication ticket
  into a web session cookie. The `auth-ticket` and `join` commands never call
  it. The launcher path (`docs/spec/launcher.md`) redeems one `roblox-player:`
  URI ticket, once, in memory, for that run only (owner decision, 2026-12-12);
  the session it returns is never written, logged or reused;
- **ticket validation.** A Roblox-issued place ticket can only be validated
  by Roblox's own services. rustblox treats it as opaque bytes. A rustblox
  server may accept, reject or compare it under local policy; it never parses
  a signature, never derives a key and never contacts Roblox;
- **ticket issuance on the server side.** The `0x9B` Luau challenge, the
  ticket-hash algorithm and the live `0x8A` sealing key belong to the
  application/transport profiles, not here;
- **live-service transport infrastructure.** RUPP edge framing, TLS
  fingerprinting, anti-cheat and bot detection are out of scope. rustblox
  does not evade them;
- **asset fetching and private web APIs.** Those are owned by
  `docs/spec/assets.md` and the individual service specs.

### 1.1 Compatibility boundary

The rest of the project is offline by default. The transport spec's
section 1.1 boundary still applies to a build that does not opt in: no
ticket acquisition, no authentication against Roblox and no live-service
connection. That section names a separate authentication spec as the owner
of ticket acquisition; this document is that spec. It defines the **opt-in
live provider**: the player enables it, supplies a cookie it already has,
and accepts that the provider performs exactly the requests described here
and no others.

The boundary is the `TicketProvider` trait of section 10. The join pipeline
sees `PlaceTicket` bytes only. It cannot see the cookie, cannot ask the
provider to log in, and cannot make the provider retry a rejected credential.
Tests use the fake provider and never touch the network.

A live provider is not a licence to defeat a control. When the service
answers with a challenge, a CAPTCHA, a 403, a 429 or an invalid-session
status, rustblox reports it and stops. It does not solve the `0x9B` challenge,
forge a client assertion, spoof a browser fingerprint, rotate proxies to
avoid a rate limit or attempt a login.

## 2. Sources and confidence

### 2.1 Source table

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | [Archived Game Join v1 API reference, `gamejoin.roblox.com/docs/json/v1`](https://web.archive.org/web/20240823183644id_/https://gamejoin.roblox.com/docs/json/v1) (Wayback snapshot 2024-08-23) | Endpoint paths, request models, response model including `joinScript`, `status == 2` semantics, `400`/`429` error codes |
| S2 | [Game Join v1 reference, RoZod](https://rozod.alrovi.com/reference/classic/gamejoinv-1/) (mirror of the current web API reference) | Current `joinScript` field names, including `ClientTicket`, `SessionId`, `RandomSeed1`, `PepperId`, `TokenGenAlgorithm`, `ServerConnections` |
| S3 | [Archived Auth v1 API reference, `auth.roblox.com/docs/json/v1`](https://web.archive.org/web/20230409134549id_/https://auth.roblox.com/docs/json/v1) (Wayback snapshot 2023-04-09) | Shape of the official Auth v1 document, error-code style; confirms the ticket routes are not on the public list |
| S4 | [Public mirror of the Auth API v1 internal documentation](https://github.com/NoTwistedHere/Roblox-Apis/blob/main/Documentations/auth.roblox.com.md) | `/v1/authentication-ticket` and `/v1/authentication-ticket/redeem` descriptions, one-time-use wording, required `RBXAuthenticationNegotiation` header, `400`/`401`/`403` codes |
| S5 | [KillianM00/roblox-multi-instance README](https://github.com/KillianM00/roblox-multi-instance) | The two-step CSRF dance, `X-CSRF-TOKEN` plus `RBXAuthenticationNegotiation: 1`, `rbx-authentication-ticket` response header, "short-lived ticket" wording |
| S6 | [sleaze5/RobloxAccountManager PR #57](https://github.com/sleaze5/RobloxAccountManager/pull/57) | Current website flow: `GET /v1/client-assertion`, body `{"clientAssertion":"..."}`, `www.roblox.com/Game/PlaceLauncher.ashx`, old `assetgame` host now 404 |
| S7 | [ethanstoner/Roblox-Account-Manager issue #8](https://github.com/ethanstoner/Roblox-Account-Manager/issues/8) | 401 returned before the CSRF check when no cookie is sent; client-assertion body |
| S8 | [DevForum: "Unable to join created game, but able to join others"](https://devforum.roblox.com/t/unable-to-join-created-game-but-able-to-join-others/560321) (public client log) | Real `PlaceLauncher.ashx` request and response, `status` 0 versus 2, `joinScriptUrl` with `ticketVersion=2&ticket=...&sig=...`, the Join.ashx step |
| S9 | [Public 2016 `join.ashx` capture](https://github.com/outrunning/rblx-scripts/blob/master/2016/join.ashx) | Observed `ClientTicket` field and its `date;base64;base64` shape and length in a signed join script |
| S10 | [rororo-mac `docs/spec.md`](https://github.com/estevanhernandez-stack-ed/rororo-mac/blob/main/docs/spec.md) | Independent summary of the CSRF dance and the `RBX-Authentication-Ticket` header |
| S11 | [DevForum: "Restrict roblox authentication tickets functionality"](https://devforum.roblox.com/t/restrict-roblox-authentication-tickets-functionality-make-it-safer-by-comparing-user-ips/783546) | Auth ticket is one-time and is exchanged for a `.ROBLOSECURITY` cookie; reuse after exchange is not possible |
| S12 | [Boblox-main client-stack write-up](https://github.com/thetoaster97/Boblox-main) (`README.md`, `FINDINGS.md`), used as source S15 in `net-transport-roblox.md` | 2025-2026 observation that a live ticket looks like `ts;b64;b64;b64;17` and that `0x8A` is about 1.7 KiB |
| S13 | [`docs/spec/net-transport-roblox.md`](net-transport-roblox.md) | `0x8A` field order, ticket cap, encryption caveat, server rejection paths |
| S14 | [`docs/spec/net-application-roblox.md`](net-application-roblox.md) | `0x8A` plaintext fields, join-data candidate keys, `Player` identity mapping |
| S15 | [Roblox Creator Hub: client-server](https://create.roblox.com/docs/projects/client-server) | Server-authoritative identity and replication; the client is not the source of truth |

No live Roblox service was contacted while writing this document and no local
Roblox client was executed. S1 and S3 are archived official API documents;
S4 is a community mirror of an internal document; S8 and S9 are published
captures; S12 is a community wire write-up. Current applicability is labelled
per claim, not assumed from the archive date.

### 2.2 Confidence labels

| Label | Meaning |
|:-----:|:--------|
| **HIGH** | Two independent public sources agree, or an official Roblox API document plus an independent observation agrees. |
| **MED** | One official document, or one community write-up consistent with the rest of the flow; a detail may have drifted between client versions. |
| **LOW** | A single observation or an incomplete write-up; the field or endpoint may be version-specific. |
| **INF** | Inference from the stated rules, not directly observed. Written as `[INFERENCE]` in prose. |
| **OPEN** | Unknown. Candidates are listed in section 12. |

A layout marked MED is safe to implement defensively (validate lengths, fail
closed), but byte-exact interoperability must be rechecked against the peer
version it targets. A LOW claim is a lead to verify, not a contract.

## 3. Terms and artifacts

"Ticket" is overloaded in Roblox's stack. This spec uses qualified names.

| Term | What it is | Where it appears | Is it secret? |
|:-----|:-----------|:-----------------|:--------------|
| **Session credential** | The caller's web session cookie, `.ROBLOSECURITY` | Input to this spec only | **Yes.** Cookie-equivalent; never log, store or display |
| **CSRF token** | Anti-forgery token returned in an `x-csrf-token` response header | Request header `X-CSRF-TOKEN` | **Yes.** Session-bound; memory only |
| **Client assertion** | Opaque string returned by `GET /v1/client-assertion`, sent as the ticket request body | Ticket request JSON | **Yes.** Short-lived; memory only |
| **Auth ticket** | Account-level, one-time ticket returned in the `rbx-authentication-ticket` response header | Optional launcher flow | **Yes.** One-time and cookie-equivalent when redeemable |
| **Launch ticket** | URL-encoded JSON in the `ticket=` query parameter of a legacy `Join.ashx` URL | Legacy launcher only | **Identity-bearing.** Redact the whole URL |
| **Place ticket** | The `ClientTicket` string from the join script/join response | `0x8A client_ticket` | **Yes.** Single-join credential; memory only |
| **Join ticket** | The server-supplied `__joinTicket` object inside the `0x90` JSON | `0x90` | Opaque session material; not this provider's output |
| **Session id** | Join/session identifier in the join response and `0x8A` | `0x8A session_id`, `0x90` JSON | Sensitive; do not log |

Only the **place ticket** is carried in `0x8A`. The auth ticket, the launch
ticket and the join ticket are different artifacts and MUST NOT be
substituted for it (section 7.2).

## 4. Ticket acquisition

### 4.1 Common HTTP rules

All acquisition requests obey these rules regardless of endpoint.

| Rule | Value | Confidence |
|:-----|:------|:-----------|
| Scheme | `https` only; no plaintext, no downgrade | HIGH |
| Credential header | `Cookie: .ROBLOSECURITY=<value>`; no `Authorization`, no bearer token, no other cookie | HIGH |
| Hosts | Exact allowlist: `auth.roblox.com`, `gamejoin.roblox.com`, `www.roblox.com`, `assetgame.roblox.com` (legacy join scripts only) | MED |
| Redirects | At most 3. Only `307`/`308` with the same method, only to an absolute `https` URL on the allowlist. Never forward `Cookie`, `X-CSRF-TOKEN` or the request body to a host outside the allowlist | MED `[INFERENCE]` |
| User-Agent | `rustblox/<version> (+<project URL>)`; the live service may or may not accept a non-Roblox agent (Q8) | HIGH for our header, OPEN for acceptance |
| Accept | `application/json` for JSON endpoints | HIGH |
| JSON bodies | `Content-Type: application/json`; UTF-8; no form encoding | MED |
| Origin / Referer | `Origin: https://www.roblox.com` and `Referer: https://www.roblox.com/` on the browser-shaped auth-ticket route and on Game Join POSTs; configurable if the service rejects them (Q2) | LOW |
| Timeouts | Connect 10 s, whole exchange 30 s | Rustblox policy |
| Body caps | JSON 1 MiB; join script 4 MiB; reject before allocating the buffer | Rustblox policy |
| Cookies from responses | Ignore `Set-Cookie`. The provider never replaces or persists the caller's credential. The launcher redemption path is the one exception: it reads the single `.ROBLOSECURITY` cookie from the redeem response into memory for that run and never stores it (section 4.3.2) | HIGH |
| Proxies | No authenticated proxy support; proxy credentials are not part of this spec | Rustblox policy |

A response body is never logged. A response URL is never logged with its
query string: the legacy `ticket=`/`sig=` parameters and any future token
parameters are redacted by the shared URL sanitiser of section 9.2.

### 4.2 CSRF handling

Roblox's web API protects state-changing requests with a CSRF token. The
observed exchange is:

1. The first `POST` without a token receives `403` with an `x-csrf-token`
   response header. This is **not** an authentication failure.
2. The same request is repeated with `X-CSRF-TOKEN: <value>`.
3. The token is cached in memory per origin and credential, and reused for
   later requests until it is rejected.

| Rule | Value | Confidence |
|:-----|:------|:-----------|
| Token header (request) | `X-CSRF-TOKEN` | HIGH |
| Token header (response) | `x-csrf-token`; header names are case-insensitive | HIGH |
| First response | `403`; body commonly carries code `0`, "Token Validation Failed" | HIGH |
| Retry count | Exactly one retry per request with a newly supplied token | Rustblox policy |
| Cache scope | Per origin and per credential; never shared across credentials, hosts or processes | `[INFERENCE]` |
| Cache lifetime | In memory with the credential; cleared when the credential is dropped or replaced | Rustblox policy |
| Token cap | 4 KiB; reject a larger header before storing | Rustblox policy |
| Logging | Token value never logged; header dumps are forbidden | HIGH |

Order of interpretation matters. A `403` can mean four different things:

1. a CSRF challenge, recognisable by an `x-csrf-token` response header;
2. a missing custom Roblox header (`400` code `1` on the ticket route);
3. a forbidden origin or invalid user on Game Join (`403` codes `1`/`2`);
4. a place/permission refusal, which may instead be a `200` response with a
   non-joining status (section 6.2).

A `401` means the cookie is missing, invalid, expired or revoked. The
provider MUST NOT send a CSRF probe after a `401`, because the route rejects
authentication before the CSRF check (S7).

```text
POST /v1/authentication-ticket
no token                       -> 403 + x-csrf-token      (challenge)
retry with X-CSRF-TOKEN        -> 200 + rbx-authentication-ticket
retry again with a bad token   -> 403 body code 0          (terminal)
no cookie                      -> 401                       (terminal)
```

### 4.3 Account authentication ticket (optional stage)

The account ticket is not needed for a direct place join with a cookie, and
it is never carried in `0x8A`. It exists for launch compatibility: a
`roblox-player:` launch URI carries `gameinfo:<ticket>`, and the stock client
redeems it. A caller that only wants a place ticket can skip this stage
entirely and save a request.

#### 4.3.1 Endpoint

| Property | Value | Confidence |
|:---------|:------|:-----------|
| Method and path | `POST https://auth.roblox.com/v1/authentication-ticket` (trailing slash accepted) | MED |
| Authentication | `.ROBLOSECURITY` cookie | HIGH |
| Custom header | `RBXAuthenticationNegotiation: 1` | MED |
| CSRF | `X-CSRF-TOKEN`, fetched as in 4.2 | HIGH |
| Query fields | None | MED |
| Request body | `{"clientAssertion":"<opaque>"}`; older clients send no body or an empty object | LOW |
| Success status | `200` | MED |
| Ticket location | Response header `rbx-authentication-ticket` | HIGH |
| Response body | Empty or an empty JSON object; the ticket is not read from the body | LOW |
| Ticket form | Opaque ASCII header value; do not parse, split or decode | MED |
| Ticket size | Cap 16 KiB; reject a larger header value | Rustblox policy |
| Lifetime | One-time use; exact TTL OPEN (Q1) | HIGH for one-time, OPEN for TTL |

The client assertion is obtained first:

```http
GET /v1/client-assertion HTTP/1.1
Host: auth.roblox.com
Cookie: .ROBLOSECURITY=<redacted>
Accept: application/json
User-Agent: rustblox/0.1.0 (+https://github.com/freegamerskids/rustblox)
```

```http
HTTP/1.1 200 OK
Content-Type: application/json

{"clientAssertion":"<redacted>"}
```

The assertion is optional in the sense that a failed assertion request does
not by itself abort the ticket request: the current website logs a warning
and posts the ticket request without it (S6). rustblox treats an assertion
failure as a downgrade to the legacy body, not as an authentication failure.
The assertion is never logged, never stored and never reused across ticket
requests.

The ticket request:

```http
POST /v1/authentication-ticket HTTP/1.1
Host: auth.roblox.com
Cookie: .ROBLOSECURITY=<redacted>
X-CSRF-TOKEN: <redacted>
RBXAuthenticationNegotiation: 1
Content-Type: application/json
Origin: https://www.roblox.com
Referer: https://www.roblox.com/
Accept: application/json
User-Agent: rustblox/0.1.0 (+https://github.com/freegamerskids/rustblox)

{"clientAssertion":"<redacted>"}
```

```http
HTTP/1.1 200 OK
rbx-authentication-ticket: <redacted, opaque>

```

The response may carry an empty body. A `200` without the header is a
malformed response and is terminal; the provider does not retry hoping for a
different header.

#### 4.3.2 What the account ticket is used for

- Handed to a launcher URI as an opaque `gameinfo:` value, or kept in memory
  for a launch action.
- Never written to disk, never put in `0x8A`, never put in `0x90` join data
  and never sent to the game server.
- Consumed once. After a redeem or a launch it is dead; rustblox does not
  cache it for a second launch.
- Redeemed only by the launcher path. A `roblox-player:` URI's `gameinfo`
  ticket is exchanged once at
  `POST https://auth.roblox.com/v1/authentication-ticket/redeem` for an
  in-memory session cookie, which acquires that run's place ticket and is
  zeroized on drop. The request carries `RBXAuthenticationNegotiation: 1`,
  the CSRF challenge/retry of section 4.2, `Content-Type: application/json`
  and `{"authenticationTicket":"<ticket>"}`; the response's
  `.ROBLOSECURITY` cookie is read from `Set-Cookie` and never persisted.
  `docs/spec/launcher.md` owns the mapping, the user agent and the failure
  classes. The `auth-ticket` and `join` commands never redeem.

### 4.4 Place ticket through the Game Join API (primary)

The place ticket is issued by the join service after it has authenticated
the cookie and resolved the place. The `ClientTicket` field of the response's
`joinScript` is the value that goes into `0x8A`.

#### 4.4.1 Endpoints

| Method | Path | Use | Confidence |
|:-------|:-----|:----|:-----------|
| `POST` | `https://gamejoin.roblox.com/v1/join-game` | Matchmake a server for a place | HIGH (S1) |
| `POST` | `https://gamejoin.roblox.com/v1/join-game-instance` | Join a specific job by `gameId` | HIGH (S1) |
| `POST` | `https://gamejoin.roblox.com/v1/join-private-game` | Private-server code join | MED; not required by this spec |
| `POST` | `https://gamejoin.roblox.com/v1/join-reserved-game` | Reserved-server join | MED; not required |

The default is `/v1/join-game`; `/v1/join-game-instance` is used when the
caller supplies a job id. The private and reserved variants are listed for
completeness and are not part of the minimum implementation.

#### 4.4.2 Request

There are no query fields: everything is in the JSON body.

| Body field | Type | Required | Meaning | Confidence |
|:-----------|:-----|:---------|:--------|:-----------|
| `placeId` | `i64` | yes | Place to join | HIGH (S1) |
| `gameId` | UUID string | for `join-game-instance` | Target job id | HIGH (S1) |
| `gameJoinAttemptId` | UUID string | no | Client-generated attempt id | LOW |
| `isTeleport` | bool | no; default `false` | Teleport join | HIGH (S1) |
| `browserTrackerId` | `i64` | no; default `0` | Client install id | HIGH (S1) |
| `gamerTag` | string | no | Legacy party tag | MED (S1) |
| `isPartyLeader` | bool | no | Legacy party flag | MED (S1) |
| `isPlayTogetherGame` | bool | no | Play-together flag | MED (S1) |
| `isQueueAllowedOverride` | bool | no | Queue override | LOW (S2) |
| `channelName` | string | no | Release channel | LOW (S2) |
| `joinOrigin` | string | no | Join provenance | LOW (S2) |
| `partyId` | string | no | Party id | LOW (S2) |

The minimum rustblox request is `{"placeId":<id>,"isTeleport":false}` for
`/v1/join-game`, plus `"gameId":"<uuid>"` for `/v1/join-game-instance`.

#### 4.4.3 Headers

| Header | Value | Confidence |
|:-------|:------|:-----------|
| `Cookie` | `.ROBLOSECURITY=<redacted>` | HIGH |
| `X-CSRF-TOKEN` | cached token from 4.2 | MED `[INFERENCE]`; the API is a state-changing POST |
| `Content-Type` | `application/json` | HIGH |
| `Origin` | `https://www.roblox.com` | LOW |
| `Referer` | `https://www.roblox.com/` | LOW |
| `Accept` | `application/json` | MED |
| `User-Agent` | `Roblox/WinInet` | HIGH: the endpoint answers any other agent with `200` + `status: 12` (4.4.5); observed 2026-12-12 |

#### 4.4.4 Response

A `200` response is JSON. The fields below are from the official 2024 model
(S1) and the current reference (S2).

| Field | Type | Meaning | Confidence |
|:------|:-----|:--------|:-----------|
| `jobId` | string | Job/session id; may be a placeholder such as `JoinPlace=<id>;` on refusal | HIGH for field, LOW for placeholder |
| `status` | `i32` | Join status; `2` means joining | HIGH (S1 comment) |
| `statusData` | object | Extra refusal detail; may contain `creatorExperienceBan` | HIGH (S1) |
| `joinScriptUrl` | string | URL of the signed join script; set when `status == 2` | HIGH (S1) |
| `authenticationUrl` | string | Launcher negotiation URL; not used when a cookie is already held | MED |
| `authenticationTicket` | string | Launcher session-negotiation ticket; **not** the place ticket | MED |
| `message` | string | Human-readable refusal detail | MED |
| `joinScript` | object | Inline join information, including `ClientTicket` | HIGH (S2) |
| `queuePosition` | `i32` | Queue position; `0` when not queued | HIGH (S2) |

The `joinScript` fields this spec relies on:

| Field | Type | Use | Confidence |
|:------|:-----|:----|:-----------|
| `ClientTicket` | string | **The place ticket** carried in `0x8A` | HIGH |
| `PlaceId` | `i64` | Must equal the requested place; mismatch is a malformed response | HIGH for field; check is rustblox policy |
| `GameId` | string | Job id | HIGH (S1) |
| `UniverseId` | `i64` | Universe id | HIGH (S2) |
| `UserId` | `i64` | Authenticated user id | HIGH for field; identity is a claim until the join server confirms |
| `UserName` | string | Account name | HIGH for field |
| `DisplayName` | string | Display name | HIGH (S2) |
| `MembershipType` | string | Membership tier | HIGH (S2) |
| `AccountAge` | `i32` | Account age in days | HIGH (S2) |
| `CharacterAppearanceId` / `characterAppearanceId` | `i64` | Appearance id | MED; both spellings appear (S1/S2) |
| `SessionId` | string | Join session id | HIGH (S2) |
| `RandomSeed1` | string | Server-chosen seed the client is expected to echo in `0x90` | HIGH (S2); semantics LOW |
| `MachineAddress`, `ServerPort`, `ClientPort`, `ServerConnections`, `UdmuxEndpoints` | various | Game-server address(es) | HIGH (S1/S2) |
| `PingUrl`, `PingInterval` | string/`i32` | Data-ping endpoint | HIGH (S1) |

The response is a **success** only when all of these hold:

1. HTTP status is `200`;
2. `status == 2`;
3. `joinScript.ClientTicket` is a non-empty string within the size cap;
4. `joinScript.PlaceId`, when present, equals the requested place.

If `joinScript` is absent but `joinScriptUrl` is present, the provider follows
the legacy join-script fetch of 4.5.2 and extracts `ClientTicket` from the
script. It does not treat `joinScriptUrl` itself as a ticket.

```http
POST /v1/join-game-instance HTTP/1.1
Host: gamejoin.roblox.com
Cookie: .ROBLOSECURITY=<redacted>
X-CSRF-TOKEN: <redacted>
Content-Type: application/json
Origin: https://www.roblox.com
Referer: https://www.roblox.com/
Accept: application/json
User-Agent: rustblox/0.1.0 (+https://github.com/freegamerskids/rustblox)

{"placeId":123456789,"gameId":"00000000-0000-0000-0000-000000000001","isTeleport":false,"browserTrackerId":0}
```

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "jobId": "00000000-0000-0000-0000-000000000001",
  "status": 2,
  "joinScript": {
    "ClientTicket": "<redacted; ts;b64;b64;b64;17>",
    "PlaceId": 123456789,
    "GameId": "00000000-0000-0000-0000-000000000001",
    "UniverseId": 987654321,
    "UserId": 1,
    "UserName": "<redacted>",
    "DisplayName": "<redacted>",
    "MembershipType": "None",
    "AccountAge": 0,
    "SessionId": "<redacted>",
    "RandomSeed1": "<redacted>",
    "MachineAddress": "127.0.0.1",
    "ServerPort": 53640
  },
  "message": null,
  "queuePosition": 0
}
```

`authenticationTicket` from this response is not used by rustblox: it is a
launcher negotiation credential, while `ClientTicket` is the place ticket.
They are not interchangeable.

#### 4.4.5 Live Game Join contract (2026-12-12)

A live observation against the pinned service (place `920587237`, client
version `0.750`) resolved several OPEN items in this section. Confidence is
in the row.

| Observation | Detail | Confidence |
|:------------|:-------|:-----------|
| User agent gate | A Game Join `POST` with `User-Agent: rustblox/0.1.0` (or a browser agent) returns HTTP `200`, `status: 12`, `message: "Unable to join Game 211"`. The same body with `User-Agent: Roblox/WinInet` returns `status: 2` and a `joinScript`. A non-zero `browserTrackerId` and a `gameJoinAttemptId` are not required once the agent matches. | HIGH (reproduced four times, 2026-12-12) |
| `status: 12` is ambiguous | The `Game 211` suffix is not the place id and does not mean "place refused": the server uses it for the agent gate. A provider must not classify `status: 12` as a place/permission refusal without another signal, and must not retry it with a different body. It should report the numeric status plus the sanitized message class. | HIGH for the gate; `[INFERENCE]` for other causes of 12 |
| Auth and ticket routes | `POST /v1/authentication-ticket` succeeds with rustblox's own agent as long as `Referer`/`Origin` are present; only Game Join is gated. | HIGH |
| `X-CSRF-TOKEN` on Game Join | The first `POST` returns `403` with `x-csrf-token`; the CSRF retry is required before a `status: 2`. | HIGH |
| Join-script additions | The current `joinScript` also carries `NetStackTokenValue` (16-byte base64), `NetStackPort`, `NetStackConfig` (percent-encoded JSON: `pubKey`, `port`, `caps`, `certHashes`), `TokenValue` (16-byte base64), `TokenGenAlgorithm` (`1`), `PepperId` (`i64`), `ClientPublicKeyData` (JSON with `applications.RakNetEarlyPublicKey`), `EphemeralEarlyPubKey` (percent-encoded base64 32 bytes), `RandomSeed1` (base64 64 bytes), `APIsecurityToken`, `AgeChecked`, `GameChatType`, `RccVersion`, `PlaceVersion`. | HIGH for presence; LOW for semantics |
| Two transports advertised | `MachineAddress`/`ServerPort`/`ServerConnections` describe the RakNet listener; `UdmuxEndpoints` and `NetStackPort`/`NetStackConfig` describe the RbxTransport (QUIC/WebTransport) edge. The pinned `0.750` client prefers RbxTransport when the NetStack fields are valid. | MED |
| Session id form | `SessionId` is a JSON document string (`{"SessionId":...,"GameId":...,"PlaceId":...,"UniverseId":...,"ClientIpAddress":...}`) in this response, not the bare UUID the field table assumes. The `0x90`/`0x8A` carriage must treat it as opaque bytes. | MED |

The `User-Agent` gate is why the provider pins
`GAME_JOIN_USER_AGENT = "Roblox/WinInet"` in
`crates/player/src/engine/auth.rs` while every other route keeps
`DEFAULT_USER_AGENT`.

### 4.5 Place ticket through the legacy launcher (fallback)

The 2019-2022 website launch path used a `PlaceLauncher.ashx` GET followed by
a signed `Join.ashx` script. It is documented here because published captures
show its exact response shape and because the `joinScriptUrl` field of 4.4.4
uses the same join script. It is a fallback, not the default.

#### 4.5.1 Launcher request

| Property | Value | Confidence |
|:---------|:------|:-----------|
| Method | `GET` | HIGH (S8) |
| Host and path (2020 capture) | `https://assetgame.roblox.com/game/PlaceLauncher.ashx` | HIGH for that capture |
| Host and path (current community report) | `https://www.roblox.com/Game/PlaceLauncher.ashx`; the old `assetgame` address redirects to a 404 | LOW-MED (S6) |
| Query `request` | `RequestGame` (matchmake) or `RequestGameJob` (specific job) | HIGH (S8/S6) |
| Query `placeId` | decimal place id | HIGH (S8) |
| Query `browserTrackerId` | decimal install id | HIGH (S8) |
| Query `isPlayTogetherGame` | `false` or `true` | MED (S8) |
| Query `jobId` | job UUID for `RequestGameJob` | MED (S6) |
| Headers | `Cookie`; `User-Agent`; `Accept: application/json` | MED |
| CSRF | None; this is a GET | HIGH |

The response is a JSON array with one object (S8):

| Field | Type | Meaning | Confidence |
|:------|:-----|:--------|:-----------|
| `jobId` | string | Job id, or a failure placeholder such as `JoinPlace=<id>;` | MED |
| `status` | `i32` | `2` = joining; `0` observed as a refusal with all URLs null | HIGH for 2 and 0 in the capture; other values OPEN |
| `joinScriptUrl` | string or null | Signed script URL, set on success | HIGH (S8) |
| `authenticationUrl` | string or null | Negotiation URL | MED |
| `authenticationTicket` | string or null | Launcher ticket; not the place ticket | MED |
| `message` | string or null | Refusal detail | MED |
| `queuePosition` | `i32` | Queue position | MED (S2) |

A `status` of `2` with a non-null `joinScriptUrl` proceeds to 4.5.2.
Anything else is a place refusal (6.2). A `status` of `0` with `message:
null` was observed in S8 for a transient failing place; the provider reports
`PlaceRefused { status: 0, reason: Unknown }` rather than guessing.

#### 4.5.2 Join script fetch

The `joinScriptUrl` is used verbatim, subject to the host allowlist. The 2020
capture shows its shape (S8):

```text
https://assetgame.roblox.com/Game/Join.ashx?ticketVersion=2
  &ticket=<url-encoded JSON>
  &sig=<url-encoded signature>
```

The `ticket` parameter is URL-encoded JSON containing fields such as
`UserId`, `UserName`, `DisplayName`, `GameId`, `PlaceId`, `UniverseId`,
`IsTeleport`, `TimeStamp`, `CharacterAppearanceId`, `JoinTypeId` and
`MatchmakingDecisionId` (S8). It is **not** the place ticket and **not** the
value carried in `0x8A`.

| Property | Value | Confidence |
|:---------|:------|:-----------|
| Method | `GET` | HIGH |
| Host | The host of the returned `joinScriptUrl`, on the allowlist | MED |
| Authentication | `.ROBLOSECURITY` cookie | MED; the capture's client was signed in |
| CSRF | None | HIGH |
| Response | `text/plain`-ish signed script: a `--rbxsig%...%` prefix followed by JSON | HIGH for the 2016 capture (S9); 2020 form MED |
| Body cap | 4 MiB; reject before parsing | Rustblox policy |
| Signature | Treat the `--rbxsig%...%` envelope as opaque; do not verify and do not let it influence trust | HIGH |
| Extraction | Parse the JSON object and read `ClientTicket` as a string | HIGH (S9) |
| Failure | HTTP `301`/`302`/`403`/`404`, malformed JSON, missing/empty `ClientTicket` | Rustblox policy |

The signature is not a substitute for TLS and is not verified by rustblox:
the signing key is not public, and a signature check that always fails would
be worse than treating the script as an opaque TLS-delivered document. The
security boundary is the allowlisted `https` URL plus the caller's cookie.

The join script's other fields are not trusted for identity or authorization.
Only `ClientTicket` is extracted; `PlaceId` may be compared with the target
as a sanity check, and the rest are ignored.

### 4.6 Selection and request budget

- Default: Game Join API (4.4).
- Legacy launcher (4.5) only when the caller explicitly enables it or when a
  configured compatibility mode requires it. Do not silently try both on
  every attempt: each join request counts against the service's rate limits.
- One place-ticket acquisition per join attempt. A user-initiated retry is a
  new acquisition with a fresh ticket.
- Within one acquisition, at most 3 HTTP attempts for transient failures and
  at most 1 CSRF retry per request (section 6.3). The auth-ticket stage, when
  used, is one extra request plus its CSRF retry.

## 5. Ticket representation, size, expiry and refresh

### 5.1 Observed forms

| Artifact | Observed form | Observed size | Confidence |
|:---------|:--------------|:--------------|:-----------|
| Account auth ticket | Opaque request-header value; no documented structure | Not reported; policy cap 16 KiB | MED |
| Place ticket, 2016 capture | `M/D/YYYY h:mm:ss AM;<base64>;<base64>` (3 semicolon-separated fields) | 366 bytes | HIGH for the capture (S9) |
| Place ticket, 2025-2026 observation | `ts;b64;b64;b64;17` (5 semicolon-separated fields) | roughly 1-2 KiB; `0x8A` message 1765 bytes | LOW (S12 via S13) |
| `0x8A` whole message | Message id plus the fields of section 7.3 | Policy cap 64 KiB | MED (S13) |

The exact number of semicolon-separated fields is **not** a contract. A
future or older ticket may have a different count, different base64
alphabet, padding, or no semicolons at all. The observations are examples of
what the value can look like, not a parser grammar.

### 5.2 Opaque-byte rules

The provider and every consumer MUST treat the ticket as an opaque byte
string:

- Do not split on `;`, `,` or whitespace.
- Do not base64-decode any field.
- Do not parse the timestamp or evaluate expiry from it.
- Do not verify or compute a signature.
- Do not use the ticket as a key, seed or hash input in the transport.
- Do not normalise case, trim, URL-decode or re-encode it.
- Do not append, prefix or quote it.
- Preserve the exact bytes from the response; a `String` round-trip is
  allowed only because observed tickets are ASCII, and the bytes must still
  be compared verbatim.

Reject a ticket that contains `NUL`, `CR` or `LF`; observed values are
printable ASCII, and line breaks in an HTTP header or a join request are a
smuggling risk. Do not reject on other byte values merely because they are
unusual; the cap is the real bound.

### 5.3 Size limits

| Item | Limit | Action on exceed | Confidence |
|:-----|:------|:-----------------|:-----------|
| Place ticket | 16 KiB | `TicketTooLarge`, before the `0x8A` buffer is allocated | MED for live size, policy cap |
| Account auth ticket | 16 KiB | `TicketTooLarge` | Rustblox policy |
| CSRF token | 4 KiB | `MalformedResponse` | Rustblox policy |
| Client assertion | 64 KiB | `MalformedResponse`; do not send it | Rustblox policy |
| JSON response body | 1 MiB | `MalformedResponse` | Rustblox policy |
| Join script body | 4 MiB | `MalformedResponse` | Rustblox policy |
| Whole `0x8A` message | 64 KiB | transport rejects per S13 §8.9.2 | MED (S13) |

The `0x8A` cap is the only hard wire limit here; the others are local
allocation guards. A ticket that fits the provider cap but not the remaining
`0x8A` space is rejected by the transport, not truncated.

### 5.4 Expiry, freshness and refresh

| Artifact | Lifetime | Source | Policy |
|:---------|:---------|:-------|:-------|
| Session cookie | Until the service revokes or expires it; caller-managed | HIGH | Never refreshed, rotated or persisted by rustblox |
| Account auth ticket | One-time; short-lived; exact TTL OPEN (Q1) | S4, S5, S11 | Use at most once; discard immediately after the launch/redeem hand-off |
| CSRF token | Session-scoped; exact lifetime OPEN | MED | Cache in memory; refresh on a `403` code `0`; clear with the credential |
| Place ticket | One join attempt; server-evaluated; exact TTL OPEN (Q3) | MED | Use immediately; never reuse for a second join; discard after the attempt |
| Join ticket (`0x90`) | Session-scoped; exact semantics OPEN | LOW | Opaque; supplied by the server, not cached by this provider |

The provider does not schedule refreshes. "Refresh" means **request a new
ticket**; no public renewal endpoint was found for either ticket type (Q5).
The following freshness policy is a rustblox choice, marked `[INFERENCE]`:

- Acquire the place ticket at the start of the join attempt, not at process
  start and not at login.
- If the ticket has been held for more than 120 seconds before it is placed
  in `0x8A`, discard it and acquire a new one. This is a local safety margin,
  not a claim about the service's TTL.
- Never reuse a ticket after any join attempt that reached the wire, even if
  the attempt failed at the RakNet handshake. The service may have consumed
  it.
- A retry after a `401`, `403` (non-CSRF), `400`, `404` or place refusal is
  the caller's decision. The provider does not loop on a dead credential.

Do not interpret the timestamp embedded in a live-looking ticket. It is
opaque and may not even be a time in the format it appears to be. Expiry is
the service's decision and is visible only as a join rejection or a `0x15`
kick (S13 §8.10).

### 5.5 No caching

- No on-disk ticket cache, no credential cache and no "last successful
  ticket" file.
- No process-global cache shared by sessions. The provider may keep the CSRF
  token and the current ticket in its own in-memory state only.
- No cloning of a `PlaceTicket`: the ticket is moved into the join request
  and zeroed on drop.
- A failed join never leaves a ticket behind for a later join. A new attempt
  starts from the cookie and a new request.

## 6. Errors and retry policy

### 6.1 Status mapping

The provider maps HTTP results and service codes to a small typed error set.
The error never contains a response body, a cookie, a ticket or a URL with a
secret query.

| Condition | HTTP / body | `TicketError` | Retry? |
|:----------|:------------|:--------------|:------|
| No credential was supplied | local | `NoCredential` | No |
| Missing, expired or revoked cookie | `401` | `Unauthenticated { code }` | No |
| CSRF challenge | `403` + `x-csrf-token` | internal challenge; retry once | One retry |
| CSRF rejected after retry | `403` code `0`, no usable token | `CsrfRejected` | No |
| Missing `RBXAuthenticationNegotiation` | `400` code `1` | `MissingNegotiationHeader` | No |
| Invalid referrer on the auth route | `403` code `2` | `Forbidden { Referrer }` | No |
| Origin rejected on Game Join | `403` code `1` | `Forbidden { Origin }` | No |
| User invalid on Game Join | `403` code `2` | `Unauthenticated { code: Some(2) }` | No |
| Malformed join request | `400` code `-1` | `RequestRejected { code }` | No |
| Place or endpoint missing | `404` | `EndpointMissing { status }` | No |
| Rate limited | `429` code `3` | `RateLimited { retry_after }` | Bounded |
| Server failure | `5xx` | `Transient { attempts }` | Bounded |
| Ticket missing or empty on a `200` | `200` without `ClientTicket` | `MalformedResponse` | No |
| Non-joining place status | `200`, `status != 2` | `PlaceRefused { status, reason }`; `status: 12` after the user-agent gate is also seen, so the numeric status is carried and not folded into "banned/restricted" | No |
| Creator/experience ban | `200`, `statusData.creatorExperienceBan` present | `PlaceRefused { status, Banned }` | No |
| Ticket over the cap | local | `TicketTooLarge { len }` | No |
| TLS, DNS, connection reset | transport | `Network` | Bounded for reset/timeout; no for certificate failure |
| Cross-host redirect or non-allowlisted host | local | `Network` | No |

### 6.2 Place refusals

A join can be refused at HTTP level (`403`, `404`) or inside a `200`
response (`status != 2`, `message`, `statusData`). The latter is not a
transport failure: the request succeeded and the service said no.

| Evidence | Classification | Confidence |
|:---------|:---------------|:-----------|
| `statusData.creatorExperienceBan` non-null | `PlaceRefusal::Banned` | HIGH for the field; behavior LOW |
| `status == 0` with null URLs (legacy capture) | `PlaceRefusal::Unknown` | LOW (S8) |
| `status == 2` | joining, not a refusal | HIGH (S1) |
| Any other `status` with a message | classify by `message` keywords if policy is configured, otherwise `Unknown` | OPEN |
| HTTP `403` on Game Join with code `1`/`2` | `Forbidden`/`Unauthenticated`, not a place refusal | MED (S1 2020) |
| HTTP `403` on the legacy launcher | `PlaceRefused` or `Forbidden`, context-dependent | OPEN |

Known user-facing messages such as "not authorized to join this game" or
"not authorized to join this experience due to privacy setting" are
reported in public support threads. They are **not** a documented code
table. The provider MUST NOT map arbitrary message text to an authorization
decision. It may surface a bounded, sanitized classification
(`NotAllowed`, `NotFound`, `Restricted`, `QueueFull`, `Banned`, `Unknown`)
and the numeric status; the raw message is not stored in the error and is
not logged. (Q6.)

### 6.3 Retry and backoff

| Rule | Default |
|:-----|:--------|
| Attempts per acquisition for `429`/`5xx`/reset/timeout | 3 (initial plus 2) |
| CSRF retries | 1 per request, not counted as a transient attempt |
| Backoff | 1 s, 2 s, 4 s, capped at 30 s |
| `Retry-After` | Honour it when it is a delta-seconds value or an HTTP date; cap at 60 s; wake early on shutdown |
| Jitter | Optional; tests inject a fixed schedule |
| Retry on `401`/`403`/`400`/`404`/malformed/refusal | Never, except the single CSRF retry |
| Retry with a different credential or ticket | Never automatic; caller-initiated only |
| Per-run acquisition budget | At most 8 place-ticket acquisitions; the caller can lower it |
| Clock | A monotonic clock for backoff and freshness; injected in tests |

A `429` is a signal to slow down, not a challenge to work around. rustblox
does not rotate proxies, change an IP, spoof a browser or retry aggressively
to defeat the limit.

### 6.4 Redaction on error paths

- `Display` and `Debug` for `TicketError` print only the variant, HTTP status
  and numeric service code. They never print headers, bodies, URLs or bytes.
- `PlaceRefused` stores `status` and a classification, not the raw `message`.
- A transport error may name the host and path, but never the query string.
- A `TicketTooLarge` error prints the received length and the cap, not the
  bytes.
- If a lower layer produces an error with a body snippet, the provider
  discards the snippet before wrapping it. No `#[from]` conversion may carry
  a raw body into an error that a log might format.
- A failed test assertion prints the redacted error, never the fixture's
  secret.

## 7. Carriage in the `0x8A` join handshake

### 7.1 Cross-references

| Topic | Owner |
|:------|:------|
| `0x8A` message id, body shape, current/legacy field order, endianness, trailing magic, reliability | `docs/spec/net-transport-roblox.md` §8.3 |
| Wire-level authentication, ticket carriage, size caps, acceptance/rejection model | `docs/spec/net-transport-roblox.md` §8.9, §8.9.2, §8.9.4, §8.10 |
| `0x8A` plaintext field list and the `playerId`/`clientTicket`/`sessionId` fields | `docs/spec/net-application-roblox.md` §5.2.1 |
| Join data keys and `Player` identity mapping | `docs/spec/net-application-roblox.md` §5.2.2 |

This spec adds only **where the bytes come from** and **which artifact is
the ticket**. It does not redefine the message.

### 7.2 Which artifact goes where

| Wire location | Artifact | Source | Confidence |
|:--------------|:---------|:-------|:-----------|
| `0x8A client_ticket` | **Place ticket** (`ClientTicket`) | Game Join response / join script | HIGH |
| `0x90` JSON `__joinTicket` | Join-ticket object | Server's join reply; opaque | LOW (S13 §8.9.6) |
| `0x90` JSON `APIsecurityToken` | API/session token | Join script/server | LOW |
| `0x92` | Place id / nonce | Client; not a credential | MED |
| `0x8A session_id` | Session identity | Join response `SessionId` (candidate) | LOW |
| `0x8A security_key`, `ticket_hash`, `ticket_hash_xor`, `crypto_hash` | Anti-tamper/self-check fields | Encoder; not the provider | MED |

The account auth ticket and the legacy launch ticket MUST NOT appear in
`0x8A`, `0x90` join data or `0x92`. They are launch-layer artifacts.

### 7.3 Field order around the ticket

The authoritative layouts are in `net-transport-roblox.md` §8.3 and
`net-application-roblox.md` §5.2.1. For the ticket's position only:

- **Current profile:** `player_id`, `client_ticket` (varstring),
  `protocol_version` (`u32` LE), `security_key`, `platform`,
  `product_name`, `ticket_hash`, `ticket_hash_xor`, `crypto_hash`,
  `session_id`, magic `0xC001CAFE` (LE).
- **Legacy profile:** `player_id`, `client_ticket` (varstring),
  `data_model_hash`, `protocol_version` (`u32` BE), `security_key`,
  `platform`, `product_name`, `ticket_hash`, `ticket_hash_xor`,
  `luau_response`, `crypto_hash`, `session_id`, `golden_hash`.

The ticket is a varstring: a LEB128 byte length followed by that many
bytes. The ticket is not length-prefixed a second time, not NUL-terminated
and not base64-encoded as a whole. The provider returns exact bytes; the
application encoder decides which profile to emit.

### 7.4 Encryption caveat

In live Roblox, the `0x8A` body is encrypted with a key derived from the
place and version fields; the transport spec deliberately does not derive
that key and describes the plaintext only so a reader can understand what is
carried (S13 §8.3). The provider does not seal, encrypt or decrypt the
message. It supplies the plaintext ticket to the profile encoder, which
follows the transport/application spec.

For rustblox-to-rustblox joins, the plaintext carriage below is the local
profile. For a live-service join, the encoder must apply whatever sealing
the target profile requires; that is outside this spec and must not be
presented as part of the ticket acquisition contract.

### 7.5 Ticket hash fields

- `ticket_hash` and `ticket_hash_xor` are **self-check** fields in a
  rustblox profile: the second must equal the first minus `0x0BADF00D`
  (mod 2^64) (S13 §8.3).
- The live client's hash algorithm is not public (Q4). The provider does not
  compute it.
- For local rustblox peers, the encoder MAY use `ticket_hash =
  0x0BADF00D`, `ticket_hash_xor = 0`, or a locally defined hash of the
  ticket bytes, as long as the relation holds. The server treats the pair as
  a format diagnostic and MUST NOT treat it as authentication.
- For a live-service target, a wrong hash may cause a rejection. This is a
  known open blocker, not something a server can validate away.

### 7.6 Server-side use

A rustblox server receives the ticket as opaque bytes and may:

1. accept any well-formed ticket when local policy allows anonymous or
   test joins;
2. compare the whole byte string with a configured local value;
3. reject a missing, empty or oversized ticket with `0x15`/`0x98` per
   `net-transport-roblox.md` §8.9.4.

It MUST NOT:

- parse the ticket, split it or verify a Roblox signature;
- contact Roblox to validate it;
- derive an identity or membership from it;
- echo it in any message, property or script surface.

A live Roblox server performs its own validation and may reject
asynchronously with `0x15` reason 257 or a silent stall (S13 §8.9.4,
§8.10). The client must handle those paths.

### 7.7 Empty tickets

An empty ticket is valid only when local policy explicitly allows anonymous
joins (`net-transport-roblox.md` §8.9.2). A live-service join never sends an
empty ticket; a `200` response with an empty `ClientTicket` is a
`MalformedResponse`, not an anonymous join.

## 8. Join data derived from authentication

### 8.1 Source of truth

The stock client fills `0x90` join data from the authenticated join
response and its local configuration. `net-application-roblox.md` §5.2.2
lists the candidate keys and warns that they are client claims. The mapping
is:

| Join-data key (candidate) | Live source | Also replicated as | Trust |
|:--------------------------|:------------|:-------------------|:------|
| `placeId` | Requested place / join response | `PlaceId` in join script | Server-authoritative; the client claim is not |
| `userId` / `UserId` | `joinScript.UserId` | `Player.UserId` | Authenticated response value; the wire claim is not authoritative |
| `UserName` | `joinScript.UserName` | `Player.Name` | Same |
| `DisplayName` | `joinScript.DisplayName` | `Player.DisplayName` | Same |
| `MembershipType` | `joinScript.MembershipType` | `Player.MembershipType` | Same |
| `AccountAge` | `joinScript.AccountAge` | `Player.AccountAge` | Same |
| `CharacterAppearanceId` | `joinScript.CharacterAppearanceId` / `characterAppearanceId` | `Player.CharacterAppearanceId` | Same |
| `LocaleId` / `Locale2Id` | Client locale / join settings | `Player.LocaleId` | Client preference, not identity |
| `SuperSafeChat` | Join settings | — | Account setting claim |
| `GameChatType` | Join settings | — | Account/place setting claim |
| `SessionId` | `joinScript.SessionId` | `0x8A session_id` candidate | Session identity, not a credential |
| `RandomSeed1` | `joinScript.RandomSeed1` | `0x90` JSON | Server-chosen; the client should echo the value it received |
| `gameJoinAttemptId`, `browserTrackerId` | Client | — | Correlation only |
| `FollowUserId` | Join response / social context | `Player.FollowUserId` | Claim; not identity |

### 8.2 Client rules

A rustblox client:

1. Populates join data from the authenticated join response or from local
   configuration. It never invents a user id, membership tier or account
   age.
2. Never parses the place ticket to obtain any join-data value. The ticket
   is opaque; its apparent timestamp or fields are not data.
3. Never puts the cookie, auth ticket, place ticket, CSRF token, client
   assertion, `security_key` or the raw `0x90` JSON into join data.
4. May omit keys it does not know. A missing optional key is better than a
   fabricated one.
5. Sends `RandomSeed1` only if it received one. If it did not, it omits the
   key; it does not generate a random value and call it a seed.
6. Sends the `SessionId` it received, if the profile requires one, and does
   not produce a second unrelated session id. The exact `0x8A` session-id
   encoding is a transport/application question (Q9).

### 8.3 Server echo and replication rules

The server is the authority (S15). A rustblox server:

1. Derives the joined player's identity from its own verification policy or
   local configuration. It never trusts `userId`, `MembershipType`,
   `AccountAge` or `CharacterAppearanceId` from join data.
2. May replicate a `Player` creation record with `UserId`, `Name`,
   `DisplayName`, `MembershipType`, `AccountAge` and
   `CharacterAppearanceId` only when those values came from its verification
   or configuration. Otherwise it uses a guest/anonymous identity or rejects
   the join.
3. May echo `PlaceId`, `GameId`/job id, `gameJoinAttemptId` and a
   server-generated `RandomSeed1`; these are server-owned values.
4. MUST NOT echo the cookie, auth ticket, place ticket, CSRF token, client
   assertion, `security_key`, `ticket_hash`, `__joinTicket`,
   `APIsecurityToken` or the raw join-data document.
5. MUST NOT expose the ticket through `Player:GetJoinData` or any script
   surface. The script-visible join data contains only server-populated,
   non-secret fields.
6. Ignores unknown join-data keys. It does not reflect them back and does
   not store them.

For a live Roblox server, the same split applies: the server derives the
identity from its validation, and the client's join data is only a claim.
The client must accept the server-replicated `Player` properties as
authoritative and must not overwrite them with its local join data.

## 9. Privacy and storage

### 9.1 Secret classes

| Secret | Sensitivity | Lifetime | Allowed storage | `Debug`/`Display` |
|:-------|:------------|:---------|:----------------|:------------------|
| `.ROBLOSECURITY` cookie | Critical: account takeover | Caller session | Caller memory only; the provider borrows it | Never; no `Debug`, `Display`, `Serialize` |
| Account auth ticket | Critical: one-time cookie-equivalent | One launch/redeem | Memory only; zeroed after use | Never |
| Place ticket | Critical: one join | One join attempt | Memory only; zeroed after use | Never |
| CSRF token | High: session-bound write capability | Session | Memory, per origin/credential | Never |
| Client assertion | High: ticket-request capability | One request | Memory only | Never |
| Legacy launch URL (`ticket=`, `sig=`) | High: identity-bearing | One launch | Not stored; redact in logs | URL sanitiser |
| Session id | Medium | Session | Memory; not logged | Redacted in logs |
| Place id, job id | Low | Session | May be logged | Fine |

### 9.2 Logging

Allowed fields: place id, job id, HTTP method and host, path without query,
status code, numeric service code, error variant, attempt count, elapsed
milliseconds, ticket length (not bytes), and a correlation id.

Forbidden fields, at every level including trace/debug:

- `Cookie`/`Set-Cookie` and any cookie value;
- `RBX-Authentication-Ticket`, `rbx-authentication-ticket`;
- `X-CSRF-TOKEN`, `x-csrf-token`;
- `clientAssertion`;
- ticket bytes or any prefix/suffix of them;
- query strings containing `ticket`, `sig`, `gameinfo` or
  `authenticationTicket`;
- request or response bodies;
- the legacy `joinScriptUrl` and the launch URI.

The URL sanitiser replaces the values of `ticket`, `sig`, `gameinfo`,
`authenticationTicket`, `code`, `token` and any unknown query parameter
whose name contains `ticket`, `token`, `key` or `sig` with `<redacted>`. The
path is kept for diagnosis. The sanitiser runs before any log sink, panic
hook or telemetry exporter.

Structured logging must not attach a whole request/response struct. Request
and response types either have no `Debug` or have a hand-written `Debug`
that prints only the method, host, path and status.

### 9.3 Memory

- Secret buffers use a zeroing wrapper (`Zeroizing<Vec<u8>>` or the
  project's equivalent) and are zeroed on drop.
- No `Clone` for `SessionCredential` or `PlaceTicket`. Move the ticket into
  the join request and drop it after the handshake.
- Avoid `String` copies of secrets; parse lengths and slice the original
  buffer where possible.
- Clear the CSRF token and assertion when the credential is replaced or
  dropped.
- Do not put secrets in `Arc`, a global, a static or a thread-local that
  outlives the request.
- `mlock`/`madvise` are not required, but the buffers should not be large
  and long-lived. Core-dump suppression is a packaging concern, not a
  guarantee this spec can make.

### 9.4 Transport

- TLS only, with the platform root store; certificate validation is never
  disabled.
- No credential or ticket over plaintext HTTP, ever.
- No credential to a host outside the allowlist, including a redirect
  target. A redirect that would cross a host boundary is aborted before the
  follow-up request is built.
- No credential in a URL. The legacy launch URL is generated by the server,
  not by rustblox; if rustblox ever handles one, it is treated as a secret
  and never logged.
- No credential in a proxy URI. Authenticated proxies are out of scope.
- Do not send a `Referer` that contains a ticket or a token. The fixed
  `https://www.roblox.com/` referer is allowed.

### 9.5 Error and panic paths

- No secret in a `panic!`, `expect`, `unwrap` message or backtrace. Secret
  parsing returns a typed error.
- Error conversions never carry a response body. If a lower layer exposes
  one, it is dropped at the boundary.
- The provider's `Display`/`Debug` implementation is tested against a
  canary secret (section 10.5, T9).
- A failed join logs the error variant and numeric code, not the service's
  message. The user-facing surface may show a generic, sanitized reason.

### 9.6 Caller responsibility

The caller supplies the cookie. rustblox recommends:

- read it from stdin or an OS credential store, not from `argv` (visible in
  the process list) and not from a world-readable file;
- never commit it to a repository or put it in a project file;
- treat it as a full account credential, because it is;
- revoke it from the account's security page if it leaks.

rustblox never writes the cookie into a config file, cache, log or crash
report, and never asks the user for a password. If the cookie is invalid,
the caller must obtain a new one outside rustblox.

### 9.7 Tests and fixtures

- All fixtures use synthetic values marked `FAKE` or `<redacted>`. No real
  cookie, ticket, assertion, CSRF token or launch URL is committed.
- Recorded live traffic is never committed, even with redaction applied by
  hand.
- The fake provider and fake HTTP transport return canned structs; they do
  not read environment variables or files.
- A test that prints a request must use the redacted `Debug`; the secret
  canary test asserts that the raw bytes do not appear.

## 10. Testable boundary: `TicketProvider`

### 10.1 Trait and types

The join pipeline depends on this trait, not on an HTTP client. It is owned
by the authentication component; the exact crate placement is an integration
decision. `rbx-net` continues to see only opaque bytes.

```rust
/// A caller-supplied web session credential.
///
/// No `Debug`, `Display`, `Clone`, `Serialize` or `Deserialize`. The bytes
/// are zeroed on drop and are exposed only to the provider implementation.
pub struct SessionCredential(Zeroizing<Vec<u8>>);

impl SessionCredential {
    /// Accepts a non-empty cookie value. Rejects NUL, CR and LF.
    pub fn new(bytes: Vec<u8>) -> Result<Self, TicketError>;

    /// Crate-private; the public trait never gives callers the secret.
    pub(crate) fn expose(&self) -> &[u8];
}

/// An opaque place ticket, exactly the bytes of `ClientTicket`.
///
/// No `Clone`, `Debug`, `Display` or serialization.
pub struct PlaceTicket(Zeroizing<Vec<u8>>);

impl PlaceTicket {
    pub fn as_bytes(&self) -> &[u8];
    pub fn len(&self) -> usize;
    // A test-only constructor from a static byte string is allowed; it is
    // not part of the production API.
}

/// One place join target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlaceTarget {
    pub place_id: i64,
    /// `gameId` for `/v1/join-game-instance`; `None` for matchmaking.
    pub job_id: Option<JobId>,
    pub teleport: bool,
}

/// The only authentication seam the join pipeline sees.
pub trait TicketProvider {
    /// Acquires one fresh place ticket for one join attempt.
    ///
    /// Implementations never retain `credential` beyond this call, never
    /// persist the ticket, and never perform a login or a challenge solve.
    fn place_ticket(
        &mut self,
        credential: &SessionCredential,
        target: &PlaceTarget,
    ) -> Result<PlaceTicket, TicketError>;
}
```

`JobId` is the project's job-id newtype. The trait is deliberately
synchronous: the live implementation may drive its own HTTP runtime
internally, while the join pipeline and the tests stay sans-io. If an
implementation needs to be used as a trait object, the project can use a
boxed-future adapter; the contract and error model do not change.

### 10.2 Error type

```rust
#[derive(Debug)]
pub enum TicketError {
    NoCredential,
    Unauthenticated { code: Option<u16> },
    CsrfRejected,
    MissingNegotiationHeader,
    Forbidden { code: Option<u16>, reason: ForbiddenReason },
    RequestRejected { code: Option<i32> },
    PlaceRefused { status: i32, reason: PlaceRefusal },
    RateLimited { retry_after: Option<Duration> },
    EndpointMissing { status: u16 },
    MalformedResponse,
    TicketTooLarge { len: usize },
    Network,
    Transient { attempts: u8 },
}

#[derive(Debug)]
pub enum ForbiddenReason { Origin, Referrer, User, Unknown }

#[derive(Debug)]
pub enum PlaceRefusal { NotAllowed, NotFound, Restricted, QueueFull, Banned, Unknown }
```

`TicketError` contains no payload bytes. Its derived `Debug` is safe because
none of its fields are secret; `PlaceRefused` stores a classification, not
the raw message.

### 10.3 Live provider and injectable HTTP

The live implementation is a thin policy layer over an injectable exchange:

```rust
pub struct TicketHttpRequest {
    pub method: Method,
    pub url: Url,              // may carry the legacy ticket/sig query; never logged
    pub headers: HeaderMap,    // includes Cookie and X-CSRF-TOKEN
    pub body: Vec<u8>,
    // No Debug; a redacted accessor exists for tests.
}

pub struct TicketHttpResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,         // capped; never logged
}

pub trait TicketHttp {
    fn execute(&mut self, request: TicketHttpRequest)
        -> Result<TicketHttpResponse, TransportError>;
}
```

`LiveTicketProvider<H: TicketHttp>` implements `TicketProvider`. It owns the
CSRF cache, the retry policy and the freshness clock. It performs only the
requests of section 4 and never follows a cross-host redirect.

`TransportError` is already redacted: host and path only, no query, no
headers, no body.

### 10.4 Fake implementations

Two fakes are required for the test boundary:

```rust
/// Scripted results for join-pipeline tests. Performs no I/O.
pub struct FakeTicketProvider {
    script: VecDeque<Result<PlaceTicket, TicketError>>,
    targets: Vec<PlaceTarget>,
}

impl TicketProvider for FakeTicketProvider {
    fn place_ticket(
        &mut self,
        credential: &SessionCredential,
        target: &PlaceTarget,
    ) -> Result<PlaceTicket, TicketError> {
        // asserts the credential is non-empty, records the target,
        // returns the next scripted result
    }
}

/// Scripted HTTP exchanges for provider unit tests. Performs no I/O.
pub struct FakeTicketHttp {
    script: VecDeque<FakeResponse>,
    requests: Vec<RedactedRequest>,
}
```

The fake ticket provider is what join-pipeline tests use. The fake HTTP is
what the live provider's tests use. Neither opens a socket, reads a file or
consults the clock; a `FakeClock` is injected for backoff and freshness.

### 10.5 Conformance tests

Every implementation of `TicketProvider` and every test of the live provider
must satisfy:

| Test | Setup | Expected |
|:-----|:------|:---------|
| T1 CSRF dance | First response `403` + `x-csrf-token`, second `200` + `rbx-authentication-ticket` | Two requests; the second carries `X-CSRF-TOKEN`; the returned bytes equal the header value |
| T2 Unauthenticated | `401` | One request; `Unauthenticated`; no CSRF probe |
| T3 CSRF twice | `403` + token twice | `CsrfRejected`; no third request |
| T4 Rate limit | `429` + `Retry-After: 7`, then `200` | Honour 7 s on the fake clock; return the ticket |
| T5 Request rejected | `400` code `-1` | `RequestRejected`; no retry |
| T6 Place refusal | `200` `status: 0`, `message` present | `PlaceRefused`; no ticket; no raw message in the error |
| T7 Missing ticket | `200` `status: 2`, empty/missing `ClientTicket` | `MalformedResponse` |
| T8 Oversize | Response ticket longer than 16 KiB | `TicketTooLarge`; no allocation of the `0x8A` buffer |
| T9 Redaction | Canary secret in the credential/ticket; format every error | Canary bytes never appear in `Display`/`Debug`/logs |
| T10 Fake pipeline | `FakeTicketProvider` with a canned ticket | Join uses the canned bytes; zero HTTP exchanges |
| T11 Wire vector | Encode the section 11.2 ticket | Byte-for-byte match |
| T12 Cross-host redirect | `307` to a non-allowlisted host | `Network`; no request to the target; no cookie sent |
| T13 Freshness | Fake clock advances past 120 s | Ticket discarded; a new acquisition is requested |
| T14 No credential | Empty credential | `NoCredential`; zero requests |
| T15 No login | Any error | No request to a login, signup, redeem or challenge endpoint |
| T16 Game Join agent | A successful place-ticket exchange and a successful account-ticket exchange | The `/v1/join-game` request carries `User-Agent: Roblox/WinInet`; `/v1/authentication-ticket` keeps the configured provider agent |

The suite is deterministic. It uses a fixed clock, a fixed script and
synthetic bytes; it never depends on wall-clock time or the network.

## 11. Test vectors

All values here are synthetic. `FAKE` and `<redacted>` are not valid Roblox
credentials. The ticket is deliberately shaped like a live one to exercise
the opaque-byte rules; it is not real.

### 11.1 Ticket framing

Place ticket bytes (40 bytes):

```text
1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17
```

Varstring encoding (`LEB128 length 0x28` followed by the 40 bytes):

```text
28 31 37 30 30 30 30 30 30 30 30 3B 52 6B 46 4C 52 51 3D 3D 3B 56
6B 56 44 56 45 39 53 3B 56 45 6C 44 53 30 56 55 3B 31 37
```

An implementation that splits this value on `;`, base64-decodes
`RkFLRQ==` to `FAKE`, or parses `1700000000` as a timestamp has violated
section 5.2. The vector is there to catch exactly those mistakes.

### 11.2 Current-profile `0x8A` body

Synthetic fields: `player_id = 12345`, the ticket above,
`protocol_version = 36` LE, empty `security_key`, `platform = "Win32"`,
`product_name = "roblox"`, `ticket_hash = 0x0BADF00D`, `ticket_hash_xor = 0`,
empty `crypto_hash`, `session_id = {"SessionId":"test"}`, magic
`0xC001CAFE` LE. This is the current plaintext form from
`net-transport-roblox.md` §8.3; the live body would be sealed.

| Offset | Size | Bytes | Field |
|:------:|:----:|:------|:------|
| 0-2 | 3 | `F2 C0 01` | `player_id = 12345`, zigzag LEB128 |
| 3-43 | 41 | `28 31 37 30 30 30 30 30 30 30 30 3B 52 6B 46 4C 52 51 3D 3D 3B 56 6B 56 44 56 45 39 53 3B 56 45 6C 44 53 30 56 55 3B 31 37` | `client_ticket` varstring, 40 bytes |
| 44-47 | 4 | `24 00 00 00` | `protocol_version = 36`, little-endian |
| 48 | 1 | `00` | `security_key`, empty |
| 49-54 | 6 | `05 57 69 6E 33 32` | `platform = "Win32"` |
| 55-61 | 7 | `06 72 6F 62 6C 6F 78` | `product_name = "roblox"` |
| 62-65 | 4 | `8D E0 B7 5D` | `ticket_hash = 0x0BADF00D`, ULEB128 |
| 66 | 1 | `00` | `ticket_hash_xor = 0` |
| 67 | 1 | `00` | `crypto_hash`, empty |
| 68-88 | 21 | `14 7B 22 53 65 73 73 69 6F 6E 49 64 22 3A 22 74 65 73 74 22 7D` | `session_id = {"SessionId":"test"}` |
| 89-92 | 4 | `FE CA 01 C0` | magic `0xC001CAFE`, little-endian |

Total body: 93 bytes. Full message with the `0x8A` id (94 bytes):

```text
8A F2 C0 01 28 31 37 30 30 30 30 30 30 30 30 3B 52 6B 46 4C 52 51 3D
3D 3B 56 6B 56 44 56 45 39 53 3B 56 45 6C 44 53 30 56 55 3B 31 37 24
00 00 00 00 05 57 69 6E 33 32 06 72 6F 62 6C 6F 78 8D E0 B7 5D 00 00
14 7B 22 53 65 73 73 69 6F 6E 49 64 22 3A 22 74 65 73 74 22 7D FE CA
01 C0
```

The `00` after `24 00 00 00` is the empty `security_key`; the `00` after
`8D E0 B7 5D` is `ticket_hash_xor`; the `00` after it is the empty
`crypto_hash`. The last four bytes are the magic, not part of the session
id.

### 11.3 Legacy-profile `0x8A` body

Same ticket and player id, with the legacy fields: `data_model_hash = "dm"`,
`protocol_version = 36` BE, `security_key = "K"`, `luau_response = 0`,
`crypto_hash` empty, `session_id = "S"`, `golden_hash = 0xC001CAFE` BE.

| Offset | Size | Bytes | Field |
|:------:|:----:|:------|:------|
| 0-2 | 3 | `F2 C0 01` | `player_id = 12345`, zigzag LEB128 |
| 3-43 | 41 | `28 31 37 30 30 30 30 30 30 30 30 3B 52 6B 46 4C 52 51 3D 3D 3B 56 6B 56 44 56 45 39 53 3B 56 45 6C 44 53 30 56 55 3B 31 37` | `client_ticket` varstring |
| 44-46 | 3 | `02 64 6D` | `data_model_hash = "dm"` |
| 47-50 | 4 | `00 00 00 24` | `protocol_version = 36`, big-endian |
| 51-52 | 2 | `01 4B` | `security_key = "K"` |
| 53-58 | 6 | `05 57 69 6E 33 32` | `platform = "Win32"` |
| 59-65 | 7 | `06 72 6F 62 6C 6F 78` | `product_name = "roblox"` |
| 66-69 | 4 | `8D E0 B7 5D` | `ticket_hash = 0x0BADF00D` |
| 70 | 1 | `00` | `ticket_hash_xor = 0` |
| 71 | 1 | `00` | `luau_response = 0` |
| 72 | 1 | `00` | `crypto_hash`, empty |
| 73-74 | 2 | `01 53` | `session_id = "S"` |
| 75-78 | 4 | `C0 01 CA FE` | `golden_hash = 0xC001CAFE`, big-endian |

Total body: 79 bytes. Full message (80 bytes):

```text
8A F2 C0 01 28 31 37 30 30 30 30 30 30 30 30 3B 52 6B 46 4C 52 51 3D
3D 3B 56 6B 56 44 56 45 39 53 3B 56 45 6C 44 53 30 56 55 3B 31 37 02
64 6D 00 00 00 24 01 4B 05 57 69 6E 33 32 06 72 6F 62 6C 6F 78 8D E0
B7 5D 00 00 00 01 53 C0 01 CA FE
```

The legacy body is not a prefix of the current body: after the ticket it
has `data_model_hash`, then a big-endian version, then `K`; the current body
has a little-endian version and an empty security key. A decoder that tries
one and falls back to the other must validate the trailing marker/field
before accepting the ticket.

### 11.4 Size boundary

| Varstring length | Encoding | Outcome |
|:-----------------|:---------|:--------|
| `0` | `00` | valid only in anonymous/local policy |
| `40` (`0x28`) | `28` | the vector above |
| `16384` (`0x4000`) | `80 80 01` | accepted at the cap |
| `16385` (`0x4001`) | `81 80 01` | `TicketTooLarge` |

The whole-message cap is independent: a 16 KiB ticket plus the other fields
must still fit under the transport's 64 KiB `0x8A` cap. The encoder checks
both.

### 11.5 HTTP exchange vectors

The response bodies below are illustrative. Only the statuses, headers and
numeric error codes are sourced; the JSON envelopes are shown so a test can
exercise parsing without inventing a different shape. No value here is real.

#### V1. Missing or invalid cookie

```http
POST /v1/authentication-ticket HTTP/1.1
Host: auth.roblox.com
Cookie: .ROBLOSECURITY=<redacted-invalid>
RBXAuthenticationNegotiation: 1
Content-Type: application/json
```

```http
HTTP/1.1 401 Unauthorized
Content-Type: application/json

{"errors":[{"code":0,"message":"Authorization has been denied for this request."}]}
```

Expected: `Unauthenticated { code: Some(0) }`; no CSRF probe, no retry.
The body is not logged. The status and the numeric code are the contract;
the envelope is illustrative.

#### V2. CSRF challenge then success

```http
POST /v1/join-game HTTP/1.1
Host: gamejoin.roblox.com
Cookie: .ROBLOSECURITY=<redacted>
Content-Type: application/json

{"placeId":123456789,"isTeleport":false}
```

```http
HTTP/1.1 403 Forbidden
x-csrf-token: <redacted-csrf>

{"errors":[{"code":0,"message":"Token Validation Failed"}]}
```

Retry:

```http
POST /v1/join-game HTTP/1.1
Host: gamejoin.roblox.com
Cookie: .ROBLOSECURITY=<redacted>
X-CSRF-TOKEN: <redacted-csrf>
Content-Type: application/json

{"placeId":123456789,"isTeleport":false}
```

```http
HTTP/1.1 200 OK
Content-Type: application/json

{"jobId":"00000000-0000-0000-0000-000000000001","status":2,"joinScript":{"ClientTicket":"<redacted-place-ticket>","PlaceId":123456789},"queuePosition":0}
```

Expected: exactly two requests; the second carries the token; the ticket is
the exact `ClientTicket` bytes; the token and ticket are absent from logs.

#### V3. Rate limited

```http
HTTP/1.1 429 Too Many Requests
Retry-After: 7
Content-Type: application/json

{"errors":[{"code":3,"message":"Too many requests, please slow down."}]}
```

Expected: `RateLimited { retry_after: Some(7 s) }`; retry after 7 s on the
injected clock; at most 3 attempts. The raw message is not stored.

#### V4. Place refusal inside a `200`

```http
HTTP/1.1 200 OK
Content-Type: application/json

{"jobId":"JoinPlace=123456789;","status":0,"joinScriptUrl":null,"authenticationUrl":null,"authenticationTicket":null,"message":null}
```

Expected: `PlaceRefused { status: 0, reason: Unknown }`; no ticket; no
retry. This is the observed 2020 shape for a failing place (S8). A
`statusData.creatorExperienceBan` object classifies as `Banned`; a `403`
with code `1`/`2` classifies as `Forbidden`/`Unauthenticated`, not as a
place refusal.

#### V5. Success and extraction

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "jobId": "00000000-0000-0000-0000-000000000001",
  "status": 2,
  "joinScript": {
    "ClientTicket": "1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17",
    "PlaceId": 123456789,
    "UserId": 1,
    "SessionId": "<redacted>",
    "RandomSeed1": "<redacted>"
  },
  "message": null,
  "queuePosition": 0
}
```

Expected: `PlaceTicket` bytes equal the 40-byte synthetic ticket exactly;
the identity fields are available to the join-data layer but are not part of
the ticket; `authenticationTicket` is ignored.

#### V6. Legacy launcher and join script

```http
GET /Game/PlaceLauncher.ashx?request=RequestGame&placeId=123456789&browserTrackerId=0&isPlayTogetherGame=false HTTP/1.1
Host: www.roblox.com
Cookie: .ROBLOSECURITY=<redacted>
Accept: application/json
```

```http
HTTP/1.1 200 OK
Content-Type: application/json

[{"jobId":"00000000-0000-0000-0000-000000000001","status":2,"joinScriptUrl":"https://assetgame.roblox.com/Game/Join.ashx?ticketVersion=2&ticket=<redacted-json>&sig=<redacted>","authenticationUrl":"https://www.roblox.com/Login/Negotiate.ashx","authenticationTicket":"<redacted>","message":null}]
```

Then `GET` the `joinScriptUrl` with the cookie. The response is a signed
script:

```text
--rbxsig%<redacted-signature-blob>%
{"ClientPort":0,"MachineAddress":"127.0.0.1","ServerPort":53640,"ClientTicket":"1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17","PlaceId":123456789,"UserId":1,"SessionId":"<redacted>","RandomSeed1":"<redacted>"}
```

Expected: `PlaceTicket` equal to the 40-byte synthetic ticket; the
`joinScriptUrl` is never logged; the signature is not verified; the
`authenticationTicket` is not used.

### 11.6 Fake-provider sequence

```rust
let mut provider = FakeTicketProvider::new(vec![
    Ok(PlaceTicket::from_static(
        b"1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17",
    )),
    Err(TicketError::Unauthenticated { code: Some(0) }),
]);

let first = provider.place_ticket(&credential, &target).unwrap();
assert_eq!(first.as_bytes(), b"1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17");

let second = provider.place_ticket(&credential, &target);
assert!(matches!(second, Err(TicketError::Unauthenticated { .. })));
assert_eq!(provider.targets(), &[target.clone(), target]);
```

The fake performs no I/O. The join pipeline test passes the fake, opens no
socket and asserts the exact ticket bytes; the second call proves the error
path does not leak a previous ticket or a secret.

## 12. Open questions

Each question lists the candidates and the evidence. No candidate is
promoted to fact.

**Q1. What is the account auth ticket's TTL?**
Candidates: (a) a few seconds, because it is one-time and exchanged
immediately; (b) around 30 seconds; (c) longer, with single-use enforced
server-side. S4 says "one time use", S11 says it is dead after exchange, and
no public source gives a duration. Consequence: rustblox must use it
immediately and never cache it. Resolve by observing a live ticket's
rejection timing, if the project ever measures it.

**Q2. Are `Origin`/`Referer` required, and with which values?**
S4 lists `403` code `2` "The UrlReferrer was invalid or came from outside
Roblox" for the ticket route, which implies a referrer check. The exact
allowed origin set, whether `Origin` alone suffices, and whether a native
client may omit `Referer` are unknown. Candidates: send both
`https://www.roblox.com` values (current policy); send none and accept a
`403`; make them configurable. The spec makes them optional configuration,
LOW.

**Q3. What is the place ticket's TTL, and is it IP-bound?**
Candidates: (a) a single join attempt, valid for a short window (seconds to
minutes); (b) longer, with the game server checking place/user/session; (c)
IP-bound, as the launcher's negotiation ticket is described in a revival
write-up. S8's `TimeStamp` and S12's `ts` prefix suggest a time, but the
semantics are not public. Consequence: use immediately and discard after one
attempt. Resolve by measuring rejection timing and by comparing a ticket
fetched on one egress IP with a join from another.

**Q4. What hash do `ticket_hash` and `ticket_hash_xor` carry?**
Candidates: (a) a truncated SHA-1/SHA-256 of the ticket bytes; (b) a
non-cryptographic hash; (c) a constant or build-dependent value. S13 calls
the pair a self-check, and `net-application-roblox.md` calls the first a
hash of `clientTicket` in non-Studio sessions. The live algorithm is not
public. Consequence: a rustblox server treats the pair as a diagnostic; a
live-compatible client may need the exact algorithm, which is a blocker for
byte-exact live joins. Resolve only from public documentation or black-box
captures, never from decompiled code.

**Q5. Is there a ticket renewal endpoint?**
Candidates: (a) no; re-request the ticket from the same route; (b) an
undocumented `/v1/authentication-ticket/renew`; (c) the `0x8A` ticket has no
renewal and a new join requires a new join request. No public source in this
spec's set documents a renewal route. The spec therefore says "refresh =
new request" and does not use an undocumented route.

**Q6. How does a place refusal surface for a real client?**
Candidates: (a) `200` with `status != 2` and `message`; (b) `403` with a
message; (c) a `400` code; (d) a redirect to an error page. S8 shows
`status: 0` with null URLs; support threads show "not authorized to join
this game" dialogs; the official model only documents `status: 2` as
joining. The status-code table is OPEN. Consequence: classify only what is
evidenced (`statusData.creatorExperienceBan`, `status: 0`, HTTP 403 codes)
and report the rest as `Unknown` with the numeric status.

**Q7. Which host serves the current launcher?**
Candidates: (a) `www.roblox.com/Game/PlaceLauncher.ashx`, per the 2025
community report; (b) `assetgame.roblox.com/game/PlaceLauncher.ashx`, per
the 2020 capture; (c) both, with a redirect. S6 says the old `assetgame`
address now 404s. The spec uses the returned `joinScriptUrl` host and an
allowlist, not a hardcoded host, and marks the launcher path LOW-MED.

**Q8. Does the live service accept a non-Roblox `User-Agent`?**
Candidates: (a) the API is agent-agnostic; (b) a `Roblox/*` agent is
required; (c) an agent plus a client-assertion is required. No public source
documents this. rustblox sends its honest agent and reports a `403` rather
than spoofing. If a live join is blocked solely by the agent, that is a
product decision for the integration owner, not a reason to forge one in
this spec.

**Q9. Is `0x8A session_id` the join script's `SessionId`, and in what
encoding?**
Candidates: (a) the same UUID string; (b) a JSON document containing it
(S13 observes JSON in the current profile); (c) a separately generated
value. The application spec owns the payload; this spec only says the client
must not invent one. Resolve with a capture.

**Q10. Does the current Game Join API require CSRF?**
Candidates: (a) yes, like every authenticated POST; (b) no, because the
service uses the cookie plus a same-site check. The 2024 official document
drops the 403 rows that the 2020 document had, but that is not evidence of
absence. The spec sends `X-CSRF-TOKEN` when it has one and handles the CSRF
challenge; this is safe either way.

**Q11. Is the `joinScript` always inline, or only when `status == 2` via
`joinScriptUrl`?**
Candidates: (a) inline on the current API; (b) URL-only, as in the 2020
launcher; (c) both, depending on the endpoint/build. The 2024 model has both
fields. The spec handles both: use the inline `ClientTicket`; if absent,
fetch the URL and extract it.

**Q12. Are there anti-bot checks on the ticket route beyond CSRF?**
Candidates: (a) none for a cookie-bearing caller; (b) a client assertion
from `GET /v1/client-assertion` is required; (c) a browser challenge or
Arkose token is required. S6/S7 show the assertion flow and the fallback to
no body. rustblox never solves a CAPTCHA or forges an assertion. If a
challenge appears, the result is a typed failure and a report, not a bypass.

**Q13. Does the `ClientTicket` reach the wire verbatim?**
Candidates: (a) the exact join-script string is the `0x8A` value; (b) the
client URL-decodes or base64-decodes part of it first; (c) a different
ticket is minted for the game server. S12 observed the full
`ts;b64;b64;b64;17` form in `0x8A`, and S9 shows the same shape in the join
script. The spec takes verbatim bytes as the contract and forbids parsing;
resolve with a same-session capture if exact interop is required.

**Q14. What is the maximum live ticket size?**
Candidates: (a) about 2 KiB, as observed; (b) up to 16 KiB; (c) larger after
a format change. The physical `0x8A`/varstring cap is 16 KiB by policy; the
service's own limit is unknown. The provider rejects above 16 KiB and never
truncates.

**Q15. Is the legacy launch `ticket=` JSON signed separately from the join
script, and does the signature cover the query string?**
Candidates: (a) `sig` covers the encoded `ticket`; (b) the whole URL;
(c) the script's `--rbxsig%` covers the JSON only. rustblox does not verify
either signature; it relies on TLS and the allowlisted host. Resolve only if
a future implementation needs offline verification with a public key.

## 13. Source-to-claim map

| Claim | Sources |
|:------|:--------|
| Game Join paths, request bodies, response fields, `status == 2`, `400 -1`, `429 3` | S1 |
| Current `joinScript` fields including `ClientTicket`, `SessionId`, `RandomSeed1`, `PepperId`, `TokenGenAlgorithm` | S2 |
| Auth route shapes and the `400`/`401`/`403` code style | S3, S4 |
| `POST /v1/authentication-ticket`, one-time use, custom header, `rbx-authentication-ticket` | S4, S5, S10, S11 |
| CSRF 403/`x-csrf-token` → `X-CSRF-TOKEN` retry | S5, S8, S10 |
| `GET /v1/client-assertion` and `{"clientAssertion":...}` body | S6, S7 |
| 401 before CSRF with a missing cookie | S7 |
| `PlaceLauncher.ashx` request/response, `status` 0/2, `joinScriptUrl` with `ticketVersion=2&ticket=...&sig=...` | S5, S6, S8 |
| `ClientTicket` shape and length in a join script | S9 |
| Current ticket shape `ts;b64;b64;b64;17` and `0x8A` size | S12, S13 |
| `0x8A` field order, ticket cap, encryption caveat, rejection paths | S13 |
| Join-data keys, `Player` identity mapping and client-claim warning | S14 |
| Server authority over identity and replication | S15 |
| Privacy rules, size policies, retry defaults and the `TicketProvider` contract | Rustblox design decisions in this document |

## 14. Implementation notes: `player::engine::auth` (2026-12-11)

These notes record where the first implementation had to choose a behaviour
that this document marks OPEN, LOW or a policy default. Each choice is named
so a later live measurement can replace it without touching the join
pipeline.

### 14.1 Shape

- The provider lives in `crates/player/src/engine/auth.rs`. The crate owns the
  HTTP and credential boundary; `rbx-net` continues to see only opaque bytes
  in `ClientConfig.ticket`.
- `SessionCredential` is loaded from `--credential-file` (which wins) or
  `RUSTBLOX_ROBLOX_COOKIE`. It is never read from argv. The file may contain a
  bare value, `.ROBLOSECURITY=<value>`, `ROBLOSECURITY=<value>`,
  `Cookie: .ROBLOSECURITY=<value>`, a trailing newline and a UTF-8 BOM.
  Multiple cookies, whitespace inside the value, non-ASCII bytes, NUL, CR, LF
  and embedded quotes/backslashes are rejected. A named but unreadable file is
  an error; there is no silent fallback to the environment.
- `TicketProvider::place_ticket` keeps the section 10.1 signature.
  `PlaceTicket` carries the opaque bytes plus a `PlaceJoin` metadata value, so
  the caller receives the join response fields without a second trait method.
  `PlaceTicket::into_parts` moves the metadata and a `Zeroizing<Vec<u8>>` out
  for the one copy the `rbx-net` configuration requires.
- `PlaceTicket` records the local acquisition time. The diagnostic
  `expires_at_ms` is `acquired_at_ms + 120_000`, the section 5.4 freshness
  margin; it is not the service's (OPEN) TTL.
- `LiveTicketProvider` implements only the routes in section 4: the Game Join
  POST, the optional `joinScriptUrl` GET, the optional
  `GET /v1/client-assertion` and `POST /v1/authentication-ticket`. There is no
  login, sign-up, redeem, renewal or challenge endpoint.

### 14.2 Request fields chosen

- Game Join body: exactly `placeId`, `isTeleport` and `browserTrackerId: 0`,
  plus `gameId` for `/v1/join-game-instance`. `gameJoinAttemptId`,
  `gamerTag`, `isPartyLeader`, `isPlayTogetherGame`, `channelName`,
  `joinOrigin`, `partyId` and the other optional fields are omitted. This is
  the section 4.4.2 minimum plus the install id the example shows; no client
  assertion or party context is fabricated.
- `Origin: https://www.roblox.com` and `Referer: https://www.roblox.com/` are
  sent by default on POST routes and can be disabled with
  `LiveTicketProvider::with_browser_headers(false)` (Q2).
- A cached CSRF token is sent proactively on later POSTs to the same host and
  credential. The cache is scoped by a SHA-256 of the credential and by host;
  replacing the credential clears it. Tokens and assertions are zeroized when
  replaced or dropped.
- The account-ticket POST always sends `RBXAuthenticationNegotiation: 1`,
  `Content-Type: application/json` and either
  `{"clientAssertion":"..."}` or `{}` after a failed assertion (section
  4.3.1's legacy fallback). The account ticket is read only from the
  `rbx-authentication-ticket` response header.
- Ticket, CSRF token and assertion sizes use the section 5.3 caps. Bodies are
  read through a capped reader before allocation growth; the JSON cap is
  1 MiB and the join-script cap is 4 MiB.
- `joinScriptUrl` is followed only on an exact allowlisted host and only as a
  GET. Its `--rbxsig%...%` prefix is skipped, never verified. A
  `PlaceLauncher.ashx` request is **not** implemented: section 4.5/4.6 makes
  it an explicit compatibility mode and Q7 leaves the current host LOW-MED.
  The inline/URL join-script extraction inside the primary Game Join path is
  implemented because section 4.4.4 and V6 specify it.

### 14.3 Statuses and retries

| Result | Decision |
|:-------|:---------|
| HTTP `200` | success for Game Join and auth; other 2xx values are `MalformedResponse` because the endpoint models are documented as `200` |
| `307`/`308` | followed for at most 3 hops, same method and body, only to an absolute `https` allowlisted host; headers are rebuilt, never forwarded blindly |
| `301`/`302`/`303` | `Network`; section 4.1 only permits `307`/`308` |
| `401` | `Unauthenticated`, one request, no CSRF probe; the token cache is cleared |
| `403` + `x-csrf-token` | cache the token, retry once; a second 403 with a token is `CsrfRejected` |
| `403`, no token, code `0` | `CsrfRejected` |
| `403` auth code `2` | `Forbidden { Referrer }` |
| `403` Game Join code `1` | `Forbidden { Origin }` |
| `403` Game Join code `2` | `Unauthenticated { code: Some(2) }` |
| `400` auth code `1` | `MissingNegotiationHeader` |
| `400` other / other 4xx | `RequestRejected { code }` |
| `404` | `EndpointMissing { status: 404 }` |
| `429` | honour `Retry-After` (delta-seconds or an IMF-fixdate), cap 60 s; otherwise 1 s, 2 s, 4 s backoff; 3 attempts total, then `RateLimited` |
| `5xx` | 1 s, 2 s, 4 s backoff; 3 attempts total, then `Transient { attempts }` |
| reset/timeout | bounded 3 attempts, then `Transient`; TLS, DNS, non-allowlisted redirects and malformed URLs are terminal `Network` |
| `200`, `status != 2` | `PlaceRefused`; only `statusData.creatorExperienceBan` is classified (`Banned`); every other non-2 join status is `Unknown` |
| `200`, `status == 2`, missing/empty `ClientTicket` | `MalformedResponse` |
| `200`, `ClientTicket` over 16 KiB | `TicketTooLarge`, checked before a `0x8A` buffer is built |
| join-script `PlaceId` present and not the requested place | `MalformedResponse` |

Only the numeric `errors[0].code` is read from an error body; the message is
never stored, logged or put in `TicketError`. The observer receives method,
host, path (no query), status and attempt only.

### 14.4 Live join wiring

- `player launch <URI>` is the only consumer of a URI's `gameinfo` ticket;
  see `docs/spec/launcher.md` for its redemption boundary.
- `player auth-ticket --place <ID> [--credential-file <FILE>] [--job <ID>]
  [--teleport]` prints `ticket_length`, `expires_at_ms` and the `PlaceJoin`
  metadata. `SessionId` and `RandomSeed1` print as `<redacted>`; the ticket,
  cookie, CSRF token and assertion never print.
- `--join <PLACE_ID>` on `run`, `session` or `play`, or the `join` command,
  performs the same acquisition. Section 15 below replaces the handshake-only
  stop with the live client build: the session is kept past
  `ClientEvent::Joined`, its `0x0B` snapshot is imported and a client script
  host runs for the requested frames. A `0x9B` challenge is reported as
  unsupported, not solved.
- `client_config_from_ticket` requires a positive `UserId` (the claim sent in
  `0x8A`), uses protocol version `36`, platform and product `rustblox`, the
  join response's `SessionId`, a `0x92` place nonce and a `0x90` JSON document
  built from the response fields. The document never includes the ticket,
  cookie, CSRF token, assertion, security key or raw join response.
- The game-server address is taken from `MachineAddress`/`ServerPort`, then
  `ServerConnections`, then `UdmuxEndpoints`. Resolution happens only in the
  live handshake path; the ticket and HTTPS paths are DNS-free in tests.
- The one unavoidable copy is `ClientConfig.ticket: Vec<u8>`, because that is
  the landed `rbx-net` contract. The source bytes and the CSRF/assertion
  buffers are zeroized; the configuration copy is owned by the session until
  it drops.
- Content fetching is a separate boundary from the ticket: the live client's
  `ContentHost` never receives the ticket, cookie, CSRF token or assertion.
  It requests public assets only, and a restricted asset's `401` or `403` is a
  typed terminal failure. `play --join` builds the host from `--content-dir`,
  `--fetch-assets` and `--asset-cache-dir`; a join by id defaults the local
  store to `<asset-cache-dir>/content` and fetching to on.

### 14.5 Inference report

Everything below is a choice, not a sourced wire fact:

- the exact minimum Game Join body (section 4.4.2 labels the fields, not which
  optional ones the current service tolerates);
- sending `Origin`/`Referer` by default and making them configurable (Q2);
- `200` as the only accepted success status for the auth and Game Join
  routes;
- `301`/`302`/`303` as terminal `Network` rather than followed;
- treating a second `403` carrying a token as terminal `CsrfRejected` (T3);
- classifying only `creatorExperienceBan` as `Banned` and leaving the rest of
  the place-status table `Unknown` (Q6);
- the 120 s local freshness floor (section 5.4 already labels it
  `[INFERENCE]`);
- the exact cookie-file spellings accepted by the loader;
- the extra credential character restrictions (printable ASCII without
  `;`, `"` or `\`) beyond the NUL/CR/LF rule of section 5.2;
- `ClientConfig` platform/product values and the `0x90` key set.

## 15. Implementation notes: live client build (2026-12-11)

These notes extend section 14. The ticket boundary itself is unchanged.

- `player::engine::live::LiveClient` is the first consumer that keeps the
  session after `ClientEvent::Joined`. `PendingJoin::connect` validates the
  join metadata through `auth::live_join_config` and takes its public
  `into_client_config`, copies the opaque ticket once into `ClientConfig`,
  resolves the advertised game-server address, and binds a non-blocking UDP
  socket. `LiveClient::connect` polls a
  wall clock for at most 45 seconds; tests drive `PendingJoin::poll` with their
  own millisecond clock.
- `player join <PLACE_ID>` (or `join --place <ID>`) and `--join <PLACE_ID>` on
  `run` and `session` acquire a place ticket through the production provider
  and then run the live client for `--frames` frames (default 60, 1/60 s
  each). `play --join` acquires the same ticket but opens the windowed host
  over the joined replica, as `docs/spec/player-play.md` section 5 describes.
- After the join the client decodes the server's `0x97` schema, decodes every
  received `0x0B` body, converts the snapshot to `rbx_formats::Tree`, and
  imports it with the `DataModel` root as the parent. Importing roots detached
  rejects every NotCreatable service, so the root parent is required.
- The ticket, cookie, CSRF token, assertion and session id never appear in a
  `LiveError`, in host output or in the CLI diagnostics. Ticket acquisition
  failures remain `CliError::Auth`; join, schema and import failures map to
  `CliError::Live`; both print `error: <text>` and exit with status 1. A
  disconnect after the join is reported as a network warning at the frame that
  observes it, not as a process failure, matching the client loop policy.
