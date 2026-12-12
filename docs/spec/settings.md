# Client settings (`UserGameSettings`, `settings()`)

## 1. Scope

This spec covers the client-side user settings the official desktop client
persists between sessions:

- the `UserSettings()` and `settings()` script objects, the
  `UserGameSettings` service they expose, and the legacy `GameSettings` alias;
- the `settings().Rendering` table that drives the renderer quality level;
- the on-disk document, its values and the write/load rules;
- the engine effects each setting has: audio master gain, renderer quality,
  native camera sensitivity and inversion, movement and camera modes, the
  window's fullscreen state, and the accessibility values consumed by
  CoreScripts.

Out of scope: Studio settings, VR device setup, microphone/camera device
selection and the platform-specific window manager.

## 2. Sources

| ID | Source | Used for |
|----|--------|----------|
| S1 | Roblox Creator Hub, `UserGameSettings` and `UserSettings` class references, <https://create.roblox.com/docs/reference/engine/classes/UserGameSettings> | Member list, types, default values, method semantics |
| S2 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, tracker commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041` | Exact member names, value types, enum types, tags and security |
| S3 | Observed official-client profile: `$HOME/.var/app/org.vinegarhq.Sober/data/sober/appData/GlobalBasicSettings_13.xml` written by the pinned desktop client | Document layout, element spelling, which properties are serialized, `Name = GameSettings`, token/int/float/Vector2 encoding |
| S4 | Roblox CoreScripts in the 0.750 source tree: `Modules/Settings/Pages/GameSettings.lua`, `Modules/Settings/SettingsHub.lua`, `Modules/InGameMenu/Components/GameSettingsPage/*`, `CoreScripts/PerformanceStatsManagerScript.lua` | Which members the real settings UI reads and writes, the quality mapping and the dedicated change events |
| S5 | `DefaultClientSettings`/`PCDesktopClient` bucket (cached locally), plus black-box observations of the desktop client | Default shape of the client environment and the fullscreen toggle |

No decompiled or disassembled code is used. The observed profile in S3 is a
user settings file, not engine code.

## 3. `UserSettings()` and `settings()`

Both globals are **functions** returning one stable table per VM.

```lua
local gameSettings = UserSettings():GetService("UserGameSettings")
local legacy = UserSettings().GameSettings
local rendering = settings().Rendering
```

- `UserSettings():GetService("UserGameSettings")`, `UserSettings().GameSettings`
  and `settings():GetService("GameSettings")` all return the same live object.
  Writes through any alias are visible through the others.
- `settings():GetService(name)` for an unknown name returns a stable writable
  table, as the legacy client does for `PhysicsSettings` and similar internal
  settings objects.
- `UserSettings():IsUserFeatureEnabled(name)` is the per-user feature bucket:
  a boolean fast flag with that name, or `false` when the client has no such
  value. It never raises for an unknown feature name.
- `UserSettings():Reset()` restores every known property to its documented
  default and persists the document.
- `UserSettings():SaveState()` writes the document immediately. A normal
  property write already writes it; `SaveState` exists for CoreScripts that
  call it on menu close.

### 3.1 `UserGameSettings` members

The object answers reflected properties, methods and events through script
member syntax. A write updates the store, persists the document and fires the
matching property signal, then `Changed` and the dedicated event when one
applies.

Functions (S1/S2):

| Member | Behaviour |
|--------|-----------|
| `GetCameraYInvertValue()` | `-1` when `CameraYInverted`, otherwise `1`. The native camera multiplies pitch by this value. |
| `SetCameraYInvertVisible()` | Marks the inverted-camera row available by setting `IsUsingCameraYInverted = true`. The official `BaseCamera` calls this when the camera module loads. |
| `SetGamepadCameraSensitivityVisible()` | Same availability marker for the gamepad sensitivity row. |
| `InFullScreen()` | Current `Fullscreen` state. |
| `InStudioMode()` | Always `false` in the player. |
| `GetDefaultFramerateCap()` | `60`. |
| `GetTutorialState(id)` / `SetTutorialState(id, value)`, `GetOnboardingCompleted(id)` / `SetOnboardingCompleted(id)`, `ResetOnboardingCompleted(id)` | Present with the documented signatures; the offline player answers `false`/no-op because it has no onboarding backend. |

Events:

| Event | Arguments |
|-------|-----------|
| `GetPropertyChangedSignal(property)` | none |
| `Changed` | the property name |
| `FullscreenChanged` | `isFullscreen: bool` |
| `PerformanceStatsVisibleChanged` | `isPerformanceStatsVisible: bool` |
| `StudioModeChanged` | `isStudioMode: bool` (never fires in the player) |
| `VideoRecordingChangeRequest` | never fires; present because CoreScripts connect to it |

Property reads and writes use the reflected types. Enum properties accept an
`EnumItem` of the right enum; for compatibility with the real settings UI a
bare number is also accepted and treated as the enum's numeric value. A write
with the wrong type raises a Lua error instead of silently converting.

Numeric rules:

- `MasterVolume`, `MasterVolumeStudio` and `PreferredTransparency` clamp to
  `0..1`.
- `MouseSensitivity` and `GamepadCameraSensitivity` clamp to non-negative
  values; `NaN` becomes `1`.
- `SavedQualityLevel` clamps to `0..10`.
- `GraphicsQualityLevel` clamps to `0..21`.
- `UIScaleMultiplierHundredths` clamps to `0..200`.

Derived values (observed UI writes, S4):

- Writing `MouseSensitivity` writes both
  `MouseSensitivityFirstPerson = (v, v)` and
  `MouseSensitivityThirdPerson = (v, v)`.
- Writing either per-camera vector writes `MouseSensitivity = Vector.X`.
  This keeps the scripted `PlayerModule` and the native controller in sync;
  the official camera listens to `MouseSensitivity` while the settings UI
  edits the vectors.
- Writing `ComputerCameraMovementMode`, `ComputerMovementMode`,
  `TouchCameraMovementMode` or `TouchMovementMode` sets the matching
  `...Changed` boolean.
- Writing `SavedQualityLevel` recomputes `settings().Rendering.QualityLevel`.

### 3.2 `settings().Rendering`

`Rendering` is a live table, not a snapshot.

| Member | Behaviour |
|--------|-----------|
| `QualityLevel` | Renderer level, `0` = Automatic, `1..21` manual. Read/write. |
| `GetQualityLevel()` | Same value. |
| `EditQualityLevel` / `GetEditQualityLevel()` | Same value in the player; Studio's independent edit level is not modelled. |
| `SavedQualityLevel` / `GetSavedQualityLevel()` | The persisted `UserGameSettings.SavedQualityLevel` token. |
| `GraphicsQuality` | Alias of `QualityLevel`. |
| `EnableFRM` | Always `false`; accepted when written. |
| `MeshCacheSize`, `MeshPartDetailLevel` | Zero/placeholder settings; accepted when written. |
| `GetMaxQualityLevel()` | `22`. Levels are zero-based in this API, so `21` is the highest usable level; the settings UI maps its manual slider with `GetMaxQualityLevel() - 1`. |
| `SetQualityLevel(level)`, `SetEditQualityLevel(level)` | Write the renderer level. |
| `SetSavedQualityLevel(token)` | Write the saved quality token. |
| `SetMeshCacheSize(size)` | No-op. |
| `GetPropertyChangedSignal(name)` / `Changed` | Change notifications for these members. |

Writing `QualityLevel > 0` mirrors the value into the persisted
`GraphicsQualityLevel`, so a restart reproduces the level without the UI
having to run first. Automatic (`0`) does not overwrite the last concrete
level.

## 4. The document

The player keeps one file:

```text
<data-dir>/GlobalBasicSettings_13.xml
```

`<data-dir>` is the same directory the local service backends use
(`--data-dir`, default `./rbx-data`). The official client keeps the same file
name in its application data directory; a rustblox profile is therefore
self-contained and never points at the official install by default.

### 4.1 Layout

The document is a version-4 Roblox XML model with one `UserGameSettings`
item. Observed official shape (S3):

```xml
<roblox xmlns:xmime="http://www.w3.org/2005/05/xmlmime"
        xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
        xsi:noNamespaceSchemaLocation="http://www.roblox.com/roblox.xsd" version="4">
  <External>null</External>
  <External>nil</External>
  <Item class="UserGameSettings" referent="RBX...">
    <Properties>
      <float name="MasterVolume">0.2</float>
      <token name="SavedQualityLevel">3</token>
      <Vector2 name="MouseSensitivityFirstPerson">
        <X>4</X>
        <Y>4</Y>
      </Vector2>
      <string name="Name">GameSettings</string>
    </Properties>
  </Item>
</roblox>
```

Value encoding:

| Element | Meaning |
|---------|---------|
| `bool` | `true` / `false` |
| `int`, `int64` | decimal integer |
| `float`, `double` | decimal float |
| `token` | the enum item's numeric value |
| `string` | XML-escaped text; empty elements are empty strings |
| `Vector2` | `<X>` and `<Y>` child elements |

The writer emits known serialized properties in name order, then the
instance metadata the official file carries (`AttributesSerialize`,
`Capabilities`, `DefinesCapabilities`, `Name`, `SerializedOverrides`,
`SourceAssetId`). `Tags`/`SharedStrings` are omitted; they carry no settings
semantics. A parseable property the schema does not know is preserved and
written back, so a document from a newer client is not silently truncated.

### 4.2 Properties and defaults

Serialized unless marked runtime.

| Property | Type | Default |
|----------|------|---------|
| `MasterVolume` | float | `0.5` |
| `VoiceChatVolume`, `PartyVoiceVolume`, `HapticStrength` | float | `1` |
| `GamepadCameraSensitivity`, `MouseSensitivity` | float | `1` |
| `MouseSensitivityFirstPerson`, `MouseSensitivityThirdPerson` | Vector2 | `(1, 1)` |
| `CameraYInverted` | bool | `false` |
| `SavedQualityLevel` | SavedQualitySetting token | `Automatic` (0) |
| `GraphicsQualityLevel` | int | `0` (automatic until the UI resolves one) |
| `QualityResetLevel` | int | `0` |
| `GraphicsOptimizationMode` | GraphicsOptimizationMode token | `Balanced` (1) |
| `MaxQualityEnabled` | bool | `false` |
| `Fullscreen` | bool | `false` |
| `StartMaximized` | bool | `false` |
| `StartScreenPosition` | Vector2 | `(20, 20)` |
| `StartScreenSize` | Vector2 | `(800, 600)` |
| `FramerateCap` | int | `-1` |
| `PreferredTransparency` | float | `1` |
| `ReducedMotion` | bool | `false` |
| `PreferredTextSize` | PreferredTextSize token | `Medium` (1) |
| `UIScaleMultiplierHundredths` | int | `100` |
| `UiNavigationKeyBindEnabled` | bool | `true` |
| `PerformanceStatsVisible`, `OnScreenProfilerEnabled`, `MicroProfilerWebServerEnabled` | bool | `false` |
| `ChatVisible` | bool | `true` |
| `ChatTranslationEnabled` | bool | `false` |
| `ChatTranslationFTUXShown` | bool | `true` |
| `ChatTranslationToggleEnabled` | bool | `false` |
| `ChatTranslationLocale` | string | `en_us` |
| `PlayerListVisible` | bool | `false` |
| `PlayerNamesEnabled`, `BadgeVisible` | bool | `true` |
| `AllTutorialsDisabled`, `ReadAloud` | bool | `false` |
| `CompletedTutorials`, `OnboardingsCompleted`, `DefaultCameraID`, `gaID` | string | empty |
| `UsedCoreGuiIsVisibleToggle`, `UsedCustomGuiIsVisibleToggle`, `UsedHideHudShortcut` | bool | `false` |
| `VREnabled`, `HasEverUsedVR` | bool | `false` |
| `VignetteEnabled`, `VignetteEnabledCustomOption` | bool | `true` |
| `VRSmoothRotationEnabled`, `VRSmoothRotationEnabledCustomOption` | bool | `false` |
| `VRThirdPersonFollowCamEnabled`, `VRThirdPersonFollowCamEnabledCustomOption` | bool | `true` |
| `VRRotationIntensity` | int | `1` |
| `VRComfortSetting` | VRComfortSetting token | `Normal` (1) |
| `VRSafetyBubbleMode` | VRSafetyBubbleMode token | `NoOne` (0) |
| `PeoplePageLayout` | PeoplePageLayout token | `Card` (0) |
| `PlayerHeight` | float | `5` |
| `MasterVolumeStudio` | float | `1` |
| `RCCProfilerRecordFrameRate`, `RCCProfilerRecordTimeFrame` | int | `0` |
| `ControlMode` | ControlMode token | `MouseLockSwitch` (1) |
| `RotationType` | RotationType token | `MovementRelative` (0) |
| `ComputerCameraMovementMode`, `ComputerMovementMode`, `TouchCameraMovementMode`, `TouchMovementMode` | matching token | `Default` (0) |
| `ComputerCameraMovementChanged`, `ComputerMovementChanged`, `TouchCameraMovementChanged`, `TouchMovementChanged` | bool | `false` |
| `CameraMode` | CustomCameraMode token | `Default` (0) |
| Runtime only: `IsUsingCameraYInverted`, `IsUsingGamepadCameraSensitivity` | bool | `false` |
| Runtime only: `StudioPreferredTextSize` | PreferredTextSize token | `Medium` (1) |
| Runtime only: `MicroProfilerWebServerIP`, `MicroProfilerWebServerPort` | string/int | empty/0 |

`ControlMode` defaults to `MouseLockSwitch` because the pinned desktop
profile in S3 does, and the Shift toggle is otherwise inert.

### 4.3 Load and save rules

- A missing file is a first launch: the defaults are used and nothing is
  written until the first change.
- A malformed or undecodable document yields the defaults plus one warning;
  the client still starts. The warning is printed by the player and retained
  by `Engine::settings_warnings`.
- A property absent from the document keeps its default. Unknown properties
  with a known element type are retained.
- Every successful write saves the complete document immediately using a
  sibling `.tmp` file and an atomic rename. A write failure is recorded in
  the store and reported, but never rolls the in-memory value back.
- Loading a document with `SavedQualityLevel = Automatic` leaves the renderer
  automatic even when a stale `GraphicsQualityLevel` is present. A manual
  saved level uses the persisted `GraphicsQualityLevel` (or the page's
  integer mapping when it is `0`).

### 4.4 Quality mapping

The legacy settings page maps its 10-step manual slider to render levels with
`floor(21 * step / 10)`, snapping `20` to `21` and step `1` to `1`. The
in-game menu's manual slider maps levels `1..10` onto `1..21` with
`1 + (n - 1) * 20 / 9`. Both pages then write `settings().Rendering.QualityLevel`
explicitly; the store's automatic mapping uses the legacy page rule as the
fallback when a document has only `SavedQualityLevel`.

The legacy page keys its level table with
`tostring(GameSettings.SavedQualityLevel)`. Enum items therefore stringify as
`Enum.<EnumType>.<Item>` (`Enum.SavedQualitySetting.QualityLevel3`), and enum
tables as `Enum.<EnumType>`. Without that, opening the page falls back to the
highest manual level and rewrites the saved quality.

## 5. Engine effects

| Setting | Effect |
|---------|--------|
| `MasterVolume` | Multiplies the final device mix in `AudioHost::render_mix`/`render_mix_stereo`. `Sound.Volume` and script-visible playback state are untouched; `0` is silence. |
| `SavedQualityLevel` / `GraphicsQualityLevel` / `settings().Rendering.QualityLevel` | The `SceneSettings.quality` handed to the scene builder. `rbx-render` resolves it into shadow-map resolution, local-light count, post-effect support and mesh/LOD caps. |
| `MouseSensitivity`, `MouseSensitivityFirstPerson/ThirdPerson` | The native controller scales its base `0.005 rad/px` by the scalar. The scripted `PlayerModule` receives the same `MouseSensitivity` change signal and scales its `InputBinding`. |
| `CameraYInverted` / `GetCameraYInvertValue()` | Native pointer and touch pitch is multiplied by `-1`. |
| `ControlMode` | `MouseLockSwitch` enables the Shift mouse-lock toggle; `Classic` leaves it inert. |
| `RotationType` | `CameraRelative` makes the character face camera yaw; `MovementRelative` keeps movement-relative facing. |
| `ComputerMovementMode` | Consulted when the Player's `DevComputerMovementMode` is `UserChoice`; `ClickToMove` selects the native click-to-move path. A server-forced mode wins. |
| `ComputerCameraMovementMode` | `Orbital` selects `CameraType.Orbital`; `Classic`, `Follow` and `CameraToggle` use the custom follow camera. The controller only replaces a camera type it applied, so a script camera keeps control. |
| `Fullscreen`, `GuiService:ToggleFullscreen()` | Toggles the store value, fires `FullscreenChanged`, and asks the window host to enter/leave borderless fullscreen. Headless sessions record the value but have no window. |
| `PreferredTransparency`, `ReducedMotion`, `PreferredTextSize` | Read by CoreScripts and passed into the UIBlox/Foundation style settings. They affect menu/chrome surfaces, transitions and text scaling; the renderer does not apply a second transform. |
| `PerformanceStatsVisible` | Fires `PerformanceStatsVisibleChanged`; the CoreScripts performance overlay creates/destroys its stats frame from `StatsUtils.PerformanceStatsShouldBeVisible()`. |
| `OnScreenProfilerEnabled` | Persisted and signalled; the pinned client's native MicroProfiler is not drawn by rustblox, so the property has no visual overlay yet. |

The engine reads the store after each script frame and before the native
controller, GUI and scene snapshot, so a settings write takes effect on the
same rendered frame.

## 6. Settings UI reachability (clip semantics)

The real settings hub is a `ScrollingFrame` whose content frame has
`ClipsDescendants = true` and is taller than its window. A clipping
rectangle inside a scrolling canvas is expressed in **canvas coordinates**:
the rectangle moves with the content and the scrolling frame's own window
does the viewport clipping. Shifting the nested clip by `CanvasPosition`
would hide every row below the viewport height and make the camera and
controls rows unreachable. This is implemented in `rbx-gui`'s layout and
recorded in `gui-layout.md` section 10.3.

## 7. Test vectors

| ID | Input | Expected |
|----|-------|----------|
| S1 | Fresh store | `MasterVolume = 0.5`, `MouseSensitivity = 1`, `SavedQualityLevel = Automatic`, `ControlMode = MouseLockSwitch`, `ChatVisible = true` |
| S2 | `game.MasterVolume = 0.2` | one `MasterVolume` change; `Changed("MasterVolume")`; document contains `0.2`; next launch reads `0.2` |
| S3 | `game.MouseSensitivityFirstPerson = Vector2.new(0.3, 0.3)` | `MouseSensitivity = 0.3`, both vectors `(0.3, 0.3)` |
| S4 | `game.SavedQualityLevel = Enum.SavedQualitySetting.QualityLevel3` | saved changes to `3`; fallback render level `6` |
| S5 | `settings().Rendering.QualityLevel = 7` | render level `7`; `GraphicsQualityLevel = 7`; next launch keeps `7` |
| S6 | `game:GetCameraYInvertValue()` with `CameraYInverted = false/true` | `1` / `-1` |
| S7 | `game:SetCameraYInvertVisible()` | `IsUsingCameraYInverted = true` and its property signal fires |
| S8 | `GuiService:ToggleFullscreen()` | `Fullscreen` flips; `FullscreenChanged` receives the new boolean |
| S9 | Real settings page: second volume step | `MasterVolume = 0.2` in the store and document |
| S10 | Real settings page: manual graphics step 3 | `SavedQualityLevel = QualityLevel3`, render level `6` |
| S11 | Real settings page: camera sensitivity step 8 | `MouseSensitivityFirstPerson = (2.8, 2.8)`, native controller multiplier `2.8` |
| S12 | Restart the process with the S9–S11 document | values read back before the first script line; engine gain/quality/controller use them |

## 8. Known gaps

- `PerformanceStatsVisible` and `OnScreenProfilerEnabled` persist and signal,
  and the CoreScripts stats panel follows the visibility flag. The
  `Stats.PerformanceStats.*:GetValue()` hierarchy that feeds the panel with
  live counters is not implemented, so the panel shows placeholder values.
  The native MicroProfiler overlay (`Shift+F5` / the debug stats hotkeys) is
  not drawn.
- `ComputerCameraMovementMode.CameraToggle` uses the follow camera; the
  first-person toggle gesture itself is not implemented.
- `GetTutorialState`/`GetOnboardingCompleted` and their setters have no
  onboarding backend in the offline player.
- VR comfort settings are persisted and exposed to CoreScripts; VR device
  presentation is outside the player's scope.
