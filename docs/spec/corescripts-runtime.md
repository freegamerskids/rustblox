# In-experience CoreScripts runtime

Status: behavioural spec for the client's in-experience core scripts: the
engine-side boot, the containers and services they use, the identities they
run with, and the engine APIs they require. It is written from the official
client's observable behaviour and from the allowed reference material; it
contains no Roblox Lua sources, no decompiled output and no assets.

## 1. Scope

This spec covers:

- the `InExperience` `DataModelPatch`, its `CoreScripts` and
  `DataModelInstances` trees, and how the engine applies them;
- the engine-started entry points: `StarterScript`, `ServerStarterScript`,
  `LoadingScript`, `Connection`, `CEVStarterScript`,
  `CaptureModeModuleStarterScript`, `InterstitialAdStarterScript` and the
  Studio-only variants;
- the containers and services each entry point sees, and the parent used for
  the scripts it starts;
- security identities and capabilities, including the `CoreScript` class and
  `ScriptContext:AddCoreScriptLocal`;
- the ordered boot sequence of the client and server core UI;
- the separate DataModels used for cross-experience voice, capture mode and
  interstitial ads;
- the flag APIs the scripts use and where their values come from;
- the default `PlayerScripts` installation, which is adjacent to but not part
  of the core scripts;
- desktop/mobile differences;
- the internal and `RobloxScriptSecurity` API inventory, cross-referenced with
  `crates/rbx-reflection`, and the prioritised engine gaps.

Out of scope:

- the app shell before joining (`docs/spec/luaapp.md`);
- the public core UI contract and rustblox's fallback modules
  (`docs/spec/coregui.md`);
- the public script API contract and its reflected fallback
  (`docs/spec/script-api.md`, `docs/spec/script-host.md`);
- rendering, physics, audio and input subsystem behaviour, except where a
  core script's observable boot depends on them;
- any UI visual design.

## 2. Sources and confidence

| Key | Source | Version | Used for |
|:---:|:-------|:--------|:---------|
| B1 | `RobloxPlayer` Mach-O x86_64 player, `strings -a -t x` | 0.750.0.7502041 | engine names, core-script paths, patcher messages, flag APIs. Offsets are file offsets. |
| B2 | `libroblox.so` from Sober's `split_config.x86_64.apk` | 2.748.0.1527 | Android-side entry points, flag and settings paths |
| L1 | Sober log `2026-12-11_16-10-20.log` | Android 2.748.0.1527 | app boot, InExperience patch prefetch, core UI startup |
| L2 | Sober log `2026-10-30_10-16-55.log` | Android, earlier build | join sequence and core-script `submitStartGameTask` |
| L3 | Sober log `2026-10-30_23-16-07.log` | Android, earlier build | app/game stage transitions, capture-mode DataModel teardown |
| P1 | InExperience patch `DataModelPatch_80471914653504_18330`, read with `rbx-formats` | OTA 18330, max app version 748 | complete patch tree and module names |
| P2 | UniversalApp patch `DataModelPatch_118593852151835_18434`, same method | OTA 18434 | app-side containers for comparison |
| T1 | Tracker `Full-API-Dump.json` at `4b5c98b994505976bace94f57b458306d223e7f2` | 0.750.0.7502041 | classes, members, security labels, signatures |
| T2 | Tracker `FVariables.txt` at the same commit | 0.750.0.7502041 | flag families and names |
| T3 | Tracker `DeepStrings.txt` at the same commit | 0.750.0.7502041 | cross-check of engine names |
| T4 | Tracker `scripts/CoreScripts` at the same commit | 0.750.0.7502041 | which engine APIs the core scripts call; no source is copied |
| S1 | Sober `appData/ClientSettings/IxpSettings.json` | local user data | IXP layer and flag-value records |
| R1 | `docs/spec/script-host.md`, `docs/spec/script-api.md`, `docs/spec/reflection.md` | repository | script lifecycle, reflected-member fallback, security labels |
| R2 | `docs/spec/coregui.md`, `docs/spec/client-app.md` | repository | the fallback core UI and the `PlayerModule` contract |
| R3 | `crates/rbx-reflection`, `crates/rbx-script`, `crates/player` | repository | metadata coverage and current host state |

Confidence labels:

- **Observed**: a log line, a binary string or an instance read from the patch
  says this.
- **High**: observed, plus an API-dump fact or a second independent source.
- **Medium**: one observation plus a plausible reading; platform- or
  version-specific.
- **Inference**: derived from names and structure.

The Sober patches are 748-era OTA data while the pinned target is 750.0.
Entry points, containers and API names are stable across the two (they are
present in the 750 binaries), but exact module sets and asset versions are
build-specific; version-sensitive claims are Medium.

## 3. Patch and container layout

### 3.1 The InExperience patch

The patch is a signed binary `rbxm` served as a `DataModelPatch` asset and
referenced as `rbxasset://models/InExperience/InExperience.rbxm`
(B1:0x6a4af8d, B2:0x2b05e4). The log names its OTA config
`_InExperiencePatch` and its asset id 80471914653504 (L1:277-324).

The patch root is a `Folder` named `PatchRoot` with two required children.
Reading P1 gives this tree (classes only); every row is Observed from P1
unless marked otherwise.

| Path | Kind | Notes |
|:-----|:-----|:------|
| `PatchRoot/CoreScripts` | `Folder` | 86 direct children; the script source root |
| `PatchRoot/CoreScripts/StarterScript`, `ServerStarterScript`, `CEVStarterScript`, `CaptureModeModuleStarterScript`, `InterstitialAdStarterScript`, `LoadingScript`, `Connection` | `ModuleScript` each | the root-level entry modules |
| `PatchRoot/CoreScripts/CoreScriptLocalization`, `CoreScriptLocalizationTrimmed` | `LocalizationTable` each | core localization tables |
| `PatchRoot/CoreScripts/Assets` | `StringValue` | JSON asset-id map consumed by the patcher |
| `PatchRoot/CoreScripts/CoreScripts/*` | `ModuleScript` each | client-side core modules (56 entries at P1) |
| `PatchRoot/CoreScripts/ServerCoreScripts/*` | `ModuleScript` each | server-side core modules (20 entries at P1) |
| `PatchRoot/DataModelInstances` | `Folder` | the template of DataModel instances |
| `PatchRoot/DataModelInstances/CoreGui/RobloxGui` | `Folder` | contains `Modules` |
| `PatchRoot/DataModelInstances/CoreGui/RobloxGui/Modules` | `Folder` | 81 modules: `Common`, `Flags`, `Settings`, `Server`, `Captures`, `VR`, `PlayerList`, `EmotesMenu`, ... |
| `PatchRoot/DataModelInstances/CorePackages` | `Folder` | contains `Packages` and `Workspace` |
| `PatchRoot/DataModelInstances/CorePackages/Packages` | `Folder` | 78 `ModuleScript`s (Roact, UIBlox, React, Scheduler, ...) |
| `PatchRoot/DataModelInstances/CorePackages/Workspace/Packages` | `Folder` | 200 application modules used by `StarterScript` and the UI |
| `PatchRoot/DataModelInstances/CorePackages/Packages/_Index` | `Folder` | 131 entries (package index/aliases) |

The `PatchRoot/DataModelInstances` tree is a template, not a live part of the
DataModel: the engine copies each named child into the corresponding service
(see 3.2). Confidence: Observed for the tree; High for the copy rule from the
patcher strings (`Unknown child`, `Missing core script`, `RobloxGui`,
`Modules`, `Common` at B1:0x6a4a2d7-0x6a4a2f8).

**Medium:** the exact `CorePackages` split differs between P1 and P2. Both
patches have `Packages` with 78 modules; P1 additionally exposes
`Workspace/Packages` for the in-experience application, while P2 puts the app
bundle under `LuauForgeChunks` (`bundled`, `deferred`). A host must apply the
tree it is given rather than hard-code one layout.

### 3.2 Applying the patch

The patcher is the engine component that loads, verifies and applies
`DataModelPatch` assets. Observed behaviour:

| Step | Behaviour | Confidence | Evidence |
|:-----|:----------|:-----------|:---------|
| Config | each patch has an OTA config (`_UniversalAppPatch`, `_InExperiencePatch`, `_CrossExpVoiceDataModelPatch`, `_PlaybackAppPatch`, `_DataModelPatch`) with asset id, version, `maxAppVersion`, local asset URI, assets manifest and optional post-TTI content | Observed | B1:0x6a46a79-0x6a49f93; L1:104-130 |
| Deserialize + verify | the `rbxm` is deserialized and verified with blake3 (and blake2b for older content); signatures and revoked keys are checked | Observed | L1:130; B1:0x6a49824, 0x6a4986b |
| Validate | `NoCoreScripts`, `NoDataModelInstances`, `MissingCoreScript`, `UnknownDataModelChild`, `CoreScripts/Assets is not a json object` are reject reasons | Observed | B1:0x6a46c88-0x6a46cbd, 0x6a49aa9-0x6a49b09 |
| Apply | `DataModelInstances` children are cloned into the destination DataModel by name; the `CoreScripts` folder becomes the script source root; `CoreScripts/CoreScriptLocalization` is attached to `LocalizationService` | High | B1:0x6a4a23a-0x6a4a2b4, 0x69ee7e8-0x69ee889 |
| Post-TTI | a second, smaller patch can be applied later; triggers are `device_init`, `post_ixp`, `post_tti` and `at_join`; it publishes `gameLoadedSignal` and `luaAppInteractiveSignal` on the message bus | Observed | B1:0x6a4a15e-0x6a4a17c, 0x6a4ac45-0x6a4ad34 |
| Post-TTI specials | `LuauForgeChunks` children are merged and `RobloxGui/Modules/Common` is handled specially; a non-core-script patch may not carry `CoreScripts/Assets` | Observed | B1:0x6a4a2e6-0x6a4abf8, 0x6a49ac8 |

**Inference (High):** applying the patch to a DataModel is what makes
`CoreGui.RobloxGui`, `CorePackages` and the core script source exist in that
DataModel. The app DataModel and the game DataModel each apply their own patch,
so their `CoreGui`/`CorePackages` trees are distinct instances.

### 3.3 `ScriptContext:AddCoreScriptLocal`

`ScriptContext:AddCoreScriptLocal(name, parent)` is the only loader the core
scripts use for their own children. Signature and security from T1:

```text
ScriptContext:AddCoreScriptLocal(name: string, parent: Instance) -> ()
security: RobloxScriptSecurity
```

Observed semantics:

| Property | Value | Confidence | Evidence |
|:---------|:------|:-----------|:---------|
| `name` is a path relative to the patch `CoreScripts` root | `"CoreScripts/CoreScriptErrorReporter"`, `"ServerCoreScripts/OpenCloud/OpenCloudV2"` | High | T4; P1 tree |
| the second argument becomes the new script's parent | `RobloxGui` for UI modules; `script.Parent` for non-UI modules | High | T4 |
| the script is an engine-owned core script, not a place `LocalScript` | it can call `RobloxScriptSecurity` members | High | T1; T4 |
| loading is synchronous enough for the caller to continue immediately | the error reporter is started before the next require | Medium | T4: `StarterScript` adds it before `require(CorePackages...)`; `CEVStarterScript` adds it before waiting |
| a missing source is reported and skipped | patcher message `Missing core script {}, hidden {}` | Observed | B1:0x6a4a23a |

The call appears 74 times across the 72 client/server modules and starter
scripts fetched for this spec (T4). It is the core-script equivalent of
`Instance.new("LocalScript")` plus a source assignment, with core identity and
a patch-relative source name.

## 4. DataModels used by the in-experience runtime

| DataModel | Origin | Network state | Entry points | Confidence | Evidence |
|:----------|:-------|:--------------|:-------------|:-----------|:---------|
| Game client | the experience's place, replicated from the server | play client (`isPlayClient=1`) | `StarterScript`, `LoadingScript`, `Connection`, `StarterPlayerScripts` | Observed | L2:263; T4 |
| Game server | the experience's place on the server | server (`isServer=1`) | `ServerStarterScript` | High | T4; B1:0x6c6c8f2 |
| Cross-experience voice background | a background DataModel created by the voice controller | client, background | `CEVStarterScript` | High | T4: `CEVStarterScript` waits for `Players.LocalPlayer`; B1:0x6cfe6ec `Background DataModel not available`, 0x6cfea5e `LocalPlayer took too long to load in background DM` |
| Capture mode | a capture-mode DataModel created by the experience controller | client, capture | `CaptureModeModuleStarterScript` | High | B1:0x6d0a254-0x6d0a5ef (enter/exit/destroy capture-mode DM); P1 |
| Interstitial ad | an ad DataModel created by the interstitial ad controller | local | `InterstitialAdStarterScript` | Observed | T4 file header; B1:0x6d054ce-0x6d0575c |
| App shell | `Mobile.rbxl` + UniversalApp patch | local, non-networked | `LuaAppStarterScript` | Observed | `docs/spec/luaapp.md` |

**High:** the capture-mode, voice and ad DataModels are separate even though
they run core scripts. Each has its own `CoreGui`/`CorePackages` copy from the
same patch, and its own starter script; none shares `Players.LocalPlayer`'s
script state with the game DataModel.

### 4.1 Cross-experience voice

`CEVStarterScript` is started in a background DataModel. The observed script
behaviour (T4; confidence High for the script facts, Observed for the engine
controller messages):

1. requires `CorePackages.Workspace.Packages.CrossExperience` and its analytics;
2. adds `CoreScripts/CrossExperienceVoiceErrorReporter` under `RobloxGui`;
3. waits for `Players.LocalPlayer` unless
   `FStringTimeoutLoadingLocalPlayerInBackgroundDM` selects the timeout path;
4. if `game:GetEngineFeature("VoiceChatSupported")`, adds
   `CoreScripts/CrossExperienceVoiceDefaultChannel` under `RobloxGui`;
5. logs analytics events around each step.

The engine's messages confirm the background-DM failure modes (`Background
DataModel not available`, `Background DataModel dropped the request`,
`Local Player took too long to load in the background DM`; B1:0x6cfe6ec,
0x6cfe70f, 0x6cfea5e).

### 4.2 Capture mode

`CaptureModeModuleStarterScript` runs in a capture-mode DataModel. The observed
script behaviour (T4; confidence High for the script facts, Observed for the
controller messages):

1. requires `CoreGui` and `CorePackages`, initialises `UIBlox` with
   `CoreScriptsInitializer.UIBloxInGameConfig`;
2. defines local flags and, if instance-selection is active, requires the
   instance-selection protocol;
3. resolves the capture-mode exit message id through
   `MessageBusService:GetMessageId("CaptureMode", "sceneSelectionExitReason")`;
4. connects `GuiService.NativeClose` to finish the selection or publish the
   exit reason and call `ExperienceStateCaptureService:ToggleCaptureMode`;
5. waits for `SafetyService`, then mounts one of: instance selection,
   in-game asset reporting (`SafetyService.IsCaptureModeForReport`), or the
   feedback module.

The engine enters and leaves the mode through
`UgcExperienceController: switchToExperienceStateCaptureMode` and destroys the
DataModel with `destroyCaptureModeDataModelIfExists` (B1:0x6d0a254-0x6d0a5ef).

### 4.3 Interstitial ads

`InterstitialAdStarterScript` runs in the ad DataModel that
`InterstitialAdExperienceController` creates while a game joins behind it.
The observed script behaviour (T4; confidence High for the script facts,
Observed for the controller messages):

1. requires `CorePackages` and `UIBlox`, and initialises UIBlox before
   requiring the player module;
2. requires `CorePackages.Workspace.Packages.InterstitialAdPlayer`;
3. receives engine-supplied varargs: an ad config, `userId`, a `finished`
   `BindableEvent`, a `visibilityChanged` event, an `experience` value and an
   optional `screenOrientationRequested` event;
4. mounts the player with an engine host; it does not unmount because the
   engine tears the DataModel down after `finished`.

The controller logs `ad DataModel created`, `ad started`, `ad finished` and
the failure paths (B1:0x6d05625, 0x6d0575c, 0x6d05813). Any script error in
this DataModel ends the ad as `Failed` (T4 file comment; B1:0x6d0597a
`script error`).

## 5. Boot sequence

### 5.0 Entry points and containers

All engine-started core entry points are `ModuleScript`s in the patch. The
engine starts them as core scripts; they are not children of `PlayerScripts`
or `StarterPlayerScripts`. `PlayerScriptsLoader` is the exception: it is an
ordinary `LocalScript` copied into `Player.PlayerScripts`.

| Entry point | DataModel | Runs as | Children/UI parent | Confidence | Evidence |
|:------------|:----------|:--------|:-------------------|:-----------|:---------|
| `StarterScript` | game client | engine core script | child core scripts under `RobloxGui` or `script.Parent` | High | P1; T4; B1:0x6c6c906 |
| `ServerStarterScript` | game server | engine core script | child core scripts under `script.Parent`; reads `CoreGui.RobloxGui.Modules.Server` | High | P1; T4; B1:0x6c6c8f2 |
| `LoadingScript` | game client | engine core script | loading UI through `CorePackages.Workspace.Packages.ExperienceLoadingScript` | High | P1; T4 |
| `Connection` | game client | engine core script | connection-error UI driven by `GuiService.ErrorMessageChanged` | Medium | P1; T4 |
| `CEVStarterScript` | voice background | engine core script | children under `RobloxGui` | High | P1; T4; B1:0x6cfed7d |
| `CaptureModeModuleStarterScript` | capture mode | engine core script | mounts `RobloxGui.Modules.Feedback` or asset-reporting UI | High | P1; T4; B1:0x698d070 |
| `InterstitialAdStarterScript` | interstitial ad | engine core script with varargs | mounts `InterstitialAdPlayer`; no child script parent | High | P1; T4; B1:0x6d0595e |
| `LuaAppStarterScript` | app | engine core script | `CoreGui.LuaAppScreenGui` | Medium | P2; B1:0x6cf9adc; `docs/spec/luaapp.md` |
| `PlayerScriptsLoader` | game client | ordinary `LocalScript` under `Player.PlayerScripts` | its own `PlayerScripts` children | High | B1:0x6cce187; R2 |
| `Studio-StarterScript`, `StudioInterstitialAdStarterScript` | Studio | Studio-only variants | not a player entry point | High | T4 file list |

The "AppStarterScript" name sometimes used for the app entry does not occur in
the pinned binaries; the app entry is `LuaAppStarterScript` with the
`initializeWithAppStarter` engine path (B1:0x6cf9adc, 0x6a3ca6a).

### 5.1 Engine side

The engine sequence for an experience is (steps 1-2 Observed from L2/L1 and
the patch logs; steps 3-6 High from the patcher strings and T4):

1. the game DataModel is created for the join (`UgcExperienceController: join:
   initialized dm`, L2:146) and becomes the surface (`replaceDataModel`,
   L2:147);
2. the `_InExperiencePatch` config is loaded and the patch is applied, either
   from the on-disk/cached patch or from a deferred download (B1:0x6a47dbb-
   0x6a48740; L1:277-324);
3. the core script source root and `DataModelInstances` are installed;
4. the engine starts the client core scripts: `LoadingScript` for the loading
   screen, `Connection` for connection-error prompts, and `StarterScript` for
   the in-experience UI. The relative order of these three is not directly
   logged; see the open questions;
5. `StarterScript` starts its children with `AddCoreScriptLocal`, waiting for
   `Players.LocalPlayer` before the UI phase;
6. on the server, `ServerStarterScript` waits for `RunService:IsRunning()`
   and starts the server children.

`submitStartGameTask: scrips are loaded` (L2:156) marks the point where the
core-script side is considered ready for the network join step.

### 5.2 Client `StarterScript` phases

`StarterScript` is a `ModuleScript` in the patch root and runs in the game
DataModel's core-script context. Its body has a deliberate order; the phases
below follow the module's own sequence (T4). This is not a copy of the code;
it records which subsystem is started when.

| Phase | Starts | Confidence |
|:------|:-------|:-----------|
| A. Context | resolves `CorePackages`, `ScriptContext`, `UserInputService`, `GuiService`, `VRService`, `Players`, `RunService`; waits for `CoreGui.RobloxGui` and its `Modules` | High |
| B. Error reporter | `AddCoreScriptLocal("CoreScripts/CoreScriptErrorReporter", RobloxGui)` before any other require | High |
| C. Shared libraries | requires `CorePackages.Packages.Roact`, `Scheduler`, `UIBlox`, `InGameMenuDependencies`; initialises UIBlox; initialises `ExperimentCacheManager`; optional HttpStore, React scheduler flags, SDUI | High |
| D. LocalPlayer gate | waits until `Players.LocalPlayer` exists | High |
| E. Early optional core scripts | `DefaultListenerLocation` (engine feature), `AppChatMain`, `FriendsCallingMain`, cross-experience voice IXP, sessionization | High |
| F. Shell modules | channel-update prompt, Chrome configuration, SelfieView, TopBar, cloud-play overlay, side sheet, What's New, build-experience chat sheet, topbar overlay, watermark, intervention app | High |
| G. Chat and prompts | `MainBotChatScript2`, `ProximityPrompt`, `ScreenTimeInGame`, performance stats, `PlayerRagdoll`, `ChatSelector`, `PlayerListManager`, `PlayerBillboards` | High |
| H. Commerce and social | purchase prompt, publish-asset prompt, experience events, player feedback, bug-report policy watcher, groups, selfie consent/QR, block/friend prompts, avatar context menu | High |
| I. Player UI | `Backpack`, keyboard navigation, emotes menu, captures, avatar-editor prompts, virtual cursor, vehicle HUD, invite-to-game prompt, touch context actions (touch only), `InspectAndBuy`, VR modules, network pause | High |
| J. Diagnostics and input | gameplay-pop overlay, screenshot HUD, microphone logging, voice default channel, IXP wrapper initialisation, experience chat, chat emote usage, toast GUI | High |
| K. Misc scripts | facial animation streaming, avatar mood, portal teleport GUI, ad modules, voice attention, sound telemetry, sound manager, social-context toast, spawn-effect tooltip, game-invite modal, experience notifications | High |
| L. Commerce/UI tail | achievements, player view, camera-access analytics, bulk purchase, transfer app, audio focus, cancel subscription, commerce purchase, system scrim, core-GUI analytics, share sheet, details prompt, challenge interceptor, perf trackers, memory scope | High |

Ordering rules that matter to a host:

- `CoreScriptErrorReporter` is first so that errors in the remaining requires
  are reported. **High.**
- UIBlox and the shared CorePackages are initialised before any UI module.
  **High.**
- The local-player gate is before the first core UI mount. **High.**
- TopBar and the shell modules start before backpack/chat/captures; the
  module order in phase F precedes phase I. **High** for the module sequence;
  coroutine-wrapped `safeRequire` calls may interleave in practice.
- A module started through the safe-require helper (phases E-L) that fails is
  reported as `Failure to Start CoreScript module <name>` and does not abort
  the starter; the module is skipped. **High** (T4's helper). Modules started
  through `AddCoreScriptLocal` have their own engine error path.
- Missing `CoreGui.RobloxGui`, `CorePackages.Packages` or `UIBlox` is fatal to
  the starter; it waits or errors rather than skipping. **High.**

### 5.3 Server `ServerStarterScript`

`ServerStarterScript` is the server-core-script entry. Its observed order
(T4; confidence High for the whole sequence):

1. waits until `RunService:IsRunning()` (so Studio edit mode does not start
   server core scripts);
2. resolves `RbxAnalyticsService`, `CorePackages`, `RobloxReplicatedStorage`,
   `ScriptContext`, `CoreGui`; waits for `CoreGui.RobloxGui` with an infinite
   timeout and asserts it exists;
3. requires server-side helpers from `RobloxGui.Modules.Server`
   (`ServerUtil`, `getServerArchitectureSuffix`);
4. installs the remote allow list;
5. starts the server core scripts in order: OpenCloud v2, the OpenCloud client
   library, `ServerInGameMenu`, `ServerSocialScript`, optional
   `EmoteSkinningDisable`, platform leaderboard (or dev mock),
   `ServerLeaderstats`, `PlayerRagdollRigCreator`, optional
   `ServerBulkPurchaseEvent`, `ServerDialog`, optional rewarded video server,
   `ServerBuildExperiencePlaytestTeleport`, optional `ServerVIPServerTeleport`,
   optional `ServerRoCaptchaHandler`, `PlayerViewCapability`, optional
   `VoiceDefault`, optional `ReferredByPlayerRemoteEvent`;
6. creates `GetServerVersion` (and, when flagged, `GetServerChannel`)
   `RemoteFunction`s under `RobloxReplicatedStorage`;
7. installs chat: legacy `ClientChat`/`ServerChat` when `Chat.LoadDefaultChat`
   and `TextChatService.ChatVersion == LegacyChatService`, otherwise the
   `ExpChatServer` app (with a migration listener when the chat service is
   auto-migrated);
8. installs the free camera, server sound dispatcher and UGC validation;
9. reports a chat-version analytics counter on non-Studio servers;
10. starts the optional versioned-flag test, the playtest teleport, the VIP
    server teleport, the RoCaptcha handler and the VR avatar-gesture server.

The server-side modules are parented to `script.Parent` (the server
core-script container), not to `RobloxGui`.

**Observed cross-DataModel dependency:** the client's `SettingsHub` logs
`GetServerChannelRemote not available` (L3, several sessions) when the
optional `GetServerChannel` remote has not been created. This is a direct
client-to-server core-script contract through `RobloxReplicatedStorage`.

### 5.4 `LoadingScript` and `Connection`

Both are core scripts that run outside `StarterScript`'s child list.

- `LoadingScript` resolves `CoreGui.RobloxGui.Modules`, reads the place id
  from `game.PlaceId` or a vararg, and starts
  `CorePackages.Workspace.Packages.ExperienceLoadingScript.loadingScript` in a
  coroutine with a target refresh rate of 72. It is the pre-UI loading screen.
  **High** (T4).
- `Connection` renders connection errors and reconnect prompts. It binds
  `GuiService.ErrorMessageChanged`, uses
  `settings():GetFFlag("ReconnectDisabled")` and `RunService:SetRobloxGuiFocused`
  to manage focus, and hides other `CoreGui` screen GuIs when CoreGui render
  overflow is signalled. **High** (T4).

The engine starts both as core scripts in the game DataModel; their relative
order with `StarterScript` is not observable from logs.

### 5.5 Default `PlayerScripts`

The default player scripts are separate from the core scripts but start in
the same experience boot.

| Fact | Confidence | Evidence |
|:-----|:-----------|:---------|
| the source directory is `rbxasset://scripts/PlayerScripts` | Observed | B1:0x6cce0aa |
| it contains `CameraScript`, `ControlScript` and `PlayerScriptsLoader` | Observed | B1:0x6cce16c-0x6cce187 |
| the engine installs a default set when `StarterPlayerScripts` has none | High | B1:0x6cce071 `InstallDefaultScripts`; T4's player-script flags |
| a place-supplied `PlayerModule` plus `PlayerScriptsLoader` wins | High | R2 (`client-app.md`) |
| the install is gated by `StarterPlayer.CreateDefaultPlayerModule` and the per-player `PlayerModule` presence | High | B1:0x6a1c0e0, 0x6cce187; R2 |
| a player-hosted server does not get default player scripts | Observed | B1:0x6ccdff9 `Default PlayerScripts are not available on a player-hosted server; the place must provide its own` |
| the scripts are ordinary `LocalScript`s with local-user identity, not core scripts | High | class and container rules; T4 |

Flags observed around this path: `LoadPlayerScriptsASAP` (B1:0x6ccdebd),
`PlayerScripts2IAS` (0x6ccde90), `PlayerScriptStatusProperty` (0x6ccdea2),
`PlayerScriptsUseInputActionSystem` (0x6ccded3).

## 6. Security identities and capabilities

### 6.1 Labels and identities

The reflection dump uses security labels rather than numeric identities. The
labels relevant here (T1, R1):

| Label | Meaning in practice |
|:------|:--------------------|
| `None` | any script |
| `LocalUserSecurity` | local-user scripts (the official client's local user) |
| `RobloxScriptSecurity` | Roblox's own core scripts and app shell |
| `PluginSecurity` | Studio plugins |
| `RobloxSecurity` / `RobloxEngineSecurity` | engine-internal, not script-reachable |
| `NotAccessibleSecurity` | not reachable |

The engine also has a numeric script identity (observed only as the
`Current identity is %d` debug string, B1:0x6a5b1bc) and a
`SecurityCapability` enum with named capabilities. The exact numeric
identity-to-capability mapping is not observable from logs; the tables below
therefore use the labels and the API access they imply, not numbers.

| Runner | Identity label | Can reach | Confidence | Evidence |
|:-------|:---------------|:----------|:-----------|:---------|
| App shell (`LuaAppStarterScript`, app bundle) | `RobloxScriptSecurity` | `DefineFastFlag`, `GetEngineFeature`, `AppStorageService`, `HttpRbxApiService`, `CoreGui` | High | T4/T1; app code uses these APIs |
| Client core scripts (`StarterScript` and its children) | `RobloxScriptSecurity` | `AddCoreScriptLocal`, `CoreGui`, `CorePackages`, `MessageBusService`, `SafetyService`, `Instance:GetDebugId`, `RunService` internals | High | T1; T4 |
| Server core scripts (`ServerStarterScript` and children) | `RobloxScriptSecurity` on the server DataModel | `CoreGui`, `AddCoreScriptLocal`, `RobloxReplicatedStorage` remote creation | High | T4; T1 |
| Voice/capture/ad starters | `RobloxScriptSecurity` | same core surface plus their own services | High | T4; T1 |
| Place `LocalScript` | ordinary local-user script | public API only; no `RobloxScriptSecurity` or `LocalUserSecurity` members | High | T1; `docs/spec/script-api.md` |
| Place server `Script` | game-script identity | public server API only | High | T1 |
| Modules under `CorePackages` | inherits the requiring script's identity | whatever the caller can reach | Medium | `require` runs in the caller's context (R1); no separate identity is observed |

**Inference (Medium):** core scripts run with the maximum client identity,
which is why they can call both `RobloxScriptSecurity` (2,007 callable members
in T1) and `LocalUserSecurity` (100 callable members) without elevating. A
host must model this as an identity level with capabilities, not as a boolean
"is core" check, because the app DM and the game DM both need it while place
scripts in either must not.

### 6.2 The `CoreScript` class

T1 declares `CoreScript` as a `BaseScript` subclass with tags
`NotCreatable, NotReplicated` (no public constructor). `AddCoreScriptLocal`
creates scripts of this engine-owned kind (or an equivalent internal
`LocalScript` with core identity); scripts cannot create one with
`Instance.new`. Confidence: High for the class tags; Medium for which exact
class `AddCoreScriptLocal` instantiates.

`ScriptContext` also exposes `CompressLuaApp` and `ScriptsDisabled`, both
`RobloxScriptSecurity` (T1), and `CoreScriptSyncService:GetScriptFilePath`
returns the source file path for a core script. These are engine-side
bookkeeping APIs, not general script APIs.

### 6.3 Capabilities vocabulary

`SecurityCapability` (T1) contains the named capabilities a script can hold.
The ones that match the observed core-script access are: `RobloxScript`,
`LocalUser`, `RunClientScript`, `RunServerScript`, `ScriptGlobals`,
`CreateInstances`, `Basic`, `UI`, `Input`, `Players`, `Network`,
`AssetRequire`, `LoadString`, `Chat`, `Animation`, `Avatar`, `Environment`,
`Audio`, `Physics`, `DataStore`, `RemoteEvent`, `Teleport`, `Groups`,
`Monetization`, `Social`, `Capture`, `SensitiveInput`.

The exact set granted to a core script is not observable. Use this table as
the capability vocabulary; the access rules are the security labels on the
members a script actually calls.

## 7. Services and containers

| Instance | Class/tags | Populated by | Visible to | Confidence |
|:---------|:-----------|:-------------|:-----------|:-----------|
| `CoreGui` | `CoreGui` (Service, NotCreatable, NotReplicated) | engine, per DataModel that runs core scripts | core scripts; place scripts denied | High |
| `CoreGui.RobloxGui` | `Folder` | patch `DataModelInstances/CoreGui` | core scripts | Observed |
| `RobloxGui.Modules` | `Folder` | patch; 81 modules at P1 | core scripts | Observed |
| `RobloxGui.Modules.Common` | `Folder` | patch; shared flags/util modules | core scripts | Observed |
| `RobloxGui.Modules.Server` | `Folder` | patch; server helpers | server core scripts | Observed |
| `RobloxGui.Modules.Flags` | `Folder` | patch; 110 generated flag wrappers | core scripts | Observed |
| `CorePackages` | `CorePackages` (Service, NotCreatable, NotReplicated) | engine + patch `DataModelInstances/CorePackages` | core scripts | High |
| `CorePackages.Packages` | `Folder` of `ModuleScript`s | patch | core scripts | Observed |
| `CorePackages.Workspace.Packages` | `Folder` of application modules | patch | core scripts | Observed |
| `CorePackages.LuauForgeChunks` | `Folder` with `bundled` and `deferred` | patch (post-TTI for app) | core scripts | Observed |
| `RobloxReplicatedStorage` | `RobloxReplicatedStorage` (Service, NotReplicated, NotBrowsable) | engine; server core scripts add remotes | core scripts; place scripts can resolve the service | High |
| `CoreScriptSyncService` | `CoreScriptSyncService` (Service, NotReplicated) | engine | core scripts | High |
| `ScriptContext` | `ScriptContext` (Service, NotReplicated) | engine | all scripts | High |
| `LocalizationService` | `LocalizationService` (Service, NotReplicated) | engine; patch adds `CoreScriptLocalization`/`Trimmed` | all scripts | High |
| `Players`, `StarterGui`, `GuiService`, `RunService`, `UserInputService`, `ContextActionService`, `ContentProvider`, `SoundService`, `TextChatService`, `VoiceChatService`, `Chat`, `SocialService`, `PolicyService` | client services | engine | place and core scripts | High |
| `SafetyService`, `ExperienceStateCaptureService`, `MessageBusService`, `AppStorageService`, `IXPService`, `RbxAnalyticsService`, `TelemetryService`, `HttpRbxApiService` | client services | engine | core scripts | High |

Rules that follow:

- `CoreGui` is per DataModel. A server DataModel that runs core scripts has
  its own `CoreGui.RobloxGui.Modules.Server`; this is why `ServerStarterScript`
  can wait for it. A place script still cannot read `CoreGui`. Confidence:
  High for the server tree (T4); High for the place-script restriction (T1 and
  the existing fallback spec).
- `CorePackages` is the only supported way for core scripts to share Lua
  libraries. Its children are script sources, not ordinary user instances;
  a place script must not be able to enumerate or require them. Confidence:
  Medium (the service is public in T1, but the client's protection rules are
  not observable from a place script here).
- `RobloxReplicatedStorage` is the core-to-core remote channel: server core
  scripts create `RemoteFunction`s there and client core scripts consume them.
  Confidence: High (T4 and the `SettingsHub` warning).

## 8. Flags and settings

### 8.1 APIs used by core scripts

The core scripts use the same `DataModel` flag API as the app shell. The
short form (full signatures in `docs/spec/luaapp.md` section 7):

| API | Security | Used for | Observed call count in the fetched set |
|:----|:---------|:---------|---------------------------------------:|
| `DataModel:DefineFastFlag(name, default)` | `RobloxScriptSecurity` | Lua flag definitions with defaults | 82 |
| `DataModel:GetFastFlag(name)` | `LocalUserSecurity` | reads a Lua/C++ flag | 6 |
| `DataModel:DefineFastInt(name, default)` | `RobloxScriptSecurity` | integer flags | 35 |
| `DataModel:GetFastInt(name)` | `LocalUserSecurity` | reads an integer flag | 10 |
| `DataModel:DefineFastString(name, default)` | `RobloxScriptSecurity` | string flags (error reporter DSN/token, death type) | 3 |
| `DataModel:GetFastString(name)` | `LocalUserSecurity` | reads a string flag | 2 |
| `DataModel:GetEngineFeature(name)` | `LocalUserSecurity` | engine feature gates (`VoiceChatSupported`, `TouchScreenEnabled`, `ProximityPrompts`, ...) | many |
| `GlobalSettings:GetFFlag(name)` via `settings()` | `None` | connection flags (`ReconnectDisabled`) | 1 |
| `GlobalSettings:GetFVariable(name)` | `None` | string variables (`FriendRequestNotificationThrottle`) | 3 |

The fetched set is 6 starter/connection modules plus 72 `AddCoreScriptLocal`
targets (T4), so the counts are a lower bound, not a census.

Generated flag modules under `RobloxGui.Modules.Flags` and
`Modules/Common/Flags` encode the naming convention:

- `FFlag<Name>` / `FInt<Name>` / `FString<Name>` modules define and return a
  flag (`game:DefineFastFlag`/`DefineFastInt`/`DefineFastString`);
- `GetFFlag<Name>` modules return a function that reads an engine feature
  (`game:GetEngineFeature`) or a flag (`game:GetFastFlag`), depending on the
  feature;
- the `Common/Flags` variants are shared between client and server.

Confidence: High (T4 shows one module of each shape).

### 8.2 Value sources

The value sources are identical to the app shell's (client settings, flag
cache, IXP layers, local files, command line, platform manifest). The
core-script-specific observations are:

| Source | Core-script observation | Confidence |
|:-------|:------------------------|:-----------|
| Client settings application payload | `_UniversalAppPatch`/`_InExperiencePatch` configs and app settings are loaded before core scripts start (L1:104-130) | Observed |
| Flag cache | `flag_cache.dat` written after TTI (L1:189-198) | Observed |
| Android VersionB cache | `[FLog::NativeDM] ... getFlags: loaded from VersionB flag cache` (B2:0x32bdbe) | Observed |
| IXP layers | `IXPServiceWrapper:InitializeAsync(localPlayer.UserId, GetCoreScriptsLayers())` in `StarterScript` (T4); `IXPService` member surface in T1; S1 | High |
| Local IXP overrides | `ClientSettings/LocalLayerVariables.json` parser messages (B1:0x6c2351b) | Observed |
| Remote manifest | Sober applies platform app-settings before Roblox start (L1:29-30) | Observed (Sober-specific) |

The ClientSettings endpoint family and the shell's startup request list are in
`docs/spec/luaapp.md` section 7. The same settings service supplies the flags
the core scripts read; the core scripts do not fetch settings themselves.

## 9. Desktop versus mobile

CoreScripts are portable Lua; the platform differences are in the host and in
a few feature-gated modules.

| Aspect | Desktop (B1) | Mobile (B2, L1/L2) | Confidence |
|:-------|:-------------|:-------------------|:-----------|
| App/engine host | AppKit `MacLuaApp`, `ExternalIdentityService` desktop | JNI `nativeAppBridge*`, `AndroidGLView` | Observed |
| Core-script boot | same `StarterScript`/`ServerStarterScript` names (B1:0x6c6c906, 0x6c6c8f2) | same names (B2:0x24d699 region) | High |
| Touch controls | `ContextActionTouch` starts only when touch support is present (T4) | always on touch devices | High |
| Touch feature gate | `game:GetEngineFeature("TouchScreenEnabled")` then `UserInputService.TouchScreenEnabled`, else `TouchEnabled` (T4) | same script | High |
| Ads | `MacAdPlayer`/`WKWebView` ad path (B1:0x69b95xx) | `InterstitialAdStarterScript` in an ad DataModel (T4) | Medium |
| Capture mode | same `CaptureModeModuleStarterScript`; the UI differs by platform input | same starter | High |
| App retention on join | `KeepLuaAppViewOnDesktopGameJoin` (B1:0x6a3c73b) | `pauseLuaApp ... destroySurfaceView:true` (L1:437) | Medium / Observed |
| Default player scripts | desktop camera/control modules selected by the `PlayerModule` | touch camera/control modules selected the same way | High (R2) |
| Voice | cross-experience voice background DM (platform-neutral) | same | High |
| Studio variants | `Studio-StarterScript` and `StudioInterstitialAdStarterScript` exist in T4 but are not player entry points | not used | High (T4) |

## 10. Internal API inventory and engine gaps

### 10.1 What is "not in the public API dump"

The counts in this section are Observed from T1.

The pinned `Full-API-Dump.json` (T1) has 9,313 members on 975 classes and 670
enums. The public `API-Dump.json` at the same commit has 8,526 of those
members. Comparing class/kind/name:

| Category | Count | Examples |
|:---------|------:|:---------|
| Members only in the full dump | 787 | 482 properties, 277 events, 28 functions |
| Functions marked `RobloxScriptSecurity` | 1,583 | `ScriptContext:AddCoreScriptLocal`, `ScriptContext:CompressLuaApp`, `CoreScriptSyncService:GetScriptFilePath`, `MessageBusService:Publish`, `SafetyService:TakeScreenshot` |
| Events marked `RobloxScriptSecurity` | 417 | `CoreGui.UserGuiRenderingChanged`, `SafetyService.ScreenshotUploaded` |
| Properties with `RobloxScriptSecurity` read | 697 | `DataModel.IsSFFlagsLoaded`, `CoreGui.SelectionImageObject`, `ScriptContext.ScriptsDisabled` |
| Functions/events marked `LocalUserSecurity` | 86 | `DataModel:GetFastFlag`, `DataModel:GetEngineFeature`, `IXPService.*` |
| Properties with `RobloxSecurity` read | 319 | capture/inset internals |
| Classes only in the full dump | 5 | `AuroraScript`, `AuroraScriptService`, `AuroraService`, `InternalSyncItem`, `InternalSyncService` |

`crates/rbx-reflection` is generated from the full dump, so all of these names
and labels are present as metadata. A sampled check of 57 real members used by
this spec (`DataModel.DefineFastFlag`, `ScriptContext.AddCoreScriptLocal`,
`CoreGui.SelectionImageObject`, `RunService.SetRobloxGuiFocused`,
`MessageBusService.Publish`, `SafetyService.IsCaptureModeForReport`,
`ExperienceStateCaptureService.ToggleCaptureMode`,
`LocalStorageService.GetItem`, `IXPService.InitializeUserLayers`,
`GlobalSettings.GetFFlags`, and others) resolved through the class chain with
zero metadata gaps. The two names that do not resolve are not members:
`CorePackages.Packages` and `RobloxReplicatedStorage.GetServerVersion` are
child instances created by the patch/server scripts.

The gap is therefore not metadata; it is runtime:

- the host answers every reflected member regardless of `Security`, so a place
  script can currently call `DefineFastFlag` and receive the not-implemented
  error instead of a security error (`docs/spec/script-api.md` section 1, D6);
- none of the core-only members below has an implementation;
- the patch/loader/service-population layer does not exist.

### 10.2 APIs used by core scripts, with current state

Every row has metadata in `crates/rbx-reflection` (High, generated from T1);
the current-state column is Observed from this repository at the revision
reviewed.

| API family | Security | Used by | Current state | Priority |
|:-----------|:---------|:--------|:--------------|:---------|
| `ScriptContext:AddCoreScriptLocal` | RobloxScript | 74 call sites | implemented: registry lookup, core identity, parent argument, missing-path diagnostic | P0 |
| `DataModel:DefineFastFlag`/`GetFastFlag`/`DefineFastInt`/`GetFastInt`/`DefineFastString`/`GetFastString`/`GetEngineFeature` | RobloxScript/LocalUser | every starter and most modules | implemented: per-context store, engine overrides, features, diagnostics | P0 |
| `DataModel.IsSFFlagsLoaded` | RobloxScript | flag loading gate | implemented; local settings mark the store loaded | P0 |
| `CoreGui`/`RobloxGui`/`RobloxGui.Modules` | service + patch tree | every core script | implemented: Studio source tree and compiled supplement, protected subtree | P0 |
| `CorePackages` + patch children | service | every core script | implemented: `Packages`, `_Index` and `Workspace/Packages` from source or compiled modules | P0 |
| `LocalizationService` core tables | service | error UI and settings | implemented: core CSV tables, translator API, generated locale modules (see `docs/spec/localization.md`) | P1 |
| `RunService:SetRobloxGuiFocused`, `GetCoreScriptVersion`, `GetRobloxVersion`, `GetRobloxClientChannel`, `GetRobloxArchitecture`, `ClientGitHash` | RobloxScript | shell, connection UI | absent | P1 |
| `GuiService.NativeClose`, `CoreGuiRenderOverflowed`, `SetMenuIsOpen` | RobloxScript/None | capture mode, connection UI | partial: `SetMenuIsOpen`/`MenuIsOpen` and core GUI toggles; capture members missing | P1 |
| `MessageBusService:GetMessageId`/`Publish`/`Subscribe` | RobloxScript | capture mode, patcher signals | absent | P1 |
| `RobloxReplicatedStorage` remotes | service | server/client core scripts | service exists, no remotes created | P1 |
| `AppStorageService` (`LocalStorageService`) | RobloxScript | core scripts, shell | absent | P1 |
| `RbxAnalyticsService:ReportCounter`/`ReportStats`/`GetPlaySessionId` | RobloxScript | server and client core scripts | absent | P1 |
| `Instance:GetDebugId` | PluginSecurity | `SoundTelemetry` (7 calls) | absent | P1 |
| `HttpService:GetUserAgent` | RobloxScript | HTTP-using core modules | absent | P1 |
| `HttpRbxApiService:GetAsyncFullUrl`/`PostAsyncFullUrl` | RobloxScript | app/core networking | absent | P1 |
| `Players:GetPlayerByUserId`/`GetNameFromUserIdAsync`/`Player:IsFriendsWith`/`Player:GetRankInGroup` | public/LocalUser | social UI | partial (Players minimal) | P1 |
| `Animator:GetPlayingAnimationTracksCoreScript` | RobloxScript | animation UI | absent | P2 |
| `IXPService` surface | LocalUser | shell and core scripts | absent | P2 |
| `SafetyService`, `ExperienceStateCaptureService` | RobloxScript | capture mode | absent | P2 |
| `CoreScriptSyncService:GetScriptFilePath` | RobloxScript | error reporting/diagnostics | absent | P2 |
| `ScriptContext:CompressLuaApp` | RobloxScript | app compression | absent | P2 |

### 10.3 Prioritised gaps

The priority ordering is a project decision (Inference); each blocker and
current-state fact is High.

**P0: no Roblox core script can boot without these.**

1. **Patch loader and DataModel application.** Deserialize/verify the
   `DataModelPatch`, install `CoreScripts` as the source root, clone
   `DataModelInstances` into `CoreGui`/`CorePackages`, attach
   `CoreScriptLocalization`, and support the post-TTI trigger set.
2. **Core script execution and identity.** A `CoreScript`-kind script that runs
   patch modules with core identity, plus `ScriptContext:AddCoreScriptLocal`
   with patch-relative paths and an explicit parent. The current host starts
   ordinary `LocalScript`s from `rbx-coregui` and has no core identity.
3. **Flag API family.** Define/Get for flag, int and string; engine features;
   `IsSFFlagsLoaded`; the process-wide override table; the "referenced from
   Lua" diagnostic. Every starter begins with these calls.
4. **`CoreGui.RobloxGui` tree** on client and server, before the starter's
   `WaitForChild`. The current fallback tree has neither `RobloxGui` nor
   `Modules`.
5. **`CorePackages` service populated with the patch's `Packages`,
   `Workspace/Packages` and `LuauForgeChunks`, and `require` resolving modules
   from it.**
6. **`settings()`/`GlobalSettings` flags.** `GetFFlag` and `GetFVariable` are
   used by `Connection`; the current `settings()` table has only
   `GetService`.
7. **Security enforcement.** `RobloxScriptSecurity` and `LocalUserSecurity`
   members must reject place scripts and accept core scripts. Without this,
   hosting Roblox's scripts also exposes engine-only APIs to every place.

**P1: the core UI starts but its shared services are missing.**

1. `RunService` internals used by the shell and connection UI.
2. `GuiService` core events and menu state.
3. `RobloxReplicatedStorage` remote creation and client consumption
   (`GetServerVersion`, `GetServerChannel`).
4. `MessageBusService` for capture mode and post-TTI signals.
5. `AppStorageService` item/flush storage used by the shell and core scripts.
6. `Instance:GetDebugId` for telemetry (`SoundTelemetry`).
7. `RbxAnalyticsService` counters/stats/session id.
8. `LocalizationService` core localization tables and translators.
9. `HttpService:GetUserAgent` and `HttpRbxApiService` full-URL calls.
10. `Players`/`Player` social reads used by the player list and profile UI.
11. `Animator` core-only animation queries.

**P2: optional experiences and diagnostics.**

1. Capture-mode DataModel + `SafetyService`/`ExperienceStateCaptureService`.
2. Interstitial-ad DataModel host and vararg contract.
3. Cross-experience voice background DataModel.
4. `IXPService` layers and local override files.
5. `CoreScriptSyncService:GetScriptFilePath`.
6. `ScriptContext:CompressLuaApp`/`LuaAppCompression`.
7. Studio-only starter variants.
8. Memory-pressure LuaApp teardown and desktop retention.

## 11. Test vectors

These use synthetic patches and modules; no Roblox files are needed.

1. **Patch application.** Build a `PatchRoot` with `CoreScripts/StarterScript`
   (a ModuleScript whose body marks execution) and
   `DataModelInstances/CorePackages/Packages/Roact` (returns `{}`). Apply it
   to an empty game DataModel. Assert the marker runs, `CorePackages.Packages`
   is the patch child, and `CoreGui.RobloxGui.Modules` exists. Remove
   `DataModelInstances` and assert the `NoDataModelInstances` error path.
2. **`AddCoreScriptLocal` resolution.** Give the patch
   `CoreScripts/CoreScripts/ErrorReporter` and
   `CoreScripts/ServerCoreScripts/ServerThing`. Call
   `AddCoreScriptLocal("CoreScripts/ErrorReporter", RobloxGui)` and
   `AddCoreScriptLocal("ServerCoreScripts/ServerThing", script.Parent)`.
   Assert each new script is parented to the requested parent, has core
   identity, and runs once. Call with a missing path; assert the "Missing core
   script" diagnostic and no throw.
3. **Starter order.** Use marker modules for ErrorReporter, UIBlox,
   `Players.LocalPlayer` observation, TopBar and Backpack. Assert the order:
   ErrorReporter, UIBlox init, local-player gate, TopBar, Backpack. Assert a
   failing Backpack module logs the safe-require warning and the later modules
   still run.
4. **Flag APIs.** `DefineFastFlag("A", false)` then `GetFastFlag("A")` with an
   engine override `A=true` returns true; `DefineFastInt`/`GetFastInt` and
   `DefineFastString`/`GetFastString` round-trip; `GetEngineFeature("A")` is
   false when only the Lua flag is defined; `GetFastFlag("Undefined")`
   produces the "referenced from Lua" diagnostic.
5. **Security.** A place `LocalScript` calling `DefineFastFlag`,
   `AddCoreScriptLocal` or `Instance:GetDebugId` raises a security error and
   changes nothing. A core script calling the same succeeds.
6. **Server boot.** Run `ServerStarterScript` against a synthetic server
   DataModel with `RobloxGui.Modules.Server` stubs. Assert `CoreGui.RobloxGui`
   is required, `GetServerVersion` exists under
   `RobloxReplicatedStorage`, `GetServerChannel` exists only with the flag,
   and the script waits while `RunService:IsRunning()` is false.
7. **Default PlayerScripts.** With no `PlayerModule` in
   `StarterPlayerScripts` and `CreateDefaultPlayerModule = true`, assert
   `PlayerScriptsLoader` and `PlayerModule` appear in `Player.PlayerScripts`.
   With the property false, assert neither appears. With an existing pair,
   assert the place pair is used unchanged.
8. **Capture DataModel.** Toggle capture mode. Assert a second DataModel is
   created, `CaptureModeModuleStarterScript` mounts, and its `NativeClose`
   handler publishes the exit message and toggles the mode. Exit; assert the
   DataModel is destroyed and the game DataModel is untouched.
9. **CEV DataModel.** Start voice. Assert a background DataModel runs
   `CEVStarterScript`, adds the error reporter before waiting, and adds the
   default channel only when `VoiceChatSupported` is true. With no
   `LocalPlayer`, assert the configured timeout path instead of an infinite
   wait.
10. **Ad DataModel.** Start an interstitial. Assert
    `InterstitialAdStarterScript` receives the six varargs, mounts the player,
    and that `finished` tears down only the ad DataModel.
11. **Flag module convention.** Compile an `FFlagX` module and a `GetFFlagY`
    module. Assert the first defines/returns a boolean flag and the second
    returns an engine-feature reader, matching the observed shapes.
12. **Service tree.** Assert `CorePackages.Packages.Roact`,
    `CorePackages.Workspace.Packages` and `CoreGui.RobloxGui.Modules.Common`
    exist after a successful patch; assert none of them is visible to a place
    script through a protected path.
13. **Real source boot (ignored: needs the cache).** `player` integration test
    `boots_roblox_core_scripts_without_errors` boots a session client from the
    source tree, advances 120 frames and asserts `CoreGui.RobloxGui.Modules`
    exists with no captured errors.
14. **Real source escape (ignored).** `escape_opens_the_roblox_menu` presses
    Escape through the normal input path and asserts the SettingsHub
    `MenuContainer` gains a positive absolute size. The known voice-manager
    diagnostic is excluded by message and tracked in section 13.
15. **Real source frame (ignored: needs a GPU).**
    `gpu_screenshots_the_roblox_topbar_and_escape_menu` renders the same
    session through `GuiFrame`/`GuiOverlay` and writes
    `target/roblox-coregui.png`.
16. **Tree loader (synthetic).** A temporary root with
    `CoreScripts/StarterScript.lua`, `CoreScripts/Modules/Common/init.lua` and
    a `LuaPackages/Packages/Roact.lua` link asserts the folder/`init.lua`
    mapping, the `RobloxGui.Modules` placement and the `CorePackages.Packages`
    children without any Roblox files.

## 13. Boot burn-down (0.750.0.7502041 source tree)

This section records what the host now boots and what still fails, in the
order the failures appeared. It is Observed from
`crates/player/tests/corescripts_source.rs` and from
`player play --headless --corescripts roblox`.

The selected tree is the Studio source package under
`rbx-corescripts-cache/<version>/source`. The player's compiled
`InExperience.rbxm` (`dl/extracontent-models.zip`) supplies the modules the
Studio package omits: `CoreGui/RobloxGui`, `CorePackages` and the
in-experience `CoreScripts`. The loader translates its chunks with
`rbx-bytecode`, which verifies every decoded prototype before it reaches the
VM; a module that fails verification is reported and skipped, never installed.
`--corescripts-source studio|compiled|auto` chooses the module source:
`studio` uses only the Studio package and the pre-extracted supplement
directories, `compiled` requires the player patch, and `auto` (the default)
uses the patch when the version cache has it. Precedence is Studio source
text, then the compiled patch, then the pre-extracted supplements. A missing
patch or supplement is not an error for `auto`/`studio`; the source tree alone
boots through the same phases below. `--corescripts roblox` selects this tree,
`--corescripts rustblox` keeps the fallback chrome and `auto` uses the source
tree when it is present.

| Phase | Iterations | Result |
|:--|:--|:--|
| 0. Tree and identity | loader read `CoreScripts/Modules` as `RobloxGui.Modules`, installed `StarterScript` and the registry | `StarterScript` starts as a core ModuleScript; `AddCoreScriptLocal` starts ErrorReporter |
| 1. Early core scripts | ErrorReporter, NotificationScript2, MainBotChatScript2, ScreenTime, PerformanceStats, ragdoll/prompt scripts | each starts, returns or parks, and captures no error |
| 2. Default player scripts and local player | `StarterPlayer` gate, `Players.LocalPlayer`, player-module install | the starter resumes past the local-player loop; `PlayerModule` runs from `PlayerScripts` |
| 3. TopBar and SettingsHub | topbar requires, SettingsHub construction, `Roact.mount` under `CoreGui`, action bindings | TopBar and SettingsHub mount; Escape reaches `SettingsHub:ToggleVisibility` and the sheet opens |
| 4. PlayerList and chat | PlayerList controller, ChatSelector, ExperienceChatMain, TextChatService members | PlayerList mounts; chat core scripts start; ExpChat stays behind its engine-feature gate |
| 5. Rendering the core UI | automatic size, `ScreenGui.AbsoluteSize`, ancestor visibility, layer order | the menu container measures 840x642 at 1280x720 and the tabs/playlist rows are laid out |

Gaps found while burning down, in feedback order:

1. **`HttpService:RequestInternal`.** `UserProfileStore` calls it on a client.
   Implemented as a typed offline request object whose `Start(callback)` calls
   back with `Success=false`, `StatusCode=0` and a message. This removed the
   uncaught `nil`/request error pair from boot.
2. **`SessionService`.** `SessionServiceWrapper` calls `SetSession`,
   `GetSessionTag`, `GetRootSID`, `SessionExists`, metadata and removal
   methods. Implemented in memory per context.
3. **`TweenPositionInternal`.** SettingsHub animates its shield with this
   core-only member. Implemented for `GuiObject` (immediate write plus the
   optional callback); `TweenSizeInternal` shares the path.
4. **`GuiService:GetHardwareSafeViewport`.** `Settings.Utility` reads it; the
   existing implementation now returns the viewport and the core action
   handler runs with core identity.
5. **Core identity for spawned threads.** `task.spawn`, deferred work and
   connection/action handlers inherit the spawning thread's core identity.
   Without this, the scheduler's React work reached `CoreGui` as a place
   script.
6. **Automatic size on images and nested content.** The SettingsHub menu is
   an `ImageButton` with `AutomaticSize.XY`; an image's automatic size now
   includes its measured children, and nested automatic-size frames resolve in
   one pass.
7. **`ScreenGui.AbsoluteSize`.** Both the engine layout and the window overlay
   now write the viewport size on each `ScreenGui` layer, which the topbar and
   SettingsHub read for their scale calculations.

Remaining gaps (all reproduced by the ignore-only tests, none blocking the
sheet from opening):

- `CoreVoiceManager:707` indexes a nil avatar-chat settings handle
  (`GetClientFeaturesAsync`) under the pinned platform flags. The task is
  spawned by SettingsHub but does not abort the menu. The channel needs an
  `AvatarChatService` settings object or a matching platform flag pair.
- ~~BuilderIcons glyphs are ligature names (`speech-bubble-align-center`).~~
  Resolved: the family resolves from its package JSON and the shaper applies
  the font's GSUB `liga`/`rlig` substitution, so an icon name is one glyph and
  `TextBounds` measures the substituted advance
  (`docs/spec/client-content.md` 6.6, `docs/spec/gui-images.md` 7).
- ~~`rbxasset://textures/...` images in the core UI resolve to a placeholder
  in the headless path.~~ Resolved: the headless path shares the store-backed
  image resolver, so `rbxasset://` topbar and sprite-sheet images decode and
  upload; an unresolved reference draws nothing rather than a placeholder
  (`docs/spec/gui-images.md` 3 and 4).
- Foundation's `StyleSheet`/`StyleRule`/`StyleLink` tokens now apply through
  `rbx-gui`'s style engine (`docs/spec/gui-styles.md`): tagged Foundation
  surfaces take their token colours, transparency, corner radii, strokes,
  padding and typography. The pinned build's topbar and the legacy SettingsHub
  page have no Foundation tags, so their appearance is unchanged; the
  SettingsHub action bar is the visible Foundation surface. Remaining style
  limits (UIShadow, transitions, built-in environment queries and legacy
  `Font` declarations) are listed in that spec.
- ~~The profile/leaderboard PlayerList mounts visible at join.~~ Resolved: the
  desktop client enables the `AddPlayerListVisibleSettings` engine feature,
  which turns `FFlagPlayerListPersistVisibility` on and reads the persisted
  `UserSettings().GameSettings.PlayerListVisible`, whose default is off. The
  player list therefore starts hidden; the core `RbxPlayerListToggle` action
  bound through `ContextActionService:BindCoreAction` opens the leaderboard on
  the first Tab and closes it on the next. The engine selects the production
  new leaderboard tree (`PlayerListReskin4`, which the local desktop bucket
  does not carry), so the opened panel is the V2 leaderboard: "Leaderboard"
  header with its close control, `People` and stat column headers, and the
  player rows. `BindCoreActionAtPriority` is also present for the
  virtual-cursor module.
- The topbar's grouped-pill layout is present in the source tree but the
  pinned Windows layout in this build is the legacy bar. Images and icon-font
  glyphs now draw; the remaining visible difference from the reference
  capture is the pill layout and the Foundation style tokens (previous gap).
- **Core identity through signal connections.** Resolved: a connection now
  records whether it was made with core identity and its handler thread
  inherits that even when the firing thread is a host thread with no owning
  script. This removed the repeated `GetFastFlag`/`CoreGui`/`SelectedCoreObject`
  "lacking capability" failures from the new menu's React handlers.
- **`Instance:GetStyled` and styled property signals.** Resolved. Every
  instance exposes `GetStyled(name, selector?)`,
  `GetStyledPropertyChangedSignal(property)` and `StyledPropertiesChanged`.
  `GetStyled` answers from the same resolved cascade the renderer uses, with
  explicit-property precedence and the class default as the fallback; the
  optional selector reads a pseudo-instance (`"::UICorner"`, `"::UIStroke
  #Outer"`, or a bare class). `rbx-script` holds a `StyledValueProvider`; the
  player implements it over the style resolver, and the frame driver diffs
  successive resolutions to fire the per-property and aggregate events once
  per changed value. Foundation's interactable sidebar controls render their
  icons and the modern in-game menu's rail switches pages by click; the
  Settings and Help pages are reachable headlessly (see the capture status).
  The reference `115-menu-people.png` was captured with the tabbed (legacy)
  in-game menu; the pinned desktop settings select the modern sidebar
  (`FFlagEnableInGameMenuModernization`/`EnableInGameMenuChrome`), so the
  layout family differs independently of the style-token gap.
- **`GuiObject.Size` default.** Resolved. The all-instances fixture
  serializes every concrete GUI class at `0, 0, 0, 0`; Studio's inserter adds
  the familiar 100×100, which the earlier curated default had recorded as the
  class default. Foundation's `auto-xy` rows and full-size children depend on
  the zero minimum: with 100×100 the modern topbar's unibar row grew to a
  100-pixel child, the People row's `NameContainer` became 100×208, and the
  Help page's wrapped columns collapsed. The reflected default, the GUI
  engine's `ObjectNode` default and the player's mapping fallback are zero.
- **Automatic text measurement.** Resolved for the core UI: an unwrapped
  automatically-sized text label measures its natural glyph width instead of
  wrapping into a zero-width box; a wrapped one measures inside the width the
  parent offers; a wrapped label with no parent bound measures its natural
  line. Truncation now compares the shaped run extent, so a label sized to its
  own `AutomaticSize` no longer loses a character to the ellipsis.
- **GUI overlay colour space.** Resolved. The display target is encoded
  `Rgba8Unorm`; GUI colours are display-referred sRGB fractions and are
  written unchanged into it (a host sRGB target receives them decoded to
  linear). The previous shader encoded them again, lifting every mid-tone:
  the People row's `#202227` surface rendered as a grey bar and the topbar's
  accessible-transparency surfaces were washed out.
- **`task.cancel` of a dead thread and timer generations.** Resolved.
  Cancelling an already-finished or already-cancelled thread is a no-op, as
  the core UI's focus cleanup requires; a `task.delay` function starts a new
  scheduler slice at the caller's generation depth rather than deepening the
  event re-entrancy chain. This removed the `cannot cancel a dead thread` and
  `Maximum re-entrancy depth (10) exceeded` reports from the menu's React
  focus effects (`docs/spec/script-host.md` 8.5, T17 and item 50).
- **Compiled-patch translation.** Resolved. The discrepancy was `FASTCALL`
  (opcode 68) being walked as a two-word instruction: stock `getOpLength`
  treats it as one word, so the following `GETIMPORT`/`GETUPVAL` kept its
  encoded opcode and the VM faulted. The remaining `00` vs `ff` difference is
  the unused C byte of a by-reference `CAPTURE`, which the VM ignores (see
  `luau-bytecode-v14.md` §5). The decoded corpus now verifies 48,273/48,273
  modules, and the compiled patch boots by default with captures identical to
  the Studio-source path.

### 13.1 Desktop flag values and the new topbar

The desktop bucket's values are loaded before the first core script (see
`docs/spec/client-flags.md`). With those values the in-experience topbar's
`FFlagTopBarRefactor` becomes `true`, so `TopBar/init.lua` selects
`ComponentsV2/TopBarApp` instead of the legacy `Components/TopBarApp`. A probe
core script confirmed the arithmetic: without the settings
`TopBarRefactor2=false`, `EnableInGameMenuChrome=false`,
`FFlagTopBarRefactor=false`, `Chrome.Enabled()=false`; with the settings all
four are `true`. The legacy bar draws in the before capture; with the settings
the V2 tree mounts a `TopBarApp` `Folder` under `CoreGui` and draws its menu,
unibar and popup host. Its Foundation image surfaces, grouped pill and
BuilderIcons glyphs draw once the image source rectangle and slice centre are
resolved; the chat integration carries the unread badge. The pinned desktop
client selects the side-sheet variant (menu icon plus chat, with the drawer and
settings pages), while `rbx-reference/114-ingame-default.png` shows the legacy
hamburger bar on a tablet.

The V2 path needed four host calls before it would require:
`LinkingService:RegisterLuaUrl`/`RegisterLuaUrlWithPolicy`,
`AudioFocusService:GetFocusedContextId`, `VRService:GetUserCFrame` and
`Player:GetMouse`. The host records URL registrations (pattern, optional
policy and callback) in per-context state; `ScriptContext::dispatch_lua_url`
matches a URL with the Lua pattern engine and calls the first callback. The
desktop host still has no OS deep-link source. The other three are typed minimal
answers: one stable audio-focus id, the identity user CFrame, and a mouse table
with a `Move` signal, nil `Target` and zero `X`/`Y`. A full `Mouse` userdata
remains open. Later in the mount it used `ReplicatedFirst:IsDefaultLoadingGuiRemoved`,
`ThirdPartyUserService:IsChatRestrictionSupported`,
`TeleportService:GetThirdPartyTeleportInfo`, `TelemetryService:LogEvent` and
`ExperienceService:RegisterForExperienceLeave`; those are typed minimal answers
(`true`, `false`, `(0, 0)` and two no-ops). It also needed the `debug`
profiling and memory-category members as no-ops, `Instance:ClearAllChildren`,
and a lowercase `displayName` read on `Player`. All of these are in the host.

### 13.2 Desktop service surface

These service behaviours are what the pinned CoreScripts read on desktop. The
values are unauthenticated defaults: the host has no account layer and no
regional policy document.

**PolicyService.** `GetPolicyInfoForPlayerAsync` and
`GetPolicyInfoForServerRobloxOnlyAsync` return the documented dictionary with
the values of an unrestricted non-China desktop user:
`AreAdsAllowed=true`, `ArePaidRandomItemsRestricted=false`,
`IsContentSharingAllowed=true`, `IsEligibleToPurchaseCommerceProduct=true`,
`IsEligibleToPurchaseSubscription=true`, `IsPaidItemTradingAllowed=true`,
`IsPhotoToAvatarAllowed=false` (needs a server-side age check),
`IsSubjectToChinaPolicies=false`, `AllowedExternalLinkReferences={}` (legacy,
always empty), `IsEndlessContentLoadAllowed=true`,
`IsEndlessContentAutoplayAllowed=true`. `CanViewBrandProjectAsync` is `false`.
A non-`Player` argument raises `Instance was not a player`; on the client a
non-local player raises the documented error. `IsLuobuServer` and
`LuobuWhitelisted` keep their declared `false` defaults. The Luobu warning
toast therefore does not mount, matching `rbx-reference/114-ingame-default.png`.

**MemStorageService.** `GetItem` returns the reflected `string`: an absent key
reads as `""` (or the supplied default), never `nil`. `RemoveItem` returns
whether the key existed. This matters observably: the Cloud Play overlay's
`UnsuccessfulJoin.consumeUnsuccessfulJoin` compares the missing
`CloudPlayUnsuccessfulJoin` marker against `""`; with `nil` it treated every
local join as a failed Cloud Play start and drew the "Cloud Play isn't working"
snackbar. `Settings().GetService("GameSettings")` provides
`VideoRecordingChangeRequest` as a connectable signal.

**Avatar chat and voice.** `AvatarChatService` answers the core surface with a
non-voice-enabled desktop state: `ClientFeatures=0`,
`ClientFeaturesInitialized=true`, `ServerFeatures=0`,
`GetClientFeaturesAsync`/`GetServerFeaturesAsync`/`Poll*` return `0`,
`IsEnabled(mask, feature)` is a bit test against the mask,
`IsPlaceEnabled`/`IsUniverseEnabled`/`EnableVoice`/`deviceMeetsRequirementsForFeature`
are `false` and `DebugCounterGet` is `0`. The engine feature `AvatarChatServiceEnabled` is on — the desktop client
supports voice when the account and place allow it, and
`GetFFlagAvatarChatServiceEnabled` is that engine feature, not a fast flag —
so the voice manager holds a real service handle instead of indexing nil when
the menu opens. `VoiceChatService:IsVoiceEnabledForUserIdAsync` returns `false`
offline.

**Text measurement.** `TextService:GetTextSize` and `GetTextBoundsAsync` are
public members measured by the renderer's font engine
(`Engine::gui_font()`/`FontRegistry`) through `ScriptContext::set_text_measure`,
not by a character-width estimate. `GetTextSize` returns `(bounds, lineHeight)`
and `GetTextBoundsAsync` returns the `Vector2` bounds, as the pinned reflection
dump declares. Frame width wraps; a zero or absent frame does not. A context
with no font engine keeps the deterministic estimate.

**PlayerMouse.** `Player:GetMouse()` returns one shared userdata per player:
`X`/`Y` from the input provider in GUI space, `ViewSizeX`/`ViewSizeY` from the
current camera, `Hit`/`UnitRay` through the camera projection, `Target` from
the world raycast with `TargetFilter` excluded, and the `Move`,
`Button1Down`/`Button1Up` and `WheelForward`/`WheelBackward` signals fired from
the same input batch as `UserInputService`. `Icon` is a writable content
string.

**Connection identity.** A signal connection records the identity it was made
under. Handlers fired by a host thread that has no owning script (input
dispatch, a timer, a GUI action) still run as core when the connection was made
by a core script, so `GetFastFlag`, `CoreGui` parenting and
`GuiService.SelectedCoreObject` keep working inside the core UI's React event
handlers.

**Thumbnails.** `rbxthumb://type=AvatarHeadShot|Avatar|AvatarBust|Asset|GameIcon`
resolves from the local thumbnail tree first, then through the public
thumbnails API (`thumbnails.roblox.com/v1/...`, `imageUrl`, then the CDN image)
inside the normal fetch manager: request budget, retry policy and the disk
cache (keyed by the canonical `rbxthumb://` string in a namespaced hash)
apply, and the decoded image must match the requested size. Offline, no key
resolves and the scripts' `LoadableImage` fallback draws its silhouette.
`Players:GetUserThumbnailAsync` returns the canonical reference and whether the
image is already loaded.

**Capture status at the end of this burn-down.** With the desktop settings,
`114`-style join capture shows no Luobu warning toast, no Cloud Play snackbar
and no compact player card: `PlayerListVisible` defaults off. The first Tab
opens the V2 leaderboard — `CoreGui.PlayerListReskin.Container.PlayerListPanel`
at 249x179 at (1027,62) on a 1280x720 viewport — with the `Leaderboard` header
and its close control, the `People`/`Coins`/`Wins` column headers and the
`Player1 | 42 | 7` row; the second Tab closes it. The panel body keeps the
authored five-row minimum (`DESKTOP_MIN_VISIBLE_ROWS`), so a short list leaves
the lower body empty, as in the production new leaderboard. The legacy compact
card (`CoreGui.PlayerList.PlayerScrollList`, a 165x312 container with a 63 px
visible card) is not mounted on desktop. The row is the dark
`BackgroundSurface` surface rather than a grey bar, and the display name and
`@username` are both present and fully measured. The session dispatches the
server's `PlayerAdded` before the join snapshot, so a handler that creates
`leaderstats` there reaches the client with the snapshot and the store's
player records carry the columns.
The modern escape menu's People, Settings and Help pages are reachable by
clicking their rail entries in an input script; the rail rows are at
`People y=152`, `Settings y=200`, `Leaderboard y=248`, `Inventory y=296`,
`Help y=344`, `Report y=392` and `Music y=440` at 1280×720. The People page's
player row shows the compact avatar/display-name/username layout; the page
panel uses the desktop `BackgroundUIContrast` transparency because
`GuiService.PreferredTransparency` is 1.0 (`UserSettings.GameSettings` uses
the same default). A synthetic
`rbxthumb://type=AvatarHeadShot&id=1&w=150&h=150` image resolves through the
public API and draws; the local offline player has `UserId = 0`, so its People
row draws the thumbnail component's fallback surface instead of a stranger's
avatar. The final side-by-side captures are
`target/headless/styled/compare-topbar.png`,
`compare-people.png` and `compare-leaderboard.png`.

**Paint order and sheet compositing.** A place `ScreenGui` lives in paint band
0 and every `CoreGui` screen lives in band 1; `DisplayOrder` only sorts inside
a band, so a place `ScreenGui` with `DisplayOrder = 2147483647` still paints
before every core layer (measured against the real CoreScripts in
`crates/player/tests/corescripts_source.rs::place_gui_paints_below_every_core_gui_layer_at_max_display_order`).
The escape sheet and its rail are translucent by script design:
`MenuContainer.BackgroundTransparency = 0.3` over a black
`BackgroundColor3`, so the world and the place GUI show through at 30%
composite. Measured on the 1280x720 capture, the sheet surface composites
`#172022` over the sky; where the place's black label sits behind it the same
surface reads `#030305` (the rail `#0E0E11` and the People panel `#010102`),
while the opaque People row surface is `#202227`. The reference captures
measure the same row surface `#202227` (115) and a sheet composite `#141C21`
(115): the 30% world share and the surface colours match, and a dark place
label seen through the sheet darkens the composite rather than painting over
it. The sheet's own row cards
(`BackgroundTransparency = 0`) and close control stay crisp above the label,
which is the observable proof that the label is behind the CoreGui layer.

### 13.3 In-experience chat, tools and leaderstats

**TextChatService.** The pinned client boots with
`TextChatService.ChatVersion = TextChatService` and
`CreateDefaultTextChannels = true`. The server creates the service when the
place has no `TextChatService` entry and seeds it to `TextChatService` (the
reflection default still names the legacy chat); a place that saved the service
keeps its stored `ChatVersion`, and a script write after boot still wins. A
client replica never seeds `ChatVersion`: it creates its configuration objects
and mirrors the replicated value, so the server's choice always wins. The
server creates `RBXGeneral` and `RBXSystem` and the default channels'
`TextSource` entries at boot, before any script fetches `TextChatService`: the
service is created on the server and the channels replicate with the join
snapshot.
`ExperienceChatMain` waits for `RBXGeneral` before it mounts, so without the
boot-time creation the `ExperienceChat` ScreenGui stayed empty and `/` never
focused an input; `crates/player/tests/corescripts_source.rs::chat_joins_closed_and_slash_opens_enter_sends_escape_closes`
covers the client flow.
The client creates `ChatWindowConfiguration`, `ChatInputBarConfiguration`,
`BubbleChatConfiguration` and `ChannelTabsConfiguration`. The client joins
with the log closed: the engine sets
`ChatWindowConfiguration.VerticalAlignment = Bottom` and the compact
`ChatInputBarConfiguration` bar sits above the health bar and hotbar at the
bottom-left (the geometry from `docs/spec/coregui.md` section 7.4). The
window's `Enabled` stays false until the input is first focused, so only the
bar is on screen at join. The translation first-run notice is delivered as an
`RBXSystem` system message placed in the log at boot (the floating FTUX bubble
is disabled), so it is the first message when the log first opens instead of a
banner on join. A client
`TextChannel:SendAsync` runs the local `OnIncomingMessage` callbacks, fires the
client `MessageReceived`, and crosses the session's private chat remote. The
server runs `ShouldDeliverCallback`, fires its `MessageReceived`, and delivers
one record per allowed `TextSource`; the client fires `MessageReceived` from
that record. Offline messages carry `Enum.TextChatMessageStatus.Success` and
are not filtered, matching the desktop's no-filtering-available path. The
access-management AMP request is answered with the unrestricted
`social/CommunicationRestrictions` access list, and `UserGameSettings.ChatVisible`
and the player's `ChatAvailabilityStatus` start at the signed-in desktop value.
The engine applies the status once after the join handler has connected, so
`ExperienceChat` enables its message store (probe `getCanLocalUserChat` is
true) and the window, system message and channel tab render. Text-box focus is
applied to the engine as soon as a script captures it, even before the GUI
scene has laid the box out; the engine's duplicate focus action for the same
box is suppressed. `/` therefore focuses `ChatInputBarConfiguration.TextBox`,
typed characters reach its `Text`, Enter releases and submits it, and the
delivered message appears once in the window (`TextChannel:SendAsync` fires the
optimistic local record and the server's copy carries the same `MessageId`, so
the UI replaces rather than appends). Enter releases focus and submits; the
log stays open for the result. Escape while the input is focused releases it
and is marked processed. Once the log is open and nothing is typing, the
engine's chat guard consumes Escape: the log closes, the compact bar remains,
and `RBXEscapeMainMenu` does not open the escape sheet. `session::
text_chat_defaults_and_client_send_reach_the_server` covers the transport side.

The compact bar is a real mouse target: a press anywhere on the input bar's
text box (including a few pixels inside its corner) focuses the `TextBox`
through the ordinary GUI hit tester, the log opens, and the placeholder text
disappears while the input is focused. The topbar chat control
(`IconHitArea_chat`) is an ordinary `ImageButton`: clicking it while the input
is focused releases the focus and toggles the chat on the same press, closing
the log; the next click reopens it. A log with more messages than its height
scrolls under the wheel; the rows move while the app keeps its bottom lock.
The desktop test
`crates/player/tests/corescripts_source.rs::compact_bar_click_opens_the_log_topbar_toggles_it_and_the_log_scrolls`
drives all four through `FrameDriver`; the headless flow
(`target/headless/coreui5/join.png`, `open.png`, `sent.png`, `closed.png`,
`reopened.png`) shows the bar-only join, the log focused by a bar click with
the notice, the sent message, the log closed by the topbar control, and the
log reopened by it.
Bubble chat's `BillboardGui` is a world-space layer: the player GUI host maps
`SurfaceGui`/`BillboardGui` layers under `PlayerGui`, `CoreGui` and
`Workspace`, projects them into the 3D scene and composites them after the
display transform, so the bubble now draws over the avatar in the headless
capture. The capture sends `/`, the text and `Return` through the input
timeline; the bubble sizes to its full text because `TextBounds` is computed
on read (`docs/spec/gui-layout.md` §7.2), matching the sizing label ExpChat
creates in a disabled `ScreenGui`.

**Backpack and tools.** The backpack CoreScript mounts the hotbar from
`Backpack` and shows the tool's `TextureId` in each slot; the engine's
`Humanoid:EquipTool`/`UnequipTools`, `Tool:Activate`/`Deactivate`, and the
`Equipped`/`Unequipped`/`Activated` events are implemented. `Digit1`
(and the other number keys) or a slot click equips a tool, moves it from
`Backpack` to the character and raises `Equipped`; Backquote expands the
inventory panel with its search row. The expanded grid's slot icons are still
blank in the headless capture (the hotbar icons draw). `session::humanoid_equip_tool_moves_the_tool_and_raises_events`
covers the API side.

**Leaderstats and `Players.PlayerAdded`.** The session now dispatches the
server's `PlayerAdded` once after server boot and before the client join
snapshot, so per-player state created by the official join handlers (such as
`leaderstats`) is present in the snapshot; a synthetic `leaderstats` folder
created later still reaches the client with both values
(`session::later_server_leaderstats_replicate_incrementally_to_the_client`).
The modern PlayerList's `LeaderboardStore` now shows the stat columns in the
Tab panel: `Money` and `Speed` appear with their values as soon as the panel
opens, and a later `Third` stat joins them. The cause was the simulated
`os.clock()` returning one value per frame: the core Signals computed treated
every change in the same frame as the same version, so the aggregated
`GameStatsList` stayed cached at its empty initial value. `os.clock()` now
advances by a deterministic microsecond per read, which also keeps elapsed-time
reads monotonic. `ValueBase.Changed` now carries the new value and fires only
for `Value`, matching the object API; before the fix the stat cells displayed
the property name (`Value`/`Parent`) that the store's `Changed` filter read.

## 12. Open questions

- Which engine component starts `LoadingScript`, `Connection` and
  `StarterScript`, and in what order? The logs prove all three exist but not
  their relative start.
- Does `AddCoreScriptLocal` create a `CoreScript` instance or a privileged
  `LocalScript`? The class tags (NotCreatable, NotReplicated) and the
  `CoreScriptSyncService` path suggest a distinct class; no script-level
  observation distinguishes them.
- Where is the patch `CoreScripts` folder parented in the DataModel? The
  starter uses `script.Parent` but the parent itself is not exposed;
  `CoreScripts` may be a hidden folder under `CoreGui` or an engine-held
  source root.
- What numeric identity and capability set does each runner have? Only the
  labels and the API access they permit are observable.
- Does the server DataModel receive the full InExperience patch, including the
  client UI modules, or a server-filtered subset? `ServerStarterScript` uses
  `RobloxGui.Modules.Server`, so at least that subtree is present.
- Which post-TTI children are installed for a game, and are they the same for
  an app join? The patcher has a trigger for `at_join` but the exact payload
  is not observable without the live patch.
- Are `CorePackages` children protected from place scripts by identity or by a
  separate protection list? The client's behaviour from a place script could
  not be measured in this environment.
