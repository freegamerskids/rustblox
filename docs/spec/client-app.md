# Client application layer: `PlayerModule`

Behavioural specification for the default client application scripts: the
`PlayerModule` ModuleScript, its `PlayerScriptsLoader` LocalScript and the
camera, control and click-to-move controllers they expose. The primary source
is Roblox's own `PlayerScripts` package from the pinned Studio build, loaded at
runtime from the git-ignored cache or an installed client. rustblox's original
Luau in `crates/rbx-corescripts` is the fallback when no Roblox source is
available. Neither copy is vendored.

## 1. Scope

This document covers:

- how the host selects and installs the default player scripts, and how
  `StarterPlayer.CreateDefaultPlayerModule` selects between them and the native
  controller;
- the Studio `PlayerScripts` project layout (`default.rbxp`,
  `PlayerScriptsLoader.rbxp`, `PlayerScriptsCommon.rbxp`) and the instance
  classes/properties it maps;
- the script-visible surface the default scripts rely on: `Player`,
  `UserGameSettings`, `UserInputService` (`PointerAction`), `ContextActionService`
  (`PlayerActions`), `RunService`, `Humanoid`, `Animator`, `Camera`,
  `PathfindingService` and `WorldRoot` casts;
- the headless policy, the live-join path and the failure behaviour;
- which documented methods are thin or missing, with the exact gaps.

Out of scope:

- the native controller used by headless sessions: `docs/spec/humanoid-character.md`
  sections 3.12-3.14 and section 8.5;
- input matching, `InputObject` fields, signal order and the
  `ContextActionService` stack: `docs/spec/input.md`;
- camera projection, the `CameraType` formulas and render consumption:
  `docs/spec/rendering.md` section 3.3;
- turnkey UI (topbar, backpack, chat): `docs/spec/coregui.md`;
- the window, frame loop and live join transport: `docs/spec/player-play.md`
  and `docs/spec/player-run.md`.

## 2. Sources

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, `StarterPlayer`, <https://create.roblox.com/docs/reference/engine/classes/StarterPlayer> | `CreateDefaultPlayerModule`, camera and control defaults |
| S2 | Roblox Creator Hub, `StarterPlayerScripts`, <https://create.roblox.com/docs/reference/engine/classes/StarterPlayerScripts> | the default multi-platform camera and control scripts, copied once per player |
| S3 | Roblox Creator Hub, `Player`, <https://create.roblox.com/docs/reference/engine/classes/Player> | `CameraMode`, `CameraMinZoomDistance`, `CameraMaxZoomDistance`, `DevComputerMovementMode`, `DevEnableMouseLock` |
| S4 | Roblox Creator Hub, `Camera`, <https://create.roblox.com/docs/reference/engine/classes/Camera> | `CFrame`, `Focus`, `CameraType`, `CameraSubject`, `ViewportSize` |
| S5 | Roblox Creator Hub, `Humanoid`, <https://create.roblox.com/docs/reference/engine/classes/Humanoid> | `Move`, `MoveTo`, `Jump`, `RootPart`, `CameraOffset` |
| S6 | Roblox Creator Hub, `UserInputService`, <https://create.roblox.com/docs/reference/engine/classes/UserInputService> and `ContextActionService`, <https://create.roblox.com/docs/reference/engine/classes/ContextActionService> | input queries and action bindings |
| S7 | Roblox Developer Forum announcement, "New Player Scripts are coming (10.11.18)", <https://devforum.roblox.com/t/new-player-scripts-are-coming-101118-and-how-you-can-prepare/184945> | `PlayerScriptsLoader` requires `PlayerModule`; `PlayerModule` instantiates the camera and control modules and exposes getters |
| R1 | `docs/spec/humanoid-character.md` sections 3.12-3.13 | the native camera/control formulas the scripted controllers mirror |
| R2 | `docs/spec/rendering.md` sections 3.3.5-3.3.6 | `CameraType` formulas, subject pivots, screen-to-ray |
| R3 | `docs/spec/input.md` sections 3.13 and 3.6 | CAS matching, `Pass`/`Sink`, `gameProcessedEvent` |
| R4 | `docs/spec/script-host.md` sections 4, 5 and 14 | script lifecycle, module caching, provider boundaries |

The public sources do not define a reference API for the internal
`PlayerModule` tables. The method list below is the surface games use in
practice and that this project promises; where a return value or edge case is
not publicly fixed it is labelled **Decision**.

## 3. Installation

### 3.0 Source selection (`--playerscripts`)

`player play` (windowed and headless) and `player play --join` accept
`--playerscripts roblox|rustblox|auto` (default `auto`):

| Value | Behaviour |
|---|---|
| `roblox` | Read `<content-cache-dir>/<version>/source/PlayerScripts`. A missing or unreadable package is an error. |
| `rustblox` | Use the original modules in `crates/rbx-corescripts` and the native character animation path. |
| `auto` | Use the Roblox source when `default.rbxp` exists; fall back to the original modules with a warning when the package is absent or unreadable. |

The Roblox source is a Studio package, never the compiled patch: the compiled
`InExperience` patch contains the core UI but not the `StarterPlayer` default
scripts. The loader in `rbx-coregui::player_scripts` reads exactly the project
files that map the shipped default set:

| Project | Maps |
|---|---|
| `default.rbxp` | `StarterPlayerScripts/PlayerModule` with `CameraModule`, `ControlModule` and `CommonUtils` |
| `PlayerScriptsLoader.rbxp` | `StarterPlayerScripts/PlayerScriptsLoader` |
| `PlayerScriptsCommon.rbxp` | `StarterPlayerScripts/RbxCharacterSounds` and its `AtomicBinding` child |

The obsolete `CameraScript`/`ControlScript` projects and the package's lint
layout are not installed. The project format is Rojo-style JSON with comments
and trailing commas: `$className` fixes the class, `$path` names a file, a
directory (whose `init.lua`/`init.luau` is the node's source) or a
`[file, directory]` pair, and `$properties` are serialized property values. A
node whose path does not exist is skipped with a warning. Relative names,
classes and `Source` are preserved; `LocalScript` instances get
`Disabled = false`.

The installed default player scripts run with core-script privilege: the
control module registers camera/movement modes and binds actions above the
public priority band. A client that finds the pair in `PlayerScripts` marks
`PlayerModule`, `PlayerScriptsLoader` and `RbxCharacterSounds` as core scripts
before the first resumption point, whether the pair was copied from the
template or created directly.

### 3.1 Template path (`player play`)

A windowed or headless `player play` loads the place, resolves the source, then
injects the `StarterPlayerScripts` tree before constructing the session. When
`StarterPlayer.CreateDefaultPlayerModule` is `true` (the documented default)
and the place's `StarterPlayer.StarterPlayerScripts` does not already contain
a `PlayerModule`, the host adds:

| Instance | Class | Purpose |
|---|---|---|
| `PlayerModule` | `ModuleScript` | the camera/control/click-to-move controllers |
| `PlayerScriptsLoader` | `LocalScript` | requires the sibling and starts the controllers |
| `RbxCharacterSounds` | `LocalScript` | default Humanoid state sounds (with `AtomicBinding`) |

With `--playerscripts rustblox` the first two are the original modules and the
sound script is absent. A place-supplied instance of the same name wins; the
sound script is still added when the place did not supply one, because
`CreateDefaultPlayerModule` does not govern it.

The normal starter-script copy then places them in every client's
`Players.<LocalPlayer>.PlayerScripts` before the client script host boots.
The client boot sees the pair in `PlayerScripts` and disables the native
camera/control mapping. The instances are not marked `Archivable = false`,
because that is the import rule that removes an instance from the
starter-script copy.

`StarterPlayer.CreateDefaultPlayerModule = false` skips the module and loader,
so the native controller remains in charge; the default sound script may still
be installed. A place that already has a `PlayerModule` in
`StarterPlayerScripts` is left alone; the host does not overwrite it.

**Decision:** the injection is evaluated once, before the session boots.
Writing `CreateDefaultPlayerModule` during play does not add or remove scripts.

**Decision:** `--corescripts-dir` replaces only the `CoreGui` core UI set
(`docs/spec/coregui.md`); it does not replace `PlayerModule`.

### 3.2 Direct client path (live join)

A `player play --join` cannot edit the remote server's starter template. The
live client resolves `--playerscripts` from the local content cache and creates
the same tree directly in its local `PlayerScripts` before its first script
line. It reads `StarterPlayer.CreateDefaultPlayerModule` when the replica
carries the service and otherwise treats the documented default (`true`) as the
value. The place's `StarterCharacterScripts` is not visible to a live client;
the default `Animate` and `Health` models come from the local content host and
are installed like the offline client's.

The headless `join` command uses the same path. A headless in-process `Session`
uses whatever its embedding host supplies; `player play --headless` supplies
the selected source.

### 3.3 Detection and precedence

At client boot, in order:

1. if `PlayerScripts` already contains a `PlayerModule` ModuleScript and a
   `PlayerScriptsLoader` LocalScript, use them and disable the native
   controller;
2. otherwise, when the host requested the scripted module and the property is
   not `false`, create the selected pair (Roblox source or original modules)
   and disable the native controller;
3. otherwise leave the native controller active.

The default character sound script is installed independently when the Roblox
source is selected and the place did not supply one.

**Decision:** a place-supplied `PlayerModule` without a `PlayerScriptsLoader`
is not started by rustblox; the native controller remains active. A fork is
expected to ship its own loader, as the public PlayerScripts structure does.

A failed installation is recorded (`Engine::player_module_error`) and leaves
the native controller active. It never leaves a half-installed pair in charge.

### 3.4 Module identity and boot order

`PlayerScriptsLoader` is a normal eligible `LocalScript` under
`PlayerScripts`; it calls `require(script.Parent:WaitForChild("PlayerModule"))`.
With the original rustblox modules, `require` caches the module table per
script host, so a place LocalScript that requires the same instance receives
the same three controller tables the loader started; the getters construct each
controller lazily and return the singleton on later calls.

The pinned Roblox 0.750 modules construct `CameraModule` and `ControlModule`
during their own module bodies and return an empty table from each. The public
`GetCameras()`/`GetControls()` getters therefore return empty tables, and the
controllers are internal singletons. rustblox matches that observable surface:
it runs Roblox's scripts unchanged. The richer method list in section 4 is the
original fallback's surface and the historical public `PlayerModule` API, not
the 0.750 Roblox copy's.

**Decision:** the original fallback's module construction does not itself call
`Enable`. The getter that constructs a controller starts it;
`GetClickToMoveController` constructs the controller and enables it only when
`Player.DevComputerMovementMode` is `ClickToMove`.

### 3.5 Native split while the module runs

The native `PlayerController` stops its camera, movement, jump and zoom
mapping, and still reconciles the client's physics mirror for the scripted
controller's raycasts. The procedural animator runs only until a script
`AnimationTrack` is playing on the character. Consequently:

- `Engine::player_module_installed()` is `true`;
- `Engine::native_player_controls_active()` is `false`;
- `Humanoid.Motor6D.Transform` is written by the character's `Animate`
  `Animator` when that script is installed, and by the native fallback poses
  otherwise;
- `Camera.CFrame` is written only by the Luau camera controller (or by a
  script, in `Scriptable`);
- `Camera.CameraSubject` is set to the local Humanoid when the character is
  assigned, as the official client does, before the camera module reads it.

### 3.6 Headless run path (`player play --headless`)

The headless front end runs the same client application layer as a window:
the place is loaded into one in-process server and its clients, the starter
scripts and CoreScripts boot, the GUI is laid out with the same font metrics,
the scheduler advances with the same `FrameDriver`, and the scene, post chain
and 2D overlay are encoded by `rbx-render`. The only difference is the
presentation target: frames render into the renderer's offscreen display
texture instead of a wgpu surface. No winit window or event loop is created, so
the command works with `DISPLAY` and `WAYLAND_DISPLAY` unset.

```
player play <place> --headless [--size 1280x720] [--touch] \
    [--frames N | --until-input-done] [--dt 1/60] \
    [--input-script <FILE>] [--capture <FRAME>:<PATH.png>] \
    [--capture-every N --capture-dir DIR] [--capture-on-input-mark]
```

- **Frames** are zero-based scheduler frame indices. `--frames N` renders
  frames `0..N`. `--until-input-done` renders through the last frame named by
  the input script (including the release frame of a `press`/`click` and the
  drag's last step) and extends to the last explicit capture frame.
- **Timestep.** The scheduler advances by the fixed `--dt` seconds for every
  frame, including the first. There is no wall clock, cap or real-time delta in
  this path. The same place, script, timestep and adapter produce byte-identical
  capture files.
- **Input** is a timeline in text or JSON form. Each event is turned into the
  winit event the window would deliver and passed through the window input
  translator (`client::input`), so it reaches `UserInputService`,
  `ContextActionService`, `GuiService` and a focused `TextBox` by the same path
  as hardware. It is not a separate script API.
- **Captures** read back the final presented image: the scene after the
  tonemap and colour-correction pass, with the GUI overlay encoded on top.
  `--capture` may be repeated; a path's parent directory is created.
  `--capture-every N` writes `frame-<index>.png` for frames `0, N, 2N, …`;
  `--capture-on-input-mark` writes `<mark name>.png` for every `mark` line.
  Both use `--capture-dir` (default `target/headless`).
- **Device profile.** The host boots as a desktop client:
  `UserInputService.TouchEnabled` and `TouchScreenEnabled` are false until the
  window delivers a touch contact. `--touch` boots a touch-capable profile
  instead, so the touch layouts of the core scripts can be exercised headless
  (see `docs/spec/input.md` section 3.12.1).
- **Audio output** is not opened in this path; the engine still advances its
  audio state. `--audio null` additionally renders the mix on the fixed frame
  clock, and `--audio-capture FILE.wav` records it as stereo 48 kHz PCM for
  deterministic assertions (`docs/spec/audio.md` 12.4).
- **Live joins** use `player join <PLACE_ID> --headless` for offscreen
  captures. `play --join` remains windowed (`docs/spec/player-play.md` §6).

#### 3.6.1 Text timeline

One event per line, `<when> <event>`. Blank lines and lines whose first
non-space byte is `#` are ignored. `<when>` is a bare frame number, or
milliseconds with an `ms` suffix. Milliseconds round to the nearest frame at
the run's `--dt`.

| Event | Meaning |
|---|---|
| `key <Name> [down\|up\|press]` | physical key transition; `press` is down on this frame and up on the next; the action defaults to `press` |
| `text <text>` | text input; the rest of the line is literal, or a JSON string literal such as `"hello"` |
| `mouse move <x> <y>` | absolute cursor position in logical client pixels |
| `mouse <left\|right\|middle> [down\|up\|click]` | mouse button; action defaults to `click` |
| `mouse drag <x0> <y0> <x1> <y1> [steps]` | press, `steps` interpolated motion frames (default 4), release |
| `wheel <notches>` | vertical wheel, positive away from the user |
| `mouselock [on\|off\|toggle]` | toggle the engine mouse lock through the Shift transition both controllers use; `on`/`off` compare the native controller state first |
| `resize <width> <height>` | change the offscreen target and client viewport |
| `focus <on\|off\|true\|false>` | window focus |
| `mark <name>` | capture point; no engine event |

`<Name>` is the winit physical-key name (`Escape`, `Tab`, `Slash`, `KeyW`,
`Digit1`, `ShiftLeft`, `ArrowUp`, …). `Return` is accepted for `Enter`, and
`MetaLeft`/`MetaRight` for `SuperLeft`/`SuperRight`.

Example:

```
300ms key Escape press
400ms mark escape
```

#### 3.6.2 JSON timeline

A JSON array (or `{"events": [...]}`) of objects. Each object has exactly one
of `frame` (integer) or `ms` (number), plus an `event` kind:

```json
[
  {"ms": 300, "event": "key", "key": "Escape", "state": "press"},
  {"frame": 24, "event": "mark", "name": "escape"},
  {"frame": 30, "event": "mouse_move", "x": 640, "y": 360},
  {"frame": 31, "event": "mouse_button", "button": "left", "state": "click"},
  {"frame": 32, "event": "resize", "width": 800, "height": 600}
]
```

The kinds are `key`, `text`, `mouse_move`, `mouse_button`, `mouse_drag`,
`wheel`, `mouselock`, `resize`, `focus` and `mark`; their fields match the text
form. `state` is `down`, `up` or `press` for `key`, and `down`, `up` or `click`
for `mouse_button`.

The end-to-end example wrapper is `scripts/headless.sh`; it writes
`target/headless/escape.png`, `players.png` and `chat.png` from scripted
Escape, Tab and chat input.

#### 3.6.3 Windowed verification with gamescope

The windowed player can be exercised without the owner's desktop by running it
inside a headless gamescope session. The key is to start gamescope with the
session's display variables removed, and to launch the client as gamescope's
child so it inherits the nested display:

```
export XDG_RUNTIME_DIR=$(mktemp -d)
env -u DISPLAY -u WAYLAND_DISPLAY -u EGL_PLATFORM -u XDG_SESSION_TYPE \
    gamescope --backend headless --expose-wayland -W 640 -H 480 -- \
    bash -c '<client command>; echo CHILD_EXIT:$?'
```

The child receives `DISPLAY=:1` (Xwayland) and `WAYLAND_DISPLAY=gamescope-0`
(the nested Wayland compositor's socket in `XDG_RUNTIME_DIR`). The Xwayland
path is verified with the ignored window smoke test
(`client::runner::tests::windowed_client_opens_and_presents_one_frame`): the
client created a wgpu swapchain, presented its frame, asserted the frame count
and exited with status 0. On the nested Wayland path the same client also
creates a swapchain and presents, but gamescope's Vulkan WSI layer closes the
display connection while the client is shutting down, and winit 0.30's
smithay-client-toolkit teardown then aborts the child. That is a gamescope/WIP
WSI teardown interaction, not a frame-path failure; the X11 run is the
supported verification. gamescope itself aborts during its own teardown after
the child exits, so the child's result and status are what matter.

This remains an offscreen-harness addendum: the `--headless` path is still
the deterministic route for captures.

## 4. `PlayerModule` surface

This section specifies the original rustblox fallback module, which is also the
historical public `PlayerModule` surface. The pinned Roblox 0.750 modules
return empty `GetCameras()`/`GetControls()` tables and keep their controllers
internal; see section 3.4. Games that only need the default behaviour are
unaffected either way.

`require(player.PlayerScripts:WaitForChild("PlayerModule"))` returns a table
with:

| Member | Returns |
|---|---|
| `GetControls()` | the ControlModule singleton |
| `GetCameras()` | the CameraModule singleton |
| `GetClickToMoveController()` | the ClickToMoveController singleton |

Two convenience thin wrappers exist for scripts that only need one value:
`GetMoveVector()` returns `GetControls():GetMoveVector()`, and `GetCamera()`
returns `GetCameras():GetActiveCamera()`.

All getters are callable with the colon form (`module:GetControls()`) and
return the same table every time.

## 5. Controls

### 5.1 Methods

| Method | Behaviour |
|---|---|
| `Enable([enabled])` | Re-enables the controller and rebinds its `ContextActionService` actions. A `false` argument is equivalent to `Disable()`. |
| `Disable()` | Unbinds the actions, clears every held and virtual button, calls `Humanoid:Move(Vector3.zero, false)` and `Humanoid.Jump = false` when a Humanoid exists. |
| `GetMoveVector()` | The current camera-local movement direction: `X` right, `Z` negative forward, magnitude `0..1`; `(0,0,0)` while disabled. `Camera.CFrame:VectorToWorldSpace(move)` gives the world direction. |
| `GetFocusedDirection()` | The raw input axes before camera rotation: `X` right, `Z` forward, magnitude capped at 1; `(0,0,0)` while disabled. |
| `Select(name)` | See 5.4. Returns whether the name was accepted. |
| `Deselect([name])` | See 5.4. Returns whether the name was accepted. |
| `GetActiveController()` | the recorded preferred scheme (`"Keyboard"`, `"Gamepad"` or `"Touch"`), or `nil` for automatic. |
| `Move(direction[, relativeToCamera])` | Calls `Humanoid:Move` immediately with the supplied vector and the optional relative flag. Does nothing while disabled or without a Humanoid. |
| `Jump()` | Sets `Humanoid.Jump = true` immediately. Does nothing while disabled. |
| `GetButtonState(name)` | The effective state for one documented button, `true`/`false`, or `nil` for an unknown name. |
| `SetButtonState(name, state)` | Stores a virtual button state from a boolean or an `Enum.UserInputState` (`Begin`/`Change` press, `End`/`Cancel` release). Returns whether the name was accepted. |

`Enabled`, `MoveVector` and `FocusedDirection` are readable properties on the
same table.

### 5.2 Documented buttons

`Jump`, `Forward`, `Back`, `Left`, `Right`, `Up`, `Down`, `LeftTrigger`,
`RightTrigger`.

The effective state is `virtual OR physical`:

| Button | Physical sources |
|---|---|
| `Jump` | `Space`, `ButtonA` |
| `Forward` | `W`, `Up` arrow |
| `Back` | `S`, `Down` arrow |
| `Left` | `A` |
| `Right` | `D` |
| `Up` | D-pad up (`DPadUp`) |
| `Down` | D-pad down (`DPadDown`) |
| `LeftTrigger` | `ButtonL2` |
| `RightTrigger` | `ButtonR2` |

The physical sources are read from the bound action's event, with
`UserInputService:IsKeyDown` / `IsGamepadButtonDown` as a fallback. A virtual
state survives until `SetButtonState` replaces it, `Select`/`Deselect` changes
it, or the controller is disabled.

**Decision:** `Up` and `Down` are the D-pad, not the arrow keys. The arrow
keys remain the camera keys; `W`/`S` (and, as a convenience, up/down arrows)
move the character.

`LeftTrigger` and `RightTrigger` are tracked and reported but have no default
action in this release. Setting `Forward = true` moves the character; setting
`Jump = true` requests a jump on the next frame.

### 5.3 Default bindings and per-frame update

Every client frame, after `RenderStepped`:

1. refresh the held sources;
2. if the controller is disabled, a `TextBox` has keyboard focus, the
   movement mode is `Scriptable`, the movement mode is `ClickToMove`, or the
   click-to-move controller is enabled, publish `(0,0,0)` and stop (the current
   `MoveTo` goal is not cancelled);
3. compute the focused axes from `Forward`/`Back`/`Left`/`Right`;
4. project them onto the current camera's horizontal look and right vectors;
5. clamp the world vector to magnitude 1 and call `Humanoid:Move(world, false)`;
   store the camera-local form for `GetMoveVector`;
6. write `Humanoid.Jump` from the effective `Jump` button (or a queued
   `SetButtonState`/`Jump` request).

The camera's horizontal forward is its `CFrame.LookVector` with `Y` removed;
when it is degenerate the fallback is `(0,0,-1)`. This matches the native
controller's camera-relative movement and lets the authoritative server face
the movement direction under `docs/spec/humanoid-character.md` section 3.13.

Bindings are created with `BindActionAtPriority` at priority `2000` (the CAS
`Medium` default) and return `Sink`. A place that checks
`gameProcessedEvent` therefore sees the default movement keys as processed,
matching the public default-script behaviour. `Disable` unbinds, so the same
keys reach place scripts with `gameProcessedEvent = false`.

The focused-`TextBox` stop exists because the movement and camera modules also
query `UserInputService:IsKeyDown` as a fallback for held sources. The GUI layer
consumes the key event (so CAS is not dispatched and `gameProcessedEvent` is
true), but `IsKeyDown` still reports the physical key. Without the explicit
focus check, typing `W` into chat would walk the character, and the arrow keys
would rotate the camera. While a `TextBox` is focused the controller also calls
`Humanoid:Move(Vector3.zero, false)` and `Humanoid.Jump = false` once per frame
so a movement started before focus does not continue.

Camera look and zoom are handled by the CameraModule, not by these actions:
right-mouse drag, left/right arrows, the right thumbstick, the wheel, `I`/`O`
and the D-pad are read through `UserInputService`. Its `InputChanged` handler
ignores events whose `gameProcessedEvent` is true, so wheel scrolling over a
GUI `ScrollingFrame` does not also zoom the camera.

### 5.4 `Select` and `Deselect`

The public sources do not define these methods. **Decision:** they accept two
kinds of name:

- a documented button name: `Select("Jump")` is `SetButtonState("Jump", true)`
  and `Deselect("Jump")` is `SetButtonState("Jump", false)`;
- a controller name, case-insensitively `Keyboard`, `Gamepad` or `Touch`:
  `Select` records the preferred device scheme and `Deselect()` clears it.
  `Deselect(name)` clears it only when `name` is the recorded scheme.

Recording a scheme is thin: all physical sources stay active; the value is
exposed for scripts and reserved for a future device-filtered mapping.

## 6. Cameras

### 6.1 Methods

| Method | Behaviour |
|---|---|
| `GetActiveCamera()` | `Workspace.CurrentCamera`, or `nil` when absent. |
| `GetCameraType()` | the active camera's `CameraType`; `Custom` when there is no camera. |
| `SetCameraType(cameraType)` | writes the `Enum.CameraType` item. Returns `false` for a non-`EnumItem` argument or no camera. |
| `GetCameraSubject()` | the active camera's `CameraSubject`, or `nil`. |
| `SetCameraSubject(subject)` | writes an Instance subject; `nil` and non-instances are rejected and the previous subject stays. |
| `GetZoom()` | the stored (target) camera-to-subject distance in studs. |
| `SetZoom(distance)` | clamps a finite number to `[Player.CameraMinZoomDistance, Player.CameraMaxZoomDistance]` and stores it. Non-positive bounds fall back to `0.5` and `128`. |
| `GetZoomDistance()` | the distance actually used by the last applied frame after the collision ray; equals the stored distance when nothing occludes and immediately after `SetZoom`. |
| `Enable([enabled])` / `Disable()` | start or stop camera updates; disabling restores `MouseBehavior.Default` and the mouse icon. |

`CameraType`, `CameraSubject` and `ActiveCamera` are also readable properties;
writing `CameraType` or `CameraSubject` goes through the setters.

**Decision:** `GetZoom` is the target the next frame will use and
`GetZoomDistance` is the last applied distance. The public camera scripts do
not fix these names or their distinction; both are exposed because games use
both readings.

### 6.2 Default subject and follow

When a local Humanoid appears, the module sets `Camera.CameraSubject` to it
unless a script set the subject explicitly. It resets yaw and pitch to 0 and
the stored distance to `clamp(12.5, min, max)`. A respawn retargets the new
Humanoid the same way. The subject is also adopted when `Camera.CameraSubject`
is `nil`.

A direct script assignment to `Camera.CameraSubject` after the module has a
subject marks the subject as script-owned; the module stops retargeting it.
`SetCameraSubject` does the same. Per `docs/spec/humanoid-character.md` 3.12.7,
`nil` is rejected and the previous subject stays.

The `Custom` follow formula is the one in `docs/spec/humanoid-character.md`
3.12.2:

```text
root       = Humanoid.RootPart (or the character's HumanoidRootPart)
headOffset = Head.CFrame.Position - root.CFrame.Position   -- (0,1.5,0) fallback
focus      = root.CFrame.Position + headOffset
             + root.CFrame:VectorToWorldSpace(Humanoid.CameraOffset)
D          = (sin(yaw)cos(pitch), sin(pitch), cos(yaw)cos(pitch))
position   = focus + D * distance
CFrame     = CFrame.lookAt(position, focus)
Focus      = CFrame.new(focus) * CFrame.Rotation
```

The collision ray runs from `focus` toward the desired position, excludes the
local character, and shortens the applied distance to `hit - 0.25`, clamped to
`[0.5, distance]`. The stored distance is not changed, so zooming out after an
obstruction clears returns to the stored value.

A Humanoid without a root part or a subject without a position leaves the
camera where it is. A `BasePart` subject uses its CFrame position, a `Model`
uses `GetPivot().Position`, and another `Instance` uses its `CFrame` position
when it has one.

### 6.3 Camera types

| `CameraType` | Behaviour |
|---|---|
| `Scriptable` | The controller does not write `CFrame` or `Focus`. A script's camera survives. |
| `Fixed` | The controller does not move the camera. |
| `Custom` | The follow formula of 6.2. |
| `Attach` | Captures the camera and subject position when the mode or subject changes; each frame applies `CFrame.new(S) * (CFrame.new(S0):Inverse() * C0)`. |
| `Watch` | Keeps the captured camera position and looks at the current subject. |
| `Track` | Keeps the captured rotation and translates by the subject's movement. |
| `Follow` | Translates by the subject's movement and looks at the current subject. |
| `Orbital` | Captures the offset; orbits it horizontally by the input yaw and looks at the subject. Pitch and zoom are not applied. |

**Decision:** the capture is a position and a camera frame, not an anchored
subject rotation. `Attach` therefore follows the subject's translation but not
its rotation; the native controller's formulas are not reused through a host
hook. The `Custom` mode is the only fully specified one; the others are
first-order approximations and are listed as thin in section 8.

### 6.4 Input

| Action | Input |
|---|---|
| Yaw / pitch | right-mouse drag; arrows left/right for yaw; right thumbstick X/Y |
| Zoom | wheel, `I`/`O`, D-pad up/down (10 Hz repeat) |
| Mouse lock | `Shift` while `Player.DevEnableMouseLock` or `StarterPlayer.EnableMouseLockOption` allows it |
| First person | stored distance below `1`, or `Player.CameraMode = LockFirstPerson` |

Mouse look applies `0.005` radians per pixel; arrows and the right thumbstick
apply `2.0` radians per second at full deflection; pitch is clamped to
`[-80°, +80°]`. Wheel notches scale the distance by `1.1` (out) or `1/1.1`
(in). The camera is at the focus in first person, the local character's parts
receive `LocalTransparencyModifier = 1`, and `MouseBehavior.LockCenter` is
used while the window has focus and no `TextBox` is focused. Leaving first
person restores the parts and releases an automatic lock; a manual `Shift`
lock stays until `Shift` is pressed again or window focus is lost.

Touch pinch zoom and touch drag look are **missing** in this release (section
8).

## 7. ClickToMoveController

| Member | Behaviour |
|---|---|
| `Enable()` | Enables click-to-move. |
| `Disable()` | Disables it. |
| `ClickToMoveEnabled` | Readable and writable boolean property; writing goes through `SetClickToMoveEnabled`. |
| `SetClickToMoveEnabled(enabled)` / `GetClickToMoveEnabled()` / `IsClickToMoveEnabled()` | Method forms of the same state. |

The controller is constructed by `PlayerModule:GetClickToMoveController` and
starts enabled only when `Player.DevComputerMovementMode` is `ClickToMove`.
A later change of that property to `ClickToMove` enables it, and a change away
disables it. `Enable`/`Disable` and the property remain available for explicit
control. While enabled, the Controls controller publishes a zero move vector
and does not call `Humanoid:Move`, so a click goal is not cancelled.

On a left mouse press whose `gameProcessedEvent` is false, the controller:

1. takes `Camera:ScreenPointToRay(input.Position.X, input.Position.Y)`;
2. calls `Workspace:Raycast(origin, direction * 4096, params)` with the local
   character in `RaycastParams.FilterDescendantsInstances`;
3. calls `Humanoid:MoveTo(hit.Position)` for the first hit.

It does not pathfind, does not jump, and replaces the goal on the next click.
Click-to-move does not cancel itself on target arrival.

**Known engine gap:** `Humanoid:MoveTo` called on a client does not emit a
movement intent to the authoritative server in this release. The native
click-to-move path has the same limitation. Click-to-move therefore works on
an offline/authoritative host and updates the local Humanoid properties, but a
networked client's click goal is not replicated.

## 8. Thin or missing methods

Thin (present and usable, but narrower than the native controller or the
public defaults):

- `Select`/`Deselect`: records a preferred scheme and toggles virtual buttons;
  it does not filter physical sources by device.
- `GetZoom`/`GetZoomDistance`: two readings of the same target/applied
  distance; the public camera module does not define them.
- `CameraType.Attach/Watch/Track/Follow/Orbital`: captured-offset formulas with
  no spring, smoothing, touch gestures or subject-rotation capture.
- Camera collision: one ray with a fixed `0.25` margin; the `Zoom` and
  `Invisicam` occlusion modes, transparency restoration and tool exceptions
  are not implemented.
- First person: transparency covers every BasePart, including an equipped
  tool handle; the tool exception is missing.
- `LeftTrigger`/`RightTrigger`: tracked by `GetButtonState`, no action.
- `Move`/`Jump` helpers: immediate `Humanoid` calls; they do not update the
  virtual button table.

Missing:

- touch drag look and two-finger pinch zoom;
- gamepad D-pad navigation of the GUI while the module owns input;
- pathfinding or jump for click-to-move;
- replicated client `MoveTo`;
- a script-side replacement for the procedural `Animate` animation (the native
  animator keeps running);
- the Roblox default PlayerModule's internal `ControlModule`/`CameraModule`
  child instances: this module is one `ModuleScript`, not a hierarchy of
  child modules. Scripts that `require` a child by name such as
  `PlayerModule.ControlModule` do not find it;
- the public default scripts' touch buttons, gamepad GUI selection and
  `PlayerModule`-internal controller objects.

## 9. Tests

`crates/player/tests/player_module.rs` covers, through a real
`player::engine::Session`:

| Test | Contract |
|---|---|
| `require_exposes_the_three_controllers` | the pair exists in `PlayerScripts`; `require` returns the three tables; every documented method/property is present; button, zoom, subject, type, `Select`/`Deselect`, `Move` and `Jump` behave; disabled input produces a zero move vector |
| `w_moves_the_character_through_the_scripted_controls` | `W` moves the authoritative character about 4 studs in 60 frames; no script errors |
| `disabling_the_controls_stops_movement` | `Controls:Disable()` from a place script leaves the character in place while `W` is held |
| `a_scripted_camera_survives_the_default_cameras` | `SetCameraType(Scriptable)` plus a scripted `CFrame` is not overwritten |
| `the_default_camera_follows_the_local_humanoid` | `CameraSubject` is the local Humanoid and the camera is 1-20 studs from the root |
| `every_camera_type_applies_without_errors` | switching through `Attach`, `Watch`, `Track`, `Follow`, `Orbital`, `Fixed` and `Custom` raises no script error |
| `get_move_vector_is_camera_local` | virtual `Forward` gives `GetMoveVector().Z < -0.9` and `GetFocusedDirection().Z > 0.9` |
| `lock_first_person_puts_the_camera_at_the_focus` | `Player.CameraMode = LockFirstPerson` puts the camera within 3 studs of the root and raises no error |
| `click_to_move_sets_a_local_walk_goal` | enabling the click controller and clicking the floor sets `Humanoid.WalkToPoint` |
| `create_default_player_module_false_keeps_the_native_controller` | no module, native controls active, `W` still moves the character |
| `a_client_can_request_the_scripted_module_directly` | the client-side live-join path creates the pair and disables native controls |

The window check for `player play` uses a temp place whose
`StarterPlayerScripts` LocalScript requires `PlayerModule`, prints
`GetControls` and then prints its character root position twice a second. With
an X11 window, pressing `W` produced:

```text
[client1] GetControls true
[client1] GetCameras true
[client1] character ready
[client1] pos 0.00 3.00 0.00
...
[client1] pos 0.00 3.00 -1.87
[client1] pos 0.00 3.00 -9.87
[client1] pos 0.00 3.00 -17.87
...
```

The character moved about 40 studs along `-Z` while `W` was held, and stopped
when the key was released.

## 10. Open questions

1. **Exact internal method set.** The public Creator Hub does not document the
   `PlayerModule`/`ControlModule`/`CameraModule` internals. The surface here is
   the commonly used one; names such as `Select`, `Deselect` and
   `GetZoomDistance` are **Decision**.
2. **`Select`/`Deselect` semantics.** No public definition was found. The
   dual button/controller meaning above is a rustblox choice.
3. **Button state representation.** `SetButtonState` accepts both booleans and
   `Enum.UserInputState`; `GetButtonState` returns a boolean. The original may
   expose an `Enum.UserInputState` instead. **Decision.**
4. **Camera module packaging.** The original ships child ModuleScripts under
   `PlayerModule`. This release ships one module. Scripts that require the
   children directly are not supported; the documented getters are.
5. **`Attach` subject rotation.** The capture above is position-only. The
   rendering spec's `S0` is a pivot CFrame; a later revision may capture the
   full subject frame.
6. **Client `MoveTo` replication.** The engine gap in section 7 is tracked by
   the character-intent contract; fixing it is outside this document's scope.
