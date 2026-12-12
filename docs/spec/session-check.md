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
