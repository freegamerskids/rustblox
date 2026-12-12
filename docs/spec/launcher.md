# Launch protocol, deep links and the desktop handler

> **Status: implemented target spec.** This document owns the `player launch`
> command, the `roblox-player:` and `roblox://` URI grammars, the mapping of a
> launch to a join request or an app navigation, the single-instance
> supervisor and the Linux desktop integration files. It extends
> `docs/spec/auth-ticket.md` (which owns the credential and place-ticket
> boundary) and `docs/spec/luaapp.md` (which owns app deep-link delivery).
>
> Sources are public documentation, public open-source launchers and live
> black-box observation of the public website and services. No proprietary
> code, decompiled output or asset is used or reproduced.

## 1. Scope

This spec covers:

- the two URI schemes a browser hands to a desktop Roblox client:
  `roblox-player:...` (the traditional game/app launch) and
  `roblox://...` (the universal deep link);
- the field grammar, percent-decoding, bounds and rejection rules;
- mapping `placelauncherurl` to a join request: matchmaking, a specific job
  id, a private server, following a user, a reserved server and teleports;
- mapping `roblox://experiences/start` and the legacy `roblox://placeId=...`
  form to the same join request;
- routing `roblox://navigation/...` and `launchmode:app` to the Lua app shell
  through `player app --deep-link`;
- the `player launch <URI>` command line, including `--dry-run`,
  `--headless`, `--frames` and content options;
- redeeming a launch URI's one-time authentication ticket, in memory, for
  the place join of that run only (owner decision, 2026-12-12);
- the single-instance supervisor that forwards a later launch to the running
  client and replaces its session, which is also how the client observes a
  launcher-driven teleport/relaunch;
- the Linux desktop entry and the per-user install script that registers both
  schemes with `xdg-mime`;
- the redaction rules for tickets, private-server codes, launch data and the
  raw URL;
- a test boundary: deterministic URI vectors, a scripted redeem exchange, a
  sandboxed install-script test and one ignored live launch test.

Out of scope:

- Studio launch modes (`edit`, `plugin`, `build`): the player rejects them;
  Roblox Studio is a different application;
- the in-experience server-initiated teleport flow, the `0x8A` wire and the
  app's own route handling: `docs/spec/net-application-roblox.md`,
  `docs/spec/auth-ticket.md` and `docs/spec/luaapp.md` own those;
- browser integration, the website's launch-button implementation and any
  web-page scraping;
- anti-bot challenges, CAPTCHAs and fingerprint spoofing. A typed failure is
  reported instead;
- Windows registry and macOS `Info.plist` registration. This slice targets
  Linux; the same URI/CLI boundary is portable.

## 2. Sources

| Key | Source | Used for |
|:---:|:-------|:---------|
| L1 | [Bloxstrap wiki, "A deep dive on how the Roblox bootstrapper works"](https://github.com/bloxstrap/bloxstrap/wiki/A-deep-dive-on-how-the-Roblox-bootstrapper-works) (Bloxstrap is MIT; documentation read, no code copied) | The two schemes, protocol-handler registration, the `+`-separated `key:value` grammar, `launchmode:app` versus `launchmode:play`, the observed `play` URI shape, `roblox://experiences/start` parameters |
| L2 | [Roblox-Apis, `Other/roblox-player.md`](https://github.com/NoTwistedHere/Roblox-Apis/blob/main/Other/roblox-player.md) (community mirror) | The canonical `roblox-player:1+launchmode:...` example and the `--play -a ... -t ... -j ... -b ...` command line the stock player derives from it |
| L3 | [Roblox Creator Hub, "Deep links"](https://create.roblox.com/docs/production/promotion/deeplinks) | Official `roblox://placeId=...` format, the `placeId`/`userId`/`accessCode`/`linkCode`/`gameInstanceId`/`launchData` parameters, the 200-byte decoded launch-data limit, URL-encoding rule |
| L4 | [Bloxstrap wiki: `roblox://experiences/start` parameter list](https://github.com/bloxstrap/bloxstrap/wiki/A-deep-dive-on-how-the-Roblox-bootstrapper-works) | `gameInstanceId`, `reservedServerAccessCode`, `joinAttemptId`, `joinAttemptOrigin`, `callId`, `browserTrackerId` as observed parameters |
| L5 | [`docs/spec/auth-ticket.md`](auth-ticket.md) | The credential boundary, the Game Join request and response, the auth-ticket endpoint, CSRF rules, the redemption endpoint and its statuses, privacy rules |
| L6 | [Public mirror of the Auth API v1 internal documentation](https://github.com/NoTwistedHere/Roblox-Apis/blob/main/Documentations/auth.roblox.com.md) | `POST /v1/authentication-ticket/redeem`: `authenticationTicket` body, required `RBXAuthenticationNegotiation` header, `400` code 1, `403` codes 3/4, `200` success |
| L7 | [Roblox Open Cloud documentation, deprecated deep-link note](https://create.roblox.com/docs/production/promotion/deeplinks) | The current direct-to-app form is deprecated in favour of share links; the parser still accepts it for installed clients |
| L8 | Live black-box observation of `www.roblox.com` and `auth.roblox.com` (2026-12-12), statuses and header presence only; no response bodies or secrets retained | The `Roblox/WinInet` user agent on the web join routes, the redeem CSRF challenge, the current dead legacy `Login/Negotiate.ashx` and `PlaceLauncher.ashx` routes |
| L9 | [`docs/spec/luaapp.md`](luaapp.md) | `LinkingService.OnLuaUrl`, `player app --deep-link`, the "deeplink exits the game and returns to the app" desktop behaviour |
| L10 | [Vinegar documentation](https://vinegarhq.org/) and [Sober documentation](https://sober.vinegarhq.org/) | Linux precedent: a wrapper owns the protocol handler and launches the player; no code read |

Bloxstrap is MIT-licensed; its documentation is cited and its code is not
used. Bonsai (GPL-3.0) is cited only through its public pull-request
description for the observed 2026 launch-button flow; no code is read or
translated. Every statement below is labelled with a confidence.

### 2.1 Confidence labels

| Label | Meaning |
|:-----:|:--------|
| **HIGH** | Official documentation, or two independent public sources agree. |
| **MED** | One public source or a live observation; a field may drift. |
| **LOW** | A single incomplete observation. |
| **DECISION** | The sources do not define the behaviour; this is rustblox's canonical choice. |

## 3. Terms

| Term | Meaning |
|:-----|:--------|
| **Launch URI** | The whole string the handler receives, for example `roblox-player:1+launchmode:play+...` |
| **Player payload** | The part after `roblox-player:`; version `1` followed by `+`-separated pairs |
| **Deep link** | A `roblox://` URI; either a join (`experiences/start`, `placeId=`) or an app navigation |
| **`gameinfo`** | The opaque account authentication ticket in a player payload; one-time and secret |
| **`placelauncherurl`** | An `https://www.roblox.com/Game/PlaceLauncher.ashx?...` URL whose query describes the join |
| **Join request** | `JoinLaunch`: the validated place/job/private/follow/teleport target, plus the launcher metadata |
| **Launch plan** | The redacted, printable summary of a join request or app navigation |
| **Supervisor** | The `player launch` process that owns the single-instance socket and runs a child client |

## 4. URI behaviour

### 4.1 Entry point and limits {#entry}

`player launch <URI> [options]` parses one URI, then either joins, runs the
app or prints the plan with `--dry-run`. The desktop entry calls the installed
wrapper, which calls `player launch "$@"`.

| Rule | Value | Confidence |
|:-----|:------|:-----------|
| Surrounding ASCII whitespace | Trimmed | DECISION |
| Maximum URI size | 16 KiB before parsing | DECISION |
| Control characters | Rejected (`0x00`-`0x1F`, `0x7F`) | DECISION |
| Scheme matching | ASCII case-insensitive `roblox-player:` and `roblox:` | HIGH |
| Other schemes | `LaunchError::UnknownScheme` | DECISION |
| Empty input | `LaunchError::EmptyUri` | DECISION |
| Output | Exit 0 on a parsed plan or successful run; exit 1 on any launch failure, including invalid options or a URI failure | DECISION |

### 4.2 `roblox-player:` grammar {#player}

The observed shape (L1, L2) is:

```text
roblox-player:1+launchmode:play+gameinfo:<ticket>+launchtime:<unix-ms>
  +placelauncherurl:<url>+browsertrackerid:<id>+robloxLocale:<locale>
  +gameLocale:<locale>+channel:<channel>+LaunchExp:InApp
```

| Rule | Behaviour | Confidence |
|:-----|:----------|:-----------|
| Version | The payload must start with `1+`; another version is `UnsupportedVersion` | MED |
| Separator | `+` between pairs; a pair is `key:value` | HIGH |
| Keys | ASCII letters, digits, `_`, `-`, `.`; compared case-insensitively | DECISION |
| Duplicate keys | Rejected; the URI is machine generated | DECISION |
| Leading `+` or empty segments | Ignored | DECISION |
| Values | Percent-decoded once (`%XX`); `+` is **not** a space in the outer payload | DECISION |
| `+` inside a value | A segment without a plausible `key:` continues the previous value. This preserves base64 `+` in `gameinfo` and form-encoded `+` inside a raw `placelauncherurl` | DECISION |
| `placelauncherurl` already percent-encoded (`https%3A...`) | Decoded once before URL parsing; a raw `https:` value is used as-is | DECISION |
| Unknown keys | Stored in the parse map and ignored | DECISION |
| Extension key size | 64 bytes, ASCII alphanumeric/`_-.`, else the parser treats it as a value continuation | DECISION |

The `+`-continuation rule is a deliberate trade-off. The stock format is
ambiguous when a value contains `+`; the stock ticket alphabet contains `+`,
and the website form-encodes spaces as `+` inside a raw `placelauncherurl`.
A continuation is only treated as a new pair when the text before its first
`:` is a plausible key, so `AAA+BBB` stays one ticket value. A value that
happens to contain `+word:` could be misread; it is bounded and the resulting
request is validated before any network exchange.

#### 4.2.1 Keys

| Key | Type | Use | Confidence |
|:----|:-----|:----|:-----------|
| `launchmode` | token | `play`, `app`, `edit`, `plugin`, `build` (case-insensitive) | HIGH |
| `gameinfo` | opaque ticket, or `0`/empty | Account authentication ticket; secret | HIGH |
| `launchtime` | Unix milliseconds | Diagnostic only | MED |
| `placelauncherurl` | absolute HTTPS URL | Join request description | HIGH |
| `browsertrackerid` | decimal `i64` | Install id echoed to Game Join | MED |
| `robloxLocale` | locale token (`en_us`) | Client locale | MED |
| `gameLocale` | locale token | In-experience locale; not separately wired by the engine | MED |
| `channel` | token | Deployment channel; recorded, not used to select a build | LOW |
| `LaunchExp` | token (`InApp`, `PreferInApp`) | Launch experiment marker; recorded | LOW |

An empty optional value is absent: the website writes `gameinfo:0` or
`+channel:` for "no ticket" and "default channel", and the parser stores
`None` rather than rejecting the URI. `launchtime` and `browsertrackerid`
follow the same rule.

`edit`, `plugin` and `build` are Studio modes. The player reports
`StudioMode` and exits; it never routes them to the app or to a place.

`launchmode:app` becomes an app launch with no deep link. The stock client
opens the desktop app; rustblox runs `player app` with the forwarded options.
An unknown launch mode is `UnknownLaunchMode`.

#### 4.2.2 `gameinfo` authentication ticket {#redeem}

`gameinfo` is an account-level, one-time authentication ticket
(`docs/spec/auth-ticket.md` section 4.3). It is not a place ticket and never
goes into `0x8A`.

| Rule | Behaviour | Confidence |
|:-----|:----------|:-----------|
| Value `0` or empty | No ticket | MED |
| Other value | Percent-decoded, validated as 1-16 KiB with no NUL/CR/LF, stored in a zeroized `AccountTicket` | DECISION |
| Logging | Never logged, printed, serialized or written | HIGH |
| Reuse | One redemption per process; after that the value is dead | HIGH |
| Redemption | `POST https://auth.roblox.com/v1/authentication-ticket/redeem` | HIGH (L6) |
| Request body | `{"authenticationTicket":"<ticket>"}`, `Content-Type: application/json` | HIGH (L6) |
| Required header | `RBXAuthenticationNegotiation: 1` | HIGH (L6) |
| CSRF | First POST without a token; on `403` with `x-csrf-token`, retry exactly once with `X-CSRF-TOKEN` | HIGH (L5) |
| Other headers | `User-Agent: Roblox/WinInet`, `Origin: https://www.roblox.com`, `Referer: https://www.roblox.com/my/account`, `Accept: application/json` | MED (L8) |
| Success | `200` with one `.ROBLOSECURITY` cookie in `Set-Cookie` | HIGH (L6) |
| Cookie handling | Read into a `SessionCredential` in memory for this run; never written, logged, cached or reused; zeroized on drop | DECISION |
| `400` code 1 | `MissingNegotiationHeader` | HIGH (L6) |
| `401` | `Unauthenticated` | HIGH (L5) |
| `403` code 3/4 | `Unauthenticated` (missing/invalid ticket) | HIGH (L6) |
| Other `403` | `CsrfRejected` when a token was sent, otherwise `Unauthenticated` | DECISION |
| `429` | `RateLimited`; no automatic retry | DECISION |
| `5xx` | `Transient`; no automatic retry | DECISION |
| Other status | `Rejected` | DECISION |
| Redirects | None; a 3xx is `Rejected` | DECISION |
| Body cap | 1 MiB; a larger response is malformed | DECISION |

This is the one place where rustblox redeems a ticket. The owner decision of
2026-12-12 makes the launcher behaviour match the stock client, which trades
`gameinfo` for a session at launch time (L2's `-a ... -t ...` arguments). The
`auth-ticket` and `join` commands still never redeem. The redemption session
is used only for the Game Join ticket of this launch; it is dropped as soon as
`execute_join` returns.

The stock client's legacy negotiation endpoints are dead as observed on
2026-12-12: `www.roblox.com/Login/Negotiate.ashx` answers
`301 /request-error?code=404` and `www.roblox.com/Game/PlaceLauncher.ashx`
answers `404` with a JSON error for both authenticated and unauthenticated
requests (L8). rustblox therefore maps `placelauncherurl` locally and uses the
Game Join API of `docs/spec/auth-ticket.md`; it never fetches the launcher URL.

#### 4.2.3 Join request from `placelauncherurl`

The URL must be an absolute HTTPS URL on `www.roblox.com` or
`assetgame.roblox.com` (port 443 or none), with no user info or fragment, and
its last path segment must be `PlaceLauncher.ashx` (case-insensitive). The
query is percent-decoded and parsed into a join request. rustblox never sends
a request to this URL; it is a description of the join.

| Query field | Type | Meaning | Confidence |
|:------------|:-----|:--------|:-----------|
| `request` | `RequestGame`, `RequestGameJob`, `RequestFollowUser`, `RequestPrivateGame`, `RequestReservedGame` | Join family; required | HIGH for the first four (L1/L2), MED for reserved |
| `placeId` | positive `i64` | Place to join; required except for follow-user | HIGH |
| `gameId` | job id string | Server job for `RequestGameJob` | HIGH |
| `userId` | positive `i64` | User to follow | HIGH |
| `accessCode` | 1-256 graphic ASCII | Private server access code; secret | HIGH |
| `linkCode` | 1-256 graphic ASCII | Private server link code; needs web resolution; secret | HIGH |
| `reservedServerAccessCode` | 1-256 graphic ASCII | Reserved server code; secret | MED |
| `launchData` | UTF-8, at most 200 decoded bytes | Custom join data | HIGH (L3) |
| `browserTrackerId` | decimal `i64` | Install id; the top-level key wins | MED |
| `joinAttemptId` | token, at most 128 bytes | Client attempt id | MED |
| `joinAttemptOrigin` | token | Provenance (`PlayButton`, `ShareLink`, ...) | MED |
| `isTeleport`, `teleport` | boolean | Teleport marker | LOW |
| `isPlayTogetherGame`, `referredByPlayerId`, `gender`, `conversationId`, `callId` | ignored | Not part of this join request | LOW |

Mapping:

| `request` | `JoinRequestKind` | Required fields | Current provider support |
|:----------|:------------------|:----------------|:-------------------------|
| `RequestGame` | `Matchmaking` | `placeId` | Ready (`/v1/join-game`) |
| `RequestGameJob` | `Job` | `placeId`, `gameId` | Ready (`/v1/join-game-instance`) |
| `RequestFollowUser` | `FollowUser` | `userId`; `placeId` optional | Not ready: a launch URI does not carry the user's server job, and resolving it needs the web presence API |
| `RequestPrivateGame` | `PrivateServer` | `placeId`, `accessCode` or `linkCode` | Not ready: the current provider has no `/v1/join-private-game`; a link code also needs web resolution |
| `RequestReservedGame`, or a present `reservedServerAccessCode` | `ReservedServer` | `placeId`, `accessCode` | Not ready; it is a teleport join |

Unknown `request` values are `UnsupportedRequest`; they are never silently
treated as matchmaking. A request with no `placeId` (except follow-user) is
`MissingKey("placeId")`.

The join target is `PlaceTarget { place_id, job_id, teleport }`. Matchmaking
and job requests are ready for `LiveTicketProvider::place_ticket`. The other
variants are reported as a redacted `JoinSupport` reason and fail before a
network request. They are still parsed and planned so the mapping is testable
and so a later provider can execute them without changing the URI layer.

### 4.3 `roblox://` deep links {#deeplinks}

After the scheme and optional `//`, the rest is split at the first `?` into a
route and a query. The route is compared case-insensitively.

| Route | Action | Confidence |
|:------|:-------|:-----------|
| `experiences/start` | Join from the query | HIGH (L1, L4) |
| `placeId=<...>` (legacy direct form) | Join from the whole tail as a query | HIGH (L3) |
| `navigation/...` | App deep link | HIGH (L9) |
| anything else | App deep link | DECISION |
| bare `roblox://` | App with no route | DECISION |

#### 4.3.1 `experiences/start` and `placeId=` parameters

| Parameter | Type | Mapping | Confidence |
|:----------|:-----|:--------|:-----------|
| `placeId` | positive `i64` | Place to join; required unless `userId` is present | HIGH (L3) |
| `userId` | positive `i64` | Follow a user; with no `placeId` the request is `FollowUser` and not ready | HIGH (L3) |
| `gameInstanceId` (or `gameId`) | job id | Server job | HIGH (L3, L4) |
| `accessCode` | 1-256 graphic ASCII | Private-server code | HIGH (L3) |
| `linkCode` | 1-256 graphic ASCII | Private-server link code | HIGH (L3) |
| `launchData` | UTF-8, at most 200 decoded bytes | Custom join data; `+` is a space in a query value | HIGH (L3) |
| `reservedServerAccessCode` | 1-256 graphic ASCII | Reserved server; implies `ReservedServer` and teleport | MED (L4) |
| `browserTrackerId` | decimal `i64` | Install id | MED (L4) |
| `joinAttemptId`, `joinAttemptOrigin` | tokens | Recorded join metadata | MED (L4) |
| `callId`, `referralLinkId` | ignored | Not used by this client | LOW |

The join family is chosen in this order: reserved server, follow-user,
private server, job, matchmaking. `isTeleport=true` sets `teleport`; a
reserved server always sets it. A malformed or duplicate query key is
rejected. Percent escapes are decoded once; invalid UTF-8 or an invalid escape
is `InvalidEncoding`.

#### 4.3.2 App navigation

`roblox://navigation/...` and unknown routes are normalised to
`roblox://<rest>` and delivered to the app as `player app --deep-link <URI>`.
The app's `LinkingService.OnLuaUrl` routing (including
`roblox://navigation/games` and
`roblox://navigation/game_details?placeId=...`) is owned by
`docs/spec/luaapp.md`. A `launchmode:app` launch runs the app with no deep
link.

### 4.4 Launch plan {#plan}

`--dry-run` prints exactly the parsed request with secrets replaced:

```text
launch: join
  request: job
  place_id: 1818
  job_id: present
  access_code: none
  link_code: none
  follow_user_id: none
  launch_data: 7 bytes
  browser_tracker_id: 42
  teleport: false
  locale: en_us
  game_locale: pt_br
  channel: zCanary
  launch_time_ms: 1700000000000
  launch_exp: InApp
  gameinfo: present
  support: ready
```

Rules:

- the ticket is reported only as `present`/`none`;
- access and link codes are reported only as `present`/`none`;
- launch data is reported by byte length, never by content;
- the job id is `present`, not printed;
- an app plan prints the deep link with its query removed, so a custom
  launch-data payload is never echoed;
- a join plan that the provider cannot execute prints the `support` reason and
  still exits 0 under `--dry-run`.

## 5. Execution

### 5.1 Credential resolution

For a join, `player launch` resolves a session in this order:

1. `--credential-file <FILE>` (wins over the environment);
2. `RUSTBLOX_ROBLOX_COOKIE`;
3. the URI's `gameinfo` ticket, redeemed once as in section 4.2.2;
4. otherwise a typed error that names both `--credential-file` and the
   environment variable.

The cookie from step 3 exists only as a local `SessionCredential`; it is
never written or logged, and the provider drops it when the place ticket has
been acquired. A failed redemption is terminal; there is no login fallback and
no second redemption.

### 5.2 Game Join user agent

The live Game Join POST uses `User-Agent: Roblox/WinInet`, as the stock
windows client does (L8). Live observation on 2026-12-12 showed the service
returns a normal join model only for that agent; a rustblox agent receives a
`200` refusal with `status: 12` and `"Unable to join Game 211"` for every
place and credential. The `LiveTicketProvider` owns the per-route header; the
launcher sets the same value explicitly so a launcher run does not depend on
another provider default.

### 5.3 Headless and windowed

- Default: windowed live join. The client connects with the player module and
  runs the same winit/GPU host as `player play --join`.
- `--headless`: offscreen live join, prints one
  `joined: place_id=... player_id=... peer_id=... mtu=...` line, advances
  `--frames` frames (default 60) at `--dt` (default 1/60) and exits. Script
  output is tagged `[client1]`, as `player join` does.
- `--frames` is valid only with `--headless`; a windowed launch runs until
  the user closes it.
- App actions forward the same options to `player app`; the app's own
  `--headless`/`--frames`/capture semantics apply (default 600 frames).
- Frame captures, `--input-script`, `--size` and `--until-input-done` are app
  options. They are rejected for a join because the live headless path does
  not render frames.

### 5.4 Join support matrix

| Variant | Parse | Plan | Live join |
|:--------|:-----:|:----:|:---------:|
| Matchmaking | yes | yes | yes |
| Specific job (`gameId`) | yes | yes | yes |
| Teleport marker (matchmaking/job) | yes | yes | yes (`isTeleport: true`) |
| Follow user | yes | yes | no; needs the user's server |
| Private server with `accessCode` | yes | yes | no; provider route absent |
| Private server with only `linkCode` | yes | yes | no; needs web resolution |
| Reserved server | yes | yes | no; provider route absent |

A `no` is a typed `JoinSupport`/error, never a silent different join.

## 6. Single instance and teleport/relaunch {#single-instance}

The stock Windows client owns a per-user singleton and a second launch is
forwarded to the running client, which leaves the current game and joins the
new one. On Linux there is no registry singleton; rustblox implements the
observable behaviour with a supervisor process.

### 6.1 Supervisor

- `player launch <URI>` (without `--foreground`) binds a Unix datagram socket
  at `$RUSTBLOX_LAUNCH_SOCKET`, else
  `$XDG_RUNTIME_DIR/rustblox-player-<hash>.sock`, else the same name under the
  system temporary directory. The hash is FNV-1a of `$HOME`/`$USER`.
- The socket and its containing directory are user-private; the script sets
  the socket mode to `0600`.
- If the bind fails with `AddrInUse`, the new process sends the raw URI as one
  datagram to the socket and prints `launch: forwarded to the running
  rustblox client`. A stale socket (`ECONNREFUSED`) is removed and the launch
  becomes the supervisor.
- The supervisor spawns itself as `launch <URI> --foreground` with the same
  options and inherits stdio. `--foreground` bypasses both binding and
  forwarding, so the child never recurses.
- While the child runs, the supervisor polls the socket every 25 ms. A
  valid new URI kills and reaps the child and starts a new one with the same
  options. This is the observable teleport/relaunch: the old place is left,
  the new place is joined. An app navigation URI while a game is running
  stops the game child and starts the app child, matching the desktop
  behaviour recorded in `docs/spec/luaapp.md` ("deeplinks exit the game and
  return to the app").
- An invalid forwarded URI prints `error: forwarded launch: ...` and keeps
  the current child.
- The supervisor exits with the child's status. A child that exits normally
  ends the supervisor unless a launch was already queued.
- The child binary is `current_exe()`, overridable with
  `RUSTBLOX_PLAYER_BIN` for tests.
- `--dry-run` bypasses the supervisor entirely.

### 6.2 Limits

- Windowed children are killed and restarted; a window's unsaved UI state is
  not preserved. The official client also replaces the game view on a new
  launch.
- A forwarded URI is one datagram of at most 16 KiB. Nothing acknowledges it;
  if the supervisor dies between receiving and restarting, the launch is lost
  and the user can click again.
- Server-initiated teleports inside a live session are not this supervisor's
  job; `TeleportService` and the live protocol owner handle those.
- Multiple clients under different users are independent (different socket
  hashes and runtime directories). Multiple clients for the same user need
  distinct `RUSTBLOX_LAUNCH_SOCKET` values.

## 7. Desktop integration

### 7.1 Files

- `packaging/linux/rustblox-player.desktop`: a `NoDisplay=true` application
  entry whose `MimeType` is
  `x-scheme-handler/roblox-player;x-scheme-handler/roblox;` and whose `Exec`
  is `rustblox-player launch %u` before installation. It uses rustblox's own
  name and no Roblox logo or trademark.
- `packaging/linux/install.sh`: installs the wrapper and the entry for the
  current user and registers both schemes with `xdg-mime default`.
  `--dry-run` changes nothing and prints the planned paths and commands;
  `--uninstall` removes the files and only clears a scheme whose current
  handler is `rustblox-player.desktop`. It never uses `sudo`.
- The wrapper is `$XDG_BIN_HOME/rustblox-player` (default
  `~/.local/bin/rustblox-player`):

  ```sh
  #!/bin/sh
  exec '/absolute/path/to/player' launch "$@"
  ```

  The installed desktop entry's `Exec` is the absolute wrapper path plus
  `launch %u`, so the desktop session does not need the user's shell PATH.
  The wrapper preserves the URI and any options a caller adds.

### 7.2 Registration commands

```sh
xdg-mime default rustblox-player.desktop x-scheme-handler/roblox-player
xdg-mime default rustblox-player.desktop x-scheme-handler/roblox
```

`update-desktop-database` runs on the applications directory when it is
installed; its absence is not an error. `xdg-mime` is required for
registration; if it is missing the files stay installed and the script exits
1 with a message.

### 7.3 Do not run on the owner's machine

The install script changes the owner's default URI handlers. Agents and the
gate never run it. Tests run it with a temporary `HOME`, `XDG_DATA_HOME`,
`XDG_BIN_HOME` and a fake `xdg-mime`/`update-desktop-database` on `PATH`, and
they never call `xdg-mime query` against the real session. Manual
verification is `player launch <URI> --dry-run` and
`player launch <URI> --headless --frames 1`.

## 8. Privacy and security

- The launch URI is a bearer credential: `gameinfo` is an account ticket and
  the private-server codes are access material. None of them appears in
  `Debug`, the launch plan, host output, error text, a file or a cache.
- `gameinfo` lives in an `AccountTicket`, which zeroizes on drop; access/link
  codes live in `Zeroizing<String>`; the redeem request and response bodies
  zeroize on drop.
- The redeemed session cookie is a `SessionCredential` and zeroizes on drop.
  It is not attached to any host other than the Game Join allowlist of
  `docs/spec/auth-ticket.md`.
- The place-launcher URL is never fetched. Only its host, path and query
  fields are inspected. The raw URL is not retained after parsing.
- The redeem request never follows redirects, never logs headers or bodies,
  rejects bodies over 1 MiB and accepts only a single `.ROBLOSECURITY`
  cookie value.
- The launch socket is per-user and mode `0600`; other local users cannot
  deliver a URI.
- A URI supplied by another local application is validated exactly like a
  browser's. It cannot select an arbitrary host, path or URL scheme.

## 9. Test vectors

Synthetic tickets and codes; no real value.

### 9.1 Player play URI

```text
roblox-player:1+launchmode:play+gameinfo:AbC%2Bd%2F%3D
  +launchtime:1700000000000
  +placelauncherurl:https%3A%2F%2Fwww.roblox.com%2FGame%2FPlaceLauncher.ashx
    %3Frequest%3DRequestGame%26browserTrackerId%3D42%26placeId%3D1818
    %26isPlayTogetherGame%3Dfalse
  +browsertrackerid:42+robloxLocale:en_us+gameLocale:pt_br
  +channel:zCanary+LaunchExp:InApp
```

Expected: join; matchmaking; place `1818`; tracker `42`; locales `en_us` /
`pt_br`; channel `zCanary`; launch time `1700000000000`; ticket bytes
`AbC+d/=`; `support: ready`; plan does not contain `AbC+d/=`.

### 9.2 Job request

```text
roblox-player:1+launchmode:play
  +placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx
    ?request=RequestGameJob&placeId=5
    &gameId=00000000-0000-0000-0000-000000000001
```

Expected: `Job`; `place_id=5`; job
`00000000-0000-0000-0000-000000000001`; `PlaceTarget.job_id` present.

### 9.3 Private server

```text
roblox-player:1+launchmode:play
  +placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx
    ?request=RequestPrivateGame&placeId=7&accessCode=abc-123&linkCode=link-456
```

Expected: `PrivateServer`; access code `abc-123`; link code `link-456`;
`support: the join provider has no private-server route`; plan shows both as
`present` and contains neither value.

### 9.4 Follow user

```text
roblox-player:1+launchmode:play
  +placelauncherurl:https://www.roblox.com/Game/PlaceLauncher.ashx
    ?request=RequestFollowUser&placeId=7&userId=1234
```

Expected: `FollowUser`; `follow_user_id=1234`;
`support: following a user needs a server job id`.

### 9.5 Deep link join

```text
roblox://experiences/start?placeId=1818
  &gameInstanceId=abc-123&launchData=%7B%22room%22%3A%202%7D
  &accessCode=SECRET&linkCode=LINK&joinAttemptId=attempt-1
  &joinAttemptOrigin=ShareLink&browserTrackerId=77
```

Expected: `PrivateServer`; place `1818`; job `abc-123`; launch data
`{"room": 2}` (11 bytes); access/link codes present; tracker `77`; request
metadata recorded; `support` private-server unsupported.

### 9.6 Follow a user

```text
roblox://experiences/start?userId=42
```

Expected: `FollowUser`; no place; `support: missing placeId`.

### 9.7 Reserved server / teleport

```text
roblox://experiences/start?placeId=9&reservedServerAccessCode=reserved
```

Expected: `ReservedServer`; teleport `true`; access code `reserved`;
`support: the join provider has no reserved-server route`.

### 9.8 Legacy direct form

```text
roblox://placeId=1818&launchData=custom
```

Expected: matchmaking; place `1818`; launch data `custom`.

### 9.9 App navigation

```text
roblox://navigation/game_details?placeId=1818
roblox-player:1+launchmode:app
```

Expected: app action; the first carries
`roblox://navigation/game_details?placeId=1818` as the deep link; the second
has no deep link.

### 9.10 Rejections

| Input | Error |
|:------|:------|
| `https://www.roblox.com` | `UnknownScheme` |
| `roblox-player:2+launchmode:play` | `UnsupportedVersion` |
| `roblox-player:1+launchmode:edit` | `StudioMode` |
| Play with no `placelauncherurl` | `MissingKey("placelauncherurl")` |
| `placelauncherurl` with `request=RequestMagic` | `UnsupportedRequest` |
| `placelauncherurl` host `evil.example` | `HostNotAllowed` |
| `placelauncherurl` path `/Login/Negotiate.ashx` | `InvalidUrl` |
| `%zz` or `%FF` in a decoded value | `InvalidEncoding` |
| duplicate `placelauncherurl` | `DuplicateKey("placelauncherurl")` |
| duplicate `placeId` in a deep-link query | `Malformed("duplicate query key")` |
| 201-byte `launchData` | `LaunchDataTooLong` |

## 10. Redeem exchange vectors

All values synthetic. The exchange is injectable; these vectors run without a
socket.

### V1. CSRF challenge then success

```http
POST /v1/authentication-ticket/redeem HTTP/1.1
Host: auth.roblox.com
RBXAuthenticationNegotiation: 1
Content-Type: application/json
User-Agent: Roblox/WinInet

{"authenticationTicket":"<synthetic>"}
```

```http
HTTP/1.1 403 Forbidden
x-csrf-token: <redacted>

{"errors":[{"code":0,"message":"Token Validation Failed"}]}
```

Retry with `X-CSRF-TOKEN`; `200` and:

```http
Set-Cookie: RBXSessionTracker=abc; Path=/
Set-Cookie: .ROBLOSECURITY=<redacted>; Domain=.roblox.com; Path=/; Secure
```

Expected: exactly two requests; the first has no token; the second carries
the challenge token; both carry `RBXAuthenticationNegotiation: 1`,
`Content-Type: application/json` and the WinInet agent; the returned
`SessionCredential` has the exact cookie value length and is zeroized on drop.

### V2. Other statuses

| Response | Result |
|:---------|:-------|
| `200` without a `.ROBLOSECURITY` cookie | `MalformedResponse` |
| `401` | `Unauthenticated` |
| `403` code 4 | `Unauthenticated` |
| `400` code 1 | `MissingNegotiationHeader` |
| `403` with no challenge, no code | `Unauthenticated` |
| second `403` with a token | `CsrfRejected` |
| `429` | `RateLimited` |
| `500`-`599` | `Transient` |
| a non-UTF-8 ticket | `MalformedTicket` |

## 11. Tests

- Unit tests in `crates/player/src/launcher.rs` cover every vector in
  sections 9 and 10, redaction of `Debug` and the plan, child argument
  construction, and the Unix socket forwarding primitive.
- `crates/player/tests/launcher.rs` runs the built binary with `--dry-run`
  and a sandboxed `install.sh` whose `HOME`, XDG directories and
  `xdg-mime` are temporary/fake; it never touches the real handler.
- `crates/player/tests/launcher_live.rs` is ignored
  (`needs network and a credential`). It obtains one account ticket with the
  environment credential, builds a `roblox-player:` URI with the ticket and a
  synthetic `placelauncherurl` for a public place, runs
  `player launch <URI> --headless --frames 1 --foreground` with the credential
  removed from the child environment, and asserts the join line, so the
  redemption path is the only credential source.

## 12. Open questions and gaps

**Q1. Does the real redeem route require the CSRF token on a first call?**
Candidates: (a) always, as a generic authenticated POST; (b) only when a
cookie is present; (c) no. The implementation handles both a direct `200` and
the `403` challenge, so either is accepted. Confidence OPEN.

**Q2. Which exact `Origin`/`Referer` values does redeem accept?** The public
documents do not state them. L8's observed launcher write-ups use
`https://www.roblox.com` and `/my/account`; a rejection is reported, not
retried with a spoofed browser. Confidence LOW.

**Q3. Is the redeemed cookie IP-bound or single-use?** The auth ticket is
single-use (HIGH); the cookie's binding is OPEN in
`docs/spec/auth-ticket.md` (Q3). The launcher discards it after the place
ticket, so the question only affects how quickly a failure appears.

**Q4. Is `gameLocale` independently settable in the engine?** Today the
engine has one `LocalizationService` locale from `--locale`; the launch's
`robloxLocale` wins over the default and `gameLocale` is recorded only. The
official client may use both. Gap: no separate in-experience locale.

**Q5. Should private-server, reserved-server and follow-user joins become
live?** The URI layer and plan are complete; the Game Join provider has no
`/v1/join-private-game` or presence resolution yet. This is a provider-side
follow-up, not a launcher-parser change.

**Q6. Does the official client forward or replace the running session on a
second launch?** Windows uses a singleton event and the client replaces the
game view. The supervisor replaces the child. Whether unsaved app state is
kept (the `KeepLuaAppViewOnDesktopGameJoin` flag in `docs/spec/luaapp.md`) is
OPEN for the app host; the launcher preserves only the options, not app state.

**Q7. What is the exact stale-socket race?** Two supervisors can both see a
stale path; one binds, the other gets `AddrInUse` and forwards. The loser can
forward to the winner before the winner is listening; the datagram is dropped
and the sender exits 0. A retry loop could close this; the current design
keeps the supervisor simple and a user retry is cheap.

**Q8. Should `LaunchExp` change launch behaviour?** Observed values `InApp`
and `PreferInApp` select desktop in-app versus browser handoff on the
website; the player records them and does not branch. OPEN.

**Q9. Are there additional `roblox-player:` keys in 0.750?** The parser
ignores unknown plausible keys and rejects duplicate known ones. A new key
never changes a target unless it is added to the table above.

## 13. Implementation notes (2026-12-12)

These notes record where the implementation chose a behaviour and what the
first live run observed. They do not change the contract above.

### 13.1 Shape

- `crates/player/src/launcher.rs` owns the parser, the join request model,
  the redacted plan, the redeem exchange, the `player launch` command line and
  the Unix supervisor.
- `player` dispatches `launch` before the place-runner parser, as it does for
  `app` and `corescripts`; `CliError::Launch` prints `error: <text>` and exits
  1.
- `AccountTicket::from_launch_bytes` is the only addition to
  `engine::auth`; the provider, CSRF cache and place-ticket boundary are
  unchanged. `LiveJoin` owns the per-route Game Join user agent; the launcher
  also sets `Roblox/WinInet` explicitly on its provider so a launch does not
  depend on another crate's default.
- `JoinLaunch` stores the access and link codes in `Zeroizing<String>` and
  the ticket in `AccountTicket`; `Debug` reports only presence and the plan
  reports only lengths.
- The supervisor is `#[cfg(unix)]`; other targets execute the launch
  directly. `RUSTBLOX_LAUNCH_SOCKET` and `RUSTBLOX_PLAYER_BIN` are test and
  embedding seams, not user-facing options.

### 13.2 Live verification

- The ignored `crates/player/tests/launcher_live.rs` mints one real account
  ticket with the environment credential, builds a synthetic
  `roblox-player:` URI, removes the cookie from the child environment and
  runs `player launch <URI> --headless --frames 1 --foreground`.
- Observed on 2026-12-12: the URI ticket was redeemed, the Game Join POST
  returned a real join model (with `Roblox/WinInet`), and the client reached
  the RakNet handshake. The public game server did not answer the UDP open
  connection request from the test network, so the run ended at
  `HandshakeFailed("no reply to the open connection request")` rather than
  `joined:`. The test treats that handshake attempt as the pass condition for
  "reach the join handshake" and asserts that it is not a redemption or place
  refusal; a reachable server would produce the `joined:` line.
- The legacy `Login/Negotiate.ashx` and `Game/PlaceLauncher.ashx` endpoints
  were both dead on the same day (`301 /request-error?code=404` and `404`),
  so the launcher never fetches `placelauncherurl`.
- A sandboxed run of `install.sh` with a fake `xdg-mime` under a temporary
  `HOME` verified the wrapper, the absolute `Exec`, both `MimeType` schemes
  and both registration calls. It was not run against the owner's session.

### 13.3 Remaining gaps

- Private-server, reserved-server and follow-user joins fail before the
  network with a typed reason; the Game Join provider has no private or
  reserved route and does not resolve a user's current server.
- The live UDP join must be retried from a network the advertised server can
  reach; nothing in the launcher changes that path.
- Windowed supervisor replacement kills the old window; app state retention
  across a game exit is the app host's open question.
