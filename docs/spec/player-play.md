# Windowed player client (`player play`)

Behavioural specification for the `player play` command and the
`player::client` library module. It covers the window, the real-time frame
loop, platform input translation, resize handling and the render hand-off. The
scheduler order itself belongs to `docs/spec/frame-pipeline.md`; this document
records how the windowed host drives it.

## 1. Scope

This spec covers:

- the `player play <place> [options]` command line: options, defaults,
  validation, help and exit statuses;
- the in-process session the window shows: one server and `N` clients, with
  client 1 displayed;
- the real-time frame loop, the frame-rate cap and the delta passed to the
  scheduler;
- translation of winit keyboard, mouse, wheel, text, focus and resize events
  into `rbx_input::HostEvent` values and `Engine::push_input` /
  `Engine::push_input_event` / `Engine::set_client_size` calls;
- the DPI and coordinate rules for the client area, and the `Camera.ViewportSize`
  write on resize;
- the per-frame render hand-off: `engine::scene`, `rbx_render`'s wgpu backend
  and the window surface;
- the GUI overlay pipeline: layout, real font metrics, `Absolute*` sync, hit-tester installation, draw-list conversion and image resolution;
- the system audio-output path: cpal device discovery, stereo mix pulling, resampling, the producer ring and its failure modes;
- graceful behaviour when no window system, no GPU adapter or no audio device is available;
- the host output stream and the smoke test.

Out of scope:

- the scheduler phase order, physics stepping and delta quantisation: see
  `docs/spec/frame-pipeline.md`;
- the input pipeline after `HostEvent`: `docs/spec/input.md` owns key codes,
  `InputObject`s, signals, GUI sinking and context actions;
- rendering internals, shaders, post effects and the render snapshot fields:
  see `docs/spec/rendering.md`;
- GUI layout algorithms, text shaping and overlay rasterisation: these belong
  to `docs/spec/gui-layout.md`, `rbx-gui` and `rbx-render`; this host maps the
  client tree onto them and submits the result;
- the place loader, script boot and headless commands: see
  `docs/spec/player-run.md`;
- replication: `docs/spec/net-replication.md` owns the wire behaviour;
- the mixer itself, panning laws, gain composition and asset decoding: see
  `docs/spec/audio.md`; this host only pulls its stereo render hook.

## 2. Sources

| Key | Source | Used for |
|:---:|:-------|:---------|
| R1 | `docs/spec/frame-pipeline.md` | client and server phase sets, the input row, the render rows and `frameDelta` |
| R2 | `docs/spec/player-run.md` | place loading, script contexts, output policy and exit-status conventions |
| R3 | `docs/spec/rendering.md` | the immutable render snapshot and viewport rules |
| R4 | `docs/spec/input.md` | host event semantics, DPI-scaled client pixels, physical key names |
| R5 | `docs/spec/gui-layout.md` | `GuiScene` mapping, layout, `Absolute*` sync and hit testing |
| R6 | `docs/spec/rendering.md` | the 2D overlay pass, `OverlayDrawList`/`OverlayFrame` preparation and composited present |
| W1 | winit 0.30 documentation, <https://docs.rs/winit/0.30.13> | window creation, `ApplicationHandler`, redraw scheduling, DPI events, input event fields |
| W2 | wgpu 31 documentation, <https://docs.rs/wgpu/31.0.1> | instance, adapter, device, surface configuration and `Surface::configure` |
| W3 | Roblox Creator Hub, `Camera` reference, <https://create.roblox.com/docs/reference/engine/classes/Camera> | `ViewportSize` is a read-only `Vector2` of the device-safe viewport |
| W4 | cpal 0.15 documentation, <https://docs.rs/cpal/0.15.3> | default host and output device, stream configuration, sample formats, output callback and stream errors |

No proprietary source, decompiled output, tracker data or Roblox asset is used.
The window title is `rustblox`; the host draws its own application icon at runtime and ships no image asset.

Where this document says **Decision**, the sources do not define the
behaviour. The decision is the canonical rustblox behaviour.

## 3. Behaviour

### 3.1 Command line

```
player play <place> [--width W] [--height H] [--fps-cap N]
                    [--session-clients N] [--mute]
                    [--audio auto|null] [--audio-capture FILE.wav]
```

- `<place>` is one positional path accepted by the loader in R2. The container
  is sniffed from the bytes exactly as `player run` does.
- `--width` and `--height` take a positive decimal integer of logical pixels.
  The default is **1280 × 720**. Zero, a negative value and a non-number are
  usage errors.
- `--fps-cap` takes a non-negative decimal integer. The default is **60**.
  `0` disables the cap. The option parses as `u32`; larger values are usage
  errors.
- `--session-clients` takes a positive decimal integer and defaults to **1**.
  The visible client is client 1; additional clients run in the same session
  but are not displayed. Zero is a usage error.
- `--mute` takes no value and disables the system audio output. It accepts
  only `--mute`, not `--mute=value`, and is rejected by `run` and `session`.
- `--audio <auto|null>` selects the output backend. `auto` (the default) opens
  the default system device; `null` renders the mix on the frame clock without
  opening a device. One value may also be written as `--audio=null`.
- `--audio-capture <FILE.wav>` records the mixed stereo 48 kHz output as
  signed 16-bit PCM. A recording always runs on the null backend and never
  opens a device, so the recorder writes exactly the frames the scheduler
  advanced. The parent directory is created. Both options are rejected by
  `run` and `session`.
- `-h` and `--help` print the help text to stdout and exit with status 0. They
  are accepted after `play` as well as before it.
- Options accept `--name value` and `--name=value`. `--` ends option parsing.
  Option names and values must be valid UTF-8; the place path may be any OS
  path.
- Options belonging to another subcommand (`--frames`, `--dt`, `--context`,
  `--clients`, `--strict`, `--verbose`) and unknown options are usage errors.
  `--width`, `--height`, `--fps-cap`, `--session-clients` and `--mute` are
  rejected by `run` and `session`.

### 3.2 Session model

The command loads the place once and builds one in-process `Session`:

- the server host owns the loaded `DataModel` and runs server scripts;
- every requested client joins through the loopback transport and receives the
  initial replica;
- the client hosts boot after the server, matching `Session::new`;
- the window renders and receives input for **client 1**, the first client in
  connection order.

The server and every client are advanced once per presented frame. The order
is server first, then clients in connection order. This is the order
`Session::advance` uses; the window host advances the engines itself only so it
can pass the measured real-time delta instead of the session's fixed configured
delta.

**Decision:** `--session-clients` above one is allowed. The extra clients exist
so session behaviour can be exercised from a window; they have no window, no
renderer and no window input. Their scripts still run and their output is
drained like client 1's.

### 3.3 Real-time frame loop

One frame is one redraw of the window. The loop follows the client table of
`docs/spec/frame-pipeline.md` and adds the window actions around it:

1. **Redraw scheduling.** The loop runs from a winit redraw request. With a cap
   greater than zero it waits until `1 / fps_cap` seconds have elapsed since
   the previous frame start; with a cap of zero it requests the next redraw
   immediately. The first frame starts as soon as the window is ready.
2. **Clock.** The host takes the current `Instant`, computes the real seconds
   since the previous frame start (the first frame reports `0.0`) and starts
   the frame. The render snapshot's `frame_delta` is this value.
3. **Simulation.** The server's `Engine::advance(delta)` runs first. Then each
   client's `Engine::advance(delta)` runs in connection order. For client 1 the
   window's queued input events are pushed before the advance, so the input
   batch is dispatched at the client input row (row 10 of the client table),
   after `Heartbeat` and replication send.
4. **Render hand-off.** For client 1 the host builds `SceneSettings` with the
   frame counter, the real delta, the logical viewport and
   `QualityLevel::AUTOMATIC`, then calls `engine::scene::build_snapshot`. A
   snapshot is present when the client's `Workspace.CurrentCamera` is a
   `Camera`. The host presents the snapshot through the wgpu backend into the
   window surface. A frame with no camera advances the scheduler but presents
   nothing.
5. **Output.** The session's fresh `print`, `warn`, uncaught-error and network
   records are drained after the frame and written to the host streams.
6. **Counter.** The monotonic render counter increments once per presented
   scheduler frame, including a frame with no camera snapshot.

A minimized window still runs steps 1-3, 5 and 6: scripts, physics, audio and
input dispatch continue at the configured cap, but the host skips GUI layout,
render-input construction and presentation until the window is visible again.
A zero-sized client area, `Window::is_minimized() == Some(true)` or a missing
window size enters the minimized state; the first non-zero resize leaves it.
The next visible frame rebuilds the GUI from the tree. Wayland does not report
minimization to clients, so a Wayland window keeps presenting while its
compositor discards the frames.

The cap does not alter the delta passed to the scheduler. A frame that starts
late reports its full lateness, as R1 requires; the cap only decides when the
next redraw is requested.

**Decision:** a cap of `0` means "uncapped", not "one frame per second" and not
"no frames". The window then renders as fast as the platform delivers redraws.

**Decision:** the very first frame's delta is `0.0`. There is no previous frame
start to measure against; using the time since window creation would charge the
scheduler for loading and GPU setup.

**Decision:** a redraw requested by the operating system before the cap has
elapsed (for example an expose event) does not run a scheduler frame. The frame
is skipped and the next one is scheduled at the capped deadline. This keeps the
cap a real cap rather than only a minimum delay.

### 3.4 Input translation

Window events are translated into `rbx_input::HostEvent` values and queued for
client 1. The queue is drained at the next frame start. Ordering follows the
operating system's event order; the host adds no reordering or coalescing.

Coordinates are client-area logical pixels: winit reports physical positions,
which the host divides by the current window scale factor. The origin is the
top-left of the client area, Y points down. A resize changes the coordinate
space for later events; the host generates no synthetic move on resize.

#### 3.4.1 Keyboard

- `KeyboardInput` uses the **physical key position**, never the logical
  character. `Pressed` maps to `Down`, `Released` to `Up`, and winit's `repeat`
  flag is carried through unchanged.
- A known physical position maps to the `HostKey` of the same W3C name.
- winit names the operating system Meta keys `SuperLeft` and `SuperRight`;
  those map to `HostKey::MetaLeft` and `HostKey::MetaRight`. `HostKey::SuperLeft`
  and `SuperRight` are not produced by this backend because winit reports the
  generic Super key as unidentified.
- winit's `KanaMode` maps to `Lang1`. `NumpadStar` maps to `NumpadMultiply`.
  `MediaSelect` maps to `LaunchMediaPlayer`.
- `F16`–`F24` are passed through as host keys; R4 drops them later because no
  script `KeyCode` item exists. `F25` and above never reach the input pipeline.
- Media, audio, browser, launch, language-editing, clipboard and other keys
  with no `HostKey` variant are dropped. An unidentified physical key is
  dropped.
- Composed text arrives through winit's `Ime::Commit(text)` and becomes
  `HostEvent::Text`; it is delivered only to a focused `TextBox`. Keyboard
  events do not synthesize a second `Text` event. `Ime::Preedit` updates the
  window's composition state (so an empty pre-edit clears it and a focus loss
  discards it); the platform IME draws the pre-edit itself, because the overlay
  does not render composition text. `Ime::Enabled` and `Ime::Disabled` toggle
  IME input; `Disabled` also clears the composition.
- IME is enabled with `Window::set_ime_allowed(true)` only while a player
  `TextBox` owns keyboard focus and the window is focused and visible. The
  candidate window is anchored at the bottom-left of the focused box, computed
  from its `AbsolutePosition`/`AbsoluteSize` in logical pixels and converted to
  physical window pixels. Focus loss, core UI keyboard focus and a minimized
  window disable IME and clear the composition. This makes CJK composition and
  commit work on X11 and Wayland without changing the host-event vocabulary.
- An operating-system auto-repeat is carried through to `rbx-input` with
  `repeat = true`. It never creates a second `UserInputService` press, but a
  focused `TextBox` still repeats the edit (characters, Backspace, Delete and
  caret movement) through the GUI layer.
- `F11` and `Alt+Enter` are window commands: on press they toggle borderless
  fullscreen and are consumed, including their release. They are not delivered
  to scripts. `Ctrl`/`Meta` + `C`, `V` are forwarded normally and additionally
  act on the system clipboard while a player `TextBox` owns keyboard focus
  (section 3.4.3).

#### 3.4.2 Mouse and focus

- `CursorMoved` becomes `CursorMove { x, y, dx, dy }`. `x`/`y` are the scaled
  position; `dx`/`dy` are the change from the previous reported position and
  are `0` for the first move after entering the window or after a scale-factor
  change. `CursorLeft` clears the remembered position, so re-entry does not
  report the jump as relative motion.
- `MouseInput` maps `Left`, `Right` and `Middle` to the three host mouse
  buttons. `Back`, `Forward` and `Other` are dropped, as R4 requires.
- `MouseWheel` maps line delta `y` directly to `notches`: winit's positive
  vertical direction is content moving down, which is a forward/away notch in
  the host vocabulary. A pixel-precise `PixelDelta` converts at
  **100 physical pixels per notch**. Horizontal components are dropped, zero
  motion is not forwarded, and fractional notches are left for the input
  pipeline to accumulate.
- `Focused(focused)` becomes `WindowFocus { focused }`, including the false
  edge. No keyboard state is released by the host; that is the input
  pipeline's documented focus behaviour.

**Decision:** the wheel pixel distance is `100.0`. Windows, Wayland and X11
disagree on a native notch distance; 100 is the fixed host convention, and
line-based devices never use it.

#### 3.4.3 Mouse cursor and lock

The window presents the cursor the engine reports from `UserInputService` and
the player mouse:

- `UserInputService.MouseIcon` and `Player:GetMouse().Icon` are content
  references. A non-empty `Mouse.Icon` wins over `MouseIcon`; an empty pair
  shows the platform arrow, or the platform I-beam while a `TextBox` owns
  keyboard focus. `MouseIconEnabled = false` hides the cursor.
- `OverrideMouseIconBehavior` (core-script only) overrides both: `ForceHide`
  hides the cursor and `ForceShow` shows it even while locked or disabled.
- A `rbxasset://textures/Cursors/...` reference is decoded from the active
  content packages and installed as a custom OS cursor. The package images
  have no hotspot metadata, so the name decides: arrow and hand images use
  their top-left pixel and cross, I-beam, camera and zoom images are centred.
  Until the image resolves, or when the platform cannot install it, an
  equivalent platform cursor is used (`Arrow*` → default, `IBeam*` → text,
  `CrossMouseIcon` → crosshair, camera `*Orbit*`/`*Track*` → grab, `*Zoom*` →
  zoom-in); an unknown reference falls back to the platform arrow.
- A window that is not focused shows the platform arrow.

When the engine reports an effective mouse lock (`MouseBehavior.LockCenter` or
`LockCurrentPosition` with no modal override and a focused window), the host:

1. hides the cursor and tries `CursorGrabMode::Confined`, then `Locked`;
2. warps the OS pointer to the lock anchor: the physical client centre for
   `LockCenter`, or the engine's reported locked position for
   `LockCurrentPosition`;
3. while confined, warps back to the anchor after every frame so relative
   motion never reaches a window edge. The window tells the input translator
   to swallow the `CursorMoved` echo of its own warp, so a recentre is not
   reported as camera motion.

If neither grab mode is supported, the cursor stays hidden and the per-frame
warp is the fallback. Setting `MouseBehavior.Default`, a `Modal` button
override, or losing window focus releases the grab immediately, restores the
cursor at the engine's reported locked position and shows the cursor again.
Re-focusing re-applies the configured lock on the next frame.

#### 3.4.4 Clipboard

While a player `TextBox` owns keyboard focus and core UI does not, the window
implements the desktop clipboard shortcuts:

- `Ctrl`/`Meta` + `V` reads the system clipboard, normalises CRLF and lone CR
  to LF and queues the result as `HostEvent::Text`. It therefore follows the
  same path as IME commit: the focused `TextBox` inserts it at the caret,
  replacing an active selection.
- `Ctrl`/`Meta` + `C` copies the focused player `TextBox` selection (the byte
  range between `CursorPosition` and `SelectionStart`) to the system
  clipboard. With no selection nothing is written.

Both keys are also delivered to the input pipeline normally. The clipboard is
opened lazily with `arboard`; an unavailable or failed clipboard prints one
`warning: clipboard ...` line and never stops the frame loop. Core UI text
fields keep their own clipboard handling.

### 3.5 Window, DPI and resize

- The window title is `rustblox` and the window is resizable. The application
  icon is a 64 × 64 rustblox mark drawn at runtime as RGBA8 (`brand_icon_rgba`)
  and installed with `Window::set_window_icon`; no image asset is shipped and
  no Roblox trade dress is used. The initial inner size is the
  `--width`/`--height` logical size; the minimum inner size is 320 × 200
  logical pixels.
- `F11`, `Alt+Enter` and a write to `UserGameSettings.Fullscreen` switch
  between the decorated window and borderless fullscreen on the current
  monitor (`Fullscreen::Borderless(None)`). The client never changes the
  monitor's video mode. A hotkey toggle writes the setting back through the
  script lifecycle, so scripts observing the property see the change.
- The logical viewport keeps fractional pixels: a 1601-pixel-wide window at
  scale 1.25 is 1280.8 logical pixels. GUI layout, `InputObject` coordinates,
  `Camera.ViewportSize`, `GuiService` screen queries and `Absolute*` all use
  that same logical size; the surface and overlay use the physical size.
- The wgpu surface is configured with the physical inner size and the adapter's
  default format and present mode for that surface.
- `Resized` reconfigures the surface at the new physical size and recomputes the
  logical viewport. `ScaleFactorChanged` updates the input translator and the
  device scale, then reconfigures using the window's current inner size.
- The logical viewport is written to client 1's input layout with
  `Engine::set_client_size`. It is also written to the current camera as
  `Camera.ViewportSize`.
- `Camera.ViewportSize` is read-only to scripts (W3), so the host writes it
  through the tree's load-mode property update. Scripts reading the property or
  listening to its change signal observe the new `Vector2`; a script write is
  still refused by the tree.
- The camera is the current camera of client 1's replica when it exists. A
  missing `Workspace`, a missing `CurrentCamera` or a non-`Camera` referent is
  not an error: there is simply nothing to update. A failed write of an
  existing camera is a host error.
- The render snapshot's viewport is the same logical size. The surface and the
  GPU targets use the physical size, so a HiDPI window renders at native
  resolution while scripts see logical pixels.
- A zero-sized resize (minimised window) is ignored for surface
  configuration; the host keeps the last configured size, pauses presentation
  and keeps simulating (section 3.3). A non-zero resize restores the surface,
  recomputes the viewport and rebuilds the GUI before the next present.

### 3.6 Rendering hand-off and GUI overlay

The renderer is `rbx_render::gpu::GpuRenderer`, created on the adapter and
device that were selected with the window surface as `compatible_surface`. The
host owns the wgpu instance, adapter, device, queue, surface configuration,
renderer and GUI overlay for the life of the window.

#### 3.6.1 GUI layout and input hit testing

Client 1's `PlayerGui` is rebuilt after every scheduler advance and before the
frame is presented:

1. `GuiScene::from_dom` maps the client tree (preferring `PlayerGui`, falling
   back to `StarterGui`) onto `rbx_gui::Gui`.
2. The scene is laid out at the current logical viewport. The layout font is
   `SystemFontMetrics`, a `rbx_gui::FontMetrics` adapter over
   `rbx_render::text::TextMetrics`; a platform with no system font set falls
   back to `MonospaceFontMetrics` and prints one warning. The fallback keeps
   the deterministic tests and a usable window on a fontless host, but it does
   not draw glyphs.
3. `GuiScene::sync_absolute_properties` writes `AbsolutePosition`,
   `AbsoluteSize`, `AbsoluteRotation`, `TextBounds` and
   `AbsoluteCanvasSize` back to the tree as engine-side updates.
4. The layout's `PlayerGuiHitTest` is built with the reflected `InputSink`
   defaults applied and is installed on client 1 with
   `Engine::set_gui_hit_test`. The first installation disables the input
   runtime's built-in monospace rebuild, so later input batches keep the
   real-metric tester. The tester adds the top-left GUI inset back to the
   GUI-space pointer before the layout hit test.
5. The layout's draw list is converted command by command into
   `rbx_render::gpu::OverlayDrawList`: rectangles, gradients, images, text runs
   and stroke bands keep paint order, clip regions, rounded corners, rotation,
   colours, gradients and z-order. Logical layout pixels are multiplied by the
   window scale factor so the overlay lands on physical target pixels.
6. `OverlayFrame::prepare` builds the GPU-ready geometry and packs needed
   glyphs into the glyph atlas.

**Decision:** the hit tester installed for a frame describes the same layout
the player saw at the end of the previous frame. Input is dispatched inside
`Engine::advance`, before that frame's post-advance layout exists. This gives
hit testing a one-frame-old layout, matching the displayed frame, instead of a
layout that has already consumed this frame's script writes. The window
creation path installs the first tester before the first advance, and a resize
rebuilds it immediately.

**Decision:** the host inset is the core topbar height (default 40 px, reported
by the topbar core script through `GuiService:SetTopbarInset`). The frame driver
passes the same inset to ScreenGui layout, pointer conversion and the hit
tester, so `IgnoreGuiInset` layers and the topbar agree.

#### 3.6.2 Draw-list conversion and the overlay present

The command conversion is a field-for-field copy plus the GUI inset scale:

- rects and gradient fills carry their rotated rectangle, corner radii, fill
  colour/transparency, gradient parameters and z-index;
- image commands carry the resolved texture handle and its pixel size; `Crop`,
  `Fit`, `Slice` and `Tile` are already resolved into placements by `rbx-gui`;
- text commands carry shaped runs, style, per-run stroke/mark, line rotation and
  the glyph cache used to prepare them;
- stroke bands carry both quads, join, border position, rounded corners and an
  optional gradient;
- clips become `OverlayClip` regions; a clip command replaces the active
  region.

`GpuRenderer::render_to_surface_with_overlay` receives the scene snapshot and
the prepared `OverlaySubmission` in one surface acquisition, so the GUI
composites after tonemap/colour correction and before the final blit or
readback. If the surface texture cannot be acquired, the host reconfigures the
surface once and retries the whole present once; a second failure or any other
GPU error is fatal.

**Decision:** the scene snapshot is built for every presented scheduler frame,
even when the scene contains no parts. The renderer owns the procedural sky,
the clear and the post chain, so an empty place still produces a defined image
and the GUI paints over it.

#### 3.6.3 Image content

`ImageAssetResolver` is the only image content seam. It maps an `Image` content
id to `ImageAsset` (`width`, `height`, tightly packed RGBA8). The host caches
one `ImageHandle` per id, uploads new textures before the first present and
reuses the handle afterwards. The default `NullImageResolver` resolves nothing,
so an image command is dropped: an unresolved image draws no pixels, not a
placeholder, a network request or a Roblox asset. A resolved asset with zero
dimensions or a byte count that does not match `width * height * 4` is treated
as unresolved.

`run_play` installs `NullImageResolver`; `run_play_with_image_resolver`
installs a host-supplied resolver, and `run_play_live` installs
`StoreImageResolver` over the live client's active content host. The CLI has
no resolver flag because a decoder is a library seam, not a command-line
resource.

### 3.7 Failure behaviour

All host failures are a typed `player::client::PlayError`. The `player` binary
prints `error: <message>` to stderr and exits with status 1.

| Failure | Message prefix | Exit |
|:--------|:---------------|:----:|
| place load or script host failure | the `EngineError` text | 1 |
| session construction failure | the `SessionError` text | 1 |
| no window system (no X11/Wayland display, no event loop) | `could not open a window system:` | 1 |
| window creation refused | `could not create the client window:` | 1 |
| surface creation refused | `could not create the window surface:` | 1 |
| no matching adapter, device request failure, render failure | `GPU setup or rendering failed:` | 1 |
| system font set or glyph atlas creation failure | `GUI font setup failed:` | 1 |
| draw-list conversion or overlay preparation failure | `GUI overlay failed:` | 1 |
| camera viewport write failure | `instance tree error:` | 1 |
| writing stdout/stderr failed | `writing host output failed:` | 1 |

A clean window close is status 0. Uncaught script errors are reported but do
not change the status; `play` has no `--strict` mode. Usage errors print the
message and the help text and exit with status 2.

**Decision:** no display and no GPU are graceful failures, not panics and not
silent success. The command never falls back to a headless run under the `play`
name.

### 3.8 Output

Boot output is drained before the event loop starts, so an immediate close or
a display failure loses nothing. Output is then streamed after every frame,
using the session's context tags:

| Record | Stream | Format |
|:-------|:-------|:-------|
| `print` | stdout | `[<context>] <text>` |
| `warn` | stderr | `warning: [<context>] <text>` |
| uncaught error | stderr | `error: [<context>] <message>`, then the trace lines when non-empty |
| network failure | stderr | `warning: [<context>] network: <error>` |
| audio warning | stderr | `warning: audio: <message>` |

`<context>` is `server` or `clientN`, one-based, exactly as `player session`
reports it. Records are drained in session order: server first, then clients in
connection order. Audio warnings are drained once each: the unavailable-device
warning before the event loop starts, and a device-loss warning on the frame
that observes it. Neither is repeated.

**Decision:** the window and the GUI pipeline produce no output of their own.
The one font-fallback warning goes to stderr; all script output keeps the
session tags so a windowed run can be compared with its headless equivalent.

### 3.9 Audio output

The windowed host plays the client engine's stereo mix through the default
system output device. The mixer runs at 48 kHz (`docs/spec/audio.md` 12.1); the
device may run at another rate.

- **Device selection.** `player play` asks cpal's default host for its default
  output device and uses that device's default output configuration. There is
  no device-name or device-index option. The stream's channel count is
  honoured: one device channel receives the average of left and right, two
  channels receive left and right, and extra channels stay silent.
- **Producer.** After the server and every client have advanced, the frame loop
  calls `Engine::render_audio_stereo` and writes the result into the ring. It
  tops the ring up to a **60 ms** target and bounds both the mixer frames per
  render and the render attempts per pump, so a pump cannot monopolise a
  frame. Rendering is the pure read described in `docs/spec/audio.md` 12.1 and
  12.2: it does not move playheads or produce events.
- **Resampling.** The producer converts 48 kHz mixer frames to the device rate
  with a streaming linear interpolator. The fractional position and the
  previous frame carry across blocks, so a 44.1 kHz device stays at wall-clock
  pace instead of playing fast or drifting.
- **Ring buffer.** A bounded single-producer/single-consumer ring holds up to
  **500 ms** of device frames. Samples travel as atomic `f32` bit patterns with
  release/acquire indexes; a full ring rejects the frame instead of blocking,
  so the frame loop never waits for the audio thread.
- **Consumer and underruns.** cpal's callback drains the ring into its device
  buffer. It reuses a scratch buffer and does not lock, resample or call the
  engine. When the ring runs dry the remainder of the device buffer keeps the sample format's
  silence value; an underrun is a short silence, never a stall.
- **Device loss.** A stream error queues one typed warning,
  `warning: audio: audio output device lost (<error>); playback continues
  muted`. The producer stops, the frame loop keeps advancing and rendering,
  and any later audio is silent.
- **No device.** A host with no default output device, or whose stream cannot
  be built or started, prints one `warning: audio: system audio output
  unavailable (<error>); playback is muted` and runs silently. This is not a
  `PlayError`; the window, scripts and exit status are unaffected.
- **`--mute`.** Skips device discovery entirely and prints no warning. Window,
  session, input and rendering are unchanged. The scheduler still advances the
  mixer, so scripts observe playing sounds even though nothing is rendered.
- **`--audio null`.** No device is opened. After each scheduler frame the host
  renders the same stereo mix on the frame clock, in blocks of at most 1,024
  frames (21.3 ms at 48 kHz), and discards it unless a recording is open. This
  is the deterministic path for tests and headless runs; the mixer's block size
  and latency budget are in `docs/spec/audio.md` 12.4.
- **`--audio-capture`.** Opens a WAV writer on the null backend and appends
  every rendered block. The header sizes are patched at shutdown, so a long
  run never buffers the recording in memory. A file that cannot be created is
  a `run_play` configuration error; a write failure is reported as
  `audio capture failed: <message>` and leaves the session otherwise intact.

**Decision:** sound is paced by the frame loop's wall-clock frames rather than
by a second mixer clock. The ring can therefore hold several frames of the same
playback state; playhead motion remains owned by the scheduler row in
`docs/spec/audio.md` 12.1. Underruns and device loss degrade to silence because
audio is a display-side convenience, not a reason to stop a place.

### 3.10 Testing

- Keyboard, mouse, wheel, focus, cursor and scale-factor translation are unit
  tests with synthetic winit events. `KeyEvent` cannot be constructed outside
  winit, so the tests call the same `key_event` helper the window path uses
  with a `PhysicalKey`, `ElementState` and repeat flag.
- Frame-cap arithmetic and the real-delta rule are unit tests over explicit
  `Instant` values; no wall-clock assertion is made.
- The `Camera.ViewportSize` write is a unit test over a headless `Dom` and a
  client `Engine`.
- The overlay adapter is unit-tested without a GPU: field-by-field draw-list
  conversion and scale, unresolved/resolved image caching, image-owner order,
  `Absolute*` sync, hit-tester construction and the system-metric adapter.
- The input-runtime override is tested by dispatching a real input batch and
  observing that the host's tester (not the monospace rebuild) receives it.
- Window policy is unit-tested without a display: fractional DPI conversion,
  the minimum size, the fullscreen/clipboard shortcut table, cursor choice
  precedence and hotspots, lock plans and anchors, IME composition and
  commit, pasted-text normalisation and the generated application icon. The
  cursor and lock state the window applies is a unit test over a headless
  `Engine` (`window_input_state`), and a key-repeat test dispatches a real
  input batch through a focused `TextBox`.
- The audio-output module is unit-tested without a device: ring order, wrap,
  full-ring rejection and sanitisation; the resampler at equal rates, as a 2×
  downsampler, as a 2× upsampler and across block boundaries; and the pacing
  maths for the 60 ms target and its source-frame cap. The pump is tested
  against a ring and a synthetic render callback, including a muted host.
- `a_short_synthetic_tone_plays_through_the_device` is `#[ignore]`d and needs
  a system output device. It plays a 0.3 s 440 Hz stereo tone and prints the
  unavailable-device reason instead of failing when no device exists.
- `a_screen_gui_renders_through_the_overlay` is `#[ignore]`d and needs a GPU
  adapter. It renders a red `ScreenGui.Frame` plus a `TextLabel` through
  `render_to_rgba_with_overlay` and checks the composited pixels.
- The windowed smoke test was run without the owner's desktop inside
  `gamescope --backend headless --expose-wayland`, with the client launched as
  gamescope's child. The nested Xwayland path (`DISPLAY=:1`) created a
  swapchain, presented the frame, asserted the frame count and exited 0; the
  nested Wayland path (`WAYLAND_DISPLAY=gamescope-0`) also presented but
  gamescope's WSI teardown aborts the child during shutdown.
  `docs/spec/client-app.md` section 3.6.3 records the command.
- `windowed_client_opens_and_presents_one_frame` is `#[ignore]`d. It needs an
  X11 or Wayland display and a GPU adapter. When `cargo test` runs it on Linux,
  it uses the X11/Wayland `any_thread` extension because the test harness runs
  the test on a worker thread; the production binary always creates the event
  loop on the main thread. If no event loop, window or GPU adapter is available
  the test prints the reason and returns instead of failing. On platforms
  without the X11/Wayland extensions the test is not compiled and the ignore
  reason in this section is the documentation.

### 3.11 Default player scripts

`player play` installs the Luau `PlayerModule` before the session boots. After
the place is loaded, the host checks
`StarterPlayer.CreateDefaultPlayerModule` and, when it is not `false`, adds a
`PlayerModule` ModuleScript and a `PlayerScriptsLoader` LocalScript to
`StarterPlayer.StarterPlayerScripts`. The existing starter-script copy places
them in each client's `PlayerScripts`; the client boot then hands the camera
and control mapping to the scripts and keeps only the procedural animator in
the native controller. The full script surface and the direct client-side path
used by `play --join` are in `docs/spec/client-app.md`.

`CreateDefaultPlayerModule = false` performs no injection: the client keeps
the native controller and `PlayerScripts` has no `PlayerModule`. Headless
commands (`run`, `session`, `join`) never inject the pair, so they keep the
native controller too. `--corescripts-dir` is unaffected; it replaces the
`CoreGui` set, not the player scripts.

**Decision:** injection happens once, before the session boots. A runtime
write to `CreateDefaultPlayerModule` does not add or remove the scripts.

Window check: a temp place whose `StarterPlayerScripts` LocalScript requires
`PlayerModule`, prints `GetControls`, and prints its character root position
twice a second. Under X11, holding `W` moved the printed `Z` from `0.00` to
`-40.00`; releasing the key stopped the motion. The scripted controls produced
the movement with the native control mapping disabled.

## 4. Test vectors

### V1. Frame-cap arithmetic

| Cap | Interval |
|:---:|:---------|
| 60 | 16 666 666 ns |
| 30 | 33 333 333 ns |
| 0 | none (uncapped) |
| `u32::MAX` | 1 ns |

For a 60 FPS cap and elapsed times `0`, `16 666 666 ns` and `1 s`, the time
until the next frame is `16 666 666 ns`, `0` and `0`.

### V2. Real delta is not the cap

A 10 FPS cap has a 100 ms interval. If the next frame starts 16 ms after the
previous one, the scheduler receives `0.016` seconds, not `0.1`, and the clock
still has 84 ms to wait. The first frame of a clock receives `0.0`.

### V3. Key translation

| winit physical key | State | Result |
|:-------------------|:------|:-------|
| `KeyW` | pressed, no repeat | `Key { KeyW, Down, repeat: false }` |
| `KeyW` | released | `Key { KeyW, Up, repeat: false }` |
| `F5` | pressed, repeat | `Key { F5, Down, repeat: true }` |
| `SuperLeft` | pressed | `Key { MetaLeft, Down, repeat: false }` |
| `SuperRight` | pressed | `Key { MetaRight, Down, repeat: false }` |
| `KanaMode` | pressed | `Key { Lang1, … }` |
| `NumpadStar` | pressed | `Key { NumpadMultiply, … }` |
| `F25` | pressed | dropped |
| `AudioVolumeUp` | pressed | dropped |
| unidentified | pressed | dropped |

### V4. Mouse and wheel

| Input | Result |
|:------|:-------|
| left button pressed | `MouseButton { Left, Down }` |
| right button released | `MouseButton { Right, Up }` |
| back button | dropped |
| line wheel `(0, 2)` | `Wheel { notches: 2.0 }` |
| line wheel `(3, 0)` | dropped (horizontal only) |
| pixel wheel `y = 100` | `Wheel { notches: 1.0 }` |
| line wheel `(0, 0)` | dropped |

### V5. Cursor DPI and relative motion

At scale factor `2.0`, physical `(100, 60)` reports logical
`(50, 30, dx 0, dy 0)`. Physical `(120, 80)` then reports
`(60, 40, dx 10, dy 10)`. After `CursorLeft`, the next physical `(400, 400)`
reports `(200, 200, dx 0, dy 0)`.

### V6. Camera viewport

A client tree whose `Workspace.CurrentCamera` is a `Camera` receives
`ViewportSize = (800, 600)` after a resize. A tree with no camera accepts the
same update and changes nothing. A script write to `ViewportSize` remains a
read-only property error.

### V7. Command line

| Arguments | Result |
|:----------|:-------|
| `play place.rbxl` | width 1280, height 720, cap 60, 1 session client |
| `play place.rbxl --width 800 --height=600 --fps-cap 0 --session-clients 2` | those four values |
| `play place.rbxl --width 0` | usage error |
| `play place.rbxl --session-clients 0` | usage error |
| `play place.rbxl --mute` | muted; no output device is opened |
| `play place.rbxl --mute=yes` | usage error |
| `play place.rbxl --frames 1` | usage error (`--frames` is for `run`/`session`) |
| `run place.rbxl --width 2` | usage error |
| `run place.rbxl --mute` | usage error |
| `play --help` | help on stdout, status 0, including `--mute` |
| `play missing.rbxl` | `error:` on stderr, status 1 |
| `play place.rbxl` with no display | `error: could not open a window system: …`, status 1 |
| `play place.rbxl` with no GPU adapter | `error: GPU setup or rendering failed: …`, status 1 |
| `play place.rbxl` with no audio device | one `warning: audio: …` on stderr, window runs |

### V8. Draw-list conversion

A `DrawList` with a clip, a red `Rect`, a radial `Gradient`, an unresolved
`Image`, one text run and a miter `Stroke` converts at scale `2.0` to:

- the same number of commands, minus the unresolved image;
- rect centre and half-size multiplied by two, corner radii multiplied by two;
- the gradient kind, tile mode, rotation, offset and scale unchanged;
- text run position and width multiplied by two, run size `2 * size`, and a
  context stroke thickness multiplied by two;
- stroke quads multiplied by two with the join and border position preserved;
- clip shapes multiplied by two.

### V9. Images

| Situation | Result |
|:----------|:-------|
| resolver returns `None` | image command dropped; no placeholder |
| zero width or height | treated as unresolved |
| RGBA byte count not `width * height * 4` | treated as unresolved |
| resolver returns a valid 1×1 image | one `OverlayImage` with texture size `(1, 1)` |
| the same id on a later frame | the same `ImageHandle`, no second resolve/upload |
| one ImageLabel with two placements | two image commands with the same owner id |

### V10. GUI render

An ignored GPU test builds a `ScreenGui` with a red 32×32 `Frame` at the
origin and a `TextLabel`, prepares the overlay at 64×64 and renders through
`render_to_rgba_with_overlay`. Pixel `(4, 4)` is red with alpha 255, proving the
2D overlay composited over the 3D display pass.

## 5. Windowed live join (2026-12-11)

`player play --join <PLACE_ID>` opens the window over the live client. The
command acquires one place ticket, joins the advertised server, imports the
replica as `engine::live::LiveClient` does, and then shows that replica in the
same winit host the in-process path uses. `player run --join` and
`player session --join` keep the headless join described in
`docs/spec/player-run.md` section 5; only `play --join` enters the window, GPU,
GUI overlay and audio paths. The live library API and its frame points remain
those of `docs/spec/player-run.md` section 5.

### 5.1 Command line

- `play --join <ID>` accepts the play options `--width`, `--height`,
  `--fps-cap`, `--mute`, `--content-dir`, `--fetch-assets` and
  `--asset-cache-dir`, plus the ticket options `--credential-file`, `--job`
  and `--teleport`. The content options select the host of section 5.4.
- Local `play` accepts `--credential-file <FILE>` too. The session cookie is
  sent only to `roblox.com` hosts and only for that run, so restricted
  avatar textures and clothing fetch without touching the content cache or
  any project file; without it the fetch is anonymous and `401`/`403` are
  typed terminal failures.
- `--frames N` is valid only together with `--join` for `play`. It stops the
  window after `N` presented frames; without it the window runs until the
  user closes it. `--frames 0` closes after boot without presenting a frame.
- `--session-clients` greater than one is a usage error with `--join`: a live
  join has exactly one replica.
- `--place` is a usage error for `play`; the place id comes from `--join`.
  The local service options (`--data-*`, `--test-mode`, `--seed`,
  `--clock-epoch-ms`, `--*-policy`, `--places-manifest`,
  `--marketplace-catalog`, `--shutdown-timeout`, `--exit-on-empty`) do not
  describe a live window and are accepted but ignored; the live client has no
  local server backends.
- `play --join` prints one `joined: place_id=… player_id=… peer_id=… mtu=…`
  line before draining boot output, as `player join` does.

**Decision:** `--frames` for a windowed run counts presented scheduler frames,
not wall-clock time, so a capped window and an uncapped window stop after the
same amount of simulated work.

### 5.2 Host abstraction

`player::client::PlayHost` is the seam between the window runner and the
displayed client. It owns:

- the per-frame `advance(seconds)`;
- `push_input(events)` for the next displayed frame;
- `set_client_size(size)`, which updates the input layout and writes the
  script-visible `Camera.ViewportSize`;
- `set_gui_inset(inset)` for input coordinate conversion;
- `health()`, so a host that cannot continue closes the window with a typed
  `PlayError`;
- `drain_output()`, returning already-tagged stdout/stderr lines.

`SessionClientView` implements the trait over client 1 of an in-process
`Session`; the server and every client still advance in connection order and
the non-displayed clients still drain output. `engine::live::LiveClient`
implements the trait directly: `advance` runs the live receive, script,
render-step and send rows, and the output drain tags records `client1`. Both
implementations answer `health` with `Ok` until a live transport closes; a
closed live transport is `PlayError::LiveClosed`, which the binary prints as
`error: the live connection closed` and exits with status 1.

`player::client::FrameDriver` is the window-independent half of the frame:
it owns the render counter and the logical viewport, queues input, advances
the host, rebuilds and installs the GUI hit tester, and builds the
`rbx_render::FrameInput` with `QualityLevel::AUTOMATIC`. The window presents
`FrameInput::build()`; a headless test can inspect the same `FrameInput` and
GUI draw list without a display or GPU. `FrameDriver::set_viewport` is called
on window creation and on every resize.

`play --join` requests the scripted `PlayerModule` on the joined client
(`LiveClient::connect_with_content_and_player_module`); the headless `join`
command does not. See `docs/spec/client-app.md` section 3.2.

### 5.3 Live frame behaviour

The frame loop is the in-process loop of section 3.3 with the host swapped:

1. the real-time clock and `--fps-cap` decide whether a frame runs;
2. queued window input is pushed to the live client;
3. `LiveClient::advance` adds the rounded milliseconds to the caller-owned
   session clock and runs the client scheduler frame, including the live
   receive and send rows;
4. `health` must still be `Ok`;
5. the GUI is laid out from the replica (`PlayerGui` when present, otherwise
   `StarterGui`), its `Absolute*` properties are synced and its hit tester is
   installed;
6. the render `FrameInput` is built from the replica and `FrameInput::build()`
   produces the snapshot the GPU presents;
7. the stereo mixer is pumped into the system audio device and host output is
   drained.

`Camera.ViewportSize`, the GUI inset, the overlay conversion, the
image-resolution rules and the audio-output behaviour are the same as the
in-process path. The replica's `Workspace.CurrentCamera` supplies the camera;
the client controller creates a camera if the snapshot did not carry one.

### 5.4 Live content

A live window builds a `ContentHost` with the same rules as `player run`:

- `--content-dir` selects the local store; it is relative to the process
  working directory and must exist. A join by id has no place file, so the
  default is `<asset-cache-dir>/content` and the cache directory is also the
  `rbxlocal://` project root.
- `--fetch-assets` defaults to on for `play --join` (and the headless `join`).
  Disabling it still reads the on-disk cache but opens no socket.
- `--asset-cache-dir` names the fetch cache, default `rbx-assets-cache`.

After the join snapshot is imported, the host primes every content-bearing
instance before the first frame: `MeshPart.MeshContent`/`MeshId` and
`TextureContent`/`TextureID`, `SpecialMesh` `FileMesh` meshes and textures,
`Decal`/`Texture` albedo and PBR maps, `SurfaceAppearance` maps,
`ImageLabel`/`ImageButton` images, `Sound.SoundId`/`AudioContent`, and
`Animation.AnimationId`/`AnimationContent` as animation containers.
`AudioPlayer` keeps its `AutoLoad` rule and starts no request here.

The same host feeds the scene builder, the GUI overlay's
`StoreImageResolver`, and the engine's sound resolver and probe. A content
property written after the join is recorded by a tree-level observer and
requested at the next frame start; attaching a subtree requests the content of
every instance it brought into the `DataModel`.

### 5.5 Limitations and open items

- A live window cannot authenticate content requests. Only public assets can
  be fetched; a restricted asset's `401` or `403` is a typed terminal failure
  that draws no pixels or sound, not a retry target.
- A live window is not exercised against Roblox's servers by the default
  test suite. The deterministic coverage joins a loopback `ServerSession`,
  and the windowed live test is `#[ignore]`d because it needs a display and a
  GPU adapter.
- The stock-server gaps in `docs/spec/player-run.md` section 5.6 also apply
  to the window: schema decoding, incremental creation, streaming and
  character spawning are covered only by the loopback harness.
- The GUI inset stays zero, as section 3.6.1 records; the trait carries it so
  a future top bar can set one.

### 5.6 Test coverage

`crates/player/tests/play_live.rs` starts a loopback `ServerSession`, joins a
`LiveClient` through a synthetic ticket and drives the window-independent
`FrameDriver` over the replica. It asserts that the replicated Part reaches
`FrameInput::scene.parts` at its snapshot transform, that
`Workspace.CurrentCamera` produces a render camera, that a `ScreenGui` Frame
and TextLabel reach `rbx-gui`'s draw list, and that one `ArrowRight` input
batch moves the camera. `crates/player/tests/live_content.rs` joins the same
way with a synthetic content directory and asserts the primed mesh, texture,
image, sound and animation hand-offs, a content-property write after the join,
and the fetch path through a scripted remote transport. A second test in
`play_live.rs`, `a_windowed_live_play_presents_frames`, is `#[ignore]`d: it
opens a real window over the same live replica for two frames and needs a
window system and a GPU adapter.

## 6. Superseded: headless `play --join` (retired 2026-12-11)

Before this revision `player play --join` parsed as the headless `join`
invocation and advanced 60 frames without opening a window. That fallback is
retired: `play --join` always opens the window, and the headless live command
is `player join` or `player run|session --join`.

## 6. Headless live join (2026-12-12)

`player join <PLACE_ID> --headless` is the offscreen twin of `play --join`.
It acquires one place ticket, joins the live server, and renders the replica
through `client::run_join_headless`, the same `run_headless_host` loop as
`play --headless`:

- `--size WxH` (default 1280x720), `--frames N`, `--dt S`,
  `--input-script F`, `--capture N:PATH`, `--capture-every N`,
  `--capture-on-input-mark`, `--until-input-done` and `--profile-frames` have
  the same meaning as for `play --headless`.
- `--corescripts roblox|rustblox|auto`, `--corescripts-dir`,
  `--corescripts-source studio|compiled|auto`, `--locale`, `--fflag`,
  `--content-dir`, `--fetch-assets`, `--asset-cache-dir`,
  `--content-packages` and `--content-cache-dir` select the live client's
  boot exactly as they select a local client's. The merged client flags, core
  localizations, Studio source packages and the scripted `PlayerModule` are
  installed before the joined engine boots (`LiveBootConfig`).
- A plain `join` rejects the offscreen options; `play --join` keeps its
  window and continues to reject `--headless`.
- The command prints the same `joined: place_id=… player_id=… peer_id=… mtu=…`
  line and tags output `[client1]`.

The live transport now sends the sealed Open Connection Request 2, opens the
sealed Reply 2 and switches to the steady AEAD (`join-security.md` sections
1-2; `net-transport-roblox.md` 5.6a.1 records the capture-derived layout).
The live edge still drops the sealed OCR2 because the official header and box
carry a preauthentication token chain generated from the runtime Rupp token
material and `PreAuthKey`; that generator is not specified yet. The headless path is complete and exercised by the local runner; it
produces captures as soon as a live join completes.
