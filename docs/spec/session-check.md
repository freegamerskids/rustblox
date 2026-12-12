# Native session check (`SessionCheckService`)

Status: behavioural spec, and a burn-down note for the host. It describes the
observable native session-check contract the LuaApp relies on. It contains no
Roblox code, no decompiled C++ and no Roblox assets.

## 1. Scope

This document covers:

- the engine-only `SessionCheckService` and its `SessionCheckStatusChanged`
  result;
- when the check runs (login, startup, account switch), what it validates and
  which states it reports;
- how the LuaApp hears about the result and which app states it mirrors;
- the host-side gap in `player app`.

## 2. Evidence and confidence

| Key | Source | Used for |
|:---:|:-------|:---------|
| A1 | `UniversalApp.rbxm` `CorePackages/LuauForgeChunks/bundled` constants and line tables | app-side names, statuses, endpoint and gates |
| N1 | `RobloxPlayer` 0.750.0.7502041 (macOS) strings and lifted functions | native class, status signal, endpoints, account protocol |
| L1 | Public Luau bytecode layout and this repository's bytecode parser | reading A1 |

Observed: the strings/constants and referenced addresses below. Medium: the
ordering and transport role inferred by joining the two sides with the
`AccountProtocolCore` and `CallRuntimeAdapter` strings.

## 3. Native surface

`SessionCheckService` is a `ServiceInstance` declared by the native engine (N1:
RTTI name VA `0x106a2b625`, typeinfo `0x10728b550`, primary vtable
`0x10728b638`, constructor `0x1044fefb8`). It is not in `API-Dump.json` and has
no reflected functions, events or properties; `SessionCheckServiceProp`
(`0x647624f`) is its property enum.

The only script-visible status name found in the engine is
`SessionCheckStatusChanged` (string VA `0x106d14778`, code references
`0x10576f553` and `0x10576f6f9`). Native also contains:

- `AccountProtocolCore`, `Account.didLogin`, and
  `CallRuntimeAdapter startSessionCheck` (the check waits for a logged-in
  account; log strings at N1);
- `EnableClearUserAfterSessionCheck` and
  `EnableClearUserDataAfterSessionCheck` feature names;
- the account endpoints `/v1/users/authenticated` (VA `0x106a193ef`) and
  `/v1/users/authenticated/app-launch-info` (VA `0x106d1479c`), both referenced
  from code around `0x100aaa56d`.

## 4. What is checked

The observable flow is:

1. The client has a signed-in account (the auth cookie/credential is restored
   before the app starts). The native `AccountProtocol` waits for the account's
   `didLogin`.
2. When the engine feature `SessionCheckInEngineEnabled` is in effect, the
   engine performs the session check; otherwise the Lua app falls back to its
   account-info path.
3. A success is a `2xx` answer for `/v1/users/authenticated` (with the
   authenticated user record; `app-launch-info` is fetched alongside it).
   `401` is unauthenticated. Transport failures, unexpected status codes and
   malformed bodies are an unknown error.
4. A session whose user id does not match `Players.LocalPlayer.UserId` is a
   local-player mismatch; this is reported separately from an unauthorized
   account.
5. The default settle timeout is two seconds
   (`SessionCheckDefaultTimeoutInSeconds`, A1 line 1021845).

The check is not a game join and does not create a server connection.

## 5. LuaApp side

The app's session-check manager (A1 lines 1021897-1022439) owns a
`SessionCheckStatusChanged` signal and terminals:

| Status | App outcome |
|:-------|:------------|
| `SessionCheck-Success` | authenticated; user/session stores updated |
| `SessionCheck-Failure-401-Unauthenticated` | unauthenticated; the auth failure overlay may be shown |
| `SessionCheck-Failure-UnknownError` | retryable/unknown auth state |
| `sessionCheckDidLogin` | a login was observed during the check |
| `sessionCheckLocalPlayerMatch` | the session user equals the local player |
| `sessionCheckLocalPlayerMismatch` | the session user differs from the local player |

The app never names `SessionCheckService` in its compiled module. It consumes
the result through its `NativeShellEvent` bridge. The bridge's receiver
(`NativeShellEventReceiver`, A1 line 1360917) reads event children such as
`AuthenticatedCredentials` and `usernameSuggestion`; the producer
`ConditionallyFireAuthenticatedCredentials` (A1 lines 1065894 and 1069289)
fires the app-to-native direction. The checked app constants include
`users/authenticated/roles` (the auth controller's own fallback) and
`EnableHandleEngineSessionCheckAtStartup`.

Consequence for a host: `SessionCheckService` has no Lua name to call. A host
that only creates the service and stores a status will not wake the app; the
native shell bridge is part of the observable contract.

## 6. Host status

`player app` currently reports the web-authenticated user in
`AppStorageService`, creates the local player, and calls
`Players:SetLocalPlayerInfo`. It does not yet deliver the native shell event
that carries `SessionCheckStatusChanged` into the app. As a result:

- the app's `AuthenticationStatus` stays `UNKNOWN`;
- the app fetches the home payload (`omni-recommendation` 200) and dispatches
  `AddOmniRecommendations`/`SetFetchHomePageDataStatusAll(Done)`, but
  `HomeOmniFeed` stays in `LoadingStateContainer`;
- no home tiles, charts or game-details page can be reached.

The next host step is the native-shell event bridge, then the check itself:
perform `GET /v1/users/authenticated` through the app transport, map
`2xx`/`401`/failure to the states above, compare the user id with
`Players.LocalPlayer`, and deliver the result on the bridge. This document is
the behavioural contract for that work; it is not implemented yet.

## 7. Third source: the client binary

Checked before choosing the host bridge design (0.750.0.7502041 macOS,
127,835,808 bytes):

- Four literal `RSB1` byte sequences exist. Three are inside `__TEXT,__text`
  (`0x15a522e`, `0x15a667d`, `0x15a680f`) as immediates in code; the fourth is
  a read-only constant at file `0x64c4f70` (`__TEXT,__const`, VA
  `0x1064c4f70`) followed directly by the eight-byte Luau compiled-source
  signature. It is the source-reader's format constant, not a blob.
- Sixteen zstd frame magics exist. The ones in `__TEXT,__const` are format
  constants or C++ typeinfo layouts (for example `0x64bb7fe`, whose frame
  header is all zeroes followed by a mangled C++ name). None of the sixteen
  decompresses as a frame.

The desktop executable does not embed the app shell, matching
`corescripts-pack.md` §6. The app-only `Server`/`AppSessionService` bridge is
therefore not a patch that can be loaded from the binary; it is a native shell
responsibility.

## 8. Host-owned native-shell bridge (option 2)

The LuaApp requires a `Server` service in its React services context. Its
components connect through `ExternalEventConnection`, which needs an event
object with `Connect(callback)`; the receiver reacts to children named
`AuthenticatedCredentials` and `usernameSuggestion` and the session-check
manager listens for `SessionCheckStatusChanged`. A host bridge must therefore:

1. provide a `Server` value with the native-shell signals, including
   `NativeShellEvent` and the session-check status signal;
2. deliver an authenticated-credentials event carrying the signed-in user
   (the app stores user id, username, display name, membership and locale);
3. deliver `SessionCheckStatusChanged` with the states in §5 after the host
   performs `GET /v1/users/authenticated` through the app transport, mapping
   2xx/401/failure and comparing the user id with `Players.LocalPlayer`;
4. keep the bridge host-owned Luau/native code, not a modified copy of Roblox's
   app shell. The app's call sites define the props, event names and payload
   shapes; the implementation is ours.

This section is the behavioural contract for that bridge. The current host
still stops at the missing bridge; no home tiles are rendered.
