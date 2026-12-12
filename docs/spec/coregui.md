# Core UI: native host and original Luau modules

Behavioural specification for rustblox's implementation of Roblox's public
core user-interface surface. The core UI is **our own Luau**, shipped as
readable original source in `crates/rbx-corescripts`, running in the client
script context over the same `Instance`, GUI, input and service APIs a place
script uses. A small Rust host in `crates/rbx-coregui` owns the client-only
`CoreGui` service, boots the modules before place scripts, keeps them protected,
and exposes the registry behind `GuiService` and `StarterGui`.

This document contains no Roblox CoreScript source, no decompiled or
disassembled output, and no Roblox art. The visual design, palette, sizes and
module structure are rustblox choices, called out below.

## 1. Scope

This spec covers:

- the client-only `CoreGui` service: creation, boot order, protection from
  place scripts and placement above `PlayerGui` in the draw order;
- the **public** core UI API surface implemented by rustblox:
  `GuiService:GetGuiInset()`, `GuiService.TopbarInset`,
  `GuiService.MenuIsOpen`, `GuiService:SetMenuIsOpen`,
  `GuiService:SetTopbarInset` (core-script only),
  `StarterGui:SetCoreGuiEnabled`, `StarterGui:GetCoreGuiEnabled`,
  `StarterGui:SetCore` and `StarterGui:GetCore`;
- the `CoreGuiType` values rustblox implements and the stored-but-unused
  values it accepts;
- the standard GUI/input mechanisms the modules use: `ScreenGui` layers,
  `TextButton.Activated`, `TextBox` focus and text entry, `UserInputService`
  and `ContextActionService` bindings and the reserved core binding priority;
- the topbar inset and its effect on `ScreenGui` layout and input coordinates;
- user-supplied core script directories (`--corescripts-dir` and the library
  configuration), their manifest/order rules, compile failure handling and
  fallback;
- the embedded modules: topbar, player list, backpack/hotbar, chat, escape
  menu, notifications, health display and the loading overlay. Their visual
  language is specified separately in `docs/spec/ui-design.md`.

Out of scope:

- chat channels, whispers, filtering, moderation, localization and the
  TextChatService data model;
- the complete Roblox settings menu (graphics, input, account, privacy),
  `StarterGui:SetCore("ResetButtonCallback")` and the rest of the `SetCore`
  key set;
- team switching, spectator mode, the emotes/avatar-switcher/captures menus
  and experience shop;
- tool activation, equipping and unequipping; the hotbar records a selection
  but does not equip a `Tool` because the host has no tool system yet;
- mobile core touch controls, gamepad navigation of the core UI, VR core UI
  and touch-button creation for core actions;
- Roblox's own CoreScript implementation, its assets, its exact measurements
  and its private `CoreGui` instances.

## 2. Sources

Public documentation was read at the 2026-12-10 snapshot used by the other
specs in this directory. No decompiled or disassembled output, no tracker
assets and no Roblox CoreScript source were used.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, `StarterGui`: <https://create.roblox.com/docs/reference/engine/classes/StarterGui> | `SetCoreGuiEnabled`, `GetCoreGuiEnabled`, `SetCore`, `GetCore` |
| S2 | Roblox Creator Hub, `CoreGuiType` enum: <https://create.roblox.com/docs/reference/engine/enums/CoreGuiType> | Item names and order |
| S3 | Roblox Creator Hub, `GuiService`: <https://create.roblox.com/docs/reference/engine/classes/GuiService> | `GetGuiInset`, `TopbarInset`, `MenuIsOpen`, `SetMenuIsOpen` |
| S4 | Roblox Creator Hub, `ScreenGui`, `LayerCollector` and `GuiObject`: <https://create.roblox.com/docs/reference/engine/classes/ScreenGui> | `Enabled`, `DisplayOrder`, `IgnoreGuiInset`, `AbsoluteSize`, `Activated`, `Visible` |
| S5 | Roblox Creator Hub, `UserInputService` and `ContextActionService`: <https://create.roblox.com/docs/reference/engine/classes/UserInputService>, <https://create.roblox.com/docs/reference/engine/classes/ContextActionService> | `InputBegan`, `GetFocusedTextBox`, `BindActionAtPriority`, `GetAllBoundActionInfo` |
| S6 | Roblox Creator Hub, `TextBox`: <https://create.roblox.com/docs/reference/engine/classes/TextBox> | `CaptureFocus`, `ReleaseFocus`, `FocusLost`, `ClearTextOnFocus`, `PlaceholderText` |
| S7 | Roblox Creator Hub, `Players` and `Player`: <https://create.roblox.com/docs/reference/engine/classes/Players> | `LocalPlayer`, `GetChildren`, `DisplayName`, `Team`, `Backpack`, `Character` |
| S8 | Roblox Creator Hub, *In-experience UI containers*: <https://create.roblox.com/docs/ui/in-experience-containers> | Layer behaviour and core UI above place layers |
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041` | Member signatures, security tags and the pinned `CoreGuiType` numeric values |

Only the allowed tracker file was consulted. The tracker dump is not vendored.

## 3. Terms and decisions

- **Core UI host**: the Rust side in `rbx-coregui` that creates `CoreGui`,
  installs the module `LocalScript`s, protects the tree and owns the core
  registry.
- **Core module**: one original Luau `LocalScript` from `rbx-corescripts` or a
  user-supplied directory. Modules communicate through `CoreGui` attributes,
  never through shared Lua state.
- **Core binding**: a `ContextActionService` binding created by a core module.
  Core bindings use a reserved priority, are hidden from inspection and are
  not removed by place-script unbinds.
- **Topbar inset**: the top-left GUI inset `(0, topbar height)` derived from
  `GuiService.TopbarInset`.
- Where this document says **Decision**, the public sources do not define the
  behaviour or define it only for the proprietary implementation. The decision
  is the canonical rustblox contract. **rustblox choice** marks a visual or
  measurement choice with no public contract.

## 4. The `CoreGui` service

### 4.1 Creation and boot order

`CoreGui` is created in a **client** script context, lazily, by the core UI
host. The host installs one `CoreScripts` folder containing one `LocalScript`
per module. The embedded boot order is fixed:

1. `Topbar`
2. `PlayerList`
3. `Backpack`
4. `Chat`
5. `Health`
6. `Notifications`
7. `EscapeMenu`
8. `Loading`

`ScriptContext::boot` starts marked core scripts before every place script,
then drains the normal deferred/resumption work. A core module created later
never runs ahead of the boot set. A server context has no `CoreGui` and
`GET`ting the service from a server script fails normally.

**Decision:** modules see the ordinary client tree. `game:GetService("CoreGui")`
is allowed only while a marked core script is running; a place script gets a
runtime error from `GetService` and `nil` from `FindService`. This mirrors the
publicly documented restricted access without exposing the protected tree.

### 4.2 Protection

The whole `CoreGui` subtree is protected from place scripts:

- `Instance:Destroy` on a protected instance raises an error and changes
  nothing.
- Writing `Parent` on a protected instance, or moving any instance under the
  protected tree, raises an error.
- Core scripts may create, delete and reparent their own objects.

The `CoreGui` service itself is a `Service`-locked instance, so it cannot be
destroyed through the tree even without the protection list.

### 4.3 Draw order

`CoreGui`'s direct `ScreenGui` children are ordinary GUI layers. The player
gives every layer under `CoreGui` a higher cross-screen paint band than
`PlayerGui`/`StarterGui` layers, then orders the layers inside each band by
`ScreenGui.DisplayOrder`. Core UI therefore paints above every place layer even
when the place sets `DisplayOrder` to `2147483647`, while the core layers keep
their relative order. The band is a Decision: the public API does not assign
core layers a numeric `DisplayOrder`, only the guarantee that core UI is in
front of place layers. Core layers do not appear as children of `PlayerGui`, so
a place script can neither enumerate nor reorder them.

**Measured, 2026-12-12 (with the real CoreScripts).** A place `ScreenGui`
(`DisplayOrder = 100`) holding an opaque `Frame` painted `255,0,0` at the centre
of the screen was captured twice, headless at 1280x720, with `--corescripts
roblox`: once plain, once with the escape menu open through a scripted Escape.

| Sample | Plain | Menu open |
|:-------|:------|:----------|
| centre of the red frame (640,360) | `255,0,0` | `39,0,0` |
| (520,240), inside the frame | `255,0,0` | `39,0,0` |
| (760,480), inside the frame | `255,0,0` | `39,0,0` |

The band holds: the place layer cannot reach its own colour where the core UI
covers it. What remains is the escape menu's `Scrim`/sheet alpha, which lets
**15%** of the place colour through (`255 → 39`). That is the menu's authored
transparency, not a paint-order defect — a place label therefore stays faintly
visible *through* the sheet, never above it. Do not "fix" this by making the
sheet opaque; match the reference's scrim alpha instead.

The embedded modules use these display orders (rustblox choice):

| Module | `ScreenGui` name | `DisplayOrder` |
|:-------|:-----------------|---------------:|
| Loading | `CoreLoading` | 5 |
| Topbar | `CoreTopbar` | 10 |
| Player list | `CorePlayerList` | 20 |
| Chat | `CoreChat` | 30 |
| Backpack/hotbar | `CoreBackpack` | 40 |
| Escape menu | `CoreEscapeMenu` | 50 |
| Notifications | `CoreNotifications` | 60 |
| Health | `CoreHealth` | 70 |

All embedded layers set `IgnoreGuiInset = true`, so they position against the
full client area; the topbar occupies the top `TOPBAR_HEIGHT` pixels and the
other modules place themselves around it.

## 5. Public API surface

### 5.1 `GuiService:GetGuiInset()`

Returns two `Vector2` values:

```text
topLeft     = (0, GuiService.TopbarInset.Height)
bottomRight = (0, 0)
```

The value is evaluated when the method runs, from the current registry. It is
the same inset the player passes to `ScreenGui` layout and to input coordinate
conversion. A context without an installed core UI returns zero vectors.

The default topbar height before a module reports is
`DEFAULT_TOPBAR_HEIGHT = 40` logical pixels. The embedded topbar reports its own
laid-out height, which is also 40.

### 5.2 `GuiService.TopbarInset`

A read-only `Rect`. It describes the topbar area:

```text
Rect(0, 0, viewport width, topbar height)
```

The initial value is `Rect(0, 0, 0, 40)`: the height is reserved from boot, and
the width is reported once the topbar has laid out. The embedded topbar calls
`GuiService:SetTopbarInset` at the start of its body using the camera viewport
width (or 1920 when there is no camera) and again whenever its `AbsoluteSize`
changes.

`GuiService:SetTopbarInset(rect)` is implemented but restricted to marked core
scripts, matching the reference member's `RobloxScriptSecurity`. A place script
raises an error. Writing `TopbarInset` directly is a read-only error.

### 5.3 `GuiService.MenuIsOpen` and `GuiService:SetMenuIsOpen(open, menuName?)`

`MenuIsOpen` is a read-only boolean maintained by `SetMenuIsOpen`. The embedded
escape menu calls `SetMenuIsOpen(true, "EscapeMenu")` when it opens and
`SetMenuIsOpen(false, "EscapeMenu")` when it closes or when Leave is chosen.
`SetMenuIsOpen` accepts the optional menu name but rustblox only records the
boolean; the name is not otherwise observable. The reference declares the
method `RobloxScriptSecurity`; rustblox exposes it to scripts as requested by
the owner. A context without a core UI raises the usual client-only error.

### 5.4 `StarterGui:SetCoreGuiEnabled` and `GetCoreGuiEnabled`

Signatures:

```lua
StarterGui:SetCoreGuiEnabled(coreGuiType: Enum.CoreGuiType, enabled: boolean)
local enabled = StarterGui:GetCoreGuiEnabled(coreGuiType: Enum.CoreGuiType)
```

The registry stores one boolean per `CoreGuiType` item, defaulting to `true`.
Writing `All` fills every item with the same value. Writing a single item
leaves the `All` slot untouched, so `GetCoreGuiEnabled(All)` reports the last
`All` write (default `true`) rather than recomputing the conjunction of the
other items. **Decision:** this keeps `GetCoreGuiEnabled` a plain registry read
and avoids making a script write to `Chat` silently change the `All` answer. The
embedded modules never depend on the aggregate value.

Implemented items:

| Item | Effect |
|:-----|:-------|
| `PlayerList` | Hides the topbar Players toggle; Tab does nothing; the panel closes. |
| `Health` | Hides the health bar. |
| `Backpack` | Hides the topbar Bag toggle and the hotbar; the selected slot is kept. |
| `Chat` | Hides the topbar Chat toggle; Slash/Return do not open chat; an open panel closes. |
| `All` | Writes all ten stored items. |

The remaining pinned items (`EmotesMenu`, `SelfView`, `Captures`,
`AvatarSwitcher`, `ExperienceShop`) are accepted and stored, but no rustblox
panel consumes them.

Core modules observe the setting by polling `GetCoreGuiEnabled` on short
`task.wait` intervals and by reacting to their own `CoreGui` attributes. A
change therefore reaches the visible tree within the next polling slice
(0.2 s at the current design). The modules themselves are not destroyed.

### 5.5 `StarterGui:SetCore` and `GetCore`

The implemented minimal key set is:

| Method | Key | Value |
|:-------|:----|:------|
| `SetCore` | `SendNotification` | Table with string `Title`, string `Text`, optional string `Icon` and optional number `Duration` (clamped to 1–10 seconds, default 5). |
| `GetCore` | `Version` | The rustblox implementation version string. |
| `GetCore` | `Notification` | The oldest queued notification as a table, or `nil` when the queue is empty. **rustblox extension** used by the notifications module. |

Any other key raises `SetCore: <key> is not a supported core feature` or
`GetCore: <key> is not a supported core feature`. Malformed notification tables
raise an argument error. The queue holds at most 32 payloads; the oldest is
dropped when it overflows. `SetCore` and `GetCore` require the client core UI
registry and raise the client-only error on a server or a context without one.

**Decision:** `GetCore("Notification")` is a rustblox-only key. It exists so the
notifications module can drain the public `SendNotification` queue without
inventing a second event surface. It is documented here and is not presented as
a Roblox key.

## 6. Input

### 6.1 Core GUI is a normal GUI layer

The core `ScreenGui`s are mapped into the same `GuiScene` as place layers. A
pointer press over a core button is hit-tested first because the core layer's
display order band is above `PlayerGui`. The normal GUI sink rules apply:
`TextButton` defaults to `InputSink.Activate`, a full-screen scrim uses
`Active = true` to block clicks behind it, and `gameProcessedEvent` is true for
a press the GUI layer consumed. Keyboard input goes to the focused core
`TextBox` exactly like a place `TextBox`.

### 6.2 Core `ContextActionService` bindings

Core modules bind their keys through
`ContextActionService:BindActionAtPriority` with priority 3000. The script host
recognises the calling script as a marked core script and installs the binding
at `CORE_ACTION_PRIORITY = i32::MAX`, ignoring the supplied number. Place
scripts are clamped to `ContextActionPriority.High = 3000`, so a core binding
runs first on a shared input.

Core bindings are **protected**:

- `GetBoundActionInfo` and `GetAllBoundActionInfo` omit them, and stack-order
  numbers count only place bindings;
- `UnbindAction` on a core name is a no-op;
- `UnbindCoreAction` by the core script that owns the binding removes it;
  place scripts cannot call it, and `UnbindAction` never reaches it;
- `UnbindAllActions` removes only place bindings and preserves core bindings
  and their in-progress claims.

This is the smallest mechanism that gives the core UI deterministic priority
without changing the priority values a place script can use. The public
inspection API therefore keeps its documented shape for place scripts.

The embedded bindings are:

| Action | Inputs | Behaviour |
|:-------|:-------|:----------|
| `RustbloxCoreEscape` | `Escape` (Begin) | Toggles the escape menu; sinks the input. |
| `RustbloxCorePlayerList` | `Tab` (Begin) | Toggles the player list when `CoreGuiType.PlayerList` is enabled; sinks. |
| `RustbloxCoreChat` | `Slash`, `Return` (Begin) | Opens and focuses chat when `CoreGuiType.Chat` is enabled and no other `TextBox` is focused; sinks. |

Number keys `One`–`Zero` select hotbar slots through a
`UserInputService.InputBegan` connection, not a core binding, so the event
still reaches place scripts with the normal processed flag. The handler ignores
a processed event and any focused `TextBox`.

### 6.3 Inset and pointer space

`InputObject.Position` is GUI space: full-window coordinates minus the top-left
GUI inset (`docs/spec/input.md` section 3.5). The core layers ignore the inset
for layout, so the player's hit tester adds the inset back before the core layer
hit test. The same rule makes a core button at the top of the window reachable
with a negative GUI-space Y.

## 7. Embedded modules and visuals

The visual identity is rustblox's own. The full token table, type, spacing and
radius scales, elevation, interaction states and component inventory are in
`docs/spec/ui-design.md`. In short: opaque neutral surfaces with a one-pixel
border, one rust-orange accent, semantic success/warning/danger used only for
status, the system font, radii from 4/8/12 and spacing from the 2–32 scale.
Every icon is drawn as GuiObjects by `components.luau`; no image assets are
loaded.

Each module is assembled from `theme.luau` and `components.luau` inside one
local scope (`rbx_corescripts::ui_prelude_source` is the same prelude). The
fragments are not separate scripts: modules still share no Lua state and
communicate only through `CoreGui` attributes.

### 7.1 `Topbar`

A 40-pixel `surface` strip with a one-pixel bottom hairline. From the left: an
icon-only hamburger with the hover label `Menu (Esc)`, a `VersionBadge` (the
geometric rustblox mark plus `v<version>` from `GetCore("Version")`), a
hairline, then icon-only `Chat`, `Players` and `Bag` buttons with hover labels.
The buttons flip `CoreGui` attributes (`RustbloxMenu`, `RustbloxChat`,
`RustbloxPlayerList`, `RustbloxBackpack`); they do not open panels directly.
The right edge has an 18-pixel round `warning` badge showing the active
notification count from `RustbloxNotifications`. The script reports
`TopbarInset` and hides the three panel toggles (and closes their panels) when
the matching `CoreGuiType` is disabled.

### 7.2 `PlayerList`

A 292×360 `surface` panel at the top-right, below the topbar. The header has a
left `Players` title and a muted `Tab` hint over a hairline. Rows are 32 pixels
with a left display name and right metadata: `@name`, the team name when
`Player.Team` is set, and the literal ping placeholder `ping --` (the
participant/ping API is not implemented). The local player's row uses the
accent and a 2-pixel accent edge. Rows are rebuilt every 0.25 s while open.

### 7.3 `Backpack`

Ten 48×48 squared slots in a bottom-centred horizontal `UIListLayout`, 4 pixels
apart and 12 pixels above the bottom edge. Every slot shows its number in the
top-left and the name of the corresponding `Tool` child of
`LocalPlayer.Backpack` below it. The selected slot uses a lighter surface, an
accent number and a 2-pixel accent edge. Clicking a slot or pressing its number
key records the selection. **Tool activation is not implemented**: no `Tool` is
equipped or unequipped.

### 7.4 `Chat`

A 420-pixel-wide `UI.Panel` surface anchored at the bottom-left, above the
health bar and the hotbar, with `Theme.radius.lg` corners and the standard
border band. Its height is `clamp(floor(viewport height * 0.35), 128, 300)`
pixels, reduced when the space between the topbar and the health bar is
smaller; it never overlaps the topbar, health bar or hotbar. A header row holds
the title in `Theme.type.small` and the `Enter to send · Esc to close` hint in
`Theme.type.micro`/`textMuted`, a `ScrollingFrame` log fills the middle and a
single-line `TextBox` in `raised` occupies the bottom row. The input carries a
one-pixel `border` stroke and a two-pixel accent `UI.FocusRing` while focused.
The log keeps the newest 64 messages, wraps long lines, follows new messages to
the bottom, and scrolls with the wheel or a pointer drag; it retains its
history while the panel is closed.

Return or Slash opens the panel and focuses the input. Typing goes only to the
focused `TextBox`; the GUI layer marks the key events processed, so place
`ContextActionService` bindings and `UserInputService` handlers see
`gameProcessedEvent = true`, and the default movement controller publishes a
zero move vector instead of reading the physically held keys. Enter sends the
current text as `[name]: <text>`, where `name` is `LocalPlayer.DisplayName`,
then `LocalPlayer.Name`, then `You`; the box clears and the panel stays focused
and open for a few seconds. A send schedules a four-second idle close, reset by
another send and postponed while the input contains text. Escape (a
`FocusLost` without Enter) closes the panel immediately.

A core module or the host appends a system line by writing a non-empty string
to the `RustbloxChatSystem` attribute on `CoreGui`. The module consumes it,
renders `[System]: <text>` in the muted colour, and clears the attribute so the
same text can be sent again. The log is local to this module. There are no
channels, whispers, filtering or moderation hooks.

### 7.5 `EscapeMenu`

A centred 380×360 modal over a dimming full-screen scrim (`Active = true`). The
header is left-aligned: a `Menu` title, a `rustblox core UI` subtitle, a
hairline and a top-right icon-only close button. The main page has three
40-pixel, left-aligned rows — `Resume`, `Settings` and `Leave` — with muted
shortcut/detail text on the right. Only `Leave` uses the danger surface,
danger text and danger border. A footer holds the version badge and an
`Esc to close` hint. Settings is a documented stub: it shows a `Sound: On/Off`
row writing `RustbloxMuted` (the player zeroes the audio mix while true), a
`Back` row and a note that the remaining settings are not implemented.
`Resume` closes the panel. `Leave` sets `RustbloxLeave`, which the window host
turns into a close of the session; the headless engine exposes the request
through `Engine::core_gui_leave_requested`.

### 7.6 `Notifications`

A right-aligned 300-pixel stack 16 pixels below the topbar, holding 64-pixel
toasts. The module polls `StarterGui:GetCore("Notification")`; a received
payload becomes a raised toast with a 2-pixel accent tone edge, its title and
its body, and a `task.delay` destroys it after its duration. The module
maintains the active-toast count in `RustbloxNotifications`; the topbar badge
reads that attribute. `Icon` is accepted by the registry but not drawn: the
embedded UI uses no external art.

### 7.7 `Health`

A bottom-left 196×22 block above the hotbar. It finds the local player's
`Humanoid` through `LocalPlayer.Character:FindFirstChildOfClass("Humanoid")`
and sets a single numeric label `Health <n> / <max>` above a 4-pixel rounded
status bar whose fill is `health / maxHealth` within 0–1. The fill is `success`
above 50%, `warning` from 20% to 50% and `danger` below 20%. It hides when
there is no local humanoid or `CoreGuiType.Health` is disabled.

### 7.8 `Loading`

A full-screen opaque `canvas` layer at `DisplayOrder` 5. It is hidden by
default and appears only while `CoreGui:GetAttribute("RustbloxLoading")` is
true; the optional string attribute `RustbloxLoadingText` replaces the
`Loading` caption. It draws the geometric rustblox mark, the product name, the
caption and a 160×2 accent progress bar that cycles while visible. The overlay
and its text attribute are rustblox extensions, not public Roblox API, and are
documented in `docs/spec/ui-design.md`.

## 8. User-supplied core scripts

### 8.1 Configuration

- Library: `Engine::set_core_scripts_dir(Option<PathBuf>)` before
  `Engine::boot()`, or `rbx_coregui::CoreScriptConfig::from_directory`.
- Command line: `--corescripts-dir <DIR>` on the headless `run`, `session` and
  windowed `play` commands. The flag is rejected with `play --join`.
- Unset: the embedded original modules in `rbx-corescripts`.

**Clean-room rule.** rustblox never downloads, bundles or vendors Roblox's
CoreScripts. The directory is supplied by the user. A user-supplied set runs
only as far as rustblox's script-visible API matches the files it contains;
unsupported APIs fail as ordinary script errors.

### 8.2 Order

1. If `<DIR>/corescripts.manifest` exists, each non-empty, non-`#` line names
   one file, relative to `<DIR>`, in boot order. A listed file that is absent or
   unreadable is reported and skipped.
2. Otherwise every direct `<DIR>/*.luau` child is loaded in ascending file-name
   order.

The script instance name is the file stem. Only the set in the directory is
used; embedded modules are not merged in.

### 8.3 Compile failures and fallback

Every external file is compiled with `ScriptContext::compile_source` before any
script is installed:

- a file that fails to compile is reported **once** with its file name and
  skipped; the remaining files still install;
- if no external file compiles (including an empty or unreadable directory),
  the whole set falls back to the embedded modules with a warning naming the
  directory and stating that the embedded set is used.

Warnings are collected on `CoreGui::warnings` and surfaced as
`Engine::core_gui_warnings`; the windowed and headless runners print them as
`warning: ...` lines. A failed install (for example a non-client context) is a
typed `CoreGuiError` and leaves place scripts running without core UI.

## 9. Acceptance and tests

Default tests (no GPU/display/network):

- `crates/rbx-coregui/tests/loader.rs` covers the embedded install, script
  order, registry defaults, `All` semantics, topbar inset, menu state,
  notification FIFO/bound, manifest order, missing-file warnings, compile
  failure fallback, double install and server refusal.
- `crates/player/tests/coregui.rs` covers boot creating `CoreGui` and the
  topbar, Tab toggling the player list, Escape opening the menu, the chat
  panel's geometry against the topbar, health bar and hotbar, sending exactly
  one `[name]: text` line and clearing the input, the idle close, Escape
  closing the panel, wheel scrolling of an overflowing log, system-message
  appends, processed keyboard input while the chat input is focused, caret and
  selection rendering, `SetCoreGuiEnabled(Chat,false)` hiding the toggle and
  panel, `TopbarInset`/`GetGuiInset` pushing a place `ScreenGui` down,
  `SendNotification` reaching the notification module, external marker
  scripts, broken-file warnings and the embedded fallback.
- `crates/player/tests/player_module.rs` checks that typing `W` into the chat
  input does not move the character through the scripted controls.
- `crates/player/tests/gui_signals.rs` exercises a place button below the
  topbar with the real core inset.
- `crates/player/tests/ui_design.rs` snapshots the token table and the
  component instance properties, proves no visible label is clipped,
  ellipsised, dropped or outside its clip at 1280x720 with the player list and
  escape menu open, and carries the ignored design screenshot.

The ignored `gpu_screenshots_the_ui_design` test renders the topbar, hotbar,
open player list and open escape menu through the window overlay pass and
writes `target/ui-design.png`; it requires a GPU adapter. The older ignored
`gpu_screenshots_the_topbar_and_escape_menu` test still writes a temporary
frame.

## 10. What remains

- Chat channels, whispers, `TextChatService`, message filtering, moderation,
  localization and rich text.
- The complete settings menu: volume slider, graphics quality, input and
  account pages. Only the mute toggle is wired.
- Team switching, spectator mode and the team column's interactions.
- Tool activation/equip/unequip and the backpack's relationship with the
  character. The slot state is kept.
- Notification icons, click actions and `SetCore` keys such as
  `ResetButtonCallback`, `TopbarEnabled`, `ChatEnabled` and
  `PlayerListButtonVisible`.
- Mobile core touch controls, gamepad navigation of core panels, core touch
  buttons and VR core UI.
- The `EmotesMenu`, `SelfView`, `Captures`, `AvatarSwitcher` and
  `ExperienceShop` panels; their toggles are stored only.
- `CoreGui` replication to other clients; the service is intentionally
  client-local and not replicated.
