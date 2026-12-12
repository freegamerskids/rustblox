# Lua application shell (`LuaApp`, UniversalApp)

Status: behavioural spec for the Roblox-hosted application shell that is shown
before and after an experience. It describes what the official client does, so
that `player` can host Roblox's own `LuaApp` instead of drawing our own chrome.
It contains no Roblox Lua, no decompiled output and no vendored assets.

## 1. Scope

This spec covers:

- the **app DataModel**: the separate, local `DataModel` that runs the
  home/discover/avatar/social shell;
- how it is created, started, paused, resumed and destroyed around a game
  join and leave, on desktop and on Android;
- the entry points: `LuaAppStarterScript`, the UniversalApp patch, the
  `CoreScripts`/`CorePackages` containers and the `CoreGui` tree they populate;
- the observable structure of the shell UI and the destinations it exposes;
- the services, containers and flags the shell consumes at startup;
- the impact of the desktop `KeepLuaAppViewOnDesktopGameJoin` policy;
- the engine APIs the shell depends on, with the gaps in this repository.

Out of scope:

- the in-experience core scripts (`StarterScript`, server core scripts and the
  per-experience UI). They are covered by `docs/spec/corescripts-runtime.md`;
- the visual design of rustblox's own fallback chrome (`docs/spec/coregui.md`);
- the window, renderer and network clients (`docs/spec/player-run.md`,
  `docs/spec/player-play.md`, `docs/spec/net-transport-roblox.md`);
- authentication protocol details and account cookies
  (`docs/spec/auth-ticket.md`);
- the content of Roblox's Lua packages and assets. The spec only records names
  and observable instance structure.

## 2. Sources and confidence

| Key | Source | Version | Used for |
|:---:|:-------|:--------|:---------|
| B1 | `RobloxPlayer` Mach-O x86_64 player, string table read with `strings -a -t x` | 0.750.0.7502041 | desktop entry points, flag and settings names, app lifecycle messages. Offsets are file offsets, not virtual addresses. |
| B2 | `libroblox.so` x86_64 from Sober's `split_config.x86_64.apk`, same method | 2.748.0.1527 | Android entry points, JNI bridge, mobile settings and flag paths |
| L1 | Sober log `2026-12-11_16-10-20.log` | Android client 2.748.0.1527 | one measured app boot, with stages, patch loads and startup requests |
| L2 | Sober log `2026-10-30_10-16-55.log` | Android client, earlier build | game-join transition (`replaceDataModel`, `UGCGame`) |
| L3 | Sober log `2026-10-30_23-16-07.log` | Android client, earlier build | app pause, destroy and return-to-app transitions |
| L4 | Sober log `2026-11-23_18-30-22.log` | Android client, earlier build | return-to-app before the app is initialised, then resume |
| P1 | UniversalApp patch `DataModelPatch_118593852151835_18434`, read with the repository's `rbx-formats` reader | OTA config 18434, max app version 748 | patch tree, containers and class kinds |
| P2 | InExperience patch `DataModelPatch_80471914653504_18330`, same reader | OTA config 18330, max app version 748 | the initial-experience surface the app hands off to |
| T1 | Roblox-Client-Tracker `Full-API-Dump.json` at commit `4b5c98b994505976bace94f57b458306d223e7f2` | 0.750.0.7502041 | classes, members, security labels, signatures |
| T2 | Tracker `FVariables.txt` at the same commit | 0.750.0.7502041 | flag families and names |
| T3 | Tracker `DeepStrings.txt` at the same commit | 0.750.0.7502041 | cross-check of engine-side names |
| T4 | Tracker `scripts/CoreScripts` at the same commit | 0.750.0.7502041 | which engine APIs the core scripts call; no source is copied |
| S1 | Sober `appData/ClientSettings/IxpSettings.json` | local user data | IXP layer and flag-value records |
| R1 | `docs/spec/script-host.md`, `docs/spec/script-api.md` | repository | `require`, script lifecycle, reflected-member fallback |
| R2 | `docs/spec/coregui.md`, `docs/spec/client-app.md` | repository | the fallback core UI and `PlayerModule` |
| R3 | `docs/spec/reflection.md` | repository | security labels, tags and the generated database |

Confidence labels used below:

- **Observed**: a log line, a binary string, or an instance read directly from
  the patch says this.
- **High**: observed, plus an API-dump fact or a second independent source.
- **Medium**: one observation and a plausible reading; the exact semantics may
  differ by build or platform.
- **Inference**: derived from names and structure, not directly observed.

The local Sober patches are 748-era OTA data while this project pins 750.0
Windows/Mac. Patch structure and entry-point names are stable across the two
(they appear in the 750 binaries as well), but asset versions and optional
modules are build-specific. Version-sensitive claims are labelled Medium.

## 3. Terms

- **App DataModel**: the `DataModel` created for the shell. It is loaded from
  the local place `rbxasset://places/Mobile.rbxl` and is not a play client.
- **Game DataModel**: the `DataModel` created for an experience, either a live
  client or a local play session.
- **UniversalApp patch**: the `DataModelPatch` asset
  `rbxasset://models/UniversalApp/UniversalApp.rbxm`. It carries the app's
  `CoreScripts` and its `DataModelInstances` template.
- **InExperience patch**: `rbxasset://models/InExperience/InExperience.rbxm`,
  the equivalent asset for the in-experience core scripts.
- **Stage**: the `SingleSurfaceApp` lifecycle label logged by the client. The
  observed labels are `Native`, `InitializedLuaApp`, `LuaApp`, `UGCGame` and
  `None`.
- **App starter**: the engine-side path that initialises the app DataModel and
  starts `LuaAppStarterScript`. Some descriptions call the entry
  `AppStarterScript`; that literal is not present in the pinned Mac or Android
  binaries. The observed names are `LuaAppStarterScript` (B1:0x6cf9adc,
  B2:0x53a207) and the log line `initializeWithAppStarter` (B1:0x6a3ca6a,
  L1:98).

## 4. DataModel layering

### 4.1 The app has its own DataModel

The shell runs in a `DataModel` distinct from the game's. The evidence is
direct:

| Claim | Confidence | Evidence |
|:------|:-----------|:---------|
| The client creates an app DataModel and loads `rbxasset://places/Mobile.rbxl` into it | Observed | L1:138 `DataModel Loading rbxasset://places/Mobile.rbxl`; B1:0x6cf9af0 and B2:0x51dfd1 contain the same path |
| The app DataModel is a local, non-networked DataModel, not a play client | Observed | L1:140 `[onServiceProvider] ... isServer=0 isPlayClient=0 isNonNetworkEdit=1` |
| The app is started through an "app starter" path before its Lua runs | Observed | L1:98 `[FLog::SingleSurfaceApp] initializeWithAppStarter`; B1:0x6a3ca6a |
| The app DataModel is created through the platform bridge: Android `nativeAppBridgeStartLuaAppDM`, then `initializeLuaAppWithLoggedInUser` | Observed | L1:110-111; B2:0x948e names the JNI entry |
| The app shell's Lua is already running while the stage still reads `InitializedLuaApp` | Observed | L1:172-266: Lua-flag warnings and HTTP requests at 1.4-1.9 s, `setStage(LuaApp)` only at L1:256 |
| The game join creates a second, play-client DataModel | Observed | L2:146 `UgcExperienceController: join: initialized dm`; L2:263 `isPlayClient=1 isNonNetworkEdit=0` |
| The render surface is swapped to the game DataModel rather than both being drawn by one scene | Observed | L2:147 `SurfaceController::replaceDataModel`; L1:474-477 `replaceDataModel ... reset the view` |

**High (structure):** the app DataModel is a first-class `DataModel` with the
ordinary client services (`Workspace`, `Players`, `CoreGui`, `CorePackages`,
`Lighting`, `ScriptContext`). It is local and non-networked, but it is not a
"screen GUI on top of the game DM".

**Inference (Medium):** the app DataModel is the one that owns the logged-in
`Players.LocalPlayer` before a game starts. The log shows `userDidLogin`
immediately after the app surface starts (L1:257) and startup API calls that
carry the user id (for example the `economy.roblox.com` currency request in
L1:266), which is consistent with a local player existing in the app DM.

### 4.2 Joining an experience

The observed Android sequence, in order (all steps Observed from L1-L3;
the desktop variant is section 4.5):

1. The user launches a game. The platform bridge enters through
   `nativeAppBridgeV2StartGameWithParam` (L2:111).
2. The experience controller initialises a new DataModel
   (`UgcExperienceController: join: initialized dm`, L2:146) and the surface
   is pointed at it (`replaceDataModel`, L2:147).
3. The app is paused: `pauseLuaAppAndDestroyIfNeeded` then
   `pauseLuaApp ... destroySurfaceView:true` (L3:325-326, L1:437-438).
4. `submitStartGameTask: scrips are loaded` (L2:156; the misspelling is in the
   log) records that the core-script side of the join is ready for the network
   step.
5. The game DataModel starts (`start dataModel`, L2:215) and the stage becomes
   `UGCGame` (L2:220).
6. The network join proceeds (`! Joining game ...`, L2:202).

**High:** pausing the app does not necessarily destroy its DataModel. The
client distinguishes `pauseLuaApp` from `destroyLuaApp` and logs both
separately (L3:325-326 and L3:2147-2151). The surface view is destroyed on
join; the DataModel survives unless a memory or OTA policy decides otherwise.

### 4.3 Leaving an experience

On return, the client calls `returnToLuaApp` before rebuilding a surface. Two
observed variants exist:

| Situation | Logged sequence | Confidence | Evidence |
|:----------|:----------------|:-----------|:---------|
| App was already initialised | `returnToLuaApp(stage:InitializedLuaApp)` then `returnToLuaAppInternal ... App has been initialized, returning from game` | Observed | L1:165-166 |
| Join happened before the app was ready | `returnToLuaApp(stage:UGCGame)` then `returnToLuaAppInternal ... App not yet initialized, returning from game`, followed later by `returnToLuaApp(stage:LuaApp) ... resume App` | Observed | L4:645-660, 740-741 |
| Normal app quit / update | `setStage(Native)`, `destroyLuaApp ... blocking:true`, `Lua app running status ... false`, `setStage(None)` | Observed | L3:2145-2152 |

A forced OTA update takes the destructive path: `pauseLuaAppAndDestroyIfNeeded`
reports `Force OTA update available, destroying LuaApp` and the running-status
flag becomes false (L1:446-448). The same log family shows `destroyLuaApp` on
normal shutdown.

### 4.4 Stage machine

| Stage | Meaning | Confidence | Evidence |
|:------|:--------|:-----------|:---------|
| `Native` | native window and platform layer exist; no app Lua yet | Observed | L1:112; L2:102 |
| `InitializedLuaApp` | app DataModel and patch are ready/initialising; app Lua may already run | Observed | L1:135; app code runs at L1:172 |
| `LuaApp` | the app is the foreground surface | Observed | L1:256 |
| `UGCGame` | the game DataModel is the foreground surface | Observed | L2:220 |
| `None` | no app and no game (shutdown) | Observed | L3:2152 |

Transitions are one-way per action; a join goes `LuaApp -> UGCGame`, a leave
goes `UGCGame -> LuaApp` (or `Native -> LuaApp` when the app is recreated),
and a quit goes `Native -> None`.

### 4.5 Desktop retention

`FFlagKeepLuaAppViewOnDesktopGameJoin` exists in the Mac player string table
(B1:0x6a3c73b) and in the pinned flag list (T2:11570). The name and the Mac
app-delegate behaviour support this reading:

| Claim | Confidence | Evidence |
|:------|:-----------|:---------|
| The desktop client can keep the LuaApp view alive across a game join | Medium | flag name; B1:0x6a3c73b; Mac delegate keeps a web view and returns to the app after a game (`ugcGameDidClose: Just return`, B1:0x69bce90) |
| The desktop app is one surface shared by app and game, with the app layer optionally retained | Medium | `App.SingleSurfaceAppLayer` (B1:0x6cff1d3) and `App.DestroyLuaAppV2Layer` (B1:0x6cff1ba) are IXP layer names in the layer table around `PlayerApp.SearchResultsPage` and `Social.Party` (B1:0x6cff014-0x6cff200); the Mac delegate calls `appLuaWillStart`, `ugcGameWillClose`, `ugcGameDidClose` (B1:0x69bcf04, 0x69bce51, 0x69bce90) |
| The Android client pauses the app and destroys its surface view on join | Observed | L3:325-326; L1:437-438 |
| Desktop memory pressure can pre-emptively destroy the app DataModel | Medium | `PreEmptivelyDestroyLuaAppFor32Bit` (T2:12152), `...ForAll` (T2:12153), `DestroyLuaAppV2ThresholdMB` (T2:12158), `DestroyLuaAppV2ExposureMemoryMB` (T2:3915), `EnableDestroyLuaAppV2Experiment3` (T2:10691) |

**Inference:** on desktop the app DataModel can remain resident while the game
runs, so returning to the app is a surface swap rather than a rebuild. The
mobile path in L1/L3 rebuilds the surface view and relies on the app DataModel
being paused or destroyed. The engine flag is the switch between the two
policies; the exact threshold and the "V2 layer" experiment are not observable
from logs.

### 4.6 Storage keys that record app lifecycle

The Mac player contains app-storage key names for lifecycle bookkeeping:
`LuaAppPendingStartupFatalErrorStorageKey` (B1:0x6cf9862),
`LuaAppRootUnmountRecordStorageKey` (B1:0x6cf988b) and
`AppFirstLaunchTimestampsStorageKey` (B1:0x6cf983f). They imply the shell
persists a startup failure and an unmount record through
`AppStorageService`. Confidence Medium: the key names are observed, their
payload format is not.

## 5. Boot sequence

The following order is the measured Android boot from L1, cross-checked with
the Mac strings. Times are the client's own log timestamps.

1. **Native settings and flags.** `nativeInitClientSettings` and
   `nativePostClientSettingsLoadedInitialization3` run before the app
   (L1:30-34); the platform may apply remote app-settings overrides first
   (L1:29-30). Confidence: Observed.
2. **App starter.** `SingleSurfaceApp.initializeWithAppStarter`,
   `initializeSingleton`, asset folder setup, `setStage(Native)`, instantiate
   controllers and the experience coordinator (L1:98-112). Confidence:
   Observed.
3. **App DataModel request.** `nativeAppBridgeStartLuaAppDM` calls
   `initializeLuaAppWithLoggedInUser`; the app applies the locale
   (L1:110-112). Confidence: Observed.
4. **UniversalApp patch.** The patch config for `_UniversalAppPatch` is
   loaded, the cached patch is retrieved from `ContentProvider` and verified
   with blake3 (L1:104-130). The patch asset is
   `rbxasset://models/UniversalApp/UniversalApp.rbxm` (B1:0x64bb640;
   L1:107). Confidence: Observed.
5. **Place load.** `DataModel Loading rbxasset://places/Mobile.rbxl`
   (L1:138). Confidence: Observed.
6. **Stage `InitializedLuaApp`.** Set at L1:135, before the place load, and
   the surface is updated with platform parameters (L1:144-147). Confidence:
   Observed.
7. **App start and surface swap.** `startLuaApp`,
   `returnToLuaAppInternal ... App has been initialized`, then
   `replaceDataModel` (L1:164-167). Confidence: Observed.
8. **App Lua runs.** App-bundle warnings and startup HTTP requests appear
   from L1:172 onward, while the stage still reads `InitializedLuaApp`.
   Confidence: Observed.
9. **Stage `LuaApp`.** Set at L1:256, together with the first
   `SurfaceController::start dataModel` and `userDidLogin` (L1:249-257).
   Confidence: Observed.
10. **Home UI mounts.** The first full frame shows the app GUI tree
    `CoreGui.LuaAppScreenGui.RNAppContainer...` (L1:363). Confidence:
    Observed.
11. **InExperience patch prefetch.** While the app is interactive, the client
    loads `_InExperiencePatch` config, downloads asset 80471914653504 version
    18330 and applies the OTA config (L1:277-324). Confidence: Observed.
12. **Join (later).** Section 4.2. Confidence: Observed.

**Inference (Medium):** `LuaAppStarterScript` is the module whose body starts
the app bundle and creates `LuaAppScreenGui`. The UniversalApp patch contains
`CoreScripts/LuaAppStarterScript` as a `ModuleScript` (P1), the Mac/Android
string tables contain the name (B1:0x6cf9adc, B2:0x53a207), and the shell's
Lua is attributed to `CorePackages.LuauForgeChunks.bundled` in the same log
window (L1:173, 201-203). The engine starts it in the app DataModel as a core
script; the exact engine call is not observable from scripts.

### 5.1 What the engine installs before the shell runs

| Item | Kind | Confidence | Evidence |
|:-----|:-----|:-----------|:---------|
| `rbxasset://places/Mobile.rbxl` | place (DataModel source) | Observed | L1:138; B1:0x6cf9af0 |
| `UniversalApp` patch | signed `rbxm` `DataModelPatch` | Observed | L1:104-130; P1 |
| `PatchRoot/CoreScripts` | `Folder` containing `LuaAppStarterScript` (`ModuleScript`) and `Assets` (`StringValue`) | Observed | P1 |
| `PatchRoot/DataModelInstances/CoreGui/RobloxGui` | `Folder` with `Modules` (`Folder`, one `Common` child) | Observed | P1 |
| `PatchRoot/DataModelInstances/CorePackages` | `Folder` with `Packages`, `LuauForgeChunks` (`bundled`, `deferred`), `LuauForgeContentManifest` | Observed | P1 |
| `CoreGui.LuaAppScreenGui` | `ScreenGui` created by the shell, not by the patch | Observed | L1:363; P1 has no `LuaAppScreenGui` |

### 5.2 The app container

The shell mounts one `ScreenGui` named `LuaAppScreenGui` directly under the
app DataModel's `CoreGui`. A measured frame path is:

`CoreGui.LuaAppScreenGui.RNAppContainer.NavigatorView.ContentPane.ContentPaneSurface.FocusRoot...Scene...PageBody.ChromeInset.Root.Content.Canvas.Content...GameTile...VideoFrame.Video`

(L1:363; a second variant starts `...Scene.TopBarPageContent.HomeOmniFeed...`
and includes `LoadingStateContainer.scrollingFrame...OmniFeed...GameGrid...`).
Confidence: Observed for the names and their order; the number of wrapper
layers is app-version-specific.

The tree shows the shell's design:

| Layer | Role | Confidence |
|:------|:-----|:-----------|
| `RNAppContainer` | root of the React-style app; owns the navigation stack | Observed |
| `NavigatorView` | page stack and focus root | Observed |
| `ContentPane`, `ContentPaneSurface` | animated page surface | Observed |
| `Scene`, `TopBarPageContent`, `PageBody` | page scaffolding and top bar | Observed |
| `ChromeInset`, `Canvas` | safe-area and scrollable content | Observed |
| `HomeOmniFeed`, `OmniFeed`, `GameGrid`, `CollectionGrid` | home feed and card grids | Observed |
| `GameTile`, `Thumbnail`, `MediaContent`, `VideoFrame` | game card with autoplaying video | Observed |
| `FocusRoot` | gamepad/keyboard focus navigation | Observed |

### 5.3 Destinations exposed by the shell

The engine does not define routes; the app does. The names below are observed
in the app's own asset folders, experiment layer names and strings, and show
the destination set of the pinned build. They are not a routing contract.

| Destination | Evidence | Confidence |
|:------------|:---------|:-----------|
| Home / omni feed | `HomeOmniFeed`, `OmniFeed`, `PlayerApp.HomePage.UX` (L1:363; S1; B1:0x6d00180) | Observed |
| Game details | `PlayerApp.GameDetailsPage` (B1:0x6d00102), `GameDetailsMorePage`, `GameDetailsSubtitle` in the app config string (B1:0x69fede6) | Observed |
| Discover / charts / see all | `PlayerApp.Discovery.Charts.SeeAll.Exposure` and `SduiChartsSortDetailGenreFilter` in S1; `PlayerApp.SeeAll.UX` (B1:0x6d002bb) | Observed (names); routing Medium |
| Search | `PlayerApp.SearchResultsPage` (B1:0x6cff179), `PlayerApp.TopNavSearchBox` (B1:0x6d002cf), `games-autocomplete` call (L1:237) | Observed |
| Avatar / marketplace | `AvatarExperience.UA.MarketplaceView`, `AvatarMarketplace...` in S1; `AvatarEditorShowBuyRobuxOnTopBar` in the app config (B1:0x69fede6) | Observed (names); routing Medium |
| Social / friends / profile | `Social.SocialTabsPage`, `Social.Friends`, `Social.ConnectionsHub`, `Social.SelfProfileView` in S1; friends endpoints (L1:262-266) | Observed (names); routing Medium |
| Login / signup / landing | `PlayerApp.Login`, `PlayerApp.Signup`, `PlayerApp.Landing`, `PlayerApp.UniversalAppAuthEntry` (B1:0x6c1fc0a-0x6c1fc3d) | Observed (names) |
| Bottom navigation | `PlayerApp.BottomBarNav` (B1:0x6d000c5); config keys `UseBottomBar`, `HomeIcon`, `AvatarHeaderIcon` (B1:0x69fede6) | Observed (names) |
| Notifications / messages | `.../v1/messages/unread/count`, `.../v2/stream-notifications/unread-count` (L1:262-263); `Notifications` config key | Observed |
| Returning from an experience | `PlayerApp.OnExperienceReturn` (B1:0x6d00223) | Observed (name) |

The app also carries a `MorePageType: MoreSimplified` key and a
`UseHomePageWithAvatarAndPanel: false` key in the same config blob
(B1:0x69fede6). **Inference:** the pinned build uses a bottom bar with a home
feed and an avatar header rather than a separate avatar panel layout.

## 6. Services and containers

The app DataModel contains the ordinary client services plus the patch
containers. The table records what is observed and why it matters to a host.

| Instance | Class | Populated by | Confidence | Evidence |
|:---------|:------|:-------------|:-----------|:---------|
| `CoreGui` | `CoreGui` service | engine, per DataModel | Observed | L1:363; `CoreGui.LuaAppScreenGui` path |
| `CoreGui.RobloxGui` | `Folder` | UniversalApp patch (`DataModelInstances/CoreGui`) | Observed | P1 |
| `CoreGui.RobloxGui.Modules` | `Folder` | same patch; app patch version has one `Common` child | Observed | P1 |
| `CorePackages` | `CorePackages` service | engine; children from `DataModelInstances/CorePackages` | Observed | P1; `game:GetService("CorePackages")` in T4 |
| `CorePackages.Packages` | `Folder` with 78 `ModuleScript`s | patch | Observed | P1 (Roact, UIBlox, React, Scheduler, ...) |
| `CorePackages.LuauForgeChunks` | `Folder` with `bundled` and `deferred` `ModuleScript`s | patch | Observed | P1; app code is attributed to `CorePackages.LuauForgeChunks.bundled` in L1:173 |
| `CorePackages.LuauForgeContentManifest` | `ModuleScript` | patch | Observed | P1 |
| `LocalizationService` | `LocalizationService` service | engine; receives the patch's `CoreScriptLocalization` | Medium | B1:0x69ee7e8 and 0x69ee830 name the error paths; P2 has `CoreScriptLocalization` |
| `Players` / `Players.LocalPlayer` | `Players` service | engine | Observed | `userDidLogin` (L1:257); user-scoped HTTP calls (L1:266) |
| `ScriptContext` | `ScriptContext` service | engine | High | Core scripts run in it; `AddCoreScriptLocal` in T4 |
| `AppStorageService` | `LocalStorageService` subclass | engine | Medium | `...StorageKey` names (B1:0x6cf983f-0x6cf988b); core scripts call it (T4) |
| `IXPService` | `IXPService` service | engine | Medium | `IXPServiceWrapper` in T4; S1 stores per-user layer values |
| `HttpRbxApiService` | `HttpRbxApiService` service | engine | Medium | core scripts use `GetAsyncFullUrl`/`PostAsyncFullUrl` (T4); the app's startup requests (L1) need the same HTTP path |
| `GuiService`, `UserInputService`, `ContextActionService`, `RunService`, `ContentProvider` | services | engine | High | required by the shell modules (T4) |

### 6.1 Identity of app scripts

| Runner | Identity label | Can reach | Confidence | Evidence |
|:-------|:---------------|:----------|:-----------|:---------|
| `LuaAppStarterScript` and the app bundle | `RobloxScriptSecurity` | `DefineFastFlag`, `GetEngineFeature`, `AppStorageService`, `HttpRbxApiService`, `CoreGui`, `CorePackages` | High | T1 (security labels); T4 (the same APIs in core scripts); L1:172 (Lua flag read during the app boot window) |
| Modules under `CorePackages` | inherits the requiring script's identity | the caller's surface | Medium | `require` runs in the caller's context (`script-host.md`) |
| Scripts created by the app patch | `RobloxScriptSecurity` | the core surface | High | P1; `ScriptContext:AddCoreScriptLocal` in T1 |
| Any place script hosted in a DataModel | ordinary local-user identity | public API only | High | T1; `script-api.md` |

The app does not elevate per page or per module: the whole shell runs in one
core-script context. Confidence: High for the context; Medium for whether the
engine starts the app with a dedicated identity level above
`RobloxScriptSecurity` (no numeric identity is observable).

**High:** `CoreGui`, `CorePackages` and `RobloxGui` are per-DataModel. The app
patch and the InExperience patch each ship their own `DataModelInstances`
children (P1, P2), and the app's `RobloxGui.Modules` is a different tree from
the in-experience one (one `Common` child versus the full 81-module tree).

## 7. Flags, settings and where values come from

### 7.1 Lua-facing APIs

The shell and the core scripts use the `DataModel` flag API rather than
`settings()` for most flags. Signatures from T1:

| API | Security | Signature | Returns |
|:----|:---------|:----------|:--------|
| `DataModel:DefineFastFlag(name, default)` | `RobloxScriptSecurity` | `(string, bool)` | `bool` (the effective value) |
| `DataModel:GetFastFlag(name)` | `LocalUserSecurity` | `(string)` | `bool` |
| `DataModel:DefineFastInt(name, default)` | `RobloxScriptSecurity` | `(string, int)` | `int` |
| `DataModel:GetFastInt(name)` | `LocalUserSecurity` | `(string)` | `int` |
| `DataModel:DefineFastString(name, default)` | `RobloxScriptSecurity` | `(string, string)` | `string` |
| `DataModel:GetFastString(name)` | `LocalUserSecurity` | `(string)` | `string` |
| `DataModel:GetEngineFeature(name)` | `LocalUserSecurity` | `(string)` | `bool` |
| `DataModel:SetFastFlagForTesting(name, value)` | `RobloxScriptSecurity` | `(string, bool)` | `bool` |
| `GlobalSettings:GetFFlag(name)` | `None` | `(string)` | `bool` |
| `GlobalSettings:GetFFlags()` | `RobloxScriptSecurity` | `()` | `string` |
| `GlobalSettings:GetFFlagOverrides()` | `RobloxScriptSecurity` | `()` | `string` |
| `GlobalSettings:SetFFlagOverrides(overrides, apply)` | `RobloxScriptSecurity` | `(string, bool)` | `bool` |
| `GlobalSettings:GetFVariable(name)` | `None` | `(string)` | `string` |
| `DataModel.IsSFFlagsLoaded` | read `RobloxScriptSecurity` | property | `bool` |

Behaviour:

- `DefineFastFlag`/`DefineFastInt`/`DefineFastString` register a Lua-side
  definition and return the effective value after overrides. The generated
  flag modules in the patch use exactly this form (T4: `return
  game:DefineFastFlag("MountCoreGuiBackpack", false)`).
- `GetFastFlag`/`GetFastInt`/`GetFastString` read the effective value and do
  not define one. A name known only to Lua produces the observed warning
  `Flag AppIaHomeCampaignSubTab3 referenced from Lua isn't defined in C++ code`
  (L1:172). Confidence: Observed for the warning; High for the distinction.
- `GetEngineFeature` reads an engine feature gate, not a flag. The generated
  wrappers make the distinction explicit: `GetFFlagScreenshotHudApi` calls
  `game:GetEngineFeature("ScreenshotHudApi")` while `FFlag...` modules call
  `DefineFastFlag`/`GetFastFlag` (T4). Confidence: High.
- `settings():GetFFlag` reads `GlobalSettings`; the connection UI uses it for
  `ReconnectDisabled` (T4: `Connection.lua`). Confidence: High.
- `GetFVariable` returns a string variable; the core scripts read
  `FriendRequestNotificationThrottle` (T4). Confidence: High.
- `IsSFFlagsLoaded` is a hidden, core-only property indicating that the
  "server flags" set has loaded. Confidence: Medium (name and security from
  T1; the loading protocol is not observed).

**Inference (Medium):** the flag registry is process-wide, so a flag defined
by one core script is visible to another. The scripts repeatedly define a flag
in the module that uses it and read the same name from a different module
(for example `PlayerViewRemoteEnabled` is defined in a flag module and read by
another, T4). The engine could also scope definitions per DataModel; the
observed scripts do not distinguish the two.

### 7.2 Value sources

Values arrive from several layers. The engine combines them; later layers win.

| Layer | What it provides | Confidence | Evidence |
|:------|:-----------------|:-----------|:---------|
| Compiled defaults | every C++ `FFlag`/`FInt`/`FString` and `DF*` flag has a build default | High | T2 lists 17,470 C++ flags and 422 Lua flags for the pinned build; 63 entries mention LuaApp |
| Lua defaults | `DefineFastFlag`/`DefineFastInt`/`DefineFastString` defaults in the core scripts and app bundle | High | T4; L1:172 |
| ClientSettings application settings | per-app (and per-bucket) JSON overrides fetched from the settings service | High | B1:0x6be5a43-0x6be5c39; B2:0x38ae8a, 0x55eb4b |
| Compressed settings | ZSTD frame (`.zst`) and ZSTD-dictionary (`.dcz`) variants of the same endpoints | High | B1:0x6be5ba8-0x6be5c39 |
| Secured settings | `secured-settings` and `secured-settings-internal` variants | Medium | B1:0x6be5ac7-0x6be5b46; the selection rule is not observed |
| Flag cache | a signed, compressed cache of the last settings payload, read before the network | Observed | L1:189-198 `flag_cache.dat`; B2:0x32bdbe `getFlags: loaded from VersionB flag cache` |
| IXP user/creator layers | per-user, per-layer experiment values and linked flags | High | `IXPService` in T1; S1 keys such as `FFlag..._IXPValue`; B1:0x6c2323a-0x6c23849 |
| Local IXP overrides | `ClientSettings/LocalLayerVariables.json` for developer overrides | High | B1:0x6c2351b; B2:0x2322af |
| Local `IxpSettings.json` | the persisted user layer values loaded at startup | Observed | S1; B1:0x6be469c `LoadIxpSettingsFromLocal path: "{}"` |
| Command line | `--fastFlags.load.app`, `--fastFlags.overrides`, `--fastFlags.allOn`, `--fastFlags.allOff`, `--fastFlags.allOnLuau`, `--fastFlags.dogfood`, `--fastFlags.skip` | Observed | B1:0x6c08ad2-0x6c08f8c |
| Remote app manifest | platform-level overrides applied before the engine loads flags | Observed (Sober) | L1:10-11, 29-30 |

The app settings service names observed in the binaries are
`clientsettings.roblox.com` and `clientsettingscdn.roblox.com`
(B1:0x6b61a52, 0x6b61a61). Paths:

| Path | Purpose | Evidence |
|:-----|:--------|:---------|
| `/v2/settings/application/{app}` | application settings for one app | B1:0x6be5a43; B2:0x38ae8a |
| `/v2/settings/application/{app}/bucket/{bucket}` | per-bucket settings | B1:0x6be5a5f; B2:0x55eb4b |
| `/v2/settings-compressed/application/{app}.zst` | compressed settings | B1:0x6be5c0e |
| `/v2/settings-compressed/application/{app}/{hash}.dcz` | ZSTD-dictionary compressed settings | B1:0x6be5ba8 |
| `/v2/settings-compressed/application/{app}/bucket/{bucket}.zst` and `.dcz` | compressed per-bucket settings | B1:0x6be5bd6, 0x6be5c39 |
| `/v2/settings/secured-settings/%s` and `.../secured-settings-internal/%s` | secured variants | B1:0x6be5ac7-0x6be5b46 |
| `.../v1/settings`, `.../v1/settings/user-opt-in` | browser settings paths present in the client; not used by the shell | Medium (B1:0x6926820, 0x6926a30) |
| `https://apis.roblox.com/adaptive-config-service/public/v1/configs/perfdata/envs/production:settings` | performance-control settings | Medium (B1:0x6cbdb87) |

The application identifier is platform-specific. `PCDesktopClient` is named in
the CLI help (B1:0x6c08d2b), `MacClient` appears as a client identifier
(B1:0x69b96d7) and Studio uses `application/PCStudioApp` /
`application/MacStudioApp` (B1:0x6be4614-0x6be462d). **Inference (Medium):**
the Android app uses an `AndroidClient`-style identifier; the exact string is
not present in the Mac binary or in the extracted Android library.

### 7.3 Requests the shell makes at startup

These are the shell's own HTTP calls, observed in the first ten seconds of L1.
They are not the settings fetch (which is part of native flag loading).

| Request | Observed | Purpose |
|:--------|:---------|:--------|
| `apis.roblox.com/attribution/v1/events/post-authentication` | L1:201-203 | post-login attribution event; failure is ignored |
| `apis.roblox.com/modals-api/v1/modal?hasDetectedDeepLink=false&entryPoint=HomepageLaunch` | L1:236 | launch modal |
| `apis.rbxcdn.com/games-autocomplete/v1/request-local-cache/0?cursor=0&language=en` | L1:237 | search suggestions for the home/search bar |
| `apis.roblox.com/maintenance-status/v1/alerts/alert-info` | L1:246 | maintenance banner |
| `privatemessages.roblox.com/v1/messages/unread/count` | L1:262 | unread message badge |
| `notifications.roblox.com/v2/stream-notifications/unread-count` | L1:263 | notification badge |
| `friends.roblox.com/v1/user/friend-requests/count` | L1:265 | friend-request badge |
| `economy.roblox.com//v1/users/{id}/currency` | L1:266 | currency display |
| `apis.roblox.com/account-security-service/v1/prompt-assignments?shouldReturnMetadata=true` | L1:269 | security prompts |
| `accountsettings.roblox.com/v1/email` | L1:300 | account page data |
| `apis.roblox.com/user-agreements/v1/acceptances` | L1:344 | agreements gate |
| `friends.roblox.com/v1/users/{id}/friends/find?limit=20&userSort=1` | L1:238 | friends page |
| `friends.roblox.com/v1/users/{id}/friends/online` | L1:239 | online friends |
| `assetdelivery.roblox.com/v1/asset` | L1, 8 requests | thumbnails and media |
| `pulsar.roblox.com/_/_/1px.gif` | L1, 2 requests | tracking pixel |
| `www.roblox.com/asset/` | L1, 1 request | web asset link |

The shell renders images through `rbxthumb://` URLs; the first frames request
`rbxthumb://type=AvatarHeadShot&id=&w=48&h=48...` before the user id is ready
and log an asset error (L1:302-303). Confidence: Observed.

## 8. Desktop versus mobile

| Aspect | Mac / desktop (B1) | Android / Sober (B2, L1) | Confidence |
|:-------|:-------------------|:-------------------------|:-----------|
| Native host | AppKit app delegate (`MacLuaApp`), embedded `WKWebView` for web login/browser/ads | JNI bridge (`nativeAppBridge*`), `AndroidGLView`, `libroblox.so` | Observed (both string tables) |
| App DataModel creation | `initializeWithAppStarter` then the app controller; the Mac delegate logs `Initializing lua app` (B1:0x69bc754) | `nativeAppBridgeStartLuaAppDM` then `initializeLuaAppWithLoggedInUser` (L1:110-111) | Observed |
| App place | `Mobile.rbxl` string is present (B1:0x6cf9af0) | `Mobile.rbxl` (B2:0x51dfd1; L1:138) | Observed |
| Join policy | `KeepLuaAppViewOnDesktopGameJoin` (B1:0x6a3c73b) can keep the app view; delegate `ugcGameDidClose: Just return` | `pauseLuaApp ... destroySurfaceView:true` then `replaceDataModel` (L1:437-438, L2:147) | Medium / Observed |
| External identity | `ExternalIdentityService` desktop path; `Failed to initialize desktop external identity` (B1:0x69bc4cb) | account/identity via the Android app | Observed / Inference |
| Web content | embedded `WKWebView` with `openUrlInApp`, `setWebViewVisible`, auth-cookie sync (B1:0x69b84e5-0x69b8d9a) | platform web/overlay handled by Sober | Observed |
| Return/quit | `applicationShouldTerminate` waits for the game, then terminates (B1:0x69bbdfd-0x69bd4bf) | `destroyLuaApp ... blocking:true` then stage `None` (L3:2147-2152) | Observed |
| Flag loading | client settings + flag cache (B1:0x6be4xxx) | `nativeInitClientSettings` + VersionB flag cache (B2:0x32bdbe) | Observed |
| App shell Lua | same UniversalApp bundle and `LuaAppStarterScript` names (B1:0x6cf9adc) | same `LuaAppStarterScript` (B2:0x53a207) | Observed |

The Mac delegate distinguishes "Universal App on Mac" from a game: it returns
from `ugcGameDidClose` without rebuilding a web view (B1:0x69bce90), and it
handles deeplinks by exiting the game and returning to the app
(B1:0x69bca69, 0x69bcafe). This is consistent with a retained app DataModel,
but the flag is the only direct switch observed.

## 9. Engine gaps for the app shell

The reflection database already contains the class/member metadata described
here. The gaps are runtime behaviour. Current-state claims cite the
repository at the pinned revision; "absent" means a script reaches the
reflected not-implemented fallback of `docs/spec/script-api.md` section 3.

### 9.1 P0: the shell cannot boot

All entries are High confidence: the blocker is observed in the patch or
binary, and the current state is observed in this repository.

| # | Gap | Why it blocks | Current state | Evidence | Confidence |
|:--|:----|:--------------|:--------------|:---------|:-----------|
| P0.1 | A patch loader that deserializes the UniversalApp `DataModelPatch`, verifies it and applies `PatchRoot/CoreScripts` + `DataModelInstances` | without it there is no `LuaAppStarterScript`, no `CorePackages` content and no `RobloxGui` | absent | P1; B1:0x6a49924-0x6a4a09d | High |
| P0.2 | An app DataModel bootstrap: a local `DataModel` from `Mobile.rbxl`, marked non-networked, with its own `CoreGui`/`CorePackages` | the shell must not run in a play-client or in the game DM | `player` creates only the session DataModel | L1:138-140; L2:146 | High |
| P0.3 | `CoreGui.RobloxGui` and `Modules` installed before the starter script waits for them | `WaitForChild("RobloxGui")` never returns otherwise | `rbx-coregui` installs `CoreGui/CoreScripts` only | `rbx-coregui` `install`; L1:363; T4 | High |
| P0.4 | `CorePackages` populated with `Packages` and `LuauForgeChunks` before the starter runs | `require(CorePackages.Packages.Roact)` fails on an empty service | DOM creates an empty `CorePackages` service on demand | `rbx-dom` `get_service`; T4 | High |
| P0.5 | Core-script execution of patch `ModuleScript`s (`LuaAppStarterScript`) | the shell is Lua; without a runner it never starts | absent | P1; B1:0x6cf9adc | High |
| P0.6 | `DataModel:DefineFastFlag` / `GetFastFlag` / `DefineFastInt` / `GetFastInt` / `DefineFastString` / `GetFastString` / `GetEngineFeature` | the app bundle and every core module call these before doing anything else | absent; reflected fallback raises not-implemented | T1; T4; L1:172 | Observed |
| P0.7 | `settings():GetFFlag` and `GlobalSettings:GetFVariable` | `Connection.lua` and other core modules read flags through `settings()` | `settings()` returns a stub with only `GetService` (`crates/rbx-script/src/globals.rs`) | T4; `globals.rs` | Observed |
| P0.8 | Security-label enforcement so only core scripts can call the above | otherwise a place script could read or define engine flags | the host answers every reflected member regardless of `Security` (D6 in `script-api.md`) | T1; `script-api.md` 1 | High |

### 9.2 P1: the shell runs but its UI and startup requests fail

All entries are High confidence for the missing API; the visual consequence is
Medium where noted.

| # | Gap | Current state | Evidence | Confidence |
|:--|:----|:--------------|:---------|:-----------|
| P1.1 | `HttpRbxApiService:GetAsyncFullUrl` / `PostAsyncFullUrl` and `HttpService:GetUserAgent` | absent; only `HttpService` exists | T1; T4; L1:236-300 | High |
| P1.2 | `AppStorageService:GetItem` / `SetItem` / `Flush` (inherited from `LocalStorageService`) | absent | T1; T4; B1:0x6cf983f | High |
| P1.3 | `IXPService` surface (`InitializeUserLayers`, `RegisterUserLayers`, `GetUserLayerVariables`, events) | absent | T1; T4; S1 | High |
| P1.4 | `RbxAnalyticsService:ReportCounter` / `ReportStats` / `GetPlaySessionId` and `TelemetryService` | absent | T1; T4 | High |
| P1.5 | `LocalizationService` population from `CoreScriptLocalization` and translator APIs | absent | B1:0x69ee7e8; P2 | High |
| P1.6 | `RunService:SetRobloxGuiFocused`, `GetCoreScriptVersion`, `GetRobloxVersion`, `GetRobloxClientChannel`, `GetRobloxArchitecture`, `ClientGitHash` | absent | T1; T4; B1:0x6cfe... | High |
| P1.7 | `GuiService.NativeClose` and `GuiService.TopbarInset`/`SetMenuIsOpen` wiring for app and game UI | partial (`TopbarInset` exists in the fallback core UI) | T1; T4 | Medium |
| P1.8 | `Players.LocalPlayer` lifecycle in the app DM (login, logout, user change) | engine has local-player handling only for the game session | L1:257-266; T4 | High |
| P1.9 | `ContentProvider` prefetch and `rbxthumb://` media for game tiles | content host exists but no app feed | L1:302-303 | Medium |
| P1.10 | A `VideoFrame`/video playback path for autoplaying tiles | absent (`VideoFrame` has no implementation) | L1:363 | Medium |

### 9.3 P2: optional shell features

| # | Feature | Current state | Evidence | Confidence |
|:--|:--------|:--------------|:---------|:-----------|
| P2.1 | Desktop retained app view (`KeepLuaAppViewOnDesktopGameJoin`) | only one surface/DataModel in `player` | T2:11570; B1:0x6a3c73b | Medium |
| P2.2 | Pre-emptive app teardown under memory pressure | absent | T2:3915, 10691, 12152-12153 | Medium |
| P2.3 | Embedded web view and desktop external identity | absent; rustblox has its own auth UI | B1:0x69b84e5-0x69b8d9a, 0x69bc4cb | Medium |
| P2.4 | App storage keys for pending startup errors and unmount records | absent | B1:0x6cf9862, 0x6cf988b | Medium |
| P2.5 | `ScriptContext:CompressLuaApp` / `LuaAppCompression` | absent | T1; B1:0x69e9338, 0x6a5d564 | Medium |
| P2.6 | App experiment layers (`App.SingleSurfaceAppLayer`, `App.DestroyLuaAppV2Layer`) | absent | B1:0x6cff1d3, 0x6cff1ba | Medium |

## 10. Test vectors

These run against a synthetic patch and a fake app place; they never need
Roblox files.

1. **App DataModel identity.** Build a DataModel from a minimal place named
   `Mobile.rbxl` and boot the app path. Assert `DataModel:IsLoaded()` is false
   until the place finishes, the play-client flag is false, and
   `game:GetService("Players")` exists.
2. **Patch application.** Feed a `PatchRoot` with `CoreScripts/LuaAppStarterScript`
   (a ModuleScript whose body sets a global marker) and
   `DataModelInstances/CorePackages/Packages/Roact` (a ModuleScript returning
   `{}`). Boot. Assert the marker is set, `CorePackages.Packages.Roact`
   resolves, and `CoreGui.RobloxGui` exists.
3. **Missing container.** Omit `DataModelInstances/CorePackages`. Boot. Assert
   the client reports a missing `CorePackages` child and does not hang a
   worker thread; the shell is skipped and the fallback chrome stays usable.
4. **Starter wait.** Make `LuaAppStarterScript` wait for
   `CoreGui:WaitForChild("RobloxGui")`. Boot before applying the patch. Assert
   the wait resolves only after `RobloxGui` is parented, never with a
   timeout.
5. **Flag resolution.** `DefineFastFlag("X", false)` with an engine override
   `X=true` returns `true`; `GetFastFlag("X")` returns `true`; an unknown
   `GetFastFlag("Y")` returns `false` and records the "referenced from Lua"
   warning; `GetEngineFeature("X")` is unaffected by the Lua definition.
6. **Settings.** `settings():GetFFlag("ReconnectDisabled")` returns the
   `GlobalSettings` value; `settings():GetFVariable("FriendRequestNotificationThrottle")`
   returns the stored string; a missing variable returns the empty string.
7. **Join transition.** Start with the app DataModel active, then join a local
   game. Assert: the app's `ScreenGui` is disabled or its surface is released,
   a new game DataModel is created, and the app's DataModel still exists unless
   the destroy policy fired.
8. **Leave transition.** Leave the game. Assert a `returnToLuaApp` path
   re-enables the existing app surface without recreating the DataModel when
   the app was initialised, and recreates it when it was not.
9. **Desktop retention.** With the retention flag on, join and leave; assert
   the app DataModel identity is unchanged. With it off, assert the app
   surface is destroyed on join and rebuilt on leave.
10. **Lifecycle storage.** Force a startup failure before the shell mounts;
    assert the pending-failure key is written once and the app can restart
    without reading a stale error.

## 11. Open questions

- Does the desktop client keep the app DataModel resident with
  `KeepLuaAppViewOnDesktopGameJoin`, or only its last rendered frame? The flag
  name and Mac delegate suggest residency, but no desktop log was captured.
- What is the mobile application identifier used with
  `/v2/settings/application/{app}`? The Mac binary exposes `MacClient` and the
  Studio identifiers; the Android library does not contain an `AndroidClient`
  literal.
- Is `LuaAppStarterScript` started with `ScriptContext:AddCoreScriptLocal`, or
  by a private app-controller entry point? The patch class and the engine log
  names do not distinguish the two.
- Does `CorePackages` exist in the app DataModel before the patch is applied,
  or is it created by the patch application itself? The log shows the config
  load before `DataModel Loading`, but not the service creation.
- Which of the startup requests are required before the home feed can render,
  and which are fire-and-forget? The log shows aborts for all of them when the
  window is not ready, with no visible failure.

## 12. Host implementation status

`player app` implements the host side of this spec:

- **App DataModel.** `Mobile.rbxl` is read from the client package
  `extracontent-places.zip` (or an explicit `--place`), loaded into a local
  client `DataModel`, and given its own `Players.LocalPlayer`. A `Players`
  event stream, camera and input runtime exist; the DataModel is not connected
  to a server.
- **Patch.** `UniversalApp.rbxm` is read from `extracontent-models.zip` (or an
  explicit `--patch`), flattened with `rbx-clientpack`, translated with
  `rbx-bytecode`, and installed as `CoreGui/CoreScripts/LuaAppStarterScript`,
  `CoreGui/RobloxGui` and `CorePackages`. The starter is queued as an
  engine-owned core script and starts from `ScriptContext::boot`.
- **Engine surface.** The app-only members the starter and bundle call are
  implemented: the `DataModel` fast flags, `settings()`/`FVariable` lookup,
  `AppStorageService`/`LocalStorageService` (an absent item reads `""`),
  `LinkingService`, `ExperienceService`, `EventIngestService`,
  `RbxAnalyticsService` event streams, `SystemThemeService`,
  `StartupMessageService`, `DeviceIdService`, `HttpRbxApiService` and
  `HttpService:RequestInternal`. `Players:SetLocalPlayerInfo` applies the
  signed-in identity the app recovers from its own store;
  `NotificationService:ActionEnabled` reports the action registry as enabled.
  The app's persisted user (`UserId`, `Username`, `DisplayName`, `Membership`,
  `IsUnder13`, `WebLogin`, `RobloxLocaleId`) is restored into
  `AppStorageService`/`LocalStorageService` before the starter runs, exactly
  where the native client restores it. `Instance:ResetPropertyToDefault`
  restores the reflected class default; a declared enum property accepts an
  item name.
- **Web data.** `HttpService:RequestInternal` returns a request object whose
  callback receives `(arrived, response)`; `arrived` says a response was
  received (a status, not a 2xx result), while `response.Success` is the 2xx
  predicate. The response carries `StatusCode`, `StatusMessage`, `Body`,
  `Headers` and the per-phase `Stats` table the app's network layer reads. The
  player transport allows only `https` URLs on Roblox-owned hosts, attaches the
  caller's `.ROBLOSECURITY` only to those hosts, follows at most three
  redirects, bounds the body and never logs a query, header or credential.
  Offline, every request is a typed failure and the app renders its own error
  and empty states.
- **MessageBus.** `MessageBusService` is the app's native-shell seam. The
  service `game:GetService("MessageBusService")` is the first engine call in
  the app's `MessageBus` module; the host assigns a message id per
  `namespace.name`, routes `Subscribe` callbacks, delivers host publishes to
  Lua, and records `Publish` for the embedding host. The app statically
  subscribes or publishes these ids at startup: `Credentials.*`,
  `Game.launch`, `Game.launchSuccess`, `Game.onGameLeave`,
  `Game.openSurvey`, `Linking.*`, `Locale.RobloxLocaleIdChanged`,
  `Prefetch.popPendingPrefetchGuid`, `Realtime.appResume`, `Realtime.appStop`,
  `SystemInfo.getSystemInfo`, `Screen.safeAreaInsets`,
  `ExternalContentSharing.*` and the telemetry ids. The player host answers
  `Credentials.isAvailableRequest` with `{ isAvailable = false, FIDO2 =
  { isAvailable = false } }`; this host has no passkey or keychain facility.
- **Deep links.** `LinkingService:RegisterLuaUrl` records the URL pattern and
  an optional Lua callback, and `ScriptContext::dispatch_lua_url` delivers a
  URL to the first matching callback. The app's `AppLinking` also listens on
  the reflected `LinkingService.OnLuaUrl` signal: its `listenForLuaURLs` calls
  `StartLuaUrlDelivery`, which returns a parked `{ url, attributionUrl }`, and
  later links fire `OnLuaUrl(source, url, attributionUrl)`. The host's
  `deliver_lua_url` parks a URL until `StartLuaUrlDelivery` or fires the
  signal once delivery has started, and `player app --deep-link <URL>` feeds
  it. `GetLastLuaUrl` is answered. The app registers its 157 route patterns
  with no Lua callback, because this signal path is the router hook.
- **Native-shell channel.** `MemStorageService` carries the app's native-shell
  events. The service implements `Bind`, `BindAndFire` and `Fire` with the
  observable semantics the shell relies on: a binding callback receives the
  fired string, `BindAndFire` replays the stored item, and `Disconnect`
  removes the binding. The app binds `NativeShellEvent` at startup (the
  receiver logs out on `NETWORK_ERROR_401`) and `BindAndFire`s the settings and
  policy stores.
- **Players identity.** `Players:GetUserId` is core-only and returns the
  nominated local user id; the app's local-user thunk reads it before it
  builds its user model.
- **Headless.** The app is driven through the same `PlayHost`/`FrameDriver`
  path as `player play`; `--capture`, `--capture-every`, `--capture-dir`,
  `--input-script` and `--size` produce PNG captures in
  `target/headless/luaapp` (for example
  `player app --headless --frames 300 --capture 280:target/headless/luaapp/home.png`).

Tests:

- `crates/player/src/app/mod.rs` boots a synthetic place and text app patch:
  the starter runs, the local player exists and no script error is raised.
- `crates/player/tests/luaapp.rs` (ignored, `needs Roblox UniversalApp
  content`) boots the real cached patch, drives 180 frames and asserts the
  `LuaAppScreenGui` root mounts with zero uncaught script errors.

**Current gap.** Without a web session the app settles on
`LandingPageContents` (Create Account / Sign In) with its hero artwork. Before
the `RequestInternal` completion fix the same 401s left the home feed in its
`LoadingStateContainer` spinner; the app's network layer now sees a completed
exchange with `StatusCode = 401`, rejects it, and enters its auth route. The
home feed's `HomeOmniFeedOnScreenListener` still invokes `onFocus` and the app
POSTs `https://apis.roblox.com/discovery-api/omni-recommendation`; the
endpoint answers `401` without a session. Home tiles, the charts page and game
details therefore need a real session credential, which was not available in
this checkout during this pass. The boot itself (starter, CorePackages,
RobloxGui, React root, Foundation styles, localization, `MessageBusService`
routing and `LinkingService.OnLuaUrl` deep links) is error-free.

## 13. App burn-down (0.750.0.7502041, 2026-12)

Observed from `player app --headless --frames 300`, the deep-link run with
`--frames 500`, and the ignored `crates/player/tests/luaapp.rs` boot:

1. **Starter and React root** mount with no uncaught errors.
2. **Landing page** mounts: `LuaAppScreenGui`/`RNAppContainer`/`NavigatorView`
   show `LandingPageContents` with the hero artwork, Create Account, Sign In,
   Terms and Privacy. The launch toast is dismissed by the first pointer
   press, as the native app does.
3. **MessageBus** subscriptions are live: the host records 100+ message ids,
   routes the `Credentials.isAvailableRequest` publish to the response
   subscriber, and logs no script errors.
4. **Web startup fan-out** reaches `users.roblox.com` (authenticated identity
   and app-launch-info), `apis.roblox.com` (omni recommendation, user settings,
   upsell, modals, heartbeats, account security), `friends.roblox.com` and
   `locale.roblox.com`. With no credential these return `401`/`403`, except
   the public locale and attribution endpoints (`200`).
5. **Auth route**: the 401s from the home feed and launch info settle into
   `LandingPageContents`, not the home feed; `rbx-reference/01-luapp-home.png`
   therefore cannot be matched in an unauthenticated checkout. The route to
   charts (`roblox://navigation/games`) and game details
   (`roblox://navigation/game_details?placeId=…`) is reachable through
   `LinkingService.OnLuaUrl`; with no session both deep links also land on
   the sign-in surface.
6. **Join handoff** is not reached because Play requires the signed-in home
   feed.

7. **Native session check.** With a credential, the flags the app observes are
   `EnableHandleEngineSessionCheckAtStartup = true` (PCDesktopClient) and
   `SessionCheckInEngineEnabled = true` (host engine feature); the Lua-defined
   `EnableSessionCheckManagerToListenOnce` stays `false`, and forcing it true
   does not change the outcome. The host now computes the authenticated-user
   result once, compares it with the nominated `Players.LocalPlayer`, and
   publishes `SessionCheckStatusChanged` with `{status, httpStatusCode,
   errorStatus}` as soon as the app subscribes (repeating for later
   subscribers). The app still never subscribes to that bus and never calls
   `Players:GetUserId`, so the auth manager is not instantiated on this
   startup path. The home feed also still builds `"sessionId": []`. The
   missing piece is the native startup/auth entry that runs the app's auth
   controller; session-result delivery alone cannot wake it.

8. **Native startup sequence.** The official Android 2.748 log
   (`2.748.0.1527_…_last.log`) shows the order: `initializeWithAppStarter`,
   `initializeLuaAppWithLoggedInUser`, `nativeAppBridgeV2StartApp` →
   `startLuaApp`/`returnToLuaApp`, the `CorePackages.LuauForgeChunks.bundled`
   chunk starting, `SurfaceController::start dataModel`, `userDidLogin`,
   `applyLocale`, then `[_UniversalAppPatch] Update OTA config` and
   `[_InExperiencePatch] Load configs`. The native
   `LuaAppExperienceController` receives DataModel notifications
   (`onDataModelNotificationLogin`, `onDataModelNotificationAppReady`,
   `onDataModelNotificationLogout`); these are native controller callbacks,
   not a named Lua API in the shell. The host starts the starter but never
   performs the `startLuaApp`/`userDidLogin` notification and never loads the
   deferred login/auth chunk, so the app's auth controller and
   PageSessionManager do not run. This is the native app-startup entry still
   to model.

9. **MessageBus protocol RPC.** `MessageBusService` now implements the
   protocol-method surface from the reflection dump:
   `GetProtocolMethodRequestMessageId`/`ResponseMessageId`, the
   request/response publish and subscribe pairs, `MakeRequest`,
   `SetRequestHandler`, `GetLast` and `once`/`sticky` subscriptions. Request
   and response ids are deterministic (`protocol.method.Request` /
   `.Response`) and the host records the last payload per id. A startup trace
   of the real app shows only normal subscriptions (`Game.*`, `Linking.*`,
   `Realtime.*`, `ToastNotifications.*`, `Credentials.isAvailableRequest`);
   it makes no protocol-method calls before the auth controller is loaded.
   `LuaAppStarterScript`'s main chunk is variadic but does not consume its
   arguments; it creates the container and loads `bundled`/`LUAUWEAVE_MAIN`.
   The `deferred` chunk (which contains the login/auth entry) is only resolved
   on demand, so the host must load it before the auth controller can
   subscribe.

10. **CSRF and the authenticated POST path.** The app's session mutations
    (heartbeats, account settings, logout) are POSTs. The web transport now
    caches the `x-csrf-token` returned with a `403`, retries the request once
    with `X-CSRF-TOKEN`, and replays the token on later mutating requests.
    The 403/XSRF exchange is therefore no longer a source of unauthenticated
    app state; the cookie still has to come from the caller's credential.

11. **Auth-entry trigger.** The app's deferred login screens are lazy route
    components: the deferred chunk is resolved only when a route such as
    `LoginV2MonoWrapper` mounts, and no `AppStorage`, `MemStorage`, MessageBus,
    player or flag state in `bundled` selects it at startup. The auth
    controller `gxs` is loaded by the separate `guq` launcher module, whose
    exported `LUAUWEAVE_MODULE_GLOBALS_guq_launchApp` entry takes the native
    nine-argument launch context and calls `initializeForCachedUser` when the
    provided `userId` is not `-1`. The starter main ignores its varargs and
    returns nil, so the host cannot derive that context from the starter.
    `App::boot` already performs the observable native precondition
    (`Players.LocalPlayer`, the persisted `UserId`/`Username`/`WebLogin`
    values and the session-check inputs); the remaining piece is the native
    launcher call itself, not a Lua-visible storage key.

12. **Native launcher bridge.** `player app` now installs a core script that
    reproduces the native app controller call after the React root mounts. It
    resolves the `LuauForgeChunks.bundled` chunk through its own `mount` export,
    gets the chunk's `loadModule`, and calls the launcher module's factory with
    a request bridge; the factory returns the launch callable, which receives
    the app's Rodux store built by the store module's `createStore`. The
    request bridge has the observed `(url, method, options)` shape, returns the
    app Promise package's promise, and settles it from
    `HttpService:RequestInternal` (so it uses the session credential and the
    CSRF handling). The bridge is version-gated to `0.750.0.7502041`; other
    versions and synthetic text patches skip it, and a missing chunk, entry or
    store produces a logged `rustblox app launcher:` warning instead of a
    guess. This is the host-side equivalent of `initializeWithAppStarter` →
    `initializeLuaAppWithLoggedInUser` → `startLuaApp`/`userDidLogin`, not a
    script-name special case in the engine.

13. **Authenticated shell, remaining feed blocker.** With the caller's valid
    `.ROBLOSECURITY` file, the launcher bridge now moves the shell off the
    landing page: the run shows the home top bar, the For-you tab and the home
    loading container. The discovery request is still rejected by
    `apis.roblox.com/discovery-api/omni-recommendation` with `500` and an empty
    body because the request carries `"sessionId": []`. The session calls
    observed during boot are the `SessionService` hierarchy
    (`level1`/`level2a`/`level2b`, Startup/Home/HomePage); the app asks
    `GetSessionID("level2a")` and `GetSessionID("level2b")` but the host's
    session service currently returns the same root id for every structural
    name. The next engine-side gap is therefore the native per-structural
    session-id mapping (and its session objects on the wire), not the CSRF
    exchange, the credential attachment or the launcher entry. The rest of the
    authenticated feed, charts, details and Play handoff are unreachable until
    that mapping is reproduced.

Confidence: High for items 1–5 (captured GUI tree, request log, message-bus
trace); item 6 is untested on the current shell. Item 11 is inferred from the
bundled module's exports and the official startup log, not from a captured
native call. Item 12's entry names and argument shape are observed in the
pinned chunk; the launch call is reproduced, not decompiled. Item 13 is
observed from an authenticated `player app --headless --frames 600` run with
the caller's credential.
