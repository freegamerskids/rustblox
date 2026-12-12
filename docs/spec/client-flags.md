# Client fast flags, application settings and the translated-bytecode cache

Status: behavioural spec for the desktop client's fast-flag value sources and
for the cache that makes a warm CoreScripts boot skip bytecode translation. It
describes values, wire shapes, precedence and cache formats only; it contains
no Roblox settings dump, no Roblox Lua and no decompiled output.

## 1. Scope

This spec covers:

- the client-settings application bucket the desktop client reads at startup,
  its response shape and the local cache with its TTL;
- the typed fast-flag prefixes (`FFlag`, `DFFlag`, `FInt`, `DFInt`, `FString`,
  `DFString`, `FLog`, `SFFlag`) and the `_IXP` experiment-linked suffix;
- the value precedence between Lua definitions, engine defaults, the service,
  local files and the command line;
- `DataModel.IsSFFlagsLoaded` semantics;
- the IXP layer surface the core scripts query and which parts are host stubs;
- which topbar the desktop flag values select;
- the translated-bytecode cache under the version cache, its key, its
  invalidation and its observable effect on boot time.

Out of scope: the flag API signatures and security labels
(`docs/spec/corescripts-runtime.md` section 8, `docs/spec/luaapp.md` section 7),
the settings service's own infrastructure, and the visual design of the topbar
(`docs/spec/ui-reference.md`).

## 2. Sources and confidence

| Key | Source | Version | Used for |
|:---:|:-------|:--------|:---------|
| B1 | `RobloxPlayer` Mach-O x86_64 player, `strings -a -t x` | 0.750.0.7502041 | endpoint paths, application ids, `--fastFlags.*` names |
| B2 | Sober's `libroblox.so` x86_64, same method | 2.748.0.1527 | Android settings paths and VersionB flag cache |
| L1 | Sober log `2026-12-11_16-10-20.log` | Android 2.748.0.1527 | settings and flag-cache timing at startup |
| R1 | `docs/spec/corescripts-runtime.md`, `docs/spec/luaapp.md` | repository | flag API surface, app-shell startup request list |
| S1 | Live `GET https://clientsettingscdn.roblox.com/v2/settings/application/PCDesktopClient` | observed 2026-12-11 | response shape, key families, topbar values |
| P1 | `InExperience` patch for the pinned version (`rbx-corescripts-cache/0.750.0.7502041`) | 0.750.0.7502041 | which flag modules the core scripts require |
| H1 | rustblox headless runs with a probe core script | this repository | selected topbar, values seen by Lua |

Confidence labels are the same as the other specs: **Observed** (read from a
log, payload or capture), **High** (observed plus a second source), **Medium**
(one observation plus a plausible reading), **Inference** (derived).

The settings payload itself is never committed. The facts below are counts,
key families and selected values, not a dump.

## 3. Application settings source

### 3.1 Endpoint and bucket

The desktop client reads its application settings from:

```
GET https://clientsettingscdn.roblox.com/v2/settings/application/PCDesktopClient
```

**Observed.** The payload is one JSON object with an `applicationSettings`
member mapping setting names to string values. On 2026-12-11 it was about
1.58 MB and contained 27,183 settings. The same host also serves
`/v2/settings/application/{app}/bucket/{bucket}` and the compressed
`/v2/settings-compressed/...` family (`docs/spec/luaapp.md` section 7.2); the
desktop startup path documented here uses the uncompressed application
document only. `PCClientBootstrapper`, `MacClient`, `AndroidClient` and Studio
buckets are different applications and are not part of the pinned desktop
path.

### 3.2 Key families

**Observed** in the 2026-12-11 `PCDesktopClient` document:

| Prefix | Type | Count | Meaning |
|:-------|:-----|------:|:--------|
| `FFlag` | bool | 18,169 | non-dynamic fast flag |
| `DFFlag` | bool | 4,928 | dynamic fast flag; overrides its `FFlag` twin |
| `FInt` | integer | 1,121 | non-dynamic integer |
| `DFInt` | integer | 2,064 | dynamic integer |
| `FString` | string | 480 | non-dynamic string |
| `DFString` | string | 138 | dynamic string |
| `FLog` | bool | 78 | logging toggle |
| `DFLog` | bool | 72 | dynamic logging toggle |
| `SFFlag` | bool | 39 | server-side fast flag carried in the same document |

Names without one of these prefixes are engine settings, not fast flags, and
the flag loader ignores them. Two suffixes are special:

- `_PlaceFilter` and `_UniverseFilter` are per-place/per-universe overrides;
  they do not name a flag and are ignored (485 keys on the observed date);
- `_IXP` marks an experiment-linked value (858 keys on the observed date).

`SFFlag` names are loaded into the same value table; they are still `SFFlag`
values, not `FFlag` definitions in Lua. The host has no server process that
would apply them differently.

### 3.3 `_IXP` values

**Observed shape.** An experiment-linked setting looks like:

```
FFlagTopBarRefactor2_IXP = 1;Experience.Menu;Experience.Menu.TopBar.CodeModernization-v2;958608453;flagbank
DFFlagUnibarMenuOpenHamburgerGamepadIXP684_IXP = 1;Experience.Menu;Unibar.InExperience.Controls.ConsoleV4-copy-on-console-layer;1621311774;flagbank
```

The first semicolon-separated field is the value; the remaining fields name
the experiment layer, variant, experiment id and source. The host parses the
first field as the base flag's type and ignores the rest. The base name is the
key with the typed prefix and `_IXP` removed: `TopBarRefactor2`,
`UnibarMenuOpenHamburgerGamepadIXP684`.

**Inference (Medium):** the official engine applies these values to the base
flag before Lua reads it; generated `GetFFlag...` modules in the core scripts
define the suffixed engine names (`EnableConsoleExpControls684`,
`TopBarSignalizeKeepOutAreas5`) and rely on the value table, not on calling
`IXPService` for each flag.

### 3.4 Cache and TTL

The settings document is cached once per client version:

```
<content-cache-root>/<client-version>/cache/client-settings/<application>.json
```

The file is JSON:

```json
{
  "application": "PCDesktopClient",
  "fetched_unix_secs": 1765475100,
  "settings": { "FFlagEnableInGameMenuChrome": "True", "...": "..." }
}
```

- A cached document younger than the TTL (six hours) is used without a network
  request.
- An older document is used when the fetch fails; a missing cache with
  fetching disabled is an empty value set.
- A corrupt cache is reported and replaced by the next successful fetch.
- Writes go through a temporary file and a rename, so a crash leaves either a
  valid old file or a valid new one.
- The request has a 15-second timeout and accepts at most 8 MiB.
- No test touches the network: the transport is a trait and every test uses a
  fake.

**Observed:** the first launch with a cold settings cache fetched the document
and wrote 1,583,959 bytes; the next launch reported a cache hit and made no
request.

## 4. Value precedence

The effective value of a flag is resolved in this order, highest first:

1. `--fflag Name=Value` command-line overrides (last repeated occurrence wins);
2. `ClientAppSettings.json` entries;
3. `_IXP` experiment-linked values;
4. `DF*` dynamic application settings;
5. `F*` application settings;
6. engine defaults installed by the host;
7. the Lua default passed to `DefineFastFlag`/`DefineFastInt`/
   `DefineFastString`.

A source never replaces a value from a higher source, even if it is applied
later. Within one source, a later value for the same name wins.

**Typed overrides.** `--fflag` values are text. When the flag already has a
typed value from a definition, setting or local file, the text is parsed as
that type; an unparseable value is ignored. An unknown flag accepts `true`/
`false`/`1`/`0` as a bool, an integer literal as an int, and anything else as a
string. A leading typed prefix on the command-line name is accepted and
stripped, so `--fflag FFlagEnableInGameMenuChrome=False` and
`--fflag EnableInGameMenuChrome=False` are the same override.

Booleans accept `True`, `False`, `true`, `false`, `1`, `0`, `on`, `off`, `yes`
and `no`, case-insensitively. Integers are decimal `i64` values. Strings are
used verbatim.

### 4.1 `ClientAppSettings.json`

The local override file is searched in this order under the user's content
directory:

1. `<content-dir>/ClientAppSettings.json`;
2. `<content-dir>/ClientSettings/ClientAppSettings.json`;
3. `<content-dir>/../ClientSettings/ClientAppSettings.json` (the official
   version-root layout, where `content` and `ClientSettings` are siblings).

Keys may carry a typed prefix or be bare names. A bare name is typed from the
JSON value: a bool becomes a bool flag, an integer number becomes an integer
flag, and anything else becomes a string flag. Local entries are applied in
sorted name order within the source.

## 5. `IsSFFlagsLoaded`

`DataModel.IsSFFlagsLoaded` is a core-only read that answers whether the
settings layer is final for this context. The host sets it before the first
core script runs, after the local file, cache/fetch result and command line
have been applied. A failed fetch, a missing cache and disabled fetching all
count as final: the Lua defaults and any local values are in effect, and the
client must not stall waiting for the service.

Without the Roblox core-script path the host installs an empty loaded set, so
the property is `true` there too. The previous behaviour (`false` until a host
explicitly marked it) was the boot gap this spec replaces.

## 6. IXP and experiments

The core scripts call the following IXP surface. Names come from
`GetCoreScriptsLayers` and the individual modules that read layer data:

| Member | Kind | What the core scripts use it for | Host behaviour |
|:-------|:-----|:---------------------------------|:---------------|
| `IXPService:GetUserLayerLoadingStatus` and the creator/browser variants | method | wait for the user layer set | `Initialized` |
| `IXPService:GetUserLayerVariables` and the creator/browser variants | method | experiment variables for a layer | empty table |
| `IXPService:GetUserStatusForLayer`, `GetCreatorStatusForLayer`, `GetBrowserTrackerStatusForLayer` | method | per-layer status | `Initialized` |
| `IXPService:GetRegisteredUserLayersToStatus`, `GetRegisteredCreatorLayersToStatus` | method | registered layers | empty table |
| `IXPService:Initialize*`, `Clear*`, `Log*LayerExposure` | method | lifecycle and exposure logging | no-op |
| `RunService:GetRobloxClientIxpEnrolledExperiments` | method | enrolled experiments | empty table |
| `LinkingService` deep links | events | app links, not experiments | recorded, not dispatched |

**Observed (High):** the layer names the in-experience scripts request are
built by `GetCoreScriptsLayers`: `AbuseReports`, the desktop toast layer, the
report menu/reporting layers, social capture and capture-taken layers, the
LuaApp experience menu layers, larger-robux upsell, report-anything annotation,
chat translation, voice user agency, camera performance, voice exposure,
Android/iOS phone verification, app-chat-in-experience, and the shop exposure
layers. Their values are server-side experiment data; the host keeps the empty
tables that make the Lua defaults apply, and the `_IXP` settings above supply
the linked flag values the desktop client receives.

**Medium:** a real account can be enrolled in experiments that change layer
variables. Until an authenticated IXP service exists, a host cannot reproduce
those per-user values; this is a server-only gap, not a flag-store gap.

## 7. Which topbar the desktop flags select

The in-experience topbar module chooses its implementation from
`InExperienceTopBar.Flags.FFlagTopBarRefactor`:

- `false` selects `TopBar/Components/TopBarApp` (the legacy grouped bar used by
  older layouts);
- `true` selects `TopBar/ComponentsV2/TopBarApp` (the newer bar).

The value is computed by the `InExperienceTopBar.Flags` module from these
observable inputs:

| Input | How it enters | Desktop value |
|:------|:--------------|:--------------|
| `FFlagTopBarRefactor2` | `DefineFastFlag` default `false`; experiment-linked `_IXP` value | `true` |
| `ExperienceAgeRatingBadge2` | local `DefineFastFlag`, default `false`; `FFlagExperienceAgeRatingBadge2` | `true` |
| `FFlagFixBulkPurchaseTopBarObfuscation` | getter, experiment-linked | `true` |
| `Chrome.Enabled()` | requires `EnableInGameMenuChrome` (or the console/touch alternatives) | `true` |
| `FFlagTopBarSignalizeKeepOutAreas5`, `...MenuOpen`, `...ScreenSize2` | getters | all `true` |
| `EnableConsoleExpControls684` | getter for `FFlagEnableConsoleExpControls` | `true` |
| `FFlagAddUILessMode` | getter; negated in the chain | `false` |

With those values `FFlagTopBarRefactor` is `true`; the desktop bucket selects
the components-V2 topbar. **Observed (H1)** with a probe core script:

```
without settings: TopBarRefactor2=false EnableInGameMenuChrome=false
                  InExperienceTopBar.Flags.FFlagTopBarRefactor=false Chrome.Enabled()=false
with settings:    TopBarRefactor2=true  EnableInGameMenuChrome=true
                  InExperienceTopBar.Flags.FFlagTopBarRefactor=true  Chrome.Enabled()=true
```

`FFlagChromeCentralizedConfiguration4` is `false` in the same document, so
`ConfigureChrome` does not run; that is consistent with the desktop bar being
chosen by the TopBar module rather than by the centralized Chrome
configuration path.

### 7.1 Headless captures

`target/debug/player play /tmp/demo.rbxlx --headless --size 1280x720
--corescripts roblox --frames 120 --capture 119:...`:

- **Before real settings** (settings cache absent, fetching off): the legacy
  36-pixel bar draws with the Roblox mark and a chat control at the left and
  the overflow control at the right. It is the legacy bar from
  `Components/TopBarApp`, not the floating grouped bar in
  `rbx-reference/114-ingame-default.png`.
- **After real settings**: the legacy bar is replaced by the components-V2
  tree. A probe core script observes a `TopBarApp` `Folder` under `CoreGui`
  while `InExperienceTopBar.Flags.FFlagTopBarRefactor` and `Chrome.Enabled()`
  are both `true`. The V2 bar draws a full-width top frame, the menu control,
  the unibar chat control and the right-hand popup host. It does not yet match
  the floating grouped pill in `rbx-reference/114-ingame-default.png`: the
  Foundation surface, icon spacing and the age-rating/shop cluster are still
  incomplete. The difference is visual, not a flag-selection error.

**Confidence:** High for the flag arithmetic and the selection; Medium for the
visual match, which is shared with the Foundation/style work.

## 8. Engine API gaps hit while selecting the new bar

These are small host behaviours added so the flag-selected path can require its
modules. None of them is an experiment service:

| API | Host behaviour | Limit |
|:----|:---------------|:------|
| `LinkingService:RegisterLuaUrl(pattern, callback)` | records pattern, optional callback | no OS deep-link source; a host may dispatch through `ScriptContext::dispatch_lua_url` |
| `LinkingService:RegisterLuaUrlWithPolicy(pattern, policy, callback)` | records pattern, policy text, callback | same |
| `AudioFocusService:GetFocusedContextId()` | one stable id (`1`) | no app/game split |
| `VRService:GetUserCFrame(kind)` | identity `CFrame` | no tracked devices |
| `Player:GetMouse()` | shared `PlayerMouse` userdata: live `X`/`Y`/`ViewSize`, camera `Hit`/`UnitRay`, raycast `Target`, `TargetFilter`/`Icon` and the move/button/wheel signals | no software cursor icon rendering |
| `ReplicatedFirst:IsDefaultLoadingGuiRemoved()` | `true` | the host has no default loading GUI to remove |
| `ThirdPartyUserService:IsChatRestrictionSupported()` | `false` | no third-party chat restriction |
| `TeleportService:GetThirdPartyTeleportInfo(requesting)` | `(0, 0)` | no third-party traversal |
| `TelemetryService:LogEvent(...)` | no-op | telemetry is not sent |
| `ExperienceService:RegisterForExperienceLeave(...)` | no-op | no experience-leave callback |

The V2 mount also needed three general engine behaviours: the `debug`
profiling members (`profilebegin`, `profileend`, the memory-category helpers)
as no-ops, `Instance:ClearAllChildren`, and a lowercase `displayName` read on
`Player` used by the user-library thunk. With those in place the React root
commits the `TopBarApp` folder and its controls.

**Bigger gaps left after this work:** none in this area. `VirtualCursorModular`
now boots: the crash was the third-party number-to-integer conversion rejecting
`math.huge` for `ScreenGui.DisplayOrder`, and the conversion now saturates like
the client's (`docs/spec/script-datatypes.md`, "From Lua"). `Player:GetMouse()` returns
the full `PlayerMouse` object (section 8 table). Neither gap was in the flag
store itself.

## 9. Translated-bytecode cache

### 9.1 Why

The `InExperience` patch carries about 41,762 compiled modules. Translation
rewrites every instruction word and verifies the result; on the pinned debug
build it is the dominant part of a cold boot. The cache stores the translated
bytes once per module so a warm boot only hashes and reads them.

### 9.2 Location and key

```
<content-cache-root>/<client-version>/cache/bytecode/translated.pack
```

The pack is one file. An entry is keyed by:

- the patch-relative module path (for example
  `CorePackages/Workspace/Packages/Chrome`),
- the SHA-256 of the raw compiled source bytes,
- the translator version, stored in the pack header with the Luau bytecode and
  type-encoding versions.

A change to any component misses only that entry (path or source hash) or the
whole pack (translator or Luau version). A refreshed source replaces the old
entry for the same path, so the pack does not grow across client updates.
Failed translations are cached with their message and replayed as the same
warning, so a module that can never translate is not retried on every boot.

### 9.3 Pack format

Little-endian integers; strings are UTF-8:

```
magic "RBXTBC01"       8 bytes
format version         u32
translator version     u32
Luau version           u8
type-encoding version  u8
entry count            u32
entry:
  path length          u16
  path bytes
  source hash          32 bytes
  status               u8 (0 = translated bytes, 1 = failure message)
  data length          u32
  failure length       u32
  data bytes, failure bytes
```

A warm boot reads the index only and seeks to the bytes it needs; it does not
load the whole pack. A boot that inserts or refreshes an entry rewrites the
pack to a temporary file and renames it over the old one. A crash leaves a
valid pack. A missing or corrupt pack is treated as empty.

The pack is a cache, not a source of truth: every early boot still verifies
that the source hash and translator version match, and the VM still receives
already-verified bytecode.

### 9.4 Boot measurement

Command (no window, `DISPLAY`/`WAYLAND_DISPLAY` unset, no capture):

```
player play /tmp/demo.rbxlx --headless --size 1280x720 --mute \
    --corescripts roblox --frames 120
```

"Cold" deletes `cache/bytecode` immediately before the run; "warm" keeps the
pack. The settings cache is present in both, so the numbers isolate
translation. Wall-clock seconds from `/usr/bin/time -f %e` on the owner's
machine, with other agents building concurrently; treat them as relative.

| Build | Mode | Frames | Elapsed | Max RSS |
|:------|:-----|-------:|--------:|--------:|
| debug | cold | 0 | 50.48 s | 1,076,344 KiB |
| debug | warm | 0 | 23.65 s | 1,077,320 KiB |
| debug | cold | 120 | 149.23 s | 1,149,824 KiB |
| debug | warm | 120 | 119.19 s | 1,163,000 KiB |
| release | cold | 0 | 15.37 s | 1,059,888 KiB |
| release | warm | 0 | 8.48 s | 1,059,348 KiB |
| release | cold | 120 | 33.53 s | 1,174,324 KiB |
| release | warm | 120 | 25.45 s | 1,174,184 KiB |

The pack was 75,476,648 bytes for 41,762 modules after a cold debug boot.
Boot-only is the meaningful translation comparison; at 120 frames the debug
VM's per-frame cost dominates. A 120-frame run is not a boot benchmark, which
is why both rows are reported.

## 10. Tests

Default tests use synthetic fixtures and a fake transport; no test touches the
network, the real settings payload or the Roblox cache.

| Test | Asserts |
|:-----|:--------|
| `rbx-script` `flags` tests | typed prefix parsing, bool grammar, source precedence, dynamic-over-static, command-line casting |
| `rbx-script` `client_settings` tests | all typed families, `_IXP`, filters, cache hit/miss/TTL expiry, stale fallback, corrupt cache, local file, CLI last, mixed JSON types |
| `rbx-script` `linking_service_records_url_registrations` | pattern, policy and callback presence are recorded |
| `rbx-bytecode` cache tests | round trip, source-hash miss, path key, failure replay, translator-version invalidation, corrupt pack, warm boot does not rewrite |
| `rbx-coregui` `a_warm_core_load_reuses_the_translated_bytecode_cache` (`#[ignore]`, real data) | a warm load has the same module count/warnings and does not touch the pack |

## 11. Open questions

- Does the desktop client fetch any second application bucket before the
  in-experience scripts start? The observed startup path uses
  `PCDesktopClient` only; `MacClient` and the per-bucket endpoints remain
  unobserved for this target.
- The exact official TTL for the settings cache is not observable; six hours
  is the host's choice (section 3.4).
- Do `SFFlag` values affect client behaviour on a listen server, or are they
  only meaningful to a hosted server? The host applies them like other
  settings today.
- The components-V2 topbar commits and draws, but its Foundation surface and
  grouped-pill layout still differ from the reference capture. Which token or
  layout rule accounts for the remaining difference is tracked with
  `docs/spec/gui-styles.md`.
- `VirtualCursorModular` and the full `Mouse` userdata, the two host gaps this
  earlier work exposed, are resolved; see section 8.
