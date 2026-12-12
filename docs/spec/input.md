# Input, UserInputService and ContextActionService

Behavioural specification for the client input pipeline: the platform-neutral
mapping from operating-system events to `UserInputType`, `KeyCode` and
`InputObject`; the `UserInputService` events and queries; context-action
binding and sinking; and the GUI layer that decides whether an input was
processed by the game before scripts see it. It describes only behaviour
observable from a script.

## 1. Scope

This spec covers:

- the platform-neutral host event stream (`HostEvent`) that a window backend
  produces for a client, and how each variant maps to an `InputObject`,
  `UserInputType` and `KeyCode`;
- the `InputObject` identity, property layout, mutation order and complete
  lifecycle across `Begin`, `Change`, `End` and `Cancel`, including which
  object is reused and which object is newly created;
- `UserInputService.InputBegan`, `InputChanged`, `InputEnded`, the
  `gameProcessedEvent` argument, and the order in which they fire relative to
  GUI input, `ContextActionService` and world input;
- the `IsKeyDown`/`GetKeysPressed`, `IsMouseButtonPressed`/
  `GetMouseButtonsPressed`, `IsGamepadButtonDown`/`GetGamepadState` and
  `GetMouseDelta`/`GetMouseLocation` families;
- keyboard input: physical `KeyCode` mapping, left/right modifiers,
  auto-repeat suppression, text entry, window focus and `TextBox` focus;
- mouse input: movement, buttons and wheel; `MouseBehavior`,
  `LockCenter`/`LockCurrentPosition`, `MouseDeltaSensitivity`, the GUI inset and
  the `GuiButton.Modal` override;
- touch input: per-contact `InputObject`s, `TouchStarted`/`TouchMoved`/
  `TouchEnded`, and the tap, long-press, drag, swipe, pan, pinch and rotate
  gesture events;
- gamepad input: connection slots, normalized Xbox/PlayStation/Switch
  controls, buttons, triggers, thumbsticks, query methods and the
  `PreferredInput`/`GetLastInputType` bookkeeping;
- `ContextActionService`: binding, rebinding, priority, stack order,
  `Sink`/`Pass` semantics, cancellation of an in-progress action, input
  matching and the touch-button surface;
- GUI input sinking: hit testing, `GuiObject.InputSink`, the legacy `Active`
  property, `GuiButton` activation, `TextBox` consumption, core UI and the
  resulting `gameProcessedEvent` value;
- gamepad GUI navigation: `GuiService.GuiNavigationEnabled`,
  `AutoSelectGuiEnabled` and `SelectedObject`, `Selectable`/`SelectionOrder`,
  `NextSelection*`, `SelectionGroup`/`SelectionBehavior*`, the movement
  algorithm and the selection events;
- the client frame position of input dispatch and the interaction with
  deferred signals.

Out of scope:

- GUI layout, rendering, `ZIndexBehavior` internals, text shaping, and the
  exact geometry of rotated or non-rectangular GUI objects; this spec consumes
  the renderer's ordered hit list and defines only the sink decisions;
- character and camera control logic: the default movement, jump, tool and
  camera bindings are ordinary core actions; only their sink results are in
  scope;
- VR, head tracking, accelerometer/gyro integration, haptics, `HapticService`,
  on-screen keyboard layout and animation;
- chat and top-bar UI behaviour, plugin/dock-widget input, the Studio command
  bar, and `CreateVirtualInput`/the `VirtualInput` test API;
- text composition and IME algorithms; only the host `TextInput` event and
  its delivery to a focused `TextBox` are mapped;
- network replication of input, server-side input services, exploit and
  anti-cheat behaviour, and the platform windowing API itself;
- the new Input Action System (`InputContext`, `InputAction`, `InputBinding`),
  which is separate from `ContextActionService` and not specified here.

## 2. Sources

### 2.1 Documentation

Snapshot for every `creator-docs` source: commit
`8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10), the same snapshot used
by the other specs in this directory.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, *Input*: <https://create.roblox.com/docs/input> | Cross-platform input classes, `PreferredInput` scenarios, default and reserved bindings |
| S2 | Roblox Creator Hub, *Mouse and keyboard input*: <https://create.roblox.com/docs/input/mouse-and-keyboard> | Mouse/keyboard basics, mouse icon, lock and delta behaviour |
| S3 | Roblox Creator Hub, *Mobile input*: <https://create.roblox.com/docs/input/mobile> | Touch devices, orientation and native touch features |
| S4 | Roblox Creator Hub, *Gamepad input*: <https://create.roblox.com/docs/input/gamepad> | Standard gamepad controls, common schemas and controller normalization |
| S5 | Roblox Creator Hub, `UserInputService`: <https://create.roblox.com/docs/reference/engine/classes/UserInputService> | Properties, methods, events, `gameProcessedEvent` descriptions |
| S6 | Roblox Creator Hub, `InputObject`: <https://create.roblox.com/docs/reference/engine/classes/InputObject> | Property meanings, object lifetime, `IsModifierKeyDown` |
| S7 | Roblox Creator Hub, `ContextActionService`: <https://create.roblox.com/docs/reference/engine/classes/ContextActionService> | Binding methods, action stack, priority, `Pass`/`Sink`, touch buttons, cancellation |
| S8 | Roblox Creator Hub, `GuiObject`: <https://create.roblox.com/docs/reference/engine/classes/GuiObject> | `Active`, `InputSink`, `Interactable`, input events, `GuiState` |
| S9 | Roblox Creator Hub, `GuiButton`: <https://create.roblox.com/docs/reference/engine/classes/GuiButton> | `Activated`, `MouseButton1*`, `MouseButton2*`, `SecondaryActivated`, `Modal` |
| S10 | Roblox Creator Hub, `TextBox`: <https://create.roblox.com/docs/reference/engine/classes/TextBox> | `Focused`, `FocusLost`, `HasFocus`, `CaptureFocus`, `ReleaseFocus`, `GetFocusedTextBox` |
| S11 | Roblox Creator Hub, `KeyCode` enum: <https://create.roblox.com/docs/reference/engine/enums/KeyCode> | Keyboard, gamepad and pseudo key-code names and meanings |
| S12 | Roblox Creator Hub, `UserInputType` enum: <https://create.roblox.com/docs/reference/engine/enums/UserInputType> | Input-type values |
| S13 | Roblox Creator Hub, `UserInputState` enum: <https://create.roblox.com/docs/reference/engine/enums/UserInputState> | State values and the `Cancel` meaning |
| S14 | Roblox Creator Hub, `MouseBehavior` enum: <https://create.roblox.com/docs/reference/engine/enums/MouseBehavior> | `Default`, `LockCenter`, `LockCurrentPosition` |
| S15 | Roblox Creator Hub, `InputSink` enum: <https://create.roblox.com/docs/reference/engine/enums/InputSink> | `None`, `Activate`, `All` |
| S16 | Roblox Creator Hub, `ContextActionPriority` and `ContextActionResult` enums: <https://create.roblox.com/docs/reference/engine/enums/ContextActionPriority>, <https://create.roblox.com/docs/reference/engine/enums/ContextActionResult> | `Low`/`Medium`/`High` and `Sink`/`Pass` |
| S17 | Roblox Creator Hub, `GuiService`: <https://create.roblox.com/docs/reference/engine/classes/GuiService> | `GetGuiInset`, navigation and selection-related members |
| S18 | Roblox Creator Hub, `ModifierKey` enum: <https://create.roblox.com/docs/reference/engine/enums/ModifierKey> | Modifier queries |
| S19 | Roblox Creator Hub, `PreferredInput` enum: <https://create.roblox.com/docs/reference/engine/enums/PreferredInput> | Preferred input values |
| S20 | Roblox Creator Hub, `TextBox:GetFocusedTextBox`, `UserInputService:GetMouseDelta`, `:GetMouseLocation`, `:GetKeysPressed`, `:GetMouseButtonsPressed`: <https://create.roblox.com/docs/reference/engine/classes/UserInputService> | Query semantics |
| S21 | Roblox Creator Hub, `GuiObject.InputBegan`, `:InputChanged`, `:InputEnded`, and the touch events: <https://create.roblox.com/docs/reference/engine/classes/GuiObject> | GUI event arguments and the "fires regardless of game state" rule |
| S22 | Roblox Creator Hub, `UserInputService.TouchStarted`, `:TouchMoved`, `:TouchEnded`, `:TouchTap`, `:TouchLongPress`, `:TouchDrag`, `:TouchSwipe`, `:TouchPan`, `:TouchPinch`, `:TouchRotate`, `:TouchTapInWorld` | Touch event arguments, states and `gameProcessedEvent` rules |
| S23 | Roblox Creator Hub, `UserInputService:GetStringForKeyCode`: <https://create.roblox.com/docs/reference/engine/classes/UserInputService/GetStringForKeyCode> | Keyboard-layout independence and gamepad label normalization |
| S24 | Roblox Creator Hub, `UserInputService.WindowFocused` and `:WindowFocusReleased`: <https://create.roblox.com/docs/reference/engine/classes/UserInputService> | Window focus semantics |
| S25 | Roblox Creator Hub, `GuiButton.Activated`: <https://create.roblox.com/docs/reference/engine/classes/GuiButton/Activated> | Activation across mouse, touch and gamepad A |
| S26 | Roblox Creator Hub, `GuiBase2d.SelectionGroup`, `SelectionBehaviorUp/Down/Left/Right`: <https://create.roblox.com/docs/reference/engine/classes/GuiBase2d> | Selection-group behavior semantics |
| S27 | Roblox Creator Hub, `SelectionBehavior` enum: <https://create.roblox.com/docs/reference/engine/enums/SelectionBehavior> | `Escape` and `Stop` item meanings and values |
| S28 | Roblox Creator Hub, `GuiObject.Selectable`, `SelectionOrder`, `NextSelectionUp/Down/Left/Right`, `GuiService.AutoSelectGuiEnabled`, `GuiService.GuiNavigationEnabled`: <https://create.roblox.com/docs/reference/engine/classes/GuiObject>, <https://create.roblox.com/docs/reference/engine/classes/GuiService> | Selection properties, defaults, Select-button behavior |

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2`, client version `0.750.0.7502041` | Exact member signatures, argument names, enum item values and property tags for `UserInputService`, `InputObject`, `ContextActionService`, `GuiObject`, `GuiButton`, `TextBox` and the related enums |

Only the allowed tracker file was consulted. No tracker assets, scripts or
other directories were used.

### 2.3 Public observations

These are used only where the reference documentation is silent, ambiguous or
known to disagree between versions. They are not treated as guarantees.

| Key | Observation |
|:---:|:------------|
| C1 | Measured GUI/input facts, late 2026: `InputObject.Position` is in the same coordinate space as GUI `AbsolutePosition`; `UserInputService:GetMouseLocation()` is in full-window space, so subtract `GuiService:GetGuiInset()` to obtain GUI space; the measured top-bar inset was 58 px and must be read at runtime, never hard-coded. <https://roclicks.gg/resources/ui/gui-input-facts> |
| C2 | Ordering report, 2023-02-23: `GuiObject.InputBegan` callbacks run before `ContextActionService` callbacks, which run before later `UserInputService` callbacks; a callback can set a flag that later CAS/UIS callbacks observe. SurfaceGui objects with `AlwaysOnTop = false` are ordered after CAS. <https://devforum.roblox.com/t/more-options-for-sinking-input-on-guiobjects/2195524> |
| C3 | Community confirmation, 2024-04-02: `gameProcessedEvent` is true for an input that a `ContextActionService` binding used. <https://devforum.roblox.com/t/help-me-understand-this/2907858> |
| C4 | Legacy touch/mouse sink report, 2019-08-06: overlapping buttons and `Active` frames behaved inconsistently between mouse and touch, and `InputChanged` fired for objects even when `InputBegan`/`InputEnded` did not. The report prompted a planned compatibility migration; this spec uses the current `InputSink` model instead of reproducing the old inconsistencies. <https://devforum.roblox.com/t/inconsistent-input-handlingsinking-for-buttons-and-active-controls/323965> |
| C5 | Thumbstick report, 2022-11-03: thumbstick positions are read from `InputChanged`; `InputBegan` is not the documented source. The X component runs from -1 (left) to 1 (right), and Y from -1 (down) to 1 (up). <https://devforum.roblox.com/t/how-to-tell-when-player-is-holding-thumbstick-in-certain-direction/2041430> |
| C6 | Arrow-key report, 2020-10-12: the default camera binds arrow keys through `ContextActionService` and sinks them, so `UserInputService.InputBegan` reports `gameProcessedEvent = true` for arrow keys even outside a `TextBox`. <https://devforum.roblox.com/t/userinputservice-gameprocessed-always-returns-true-for-arrow-keys/817413> |
| C7 | Typing report, 2022-12-26: `gameProcessedEvent` is true while the player types into chat or a `TextBox`; this is the canonical use of the flag. <https://devforum.roblox.com/t/gameprocessed-event/2087915> |
| C8 | Touch gesture documentation cross-check, 2026: gesture events are processed only when an `Active` GUI element under the gesture has a connected gesture handler in the same `ScreenGui`; a plain `ScrollingFrame` scroll does not by itself set the gesture flag, while `TouchStarted`/`TouchMoved`/`TouchEnded` use the normal UI-processing rule. [S22] |

Where this document says **Decision**, the sources do not define the behaviour,
or define it only as unspecified/implementation-defined. The decision is the
canonical rustblox behaviour; the alternative observed in the original engine,
if any, is recorded under section 5.

## 3. Behaviour

### 3.1 Terms and the input pipeline

- **Host event**: one platform-neutral event produced by the window backend
  (section 3.2). Host events are not script-visible.
- **Input batch**: all host events drained at one point of the client frame's
  input phase. A batch is dispatched atomically: every event in it completes
  the layer sequence in section 3.6.4 before the next batch starts.
- **Logical input**: one continuous interaction such as a key hold, a mouse
  button hold, one touch contact, one thumbstick axis, or one wheel notch.
- **`InputObject`**: the script-visible `Instance` representing one logical
  input. Its identity and mutation rules are in section 3.4.
- **Consumed** or **sunk**: a layer has claimed the input. Later layers that
  honour sinking do not receive it, and `gameProcessedEvent` is true when the
  input reaches `UserInputService`. `UserInputService` still observes the
  event; it is never skipped, only marked processed.
- **GUI layer**: the engine's hit testing and delivery of input to `GuiObject`
  instances, the focused `TextBox`, core UI (top bar, menu, chat) and GUI
  gamepad navigation.
- **CAS**: `ContextActionService` and its bound actions, including the
  engine's own default camera, character and tool actions.
- **World input**: 3D interaction handlers such as `ClickDetector`,
  `DragDetector` and tool activation. This spec does not define their
  internals; it only defines their place in the sink decision.
- **`gameProcessedEvent`**: a boolean snapshot computed for one layer event.
  It answers "did an earlier layer consume this input?" It is captured at
  dispatch time and does not change afterwards, even if a deferred handler
  runs later.

Input dispatch occupies row 10 of the client frame table in
`docs/spec/frame-pipeline.md`: after replication send and before the render
step. It may produce zero, one or many batches. A host without a display still
runs the frame, but its input phase produces no batches. The server never runs
this pipeline and has no usable `UserInputService` or `ContextActionService`.

All script-visible signals in this spec are normal engine signals and follow
`Workspace.SignalBehavior` (`Immediate`, `Deferred`, `AncestryDeferred`).
The layer ordering below is the *enqueue* order. A deferred signal enqueues its
invocation and runs it at the next resumption point, so a deferred
`InputBegan` handler can observe an `InputObject` that has already advanced to
`Change` or `End` by the time it runs. `ContextActionService` callbacks are
direct engine callbacks, not signals, and always run synchronously during
dispatch.

### 3.2 The host event stream

The window backend normalizes platform events into the following conceptual
variants before they reach the input subsystem. The names are descriptive;
the implementation may choose any equivalent representation.

| Variant | Fields | Notes |
|:--------|:-------|:------|
| `Key` | `physical: HostKey`, `state: Down\|Up`, `repeat: bool`, `time` | `physical` is a physical key position, not a layout-dependent character. `repeat` is true only for an OS auto-repeat. |
| `Text` | `text: String` | Composed/IME text. Delivered only to a focused `TextBox`; never creates a key event. |
| `CursorMove` | `x`, `y`, `dx`, `dy` | Client-area pixels, top-left origin, Y down. `dx`/`dy` are raw relative motion and remain meaningful while the cursor is locked. |
| `MouseButton` | `button: Left\|Right\|Middle`, `state: Down\|Up` | Buttons beyond the middle one are dropped. |
| `Wheel` | `notches: f32` | Positive is forward/away from the user. The backend converts line, pixel or page deltas into notches. |
| `Touch` | `id: u64`, `phase: Start\|Move\|End\|Cancel`, `x`, `y` | `id` is stable for one contact and may be reused by the OS only after `End`/`Cancel`. |
| `GamepadConnected` | `slot: 1..8`, `kind` | The slot is assigned by the host; see section 3.9. |
| `GamepadDisconnected` | `slot: 1..8` | |
| `GamepadButton` | `slot`, `button: HostGamepadButton`, `value: f32` | Digital buttons report 0 or 1; triggers report 0..1. |
| `GamepadAxis` | `slot`, `axis: HostGamepadAxis`, `value: f32` | Raw stick axes in -1..1. |
| `WindowFocus` | `focused: bool` | The main client window gained or lost keyboard focus. |
| `DeviceMotion` | `kind`, `value` | Optional accelerometer/gyro sample; only the `InputObject` shape is in scope. |

Coordinates are in the same pixel space that the renderer uses for GUI
`AbsolutePosition`: client-area pixels after the host's DPI scale, with the
origin at the top-left of the whole client area. The host must not include
window decoration. A resize changes the coordinate space for subsequent
events; no synthetic move event is generated by a resize.

The host must preserve OS event order. It may coalesce pointer motion, but only
as described below. A key or button `Down` followed by `Up` in the same batch
is delivered as two events in that order, even if the physical contact was
shorter than a frame.

#### 3.2.1 Keyboard mapping

`HostKey` names in the table are the W3C `KeyboardEvent.code` physical-key
names. A backend without those names must use an equivalent stable physical
identifier. The mapping is layout-independent: an AZERTY key in the QWERTY `Q`
position produces `KeyCode.Q`, not the character printed on the keycap.

| Host key | `KeyCode` |
|:---------|:----------|
| `KeyA` .. `KeyZ` | `A` .. `Z` |
| `Digit0` .. `Digit9` | `Zero` .. `Nine` |
| `Backquote` | `Backquote` |
| `Minus` | `Minus` |
| `Equal` | `Equals` |
| `BracketLeft` | `LeftBracket` |
| `BracketRight` | `RightBracket` |
| `Backslash` | `BackSlash` |
| `Semicolon` | `Semicolon` |
| `Quote` | `Quote` |
| `Comma` | `Comma` |
| `Period` | `Period` |
| `Slash` | `Slash` |
| `IntlBackslash` | `BackSlash` |
| `IntlRo` | `Slash` |
| `IntlYen` | `BackSlash` |
| `Enter` | `Return` |
| `NumpadEnter` | `KeypadEnter` |
| `Escape` | `Escape` |
| `Backspace` | `Backspace` |
| `Tab` | `Tab` |
| `Space` | `Space` |
| `CapsLock` | `CapsLock` |
| `NumLock` | `NumLock` |
| `ScrollLock` | `ScrollLock` |
| `Pause` | `Pause` |
| `Break` | `Break` |
| `PrintScreen` | `Print` |
| `SysReq` | `SysReq` |
| `ContextMenu` | `Menu` |
| `Power` | `Power` |
| `Clear` | `Clear` |
| `Help` | `Help` |
| `Insert` | `Insert` |
| `Delete` | `Delete` |
| `Home` | `Home` |
| `End` | `End` |
| `PageUp` | `PageUp` |
| `PageDown` | `PageDown` |
| `ArrowUp` | `Up` |
| `ArrowDown` | `Down` |
| `ArrowLeft` | `Left` |
| `ArrowRight` | `Right` |
| `ShiftLeft` / `ShiftRight` | `LeftShift` / `RightShift` |
| `ControlLeft` / `ControlRight` | `LeftControl` / `RightControl` |
| `AltLeft` / `AltRight` | `LeftAlt` / `RightAlt` |
| `MetaLeft` / `MetaRight` | `LeftMeta` / `RightMeta` |
| `SuperLeft` / `SuperRight` | `LeftSuper` / `RightSuper` when the backend distinguishes them; otherwise `LeftMeta` / `RightMeta` |
| `F1` .. `F15` | `F1` .. `F15` |
| `F16` .. `F24` | dropped (no `KeyCode` item) |
| `Numpad0` .. `Numpad9` | `KeypadZero` .. `KeypadNine` |
| `NumpadDecimal` | `KeypadPeriod` |
| `NumpadDivide` | `KeypadDivide` |
| `NumpadMultiply` | `KeypadMultiply` |
| `NumpadSubtract` | `KeypadMinus` |
| `NumpadAdd` | `KeypadPlus` |
| `NumpadEqual` | `KeypadEquals` |
| `Lang1` .. `Lang5` | `World0` .. `World4` |
| `Intl1` .. `Intl9` | `World5` .. `World13` (Decision) |
| `World0` .. `World95` supplied directly by the backend | the same `KeyCode` |
| `Media*`, `Browser*`, `Launch*`, any unlisted key | dropped |

The numeric values of `KeyCode` are the pinned enum values [T1], for example
`Zero = 48`, `A = 97`, `Return = 13`, `KeypadZero = 256`, `F1 = 282`,
`LeftShift = 304`, `ButtonA = 1002`. Implementations should resolve the enum
from reflection rather than repeating magic numbers.

Character-producing keys are still reported by physical position. The
backend may additionally report a `Text` event for the composed character;
that event is not a `KeyCode` and does not create a `UserInputService` event.
Dead keys, compose sequences and IME composition therefore change text entry
without changing the physical key stream. A layout key with no QWERTY
position is dropped from the key stream but may still produce `Text`.

Punctuation items whose names describe a shifted character — `QuotedDouble`,
`Hash`, `Dollar`, `Percent`, `Ampersand`, `LeftParenthesis`, `RightParenthesis`,
`Asterisk`, `Plus`, `Colon`, `LessThan`, `GreaterThan`, `Question`, `At`,
`LeftCurly`, `Pipe`, `RightCurly`, `Tilde` and `Caret` — are not produced by the
physical-position mapping above. A US-QWERTY physical key reports its unshifted
item (`Quote` for `'`, `Two` for `2`, `Backquote` for `` ` ``), regardless of
Shift. The shifted items remain valid values for bindings, queries and
`GetStringForKeyCode`, and a layout or legacy backend that reports a shifted
character code may produce them. The original's exact treatment of Shift+digit
and non-US layouts is an open question.

The `Thumbstick1Up`/`Down`/`Left`/`Right` and `Thumbstick2*` key codes belong to
the Input Action System's directional bindings; `UserInputService` reports a
thumbstick as `Thumbstick1`/`Thumbstick2` with a two-axis `Position`. The
`MouseX`, `MouseY`, `TouchPosition` and similar pseudo keys are likewise not
produced by `UserInputService` input events.

Auto-repeat is not a new input. A `Key` `Down` with `repeat = true` while the
key is already held is ignored completely: no `InputBegan`, no `InputChanged`,
no `InputObject` change. The OS repeat stops when the key is released or the
window loses focus.

The left and right variants of Shift, Control, Alt and Meta are distinct
`KeyCode`s and distinct held-key entries. `IsKeyDown(KeyCode.LeftShift)` and
`IsKeyDown(KeyCode.RightShift)` are independent. `InputObject:IsModifierKeyDown`
maps `ModifierKey.Shift` to either Shift key, `Ctrl` to either Control key,
`Alt` to either Alt key, and `Meta` to either Meta key. `LeftSuper` and
`RightSuper` are not treated as Meta by that query; they are separate physical
keys if the backend produces them.

AltGr is reported as `RightAlt`. The backend must not synthesize a concurrent
`LeftControl` for AltGr. Caps Lock and Num Lock produce their own key events;
the input subsystem does not interpret the toggled state.

#### 3.2.2 Mouse mapping

| Host input | `UserInputType` | `InputObject.KeyCode` | Phases |
|:-----------|:----------------|:----------------------|:-------|
| `MouseButton.Left` | `MouseButton1` | `None` | `Begin`, `End` |
| `MouseButton.Right` | `MouseButton2` | `None` | `Begin`, `End` |
| `MouseButton.Middle` | `MouseButton3` | `None` | `Begin`, `End` |
| `CursorMove` | `MouseMovement` | `None` | `Change` only |
| `Wheel` | `MouseWheel` | `None` | `Change` only |

Additional mouse buttons (back/forward, tilt) produce no `InputBegan`,
`InputChanged` or `InputEnded` event. Their dedicated `KeyCode` items
(`MouseBackButton`, `MouseNoButton`) are not delivered through
`UserInputService`.

The wheel is quantized into detents. The backend accumulates fractional
`notches`; each completed whole unit emits one `MouseWheel` `Change` event with
`Position.Z = +1` for forward and `-1` for backward. A single physical
notification may produce more than one event if it reports more than one
detent. Horizontal wheel motion is dropped. High-resolution wheel devices use
the same accumulator; partial detents do not emit. The canonical accumulator
rule is a Decision; see section 5.

#### 3.2.3 Touch mapping

Each contact is a separate logical input identified by the host `id`. A
`Start` creates the contact, `Move` updates it, and `End`/`Cancel` finishes it.
If the OS reuses an `id` after the previous contact ended, it is a new logical
input and receives a new `InputObject`. Contacts are independent: a second
finger never reuses the first finger's object.

Coordinates are converted to the same GUI-relative space as
`InputObject.Position` (section 3.5.1). The Z component of a touch position is
always zero. A touch `Move` before the contact's `Start` or after its
`End`/`Cancel` is ignored. A `Start` for an already-active `id` is treated as
`Cancel` of the old contact followed by `Start` of a new one.

Mouse emulation is not performed. If an OS generates synthetic mouse events
while a native touch contact is active, the backend must suppress those
synthetic events so the experience does not see both a touch and a mouse
button for the same finger. If the OS does not generate touch events at all,
the backend may expose a touch-capable device as mouse-only.

#### 3.2.4 Gamepad mapping

A gamepad is normalized to the Xbox layout used by the Roblox control
schemas [S4]. Physical positions, not printed labels, decide the normalized
button:

| Standard gamepad input | `KeyCode` |
|:-----------------------|:----------|
| button 0 (south; cross on PlayStation) | `ButtonA` |
| button 1 (east; circle) | `ButtonB` |
| button 2 (west; square) | `ButtonX` |
| button 3 (north; triangle) | `ButtonY` |
| button 4 (left bumper) | `ButtonL1` |
| button 5 (right bumper) | `ButtonR1` |
| button 6 (left trigger) | `ButtonL2`, analog pressure in `Position.Z` |
| button 7 (right trigger) | `ButtonR2`, analog pressure in `Position.Z` |
| button 8 (select/view/share) | `ButtonSelect` |
| button 9 (start/menu/options) | `ButtonStart` |
| button 10 (left stick press) | `ButtonL3` |
| button 11 (right stick press) | `ButtonR3` |
| button 12 | `DPadUp` |
| button 13 | `DPadDown` |
| button 14 | `DPadLeft` |
| button 15 | `DPadRight` |
| axis 0/1 | `Thumbstick1`, X = axis 0, Y = -axis 1 |
| axis 2/3 | `Thumbstick2`, X = axis 2, Y = -axis 3 |
| axis 4/5 on backends that expose triggers as axes | `ButtonL2`/`ButtonR2` pressure |

The trigger axes are normalized to 0..1. The Y inversion makes "stick up"
positive, matching the observed `InputObject.Position.Y` convention [C5].
PlayStation Cross/Circle/Square/Triangle, Xbox A/B/X/Y and Switch's physical
south/east/west/north buttons all map to `ButtonA`/`ButtonB`/`ButtonX`/
`ButtonY` respectively; the printed label is not part of the mapping.

The gamepad button/axis ordering inside one batch is fixed: pads in ascending
slot order, then controls in ascending `KeyCode` numeric order, with the two
thumbsticks after the buttons (`Thumbstick1 = 1016`, `Thumbstick2 = 1017`).
This makes multi-change batches deterministic.

#### 3.2.5 Focus and text mapping

A `WindowFocus false` event cancels every active logical input, then fires
`UserInputService.WindowFocusReleased`; see section 3.14. A `WindowFocus true`
event fires `WindowFocused` and does not synthesize any key or button events.
If the OS reports a key as still held after focus returns, that key is ignored
until its next physical `Up`; the backend must remember the "cancelled but
physically held" set so a spurious `Begin` cannot occur.

`Text` events are delivered only to a focused and editable `TextBox`. They
update text, cursor and selection, but do not create a `UserInputService`
`InputChanged` event in this specification. `UserInputType.TextInput`,
`InputMethod` and `Focus` are legacy informational values that can appear in
`GetLastInputType` in the original; canonical rustblox does not produce
`InputBegan`/`InputChanged`/`InputEnded` for them, and `GetLastInputType` does
not report them. This is a Decision and an open question.

### 3.3 Enumerations used by the input contract

| Enum | Values used here |
|:-----|:-----------------|
| `UserInputType` | `MouseButton1 = 0`, `MouseButton2 = 1`, `MouseButton3 = 2`, `MouseWheel = 3`, `MouseMovement = 4`, `Touch = 7`, `Keyboard = 8`, `Focus = 9`, `Accelerometer = 10`, `Gyro = 11`, `Gamepad1 = 12` through `Gamepad8 = 19`, `TextInput = 20`, `InputMethod = 21`, `None = 22` |
| `UserInputState` | `Begin = 0`, `Change = 1`, `End = 2`, `Cancel = 3`, `None = 4` |
| `MouseBehavior` | `Default = 0`, `LockCenter = 1`, `LockCurrentPosition = 2` |
| `ModifierKey` | `Shift = 0`, `Ctrl = 1`, `Alt = 2`, `Meta = 3` |
| `PreferredInput` | `KeyboardAndMouse = 0`, `Gamepad = 1`, `Touch = 2`, `MicroGamepad = 3` |
| `InputSink` | `None = 0`, `Activate = 1`, `All = 100` |
| `ContextActionPriority` | `Low = 1000`, `Medium = 2000`, `High = 3000` |
| `ContextActionResult` | `Sink = 0`, `Pass = 1` |

`UserInputState.None` is not a live state. It is the initial value of a
freshly allocated `InputObject` before its first event fills it in, and it can
be observed in edge cases (for example an object retained before any event was
dispatched to script). A script must not use it to mean "ended".

`InputObject.UserInputType` values `Accelerometer` and `Gyro` are reserved for
the device-motion events. The input pipeline does not produce them from
keyboard, mouse, touch or gamepad events; sections 3.12 and 6 describe their
limited role.

### 3.4 `InputObject`

#### 3.4.1 Class and properties

`InputObject` is a non-creatable `Instance` (`NotCreatable`, not replicated).
It has no parent when handed to a script. Its script-visible properties are:

| Property | Type | Meaning |
|:---------|:-----|:--------|
| `UserInputType` | `UserInputType` | Which device/source class this input belongs to. Set at creation; never changes. |
| `KeyCode` | `KeyCode` | Physical key or gamepad control, or `None` for mouse, touch and wheel. Set at creation; never changes. |
| `UserInputState` | `UserInputState` | `Begin`, `Change`, `End` or `Cancel` for this dispatch. |
| `Position` | `Vector3` | Position or axis value; see the table below. |
| `Delta` | `Vector3` | Change since the previous event for continuous inputs; zero for discrete inputs. |

The property types and tags are those of the pinned API dump [T1]. The engine
owns the values. A script may assign these properties through property syntax
(the dump marks them `ReadWrite`), but the next engine update overwrites them
and a script-written value never changes matching, hit testing or engine
state. The engine's value is authoritative for all queries.

Position and delta by input kind:

| Input kind | `Position` | `Delta` |
|:-----------|:-----------|:--------|
| Keyboard key | `(0, 0, 0)` | `(0, 0, 0)` |
| Mouse button | Mouse position in GUI space at `Begin`; updated at `End` | `(0, 0, 0)` |
| Mouse movement | Current mouse position in GUI space | Raw movement since the previous batch, scaled by `MouseDeltaSensitivity`; X right, Y down |
| Mouse wheel | `(mouseX, mouseY, notch)` where notch is +1 forward / -1 backward | `(0, 0, notch)` |
| Touch | Contact position in GUI space, Z = 0 | Movement since the previous batch for that contact, X right, Y down |
| Gamepad digital button | `(0, 0, 0)` | `(0, 0, 0)` |
| Gamepad trigger | `(0, 0, pressure)` with pressure 0..1 | `(0, 0, pressure change)` |
| Gamepad thumbstick | `(x, y, 0)` with each component -1..1 and Y up | `(dx, dy, 0)` since the previous batch |
| Device motion | Sensor-defined vector | Sensor-defined change |

`InputObject.Position` for mouse and touch is in the GUI coordinate space:
the window position minus the top-left GUI inset. `UserInputService:GetMouseLocation`
is the full-window position and therefore differs by the inset [S20][C1].
The Z component of a touch position is always zero. The wheel's Z component is
the only positional component that describes the wheel; X and Y are the mouse
location when the notch was delivered.

#### 3.4.2 Identity and reuse

The same `InputObject` is reused for every phase of one logical input. Scripts
may rely on object identity to follow a key hold, a mouse-button hold, a
thumbstick or a single touch contact.

| Logical input | Creation | Reuse | End of life |
|:--------------|:---------|:------|:------------|
| Keyboard key | First `Down` while the key is not held | Every repeat is suppressed, so no further phases until `Up` | `Up` sets `End`; the next press creates a new object |
| Mouse button | `Down` | Reused until the matching `Up`/cancel | `End`/`Cancel`; the next press creates a new object |
| Mouse movement | First motion sample | One persistent object per mouse for the whole session | Never ends; state is always `Change` |
| Mouse wheel | First notch | One persistent object per mouse; each notch reuses it | Never ends; state is always `Change` |
| Touch | `Start` of a contact | Reused for every `Move`, `End` and `Cancel` of that contact | `End`/`Cancel`; a later contact, even with a reused OS id, gets a new object |
| Gamepad digital button | Press | Reused until release | `End`/`Cancel`; next press creates a new object |
| Gamepad trigger | Pressure reaches the activation threshold | Reused for pressure changes and release | `End`/`Cancel`; next press creates a new object |
| Gamepad thumbstick | First sample while connected | One persistent object per axis per gamepad | Never ends while the pad is connected; a new connection gets a new object |
| Device motion | First sample | One persistent object per sensor | Never ends |

A mouse movement or wheel object is created on first use and then updated for
the rest of the session. This is a deliberate special case: these sources have
no `Begin`/`End` and scripts commonly compare only touch and button identities.
The identity of movement and wheel objects is stable but scripts must not
depend on a new object per frame.

An object that has ended is not reanimated. A new press or contact creates a
new object even if its `UserInputType` and `KeyCode` match a previous one.
Holding a `InputObject` reference after `End`/`Cancel` is valid; its properties
keep the final values and it receives no further changes.

#### 3.4.3 Property mutation order and `Changed`

Before the first layer event for a logical input, the engine creates the object
and fills `UserInputType`, `KeyCode`, `Position`, `Delta` and
`UserInputState`. Scripts cannot observe this initial fill because the object
has not been handed to them yet.

For a later phase, the engine applies the changes in this order:

1. `Position` (if changed);
2. `Delta` (if changed);
3. `UserInputState` (if changed).

Each assignment fires the normal `Instance.Changed` signal with the property
name, and the matching `GetPropertyChangedSignal`, in that order, before the
layer events for the phase are dispatched. `UserInputType` and `KeyCode` never
change after creation, so they do not produce later `Changed` events. A batch
that only changes the state but not the position (for example a key release)
therefore produces `Changed("UserInputState")` before `InputEnded`.

When a signal is deferred, the property assignment and the enqueue happen at
dispatch time; the handler observes the property values as they are when the
handler eventually runs, which may be later than the enqueued phase. This is
the same mutable-object rule as section 3.1. `gameProcessedEvent` is a value
captured at enqueue time and is not re-evaluated.

#### 3.4.4 `IsModifierKeyDown`

`InputObject:IsModifierKeyDown(modifierKey)` returns true when the requested
modifier is currently held anywhere on the keyboard, regardless of which
`InputObject` it is called on:

| Argument | True when |
|:---------|:----------|
| `ModifierKey.Shift` | `LeftShift` or `RightShift` is down |
| `ModifierKey.Ctrl` | `LeftControl` or `RightControl` is down |
| `ModifierKey.Alt` | `LeftAlt` or `RightAlt` is down |
| `ModifierKey.Meta` | `LeftMeta` or `RightMeta` is down |

The method reads the current held-key state, not the state at the object's
creation or at the event's dispatch. Calling it from a deferred handler can
therefore observe a modifier that was pressed after the event was enqueued.
If no modifier of that kind is down, it returns false. It does not alter any
input state.

### 3.5 Coordinate spaces and GUI-relative positions

#### 3.5.1 The GUI inset

The engine has a top-left GUI inset, exposed by `GuiService:GetGuiInset()`
[S17]. It describes the reserved top bar and, on some devices, side/bottom
safe-area insets. The inset is dynamic: it can change with device orientation,
fullscreen state, safe-area changes and platform version. It must be read at
runtime and never hard-coded.

- **Full-window space** is the host coordinate space from section 3.2:
  origin at the top-left of the client area, Y down, in client pixels. It
  includes the inset area.
- **GUI space** is full-window space translated by `-(inset.left, inset.top)`.
  GUI `AbsolutePosition` values, `InputObject.Position` for mouse/touch, and
  GUI hit testing all use this space. A `ScreenGui` with
  `IgnoreGuiInset = true` can place content at negative GUI coordinates; that
  does not change the input conversion.
- `UserInputService:GetMouseLocation()` returns full-window space [S20][C1].
  To align it with a GUI element, subtract the top-left inset. Calling
  `Camera:ScreenPointToRay` with it would be off by the inset; canonical
  scripts use `InputObject.Position` or subtract the inset.

For a mouse at full-window `(wx, wy)`, `InputObject.Position` is
`(wx - inset.left, wy - inset.top, 0)`. For a touch, the same conversion is
applied with `Z = 0`. `Delta` is unaffected by the inset because it is a
difference of two positions in the same space. `GetMouseLocation()` returns
`(wx, wy)` even after the inset changes; it does not re-derive from the last
`InputObject`.

#### 3.5.2 Locked mouse positions

When the mouse is effectively locked (section 3.7), the host keeps a logical
cursor position:

- `LockCenter`: full-window position is the centre of the client area,
  `(width / 2, height / 2)` in client pixels, with fractional halves allowed;
- `LockCurrentPosition`: full-window position is the position at the moment
  the lock became effective;
- `Default`: full-window position follows the OS cursor.

`InputObject.Position` for any mouse input delivered while locked uses the
locked position converted to GUI space. `GetMouseLocation()` returns the
locked full-window position. Motion still produces `MouseMovement` events with
the attempted `Delta`; the reported position does not move.

### 3.6 `UserInputService` events and dispatch

#### 3.6.1 Event catalogue

All events are client-only. They do not fire while the client window is not
focused (except `WindowFocusReleased` and the focus events themselves), and
they do not fire on the server.

| Event | Arguments | When |
|:------|:----------|:-----|
| `InputBegan` | `input: InputObject`, `gameProcessedEvent: boolean` | A key/button/trigger press, a touch start, or the activation of a discrete input. Not mouse movement, not the wheel, not a thumbstick. |
| `InputChanged` | `input: InputObject`, `gameProcessedEvent: boolean` | Mouse movement, wheel notch, touch movement, thumbstick movement, trigger pressure change. Not a keyboard repeat. |
| `InputEnded` | `input: InputObject`, `gameProcessedEvent: boolean` | Key/button/trigger release, touch end or cancel, or a forced cancel. |
| `TouchStarted` | `touch: InputObject`, `gameProcessedEvent: boolean` | After the matching `InputBegan` for a touch contact. |
| `TouchMoved` | `touch: InputObject`, `gameProcessedEvent: boolean` | After the matching `InputChanged` for a touch contact. |
| `TouchEnded` | `touch: InputObject`, `gameProcessedEvent: boolean` | After the matching `InputEnded` for a touch contact, including cancellation. |
| `TouchTap` | `touchPositions: Array<Vector2>`, `gameProcessedEvent: boolean` | A completed tap, after `TouchEnded`. |
| `TouchTapInWorld` | `position: Vector2`, `processedByUI: boolean` | A tap that is not over a GUI element; after `TouchTap`. |
| `TouchLongPress` | `touchPositions: Array<Vector2>`, `state: UserInputState`, `gameProcessedEvent: boolean` | A held contact crosses the long-press threshold, and later its `End`/`Cancel`. |
| `TouchDrag` | `dragDirection: SwipeDirection`, `numberOfTouches: int`, `gameProcessedEvent: boolean` | The start of a deliberate one-finger drag, once per gesture. |
| `TouchSwipe` | `swipeDirection: SwipeDirection`, `numberOfTouches: int`, `gameProcessedEvent: boolean` | A completed fast swipe, on release. |
| `TouchPan` | `touchPositions`, `totalTranslation: Vector2`, `velocity: Vector2`, `state`, `gameProcessedEvent` | One- or multi-finger pan, `Begin`/`Change`/`End`. |
| `TouchPinch` | `touchPositions`, `scale: float`, `velocity: float`, `state`, `gameProcessedEvent` | Two-finger pinch, `Begin`/`Change`/`End`. |
| `TouchRotate` | `touchPositions`, `rotation: float`, `velocity: float`, `state`, `gameProcessedEvent` | Two-finger rotation, `Begin`/`Change`/`End`. |
| `GamepadConnected` | `gamepadNum: UserInputType` | A pad becomes available in a slot. |
| `GamepadDisconnected` | `gamepadNum: UserInputType` | A pad is removed; active inputs were already cancelled. |
| `LastInputTypeChanged` | `lastInputType: UserInputType` | The value returned by `GetLastInputType` changes. |
| `TextBoxFocused` | `textboxFocused: TextBox` | A `TextBox` gains focus, after `TextBox.Focused`. |
| `TextBoxFocusReleased` | `textboxReleased: TextBox` | A `TextBox` loses focus, after `TextBox.FocusLost`. |
| `WindowFocused` | none | The client window gains focus. |
| `WindowFocusReleased` | none | The client window loses focus, after active inputs were cancelled. |
| `PointerAction` | `wheel: float`, `pan: Vector2`, `pinch: float`, `gameProcessedEvent: boolean` | Pointer gesture. One wheel detent fires one event with `wheel = ±1`, `pan = Vector2.zero`, `pinch = 0`; trackpad pan/pinch aggregation is not implemented. |

The exact argument names and types are those of the pinned API dump [T1].
`SwipeDirection` values are `Up`, `Down`, `Left` and `Right`; the dominant
axis decides, with a horizontal component winning ties (Decision).

`InputBegan` does not capture mouse wheel movement [S5]. It also does not
capture a thumbstick movement: thumbsticks are continuous and only produce
`InputChanged`. Triggers are the one analog control with begin/end phases
because they also act as buttons.

#### 3.6.2 Event matrix

| Logical input | `InputBegan` | `InputChanged` | `InputEnded` |
|:--------------|:------------:|:--------------:|:------------:|
| Keyboard key | yes, at `Down` | no | yes, at `Up` |
| Mouse button | yes, at `Down` | no | yes, at `Up` or capture cancel |
| Mouse movement | no | yes, at most once per batch | no |
| Mouse wheel | no | yes, once per detent | no |
| Touch contact | yes, at `Start` | yes, at `Move` | yes, at `End`/`Cancel` |
| Gamepad digital button | yes, at press | no | yes, at release |
| Gamepad trigger | yes, when pressure reaches 0.5 | yes, while held and pressure changes | yes, when pressure falls below 0.5 |
| Gamepad thumbstick | no | yes, while the stick is outside the deadzone | no |
| Device motion | no | yes, at sensor rate | no |

Every dispatched event carries the object identity from section 3.4.2. For a
keyboard key, the `InputBegan` and later `InputEnded` use the same object. For
a touch, all three phases and all intermediate `Touch*` events use the same
object. For a mouse button, `InputBegan` and `InputEnded` use the same object;
there is no `InputChanged` for the button itself.

#### 3.6.3 `gameProcessedEvent`

`gameProcessedEvent` is true when an earlier layer consumed the input, and
false when the input reached `UserInputService` unclaimed. The layers are
listed in section 3.6.4.

| Situation | `gameProcessedEvent` |
|:----------|:---------------------|
| Mouse press/release over an `InputSink.Activate` `GuiButton` | true for the press and the release, whether or not the button is `Active` |
| Mouse movement over the same button | false; `Activate` does not sink movement |
| Mouse movement, wheel or touch over an `InputSink.All` object or `Active = true` object | true |
| Wheel over a `ScrollingFrame` that scrolls | true; the scrolling frame has a built-in wheel sink |
| Key press while a `TextBox` has focus | true for the key's `Begin` and `End` |
| Key press while chat or the top bar has focus | true |
| Input that a `ContextActionService` handler sinks | true [C3] |
| Input for which every `ContextActionService` handler returns `Pass` | false unless an earlier layer consumed it |
| Input that a `ClickDetector`/`DragDetector` handles | true; the world layer is before `UserInputService` |
| Input handled only by a `UserInputService` connection | false |
| Input that matches a default camera/tool core action that sinks | true [C6] |
| Input that matches a default character action that returns `Pass` | false |
| A GUI object has an input handler but its `InputSink` is `None` and it is not `Active` | false |
| A GUI handler errors | does not by itself change the sink; the `InputSink` property decides |
| Window loses focus and active inputs are cancelled | preserves the processed flag computed for that input's last phase; an uncontested key is cancelled with false |

`gameProcessedEvent` describes the engine's claim, not whether any script has
connected a handler. A button click is processed even if no user script is
connected to the button; the engine's button state machine still consumed it.
Conversely, a `UserInputService` connection never makes its own input
processed.

#### 3.6.4 Layer order for one event

For every logical input phase, the engine performs the following sequence.
The order is part of the contract and is the source of the `gameProcessed`
value seen by `UserInputService`.

1. **Normalize and coalesce.** The backend's events are placed in the batch in
   OS order. Cursor motion is accumulated; each touch contact's motion is
   accumulated independently. The batch may contain several discrete events
   and at most one motion change per pointer/contact.
2. **Update the `InputObject`.** Create it if this is the first phase, apply
   `Position`/`Delta`/`UserInputState` in the order from section 3.4.3, and fire
   the property signals (`Changed` and per-property changed signals).
3. **Update last/preferred input.** Set `GetLastInputType` to this input's
   `UserInputType`; if it changed, fire `LastInputTypeChanged`. Recompute
   `PreferredInput`; if it changed, fire its property-changed signal. This
   happens before the `UserInputService` event for the phase, so an
   `InputBegan` handler reading `GetLastInputType` sees the new value.
4. **Core UI and GUI layer.** First offer the event to core UI (top bar,
   menu, chat). If core UI consumes it, player GUI is skipped. Otherwise
   hit-test player GUI and deliver the appropriate `GuiObject` events
   (section 3.10). The layer's sink decision is made here. GUI signal handlers
   may be deferred; the sink decision does not wait for them.
5. **`ContextActionService`.** Unless the event is already consumed, walk the
   matching action stack (section 3.13). A handler that sinks sets the
   processed flag. CAS callbacks are synchronous.
6. **World input.** Unless already consumed, offer the event to world input
   handlers such as `ClickDetector`, `DragDetector` and tool activation. An
   accepted world interaction sets the processed flag.
7. **`UserInputService`.** Dispatch the matching `InputBegan`,
   `InputChanged` or `InputEnded` with the final processed flag. This always
   happens for a focused client, even when the input was sunk. For a touch,
   dispatch the matching `TouchStarted`/`TouchMoved`/`TouchEnded` immediately
   after the low-level event, then evaluate gestures (section 3.11).
8. **Deferred drain.** After the whole batch, drain the deferred queue as the
   frame-pipeline's row 10 specifies. Deferred GUI/UIS handlers run here.

Consequences:

- A `GuiObject.InputBegan` handler runs before the corresponding CAS handler,
  and both run before the `UserInputService.InputBegan` callback [C2].
  A flag set in the GUI handler is visible to the later CAS and UIS handlers
  for the same event.
- If the GUI layer consumes an input, CAS and world input are skipped, but
  `UserInputService` still fires with `gameProcessedEvent = true`.
- If CAS consumes an input, world input is skipped, and UIS still fires true.
- A user `UserInputService` handler cannot retroactively mark an event as
  processed for an earlier layer; the layer order is fixed.
- If a GUI or CAS callback mutates the tree, destroys the input target or
  binds a new action, the mutation affects later events, not the layer
  traversal currently in progress, except for the explicit cancellation rules
  in section 3.13.7.
- A script error in a GUI handler is reported through `ScriptContext.Error`
  and does not change the `InputSink` property. A script error in a CAS
  handler is reported and treated as `Sink` (section 3.13.5).
- If `Workspace.SignalBehavior` is `Deferred`, the layer *enqueue* order is
  still the order above. A deferred `InputBegan` handler may observe a later
  `InputObject` state; it must use the captured `gameProcessedEvent` argument
  and the object's current properties with that caveat.

#### 3.6.5 Event order within a touch phase

`UserInputService` orders the touch-specific aliases as follows:

| Phase | Order |
|:------|:------|
| Start | `InputBegan(input, gpe)`, then `TouchStarted(input, gpe)` |
| Move | `InputChanged(input, gpe)`, then `TouchMoved(input, gpe)` |
| End/Cancel | `InputEnded(input, gpe)`, then `TouchEnded(input, gpe)` |

Gesture events are evaluated after these aliases for the same batch. A
`TouchTap` is therefore delivered after `TouchEnded`, not between
`InputEnded` and `TouchEnded`. `TouchTapInWorld` follows `TouchTap` and only
when the tap was not over a GUI element.

### 3.7 Mouse behaviour, lock and delta

#### 3.7.1 `MouseBehavior`

| Value | Cursor and reported position | Motion events |
|:------|:-----------------------------|:--------------|
| `Default` | Cursor follows the OS; `GetMouseLocation()` is the OS position | `MouseMovement` reports normal deltas |
| `LockCenter` | Cursor hidden and pinned to the centre of the client area; `GetMouseLocation()` returns that centre | `MouseMovement` still fires for attempted motion, with the attempted delta |
| `LockCurrentPosition` | Cursor hidden and pinned to the position at the moment the lock became effective; `GetMouseLocation()` returns that position | Same as `LockCenter` |

The property is client-only and can be set from any client script. Setting it
does not generate a synthetic motion event. `GetMouseDelta()` returns a
non-zero value only while the mouse is effectively locked; in `Default` it
returns `(0, 0)` even though `InputChanged` continues to fire for movement.
This matches the documented lock/delta split [S5][S2].

`LockCurrentPosition` applied while the mouse is already locked pins the
current reported lock position; it does not jump to the physical cursor
position. `LockCenter` re-centres immediately, without a synthetic motion
event.

Setting `Default` releases the lock. The host places the OS cursor at the
reported locked position (or lets the OS restore it), makes the cursor visible
again, and resumes normal absolute motion. The property change itself does not
produce `MouseMovement`.

#### 3.7.2 The `GuiButton.Modal` override

A visible `GuiButton` with `Modal = true` in an enabled `LayerCollector`
overrides mouse lock while the right mouse button is not down [S5][S9]. The
`MouseBehavior` property keeps its value, but the effective behaviour becomes
`Default`:

- the cursor is visible and free;
- `GetMouseDelta()` is `(0, 0)`;
- `MouseMovement` reports real deltas and real positions.

Pressing and holding the right mouse button suspends the override; the
configured lock resumes at its configured position for as long as the button
is held. Releasing the right button restores the override. If the modal button
is hidden, destroyed or removed from an enabled layer, the configured lock
resumes. Re-entering the lock this way does not emit a synthetic motion event;
the next real motion is the first event that reports the locked position.

This override applies to mouse input only. It does not affect touch, gamepad
or keyboard input, and it does not consume the right-click itself.

#### 3.7.3 `MouseDeltaSensitivity`

`MouseDeltaSensitivity` is clamped to `0..10` on assignment. Its default is
`1`. It scales the reported change in mouse position, not the position:

- `InputObject.Delta` for `MouseMovement` is
  `(rawDeltaX, rawDeltaY) * sensitivity`;
- `UserInputService:GetMouseDelta()` returns the accumulated scaled movement
  since the previous rendered frame while effectively locked; it returns zero
  in `Default`;
- `InputObject.Position` and `GetMouseLocation()` are never scaled.

At sensitivity `0`, movement events still fire and `Position` still updates,
but `Delta` and `GetMouseDelta()` are `(0, 0)`. At `10`, the reported delta is
ten times the raw pixel motion. The property does not change the OS pointer
speed, the mouse icon position, or the player's camera sensitivity setting.

`GetMouseDelta()` is per rendered frame. Multiple calls in one frame return
the same accumulated value. The accumulator resets at frame start, so motion
that arrives in several batches between two rendered frames is summed once.
This is a Decision; see section 5.

#### 3.7.4 `MouseEnabled` and cursor visibility

When `MouseEnabled` is false, no mouse movement, button or wheel events are
delivered, and the mouse queries return their empty/false values. The last
known location is retained for `GetMouseLocation()` (it is not reset to zero).
Re-enabling starts with no held buttons and no accumulated delta; the first
motion after re-enabling produces a normal `MouseMovement`.

`MouseIconEnabled` hides or shows the icon without changing input delivery;
`MouseIcon` changes its image. Neither property affects events, lock or
`InputObject.Position`. They are otherwise out of scope.

### 3.8 Keyboard

#### 3.8.1 Delivery

A physical key `Down` while not held creates a keyboard `InputObject` with
`UserInputType.Keyboard`, the mapped `KeyCode`, zero position and delta, and
state `Begin`, then dispatches `InputBegan`. The matching `Up` sets state
`End` and dispatches `InputEnded` with the same object. There is no keyboard
`InputChanged`; the only continuous keyboard-like value is the held-key set.

An OS auto-repeat is ignored (section 3.2.1). A `Down` for a key already held
is ignored even if it is not marked repeat; this prevents duplicate `Begin`
events from backends that do not mark repeats. An `Up` for a key not held is
ignored. The held-key set is ordered by the time each key's current press
began; releasing and pressing again moves the key to the end of that order.

`InputBegan` and `InputEnded` are delivered for modifier keys themselves, with
their left/right `KeyCode`. Holding a modifier does not synthesize a different
`KeyCode` for another key; the other key's `InputObject.KeyCode` is still the
physical key. Scripts use `IsModifierKeyDown` or `IsKeyDown` to test modifiers.

#### 3.8.2 Held-key queries

`UserInputService:IsKeyDown(keyCode)` returns true exactly when the keyboard
held-key set contains that `KeyCode`. It is independent of `gameProcessedEvent`
and of whether a `TextBox` has focus. It is false for `KeyCode.None`, for
gamepad buttons, for mouse buttons and for keyboard keys that were cancelled
by a window-focus loss until they are physically pressed again.

`UserInputService:GetKeysPressed()` returns a new array of the live keyboard
`InputObject`s in press order. It never includes the same object twice, never
includes mouse or gamepad objects, and includes modifier keys. The returned
objects are the same objects that were delivered to `InputBegan`; they are live
and may advance to `End` after the call. An empty array is returned when no
key is held.

#### 3.8.3 Keyboard and `TextBox` focus

At most one `TextBox` is focused for the client. `GetFocusedTextBox()` returns
it, or `nil` when none is focused. Focus can be acquired by clicking/tapping an
editable `TextBox` or by `TextBox:CaptureFocus()`; it is released by
`TextBox:ReleaseFocus()`, by clicking/tapping outside the `TextBox`, by
`Escape`, or by `Enter` when the `TextBox` is not multi-line.

While a `TextBox` has focus:

- every keyboard `Begin`/`End` is consumed by the GUI layer, so CAS and world
  input do not receive it, and `UserInputService` receives it with
  `gameProcessedEvent = true`;
- printable key input edits the text; `Backspace`, `Delete`, `Left`, `Right`,
  `Up`, `Down`, `Home`, `End`, `PageUp` and `PageDown` perform their normal
  editing/caret functions;
- `Tab` is consumed by the `TextBox`/GUI navigation and does not reach CAS;
- `Enter` releases focus with `enterPressed = true` when the `TextBox` is
  single-line; a multi-line `TextBox` inserts a newline and keeps focus;
- `Escape` releases focus with `enterPressed = false` and is consumed; a
  second `Escape` can then reach the core menu;
- `Text`/IME events are delivered to the focused `TextBox` and never create a
  key event.

Focus acquisition and release order:

1. The GUI layer delivers the initiating input to the `TextBox` (for example
   the mouse press or touch start that clicked it).
2. `TextBox.Focused` fires.
3. `UserInputService.TextBoxFocused` fires.
4. The rest of the ordinary layer sequence for the initiating input continues
   with the `TextBox` consuming it.

On release (including clicking another `TextBox`):

1. `TextBox.FocusLost(enterPressed, inputThatCausedFocusLoss)` fires. For a
   keyboard release, the input object is the same keyboard `InputObject` that
   caused it; for a click outside it is the mouse/touch object; for
   `ReleaseFocus()` it is `nil`.
2. `UserInputService.TextBoxFocusReleased` fires.
3. `TextBox.HasFocus` is false before either handler runs.
4. If another `TextBox` gains focus in the same input, the old release pair
   completes before the new focus pair starts.

When the release is caused by a key, that key is consumed by the `TextBox`:
the `FocusLost`/`TextBoxFocusReleased` pair runs before the ordinary
`UserInputService.InputBegan` event for that key, and the UIS event still fires
with `gameProcessedEvent = true`. The same ordering applies to the pointer
input that releases focus before it is processed by the new target.

This ordering is a Decision; see section 5. Clicking outside a focused
`TextBox` releases focus before the click is processed by the new target, but
the same press still reaches that target: clicking a button (a topbar control,
a menu row) both releases the input and activates the button on that one
click. The press is consumed for CAS and world input when the new target
claims it (an `InputSink` or text box); over an inert area the release click
is ordinary pointer input.

#### 3.8.4 Display strings

`UserInputService:GetStringForKeyCode(keyCode, format)` returns a
human-readable label for binding and UI purposes. It does not affect matching:
a label is never parsed back into an input.

- `format = Default` returns the key name in the current keyboard layout. On a
  US-QWERTY layout the conventional aliases are used (`Return` -> `Enter`,
  `Backspace` -> `Backspace`, `LeftShift` -> `LeftShift`); keypad variants are
  labeled with a keypad prefix so that `KeypadEnter` is distinguishable from
  `Return`.
- `format = Abbreviated` may shorten a label (`LeftControl` -> `LCtrl`,
  `Backspace` -> `Bksp`, `Escape` -> `Esc`). If no abbreviation exists, the
  default string is returned.
- For a non-QWERTY layout, the label reflects the key that the user should
  press for that physical `KeyCode` (for example `A` on an AZERTY layout for
  `KeyCode.Q`), using the host layout information. The `KeyCode` itself stays
  the physical position.
- For gamepad codes, the label is normalized to the most recently connected
  pad: `ButtonA` is `A` on Xbox and `Cross` on PlayStation; `ButtonB` is `B`
  or `Circle`; `ButtonX` is `X` or `Square`; `ButtonY` is `Y` or `Triangle`;
  L1/R1/L2/R2/L3/R3, Start and Select have the platform-specific labels from
  the reference [S23]. The exact label table for every platform is out of
  scope; the mapping must never change the input event's `KeyCode`.

The abbreviated and localized label tables are a presentation concern. Tests
for this spec assert only that a label is a non-empty string and that the
`KeyCode` delivered by input is unchanged.

### 3.9 Gamepad

#### 3.9.1 Connection slots

Up to eight gamepads are available at once, represented by
`UserInputType.Gamepad1` through `Gamepad8`. The host assigns the lowest free
slot when a pad connects. A disconnect frees that slot for a later pad. Slot
numbers are not stable across a reconnect if another pad took the slot in the
meantime; scripts should use `GamepadConnected`/`GamepadDisconnected` and
`GetConnectedGamepads()` rather than assuming a physical controller always has
the same slot.

On connect, the service updates `GamepadEnabled`, `GetConnectedGamepads()`,
`GetGamepadConnected()` and the supported-key queries, then fires
`GamepadConnected(gamepadNum)`. No button or axis event is generated until the
next poll batch.

On disconnect:

1. Every active input from that pad is cancelled in creation order: state
   `Cancel`, `InputEnded` with the processed flag from its last phase, and a
   CAS `Cancel` for any action that owned it (section 3.13.7).
2. The slot's held state is cleared.
3. `GamepadDisconnected(gamepadNum)` fires.

A reconnect with the same physical controller is a new pad identity from the
script's point of view; it does not restore held buttons or thumbstick
objects.

#### 3.9.2 Buttons, triggers and thumbsticks

Digital buttons produce `Begin` at press and `End` at release. The normalized
mapping is in section 3.2.4. A button pressed and released within one batch
produces both events in that order, not a single combined event.

Triggers are buttons and analog axes at once. The trigger `InputObject` is
created when pressure first reaches the activation threshold `0.5`; that first
event is `InputBegan` state `Begin` with `Position.Z = pressure`. While the
trigger stays at or above `0.5`, every pressure change greater than `0.01`
produces `InputChanged` state `Change` and updates `Position.Z` and `Delta.Z`.
Falling below `0.5` produces `InputEnded` state `End` with the final pressure.
Pressure below the threshold before activation is not reported. The exact
thresholds are a Decision; see section 5.

Thumbsticks are continuous axes and have no `Begin`/`End` events. Each pad/axis
owns one persistent `InputObject` with state `Change`:

- raw axis values are clamped to `-1..1`;
- a radial deadzone of `0.15` applies. If the stick magnitude is below `0.15`,
  the reported `Position` is `(0, 0, 0)` and `Delta` is the change from the
  previous reported value;
- above the deadzone, the raw axes are reported without rescaling; the
  vector is not normalized to a circle (a diagonal can have magnitude
  `sqrt(2)` before clamping each axis individually);
- `Position.Y` is positive up, as required by the inversion in section 3.2.4;
- `InputChanged` is emitted only when the reported position or delta changes
  by more than `0.001` on either axis; a stationary stick produces no events.

`GetGamepadState(pad)` returns one `InputObject` for every supported control on
that pad, not just the active ones, each with its last reported state. A
digital button that has never been pressed is `None` with zero position; a
thumbstick that has been sampled while centred is `Change` at `(0, 0, 0)`. For
a disconnected pad it returns an empty array. The order is ascending
`KeyCode`; entries are the same objects that later events update.

#### 3.9.3 Gamepad queries and capabilities

| Query | Behaviour |
|:------|:----------|
| `GetConnectedGamepads()` | Array of the currently occupied `UserInputType` slots, ascending |
| `GetGamepadConnected(pad)` | True exactly when the slot is occupied |
| `IsGamepadButtonDown(pad, keyCode)` | True for a held digital button or an active trigger on that pad; false for a thumbstick, a disconnected pad or a non-gamepad key code |
| `GamepadSupports(pad, keyCode)` | True when the connected pad exposes that normalized control; false for a disconnected pad |
| `GetSupportedGamepadKeyCodes(pad)` | Array of supported `KeyCode`s in ascending order, empty for a disconnected pad |
| `GetGamepadState(pad)` | See above |
| `GetNavigationGamepads()` | Occupied slots enabled for GUI navigation, descending priority |
| `SetNavigationGamepad(pad, enabled)` | Changes only GUI navigation eligibility, not input delivery or event emission |
| `IsNavigationGamepad(pad)` | True when the slot is enabled for GUI navigation |

`GamepadEnabled` is true when at least one pad is connected and gamepads are
available on the device. It is a capability flag, not an event filter:
disabling gamepad support suppresses pad events and clears held state just as
`MouseEnabled = false` does for the mouse. Canonical rustblox supports the
normalized control set for all recognized pads; a pad that reports an
unrecognized button simply has no event for that button. `GamepadSupports`
returns false for a normalized control the physical pad does not have.

### 3.10 GUI input and sinking

#### 3.10.1 Hit testing

The GUI layer consumes an ordered hit list from the renderer for the current
pointer position or touch contact. The list contains every enabled,
visible, hittable `GuiObject` whose rendered area contains the point,
front-most first. The following rules are part of the input contract:

- disabled `ScreenGui`/`LayerCollector`s, invisible objects and descendants of
  invisible objects are not in the list;
- an object clipped by an ancestor with `ClipsDescendants = true` is not in the
  list if the point is outside the ancestor's rectangle;
- `SurfaceGui`/`BillboardGui` objects participate only when they are rendered
  and not occluded; their 3D projection is the renderer's responsibility;
- `ScreenGui.DisplayOrder` and `GuiObject.ZIndex` decide front-to-back order.
  Higher `DisplayOrder` is in front. Within a layer, higher `ZIndex` is in
  front; ties follow depth-first child order, with later siblings in front.
  Rotated objects use their rendered bounds as reported by the renderer; the
  exact polygon test is out of scope.
- Core UI (top bar, menu, chat) is in front of player `ScreenGui`s. It has its
  own sink areas and keyboard focus and is not a `GuiObject` list in this
  spec.
- `GuiInset` is already applied by the GUI space conversion in section 3.5;
  an `IgnoreGuiInset` root can extend into negative coordinates and is hit
  normally.

`GuiObject.InputBegan`, `InputChanged` and `InputEnded` are delivered to every
object in the hit list, front to back, regardless of that object's `InputSink`
or `Active` value [S8][S21]. The sink properties do not suppress GUI handler
delivery; they decide whether the input continues to CAS, world input and the
processed flag.

#### 3.10.2 Which GUI events an input produces

| Input | GUI events |
|:------|:-----------|
| Mouse movement over one or more objects | `InputChanged` on each hit object, front to back; `MouseEnter`/`MouseLeave`/`MouseMoved` on the objects whose hover state changes |
| Mouse wheel over one or more objects | `InputChanged` on each hit object, then `MouseWheelForward` or `MouseWheelBackward` if the object is a wheel target (`ScrollingFrame` uses the wheel itself) |
| Mouse button press | `InputBegan` on each hit object, then the button-specific events of the front-most `GuiButton` |
| Mouse button release | `InputEnded` on the captured object (and hit objects), then click/activation events |
| Touch start/move/end | `InputBegan`/`InputChanged`/`InputEnded` on each hit object for that contact, then the touch gesture events on the relevant objects |
| Gamepad button/axis | Only if the GUI navigation layer or a focused/selected object is receiving it; ordinary pointer hit testing does not apply |
| Keyboard | Only to the focused `TextBox` or the currently selected `GuiObject`; not to every object merely under the mouse |

The `InputObject` passed to a `GuiObject` is the same object passed to
`UserInputService` for that logical input. A `GuiObject` handler may retain it
and observe later phases. For a mouse button captured by a `GuiButton`, the
release is delivered to the capturing button even if the pointer has left its
rectangle; the other hit objects at the release position do not receive that
release.

#### 3.10.3 `InputSink` and the legacy `Active` property

The effective sink of a `GuiObject` is computed as follows:

- `InputSink` defaults to `Activate` on `GuiButton` and `None` on other
  `GuiObject`s [S8];
- if `Active = true`, the object also sinks as if `InputSink.All` applied,
  even if its `InputSink` property is `None`; the maximum of the two applies;
- `InputSink.None` with `Active = false` does not sink anything;
- `Interactable = false` disables the `Activate` part (no press/click
  activation and `GuiState = NonInteractable`), but an explicit `All` still
  sinks and blocks input;
- a `TextBox` has a built-in activation sink for a primary press/touch that
  focuses it, independent of its `InputSink` property; while focused it
  consumes all keyboard input;
- a `ScrollingFrame` has a built-in wheel sink for the axis/axes it can
  scroll, even when `Active = false`; a wheel over a scrollable frame is
  processed even if no user handler is connected;
- a `GuiButton` default `Activate` sink captures the primary press and the
  matching release. It does not sink mouse movement, wheel or non-primary
  buttons. `InputSink.All` sinks all pointer input over the object.

The sink is evaluated for the input category, not for the object's handler
connections. A `GuiButton` configured with `InputSink.Activate` is processed
even when `Active = false`. This resolves the legacy mouse/touch inconsistency
[C4] in favour of the current `InputSink` model.

#### 3.10.4 `GuiButton` activation

`GuiButton.Activated(inputObject, clickCount)` fires when the button is
activated by a primary press-and-release that stays within the button, by a
touch tap, or by gamepad `ButtonA` while the button is selected in GUI
navigation mode [S9][S25]. It requires the button to be visible, `Interactable`
and part of an enabled layer. `clickCount` starts at `0` for the first
activation and increments for subsequent activations within the rapid-click
window; the canonical window is `0.3 s` (Decision).

The event order for a primary mouse press/release on a `GuiButton` is:

1. `GuiState` becomes `Press`;
2. `GuiButton.MouseButton1Down(x, y)`;
3. `GuiObject.InputBegan(input)`;
4. the release: `GuiButton.MouseButton1Up(x, y)`;
5. `GuiObject.InputEnded(input)`;
6. `GuiButton.MouseButton1Click()`;
7. `GuiButton.Activated(input, clickCount)`;
8. `GuiState` returns to `Hover` if the pointer is still over the button,
   otherwise `Idle`.

If the release is outside the button, steps 6 and 7 do not run; the release
still reaches `MouseButton1Up` and `InputEnded` if the button captured the
press. If the pointer leaves and re-enters before release, activation still
requires the release to be inside at the moment of release. If
`Interactable = false`, `GuiState` is `NonInteractable` and no activation
events fire.

Right-click activation uses the analogous `MouseButton2Down`/`Up`/`Click`
sequence and fires `SecondaryActivated(inputObject)` after
`MouseButton2Click()`. A long-press on touch, gamepad `R3`, or Alt+Enter in
keyboard navigation also fires `SecondaryActivated`; the exact long-press
threshold is the same as the touch long press (section 3.11.2).

`MouseButton1Click`/`MouseButton2Click` have no arguments; `Activated` passes
the activation `InputObject` and `clickCount`; `SecondaryActivated` passes the
`InputObject`.

#### 3.10.5 GUI gamepad navigation

`GuiService.GuiNavigationEnabled` gates the default controller GUI
navigation. While it is false the GUI layer consumes no gamepad navigation
input and the events reach `ContextActionService` and `UserInputService`
normally. While it is true and a selectable object is selected:

- a **D-pad press** in one of the four directions moves the selection; the
  press and release are consumed. A held D-pad button does not auto-repeat.
- a **`Thumbstick1` change** whose reported direction differs from the last
  one moves the selection. Direction comes from the dominant axis with a
  `0.5` magnitude threshold; the latch clears below `0.3`. All `Thumbstick1`
  changes are consumed while a selection exists, whether or not they move it.
- `ButtonA` activates the selected `GuiButton`, producing `Activated` with the
  gamepad `InputObject` and `clickCount`, and is consumed. `A` on a selected
  non-button is consumed without an activation.
- `ButtonB` clears the selection, fires `SelectionLost` with
  `GuiNavigationDirection.None` and is consumed. With no selection it is not
  consumed.
- `ButtonSelect`, or the Backslash key, starts a selection when
  `GuiService.AutoSelectGuiEnabled` is true (S28). The new selection is the
  visible `Selectable` object with the lowest `SelectionOrder`, ties broken by
  tree/paint order; `SelectionGained` fires with
  `GuiNavigationDirection.None`. The input is consumed even when a selection
  already exists.
- every navigation button and stick event still reaches `UserInputService`
  after the GUI layer with `gameProcessedEvent = true`.

Selection movement is the rustblox **Decision**; the public pages describe
the properties but not the spatial algorithm (see section 5, item 25):

1. If the current object's `NextSelectionUp`/`Down`/`Left`/`Right` for the
   direction resolves to a visible `Selectable` object, that object is chosen.
   A dangling reference or a target with `Selectable = false` is ignored.
2. Otherwise the engine searches all visible `Selectable` objects whose
   unrotated layout rectangle's centre is strictly beyond the current object's
   centre in that direction. The score
   is the centre-to-centre distance along the direction plus twice the
   absolute perpendicular offset; the lowest score wins. Ties break by lower
   `SelectionOrder`, then by tree/paint order.
3. `SelectionGroup = true` starts a group. Moving out of the group uses the
   behaviour on the group root for that direction:
   `SelectionBehavior.Escape` (default) first searches targets inside the
   group and leaves it only when none is found; `SelectionBehavior.Stop`
   searches inside the group only. A group root itself counts as inside its
   own group. Without an enclosing group the behaviour properties have no
   effect.
4. A movement that finds no allowed candidate leaves the selection unchanged,
   but the navigation input is still consumed.

`GuiService.SelectedObject` is host-owned. `SelectionLost` fires on the
previous object before `SelectionGained` on the new one; both carry the
numeric `GuiNavigationDirection` of the move (`None` for script writes,
cleared selection and automatic selection). A script write also updates the
navigator's current object immediately. If the current object stops being a
visible candidate (hidden, unparented, `Selectable = false` or destroyed), the
next directional move restarts from the first auto-selection candidate.

The engine's default UI navigation is an ordinary core action set; it may be
rebound or disabled by the same mechanisms as other core actions.

### 3.11 Touch and gestures

#### 3.11.1 Contacts

Each active contact has one `InputObject` with `UserInputType.Touch` and
`KeyCode.None`. `TouchStarted`/`TouchMoved`/`TouchEnded` are aliases of the
low-level `InputBegan`/`InputChanged`/`InputEnded` phase and share its object
and processed flag (section 3.6.5). The `Position` is in GUI space with `Z = 0`.
`Delta` is the movement of that contact since its previous reported batch; if
a contact is stationary for a batch, no `TouchMoved` event is produced and its
`Delta` is reset to zero (with the normal property-change signal). The
object's position and delta are updated on every batch in which it moves, not
only when a new OS sample happens to arrive.

A cancelled contact (`Cancel` from the OS) sets `UserInputState.Cancel`,
produces `InputEnded` and `TouchEnded`, and suppresses tap/swipe recognition
for that contact. The `TouchEnded` object's `Position` is its last position;
`Delta` is the movement of the final batch. A touch that ends normally sets
`End`.

Multiple contacts are independent. The `touchPositions` arrays in gesture
events are ordered by contact start time, oldest first, and contain the
positions of the contacts participating in that gesture at that moment.

#### 3.11.2 Gesture thresholds

Gesture recognition runs after the low-level touch events of a batch. Within a
batch, gesture events are emitted in the fixed order `TouchLongPress`,
`TouchDrag`, `TouchSwipe`, `TouchPan`, `TouchPinch`, `TouchRotate`, followed by
`TouchTap`/`TouchTapInWorld` on a release batch. The canonical thresholds are
Decisions; the original's exact constants are not public.

| Constant | Value | Used by |
|:---------|:------|:--------|
| `TOUCH_SLOP` | `10 px` | Movement before a contact counts as a tap or begins a drag/pan |
| `TAP_MAX_DURATION` | `500 ms` | Maximum press-to-release time for a tap |
| `LONG_PRESS_DURATION` | `500 ms` | Time at which a held, still contact becomes a long press |
| `SWIPE_MIN_DISTANCE` | `50 px` | Minimum release displacement for a swipe |
| `SWIPE_MIN_SPEED` | `1000 px/s` | Minimum release speed for a swipe |
| `PINCH_MIN_SCALE` | `0.02` (2%) | Scale change before a pinch begins |
| `ROTATE_MIN_ANGLE` | `2°` | Angle change before a rotate begins |
| `GESTURE_END_GRACE` | `100 ms` | Minimum interval before the remaining contact can start a new one-finger gesture after a two-finger gesture ends |

Distances are measured in GUI pixels. Times use the input batch timestamp, so
test harnesses can make them deterministic.

`TouchDrag` is the beginning of a deliberate one-finger drag: it fires once,
when movement first exceeds `TOUCH_SLOP`, with the dominant direction. It is
not a completed swipe. `TouchSwipe` fires on release when the release speed is
at least `SWIPE_MIN_SPEED` and the displacement is at least
`SWIPE_MIN_DISTANCE`; its direction is the dominant displacement axis.
`TouchPan` begins when a one- or multi-finger gesture exceeds the slop and
continues with `Change` each batch; it ends when all participating fingers lift
or the gesture is replaced by a two-finger pinch/rotate.

A tap is a contact that never exceeds `TOUCH_SLOP`, is released within
`TAP_MAX_DURATION`, and is not cancelled or superseded by a second finger.
`TouchTap` fires for each completed tap group after `TouchEnded`, with all tap
positions. `TouchTapInWorld` fires after `TouchTap` only when no GUI object
consumed the tap and the tap is over the 3D world; it does not fire for a tap
on UI.

A long press begins when a still contact has been held for
`LONG_PRESS_DURATION`. `TouchLongPress` fires with state `Begin` and the
current positions; it fires state `End` when the contact ends normally, or
state `Cancel` when the gesture is cancelled.
If the contact moves beyond the slop before the threshold, the long press is
cancelled and a drag can begin instead. A moving contact does not produce
`TouchLongPress`.

Pinch and rotate require exactly two participating contacts. A third contact
cancels the two-finger gesture (`End` state) and prevents a new pinch/rotate
until the count returns to two. `TouchPinch.scale` is the current distance
between the two contacts divided by their distance when the gesture began;
`velocity` is the scale change per second. `TouchRotate.rotation` is the
signed angle change in degrees since the gesture began; `velocity` is degrees
per second. A pinch/rotate does not also produce a one-finger tap or swipe for
the same contacts.

When a second finger goes down:

- an in-progress tap is cancelled;
- an in-progress long press is cancelled;
- an in-progress one-finger drag may continue as part of a pan, but its
  `TouchDrag` event is not repeated;
- pinch/rotate begins only when its threshold is crossed.

When either finger of a two-finger gesture lifts, the gesture receives `End`
in that batch with the participant positions from the start of the batch, and
the remaining finger cannot begin a new one-finger gesture until
`GESTURE_END_GRACE` has elapsed. A cancelled gesture reports state `Cancel`,
not `End`.

`TouchDrag` always reports `numberOfTouches = 1`; the original currently only
supports one touch for that value [S22]. `TouchSwipe` reports the number of
contacts in the swipe; canonical rustblox only recognizes the one-finger
swipe, so its value is also `1`. `TouchPan` supports one or more.

#### 3.11.3 Gesture `gameProcessedEvent`

Low-level `TouchStarted`/`TouchMoved`/`TouchEnded` use the normal processed flag
from section 3.6.3. The following gesture events use the narrower documented
rule [S22][C8]:

> `gameProcessedEvent` is true only when an `Active` GUI element is under the
> gesture and a gesture handler (`TouchTap`, `TouchPan`, `TouchPinch`,
> `TouchRotate`, `TouchSwipe` or `TouchLongPress`) is connected on a
> `GuiObject` in the same `ScreenGui`. Connections on `UserInputService` do not
> count. A plain `ScrollingFrame` scroll does not by itself set the flag.

Apply this rule to `TouchLongPress`, `TouchDrag`, `TouchSwipe`, `TouchPan`,
`TouchPinch` and `TouchRotate`. `TouchTap` and `TouchTapInWorld` instead use
the ordinary UI-processed flag: a tap on a button is true, a tap in the world
is false. If the gesture is consumed by core UI, it is processed. A CAS
`UserInputType.Touch` handler that sinks the low-level touch does not by itself
set a gesture's flag; this follows the documented "UI element ... Gesture
connection" wording. This is a Decision; see section 5.

### 3.12 `UserInputService` query methods

| Method | Contract |
|:-------|:---------|
| `IsKeyDown(keyCode)` | Keyboard held-key set membership; section 3.8.2 |
| `GetKeysPressed()` | Keyboard objects in press order; section 3.8.2 |
| `IsMouseButtonPressed(mouseButton)` | True for a held `MouseButton1`, `MouseButton2` or `MouseButton3`; false for any other `UserInputType`, including `Touch` and `MouseWheel` |
| `GetMouseButtonsPressed()` | Held mouse-button objects in press order; array of `InputObject`; empty when none |
| `IsGamepadButtonDown(pad, keyCode)` | Section 3.9.3 |
| `GetGamepadState(pad)` | Section 3.9.2 |
| `GetConnectedGamepads()` | Section 3.9.3 |
| `GetGamepadConnected(pad)` | Section 3.9.3 |
| `GamepadSupports(pad, keyCode)` | Section 3.9.3 |
| `GetSupportedGamepadKeyCodes(pad)` | Section 3.9.3 |
| `GetMouseDelta()` | Scaled accumulated motion since the previous rendered frame, only while effectively locked; otherwise `(0, 0)` |
| `GetMouseLocation()` | Full-window mouse position; the locked position while effectively locked; last known position when the mouse is disabled or offscreen |
| `GetLastInputType()` | `UserInputType` of the most recent low-level input; `None` before any input |
| `GetFocusedTextBox()` | Focused `TextBox`, or `nil` |
| `GetDeviceAcceleration()` | Optional; returns an `InputObject` with `UserInputType.Accelerometer`, or a zero object when unavailable |
| `GetDeviceGravity()` | Optional; `UserInputType.Accelerometer` with the gravity vector |
| `GetDeviceRotation()` | Optional; returns the rotation `InputObject` and a `CFrame` |
| `GetNavigationGamepads()` / `IsNavigationGamepad()` / `SetNavigationGamepad()` | Section 3.9.3 and 3.10.5 |
| `GetStringForKeyCode(keyCode, format)` | Display label in the current keyboard layout; section 3.8.4 |
| `GetImageForKeyCode(keyCode)` | Platform-specific control image; out of scope except that it must not affect input |

Queries are synchronous snapshots of the state at the call, except that
`GetMouseDelta()` is a per-frame accumulator. They do not yield, and they do
not depend on `gameProcessedEvent`. A deferred handler sees the state at the
time it runs, which may be later than the event that triggered it.

`MouseEnabled`, `KeyboardEnabled`, `TouchEnabled` and `GamepadEnabled` are
capability flags. Disabling one suppresses that device's events, cancels its
held inputs with state `Cancel`, and clears its query state; re-enabling starts
empty and the first new event is a fresh `Begin`. This is the same rule as
`MouseEnabled = false` in section 3.7.4.

`TouchScreenEnabled` is read-only and reports the actual presence of a touch
screen, unlike `TouchEnabled`, which may be false on a touch-capable desktop to
avoid mobile controls [S5]. Canonical rustblox delivers touch events only when
`TouchEnabled` is true; `TouchScreenEnabled` is the hardware-capability query.
This is a Decision; see section 5.

#### 3.12.1 Device profiles

The host, not the input service, decides the platform's capabilities:

| Host | MouseEnabled | KeyboardEnabled | TouchEnabled | TouchScreenEnabled | GamepadEnabled |
|:--|:--|:--|:--|:--|:--|
| Desktop (`play`, `run`, `session`) | true | true | false | false | true only while a pad is connected |
| Touch-capable profile (`play --touch`, or a host that booted with a touchscreen) | true | true | true | true | as connected |
| After the window's first `WindowEvent::Touch` | unchanged | unchanged | true unless a script disabled it | true | as connected |

`VREnabled` is false on these desktop hosts, and
`GuiService:IsTenFootInterface()` is false; the ten-foot and VR profiles are
not part of the desktop target.

When a touch contact arrives on a host that booted as a desktop, the engine
upgrades the profile before dispatching the contact: it sets
`TouchScreenEnabled` and `TouchEnabled`, fires their
`GetPropertyChangedSignal` signals (and `Changed`), and then delivers the touch
with `LastInputTypeChanged(Touch)`. A host may also boot with a touchscreen by
calling the same capability hook before the first script step (`--touch` in
the `player play` front end does this). The capability is never downgraded at
runtime.

Gamepads follow the connection list: `GamepadEnabled` is true when a pad is
connected, and the `GamepadConnected`/`GamepadDisconnected` events fire as
section 3.9.1 describes.

#### 3.12.2 `GetLastInputType` and `PreferredInput`

`GetLastInputType()` is the `UserInputType` of the most recent low-level input,
including a processed one. The initial value is `UserInputType.None`. Mouse
movement reports `MouseMovement`, each wheel notch `MouseWheel`, and mouse
buttons their own `MouseButton1`/`2`/`3`; keyboard keys report `Keyboard`;
touch reports `Touch`; gamepad reports the occupied `GamepadN` slot. A change
fires `LastInputTypeChanged(newType)` before the `UserInputService` event of
that phase. Repeated events of the same type do not re-fire it.

`PreferredInput` is read-only and is computed from device availability and the
most recent interaction class [S1][S19]:

| Most recent interaction | Available devices | `PreferredInput` |
|:------------------------|:------------------|:-----------------|
| Touch | touch and no other active primary input | `Touch` |
| Touch | touch plus a keyboard/mouse that has been used | `KeyboardAndMouse` |
| Keyboard or mouse | any | `KeyboardAndMouse` |
| Gamepad | any | `Gamepad` |

Initial value:

- a device with no gamepad and no keyboard/mouse defaults to `Touch` if it has
  a touch screen, otherwise `KeyboardAndMouse`;
- a console-like device with only a gamepad defaults to `Gamepad`;
- a PC/console with several available classes defaults to
  `KeyboardAndMouse` unless the first observed input is a gamepad or touch, in
  which case that class wins.

If the class of the current value disappears (for example the last gamepad
disconnects while `PreferredInput` is `Gamepad`), recompute the fallback: touch
if the device is touch-only, otherwise `KeyboardAndMouse`. `MicroGamepad` is
reserved for a VR micro-gamepad and is never produced by the desktop/mobile
input pipeline; it may only be reported when a VR device provides that
capability (out of scope).

`PreferredInput` does not change on mouse movement alone if the value is
already `KeyboardAndMouse`; it changes from `Touch`/`Gamepad` to
`KeyboardAndMouse` on the first keyboard or mouse interaction. It changes to
`Gamepad` on the first gamepad button/axis event from a connected pad.

### 3.13 `ContextActionService`

#### 3.13.1 Binding model

`ContextActionService` is a client-only service. It maps string action names to
handler functions and input sets. The public entry points are:

| Method | Behaviour |
|:-------|:----------|
| `BindAction(actionName, handler, createTouchButton, ...inputTypes)` | Bind at priority `Medium = 2000`; the newest binding at the same priority is first |
| `BindActionAtPriority(actionName, handler, createTouchButton, priorityLevel, ...inputTypes)` | Bind at an explicit integer priority; higher is called first |
| `BindActionToInputTypes(actionName, handler, createTouchButton, ...inputTypes)` | Deprecated alias with the same behaviour as `BindAction`, including replacing a binding of the same name |
| `UnbindAction(actionName)` | Remove the binding and any touch button; no error if it does not exist |
| `UnbindAllActions()` | Cancel in-progress owned actions, remove all bindings and touch buttons |
| `GetBoundActionInfo(actionName)` / `GetAllBoundActionInfo()` | Inspect the binding table |
| `GetButton(actionName)` | Return the touch `ImageButton`, or `nil` |
| `SetTitle` / `SetDescription` / `SetImage` / `SetPosition` | Configure the touch button; no effect on matching |

Binding the same action name again replaces the previous binding (handler,
priority, input set and touch-button request). The replacement is removed and
the new one inserted; it does not create a duplicate entry. If the replaced
binding currently owns an in-progress input, its handler receives `Cancel`
(section 3.13.7) and the new binding becomes the owner for subsequent phases.
This is a Decision.

Input types are one or more `KeyCode` and/or `UserInputType` enum items. A
binding may mix both. Duplicate items are harmless. `PlayerActions` items are
accepted for compatibility with the original's default bindings; matching
them is the responsibility of the core default-binding layer, and this spec's
test vectors use only `KeyCode`/`UserInputType`. The enum item's numeric value
is not used as a bitmask; each argument is matched by category:

| Argument | Matches |
|:---------|:--------|
| Keyboard `KeyCode` (A, Return, LeftShift, ...) | A keyboard input with exactly that `KeyCode` |
| Gamepad `KeyCode` (ButtonA, Thumbstick1, ...) | A gamepad input with exactly that `KeyCode`, on the pad's `GamepadN` |
| `UserInputType.Keyboard` | Every keyboard input |
| `UserInputType.MouseMovement` | Every `MouseMovement` input |
| `UserInputType.MouseWheel` | Every wheel notch |
| `UserInputType.MouseButton1/2/3` | The corresponding mouse button input |
| `UserInputType.Touch` | Every touch contact low-level input; gesture events are not delivered to CAS |
| `UserInputType.GamepadN` | Every input from that pad |
| `UserInputType.None` | Nothing |
| `PlayerActions.*` | The default core character keys: `CharacterForward` = `W`/`Up`, `CharacterBackward` = `S`/`Down`, `CharacterLeft` = `A`/`Left`, `CharacterRight` = `D`/`Right`, `CharacterJump` = `Space` |

A `PlayerActions` binding expands to the default key set of that action before
matching, so the handler receives the real `InputObject` (for example
`KeyCode.W`). The default `PlayerModule` keyboard controller binds movement and
jump this way. Actions without a default key match nothing.

A gamepad `KeyCode` does not match a keyboard key with the same enum name, and
vice versa; the `UserInputType` of the event also has to be compatible. A
binding to `ButtonA` matches only `GamepadN` events, not the keyboard `A`.

#### 3.13.2 Stack order

The action stack is ordered by descending priority, then descending bind
sequence:

1. Highest `priorityLevel` first. `BindActionAtPriority(..., 3000, ...)` is
   ahead of a default `BindAction`.
2. For equal priority, the most recently bound action is first. `BindAction`
   uses `Medium = 2000`, so two `BindAction`s behave as a last-in-first-out
   stack.
3. Rebinding an existing name moves it to the newest position at its priority.
4. `UnbindAction` removes the entry; lower entries close the gap.

The documented default is 2000 even for `BindAction` [S7][T1]. `Low = 1000`,
`Medium = 2000` and `High = 3000` are conveniences; any integer is accepted,
including negative values and values between the named levels. An equal
priority is resolved by bind sequence, so the order is deterministic. The
original documents the choice as a stack and does not define equal-priority
ties beyond "last bound"; canonical rustblox uses the bind sequence above.
This is a Decision.

#### 3.13.3 Dispatch traversal

For one input phase, the engine considers every bound action whose input set
matches the input's `UserInputType`/`KeyCode`. It walks the matching entries in
stack order and calls each handler with:

1. `actionName: string` — the name originally passed to `BindAction`;
2. `inputState: UserInputState` — the phase of this event (`Begin`, `Change`,
   `End` or `Cancel`);
3. `inputObject: InputObject` — the same live object delivered to
   `UserInputService`, except for the synthetic cancellation object in
   section 3.13.7.

The handler's return value controls the traversal:

| Return value | Effect |
|:-------------|:-------|
| `Enum.ContextActionResult.Pass` | Continue to the next matching action |
| `Enum.ContextActionResult.Sink` | Stop; the input is consumed |
| `nil` or any other value | Treated as `Sink`; stop and consume |
| The handler yields | Treated as `Sink` immediately; the remaining actions do not run for this event [S7] |

A handler that errors is reported through `ScriptContext.Error`; the error is
treated as `Sink` for the current event. A handler that returns `Pass` does
not consume the event, so `gameProcessedEvent` stays false from CAS for that
event unless another layer consumed it. A handler that sinks sets the
processed flag and prevents lower-priority actions and world input from seeing
the event. `UserInputService` still fires with the processed flag.

`ContextActionService` callbacks are not `RBXScriptSignal` connections. They
run synchronously at the CAS layer, regardless of `SignalBehavior`. They are
not deferred and are not retried.

#### 3.13.4 Ownership for a held input

For a discrete input with a `Begin` phase, the first event establishes a
participant list:

- Walk the matching stack from highest priority to lowest, calling handlers.
- Every handler called before the first `Sink` (inclusive) becomes a
  participant for this logical input.
- If all matching handlers return `Pass`, there is no owner but every called
  handler is still a participant: the input is unclaimed for the processed
  flag, yet the same handlers receive the matching `Change`/`End` phases for
  cleanup. This keeps the callback sequence paired.

For subsequent `Change` and `End` phases of that same logical input, the
engine calls the participant handlers in the original order, regardless of
whether they return `Pass` on those later phases. It does not add new handlers
below the participant list, so an action that did not see the `Begin` cannot
receive an unmatched `End`. A participant that returns `Sink` on a later phase
is recorded as owning the input, but the other already-participating handlers
still receive the phase; the `Sink` only affects whether later layers
(world/UIS) are skipped. This model keeps `Begin`/`End` paired and makes the
visible callback sequence deterministic.

Continuous inputs without a `Begin` phase — `MouseMovement`, `MouseWheel` and
thumbsticks — re-traverse the matching stack on every `Change` event. There is
no participant list and no pairing. A handler may `Sink` one sample and `Pass`
the next; each sample is independent. Trigger inputs have a `Begin` at the
pressure threshold and follow the discrete participant model from that point.

#### 3.13.5 `Sink`/`Pass` and `gameProcessedEvent`

`Pass` means "I did not claim this event"; it does not undo a claim made by an
earlier handler. `Sink` means "this event is claimed"; the traversal stops and
lower actions are not called. `nil` is a sink, which is why a handler with no
return value behaves as a sink. The `gameProcessedEvent` seen later by
`UserInputService` is true if any CAS handler sank the event, even if an
earlier handler returned `Pass` (the sinker is the one that claimed it).

If a handler sinks `Begin` but passes `End`, the input remains processed: the
processed flag is associated with the logical input from the first claim
onward, not only with the last return value. The `End` still reaches the
participant handlers for cleanup. World input and any later layer remain
skipped for the whole logical input once it was claimed. A claim that first
happens on `End` sets the flag only for that `End`; earlier phases already
delivered to `UserInputService` are not retroactively changed.

#### 3.13.6 Action surfaces and touch buttons

`createTouchButton = true` asks the service to create an on-screen button for
the action on touch-enabled devices. The canonical surface is an `ImageButton`
inside a `ScreenGui` named `ContextActionGui` under `PlayerGui`, with a
`ContextButtonFrame` parent. At most seven buttons are created; a binding
beyond the seventh still works through gamepad/keyboard but has no button.
`GetButton(actionName)` returns the button when one was created, otherwise
`nil`. `SetTitle`, `SetDescription`, `SetImage` and `SetPosition` configure it;
they do not affect input matching or priority. Unbinding removes the button.
The GUI layout of the button is out of scope.

A touch button dispatches the action as a touch input: it synthesizes an
`InputObject` with `UserInputType.Touch` (or the button's activation input
type where the API specifies one), state `Begin`/`End`, and calls the bound
handler through the same participant rules. A button press that is held and
then released produces `Begin` then `End`; a tap produces both. The touch
button itself is core UI and its press is processed for `UserInputService`.

#### 3.13.7 Cancellation and mid-input changes

Cancellation is a synthetic callback, not a physical `UserInputService` event.
The handler receives `inputState = Cancel` and an `InputObject` with:

- `UserInputType = None`;
- `KeyCode = None`;
- `UserInputState = Cancel`;
- `Position = (0, 0, 0)`;
- `Delta = (0, 0, 0)`.

The synthetic object is a fresh object per cancellation and is not the live
object of the physical input. It is `NotCreatable` from script but the engine
creates it for this callback. The handler must not assume it matches the input
set it was bound to; this is exactly why the documented `Cancel` object is
`None`/`None` [S7].

Cancellation happens when:

- an in-progress action is unbound through `UnbindAction` or
  `UnbindAllActions`;
- a new binding that matches the same in-progress input is inserted above the
  current owner;
- the owning pad disconnects;
- the window loses focus;
- the script host shuts down the client or destroys the owning script's
  context;
- a touch button that owns the input is destroyed or hidden before release.

On cancellation, the owner's handler is called once with `Cancel`. Other
participants that returned `Pass` are not cancelled; they did not claim the
input. The participant list for that input is cleared. If a new binding stole
the input, it does not receive a synthetic `Begin`; the next physical
`Change`/`End` for the still-held input is offered to the new binding (and is
matched against its input set). This avoids fabricating a press the user did
not make, at the cost of a `Change`/`End` without `Begin` for the new action.
This is a Decision; see section 5.

If an action is unbound while it owns an input, its `Cancel` is delivered
before the binding is removed. If the action is unbound from inside its own
handler, the cancellation is delivered after the current handler returns and
before the next event. Binding mutations made inside a handler never affect
the traversal that is currently in progress; they affect the next event,
except that the explicit cancellation above is queued immediately.

`UnbindAllActions()` processes cancellations for all owned inputs in ascending
logical-input creation order, then removes every binding and touch button.
`GetAllBoundActionInfo()` is empty afterwards. `UnbindAction` on an unused name
is a no-op and does not raise an error [S7].

### 3.14 Window focus, loss and cancellation

`UserInputService.WindowFocused` fires when the client window gains keyboard
focus. `WindowFocusReleased` fires when it loses focus. Both are client-only
and have no arguments.

While the window is unfocused:

- no keyboard, mouse, touch or gamepad events are delivered to GUI, CAS,
  world input or `UserInputService`;
- the effective mouse lock is released, though the `MouseBehavior` property
  keeps its value;
- held inputs from before the loss are cancelled (below), so `IsKeyDown`,
  `GetKeysPressed`, `GetMouseButtonsPressed`, `IsMouseButtonPressed`,
  `IsGamepadButtonDown` and related queries return empty/false;
- the last input type and preferred input keep their values.

On focus loss, the engine performs this sequence before firing
`WindowFocusReleased`:

1. Enumerate active logical inputs in creation order (oldest first).
2. For each, set `UserInputState = Cancel`, update `Position`/`Delta` to their
   current values (do not synthesize movement), and fire the property signals.
3. Deliver `GuiObject.InputEnded` to any GUI object that had captured it.
4. Cancel any CAS-owned action for that input (section 3.13.7).
5. Deliver `InputEnded` (and `TouchEnded` for touch) to `UserInputService`
   with the processed flag preserved from the input's last phase.
6. Clear all held-key/button/touch/gamepad state.
7. Fire `WindowFocusReleased`.

The cancellations are therefore visible before the focus event; a
`WindowFocusReleased` handler sees empty held-input queries. The processed flag
on a cancelled input is the flag from its last physical phase: a key that was
free is cancelled with `gameProcessedEvent = false`, a key consumed by a
`TextBox` is cancelled with true.

On focus regain, `WindowFocused` fires. No key/button events are replayed. A
key that was physically held through the focus change is ignored until its
next physical `Up`; the backend tracks this set (section 3.2.5). The first new
`Down` after the key has been released is a fresh `Begin` with a new object.
Mouse movement after focus regain produces a normal `InputChanged`; the first
motion may include the movement that happened while unfocused only if the
backend's raw delta reports it, which is platform-dependent. Canonical
rustblox discards motion accumulated while unfocused.

### 3.15 Deferred signals and mutable input objects

Input signals follow the same rules as other engine signals. With
`SignalBehavior = Immediate`, every handler runs inside the layer that emits
it. With `Deferred`, the invocation is enqueued and runs at the next
resumption point (the input phase's drain, per the frame-pipeline spec).

The following values are captured at enqueue time:

- the `gameProcessedEvent` argument;
- the phase (`Begin`/`Change`/`End`) and the fact that this invocation is the
  one for that phase;
- the `InputObject` reference.

The following values are live and are not captured:

- `InputObject.Position`, `Delta`, `UserInputState` and other properties;
- held-key/button/touch state;
- `GetLastInputType` and `PreferredInput`;
- `ContextActionService` bindings and the focused `TextBox`.

Therefore a deferred `InputBegan` handler can observe `UserInputState.End` and
the final position of a short click. This is intentional: the original's
`InputObject` is documented as one mutable object reused across the input's
lifetime [S6]. A handler that needs the values at press time must either check
`gameProcessedEvent`/the captured phase argument it was given, connect with
`Immediate` signal behavior, or record the values in an `Immediate` handler.

A deferred GUI handler still does not change the sink decision: the engine
computes `InputSink` from properties, not from the existence or timing of
connections. A deferred `GuiObject.InputBegan` handler on a `InputSink.None`
object does not retroactively mark a `UserInputService` event as processed.

### 3.16 Client-only availability

`UserInputService` and `ContextActionService` are client services. They are
`NotCreatable`, and their members are usable from a `LocalScript`, a
`ModuleScript` required by one, or a `Script` with `RunContext.Client`. On the
server:

- the services are not available through `GetService` for script use;
- input events never fire;
- binding or querying raises a typed script error;
- a `Script` with `RunContext.Server` cannot rely on any of the events in this
  spec.

The input pipeline itself belongs to the client's frame; a host that runs no
client frame produces no input and no events.

## 4. Test vectors

The vectors are deterministic. A test harness supplies host events (section
4.1) with explicit timestamps and runs the client frame's input phase; the
scripts print an ordered log. Unless a vector says otherwise,
`Workspace.SignalBehavior = Immediate`, the GUI has no core UI, and the
harness uses a 1920x1080 client area with a 36 px top inset.

### 4.1 Harness notation

| Notation | Host event |
|:---------|:-----------|
| `key down <Key> t=<ms>` | `Key { physical: <Key>, state: Down, repeat: false }` |
| `key repeat <Key> t=<ms>` | `Key { physical: <Key>, state: Down, repeat: true }` |
| `key up <Key> t=<ms>` | `Key { physical: <Key>, state: Up }` |
| `mouse move <x> <y> d=<dx>,<dy> t=<ms>` | `CursorMove` |
| `mouse down <button> t=<ms>` | `MouseButton { state: Down }` |
| `mouse up <button> t=<ms>` | `MouseButton { state: Up }` |
| `wheel <notches> t=<ms>` | `Wheel` |
| `touch start <id> <x> <y> t=<ms>` | `Touch { phase: Start }` |
| `touch move <id> <x> <y> t=<ms>` | `Touch { phase: Move }` |
| `touch end <id> t=<ms>` | `Touch { phase: End }` |
| `touch cancel <id> t=<ms>` | `Touch { phase: Cancel }` |
| `pad connect <slot> t=<ms>` | `GamepadConnected` |
| `pad disconnect <slot> t=<ms>` | `GamepadDisconnected` |
| `pad button <slot> <button> <value> t=<ms>` | `GamepadButton` |
| `pad axis <slot> <axis> <value> t=<ms>` | `GamepadAxis` |
| `focus lost t=<ms>` / `focus gained t=<ms>` | `WindowFocus` |

A Luau harness helper `expect(label, actual)` prints `label=actual`; the
vectors below use `log(...)` for event sequences. The harness must dispatch
each listed host event through the pipeline in order and drain deferred work
between batches where stated.

### V1. `InputObject` identity and lifecycle for one touch

```lua
--!strict
local UserInputService = game:GetService("UserInputService")

local first: InputObject? = nil
local same = true

local function mark(input: InputObject, phase: string)
    if first == nil then
        first = input
    elseif first ~= input then
        same = false
    end
    print(phase, input.UserInputState.Name, input.UserInputType.Name,
        input.Position, input.Delta, input == first)
end

UserInputService.InputBegan:Connect(function(input, processed)
    mark(input, "InputBegan")
    input:GetPropertyChangedSignal("Position"):Connect(function()
        print("Changed Position", input.Position)
    end)
    input:GetPropertyChangedSignal("Delta"):Connect(function()
        print("Changed Delta", input.Delta)
    end)
    input:GetPropertyChangedSignal("UserInputState"):Connect(function()
        print("Changed State", input.UserInputState.Name)
    end)
end)
UserInputService.InputChanged:Connect(function(input)
    mark(input, "InputChanged")
end)
UserInputService.InputEnded:Connect(function(input)
    mark(input, "InputEnded")
end)
```

Host events:

```text
touch start 7 100 100 t=0
touch move  7 120 130 t=16
touch end   7 t=32
```

Expected output (with inset 36 px):

```text
InputBegan Begin Touch (100, 64, 0) (0, 0, 0) true
Changed Position (120, 94, 0)
Changed Delta (20, 30, 0)
Changed State Change
InputChanged Change Touch (120, 94, 0) (20, 30, 0) true
Changed Delta (0, 0, 0)
Changed State End
InputEnded End Touch (120, 94, 0) (0, 0, 0) true
```

Assertions:

- all three phases use the same object (`same == true`);
- the `Position` was converted to GUI space (Y = raw - 36);
- `Delta` at `Change` is `(20, 30, 0)`;
- the final `End` has `Delta = (0, 0, 0)` because the contact did not move in
  the release batch;
- property `Changed` signals fire before the corresponding `UserInputService`
  event, in `Position`, `Delta`, `UserInputState` order;
- a second touch after this one produces a different `InputObject`.

### V2. GUI, CAS and UIS order; GUI sinking

```lua
--!strict
local UserInputService = game:GetService("UserInputService")
local ContextActionService = game:GetService("ContextActionService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("Players").LocalPlayer.PlayerGui

local frame = Instance.new("Frame")
frame.Size = UDim2.fromOffset(400, 400)
frame.Position = UDim2.fromOffset(0, 0)
frame.InputSink = Enum.InputSink.None
frame.Parent = screen

local button = Instance.new("TextButton")
button.Size = UDim2.fromOffset(100, 50)
button.Position = UDim2.fromOffset(400, 0)
button.Parent = screen

frame.InputBegan:Connect(function(input)
    add("frame.InputBegan:" .. input.UserInputType.Name)
end)
frame.InputChanged:Connect(function(input)
    add("frame.InputChanged:" .. input.UserInputType.Name)
end)
frame.InputEnded:Connect(function(input)
    add("frame.InputEnded:" .. input.UserInputType.Name)
end)
button.InputBegan:Connect(function(input)
    add("button.InputBegan:" .. input.UserInputType.Name)
end)
button.InputEnded:Connect(function(input)
    add("button.InputEnded:" .. input.UserInputType.Name)
end)
button.MouseButton1Click:Connect(function()
    add("button.MouseButton1Click")
end)
button.Activated:Connect(function()
    add("button.Activated")
end)

ContextActionService:BindAction("MouseAction", function(_, state, _)
    add("CAS:" .. state.Name)
    return Enum.ContextActionResult.Sink
end, false, Enum.UserInputType.MouseButton1)

UserInputService.InputBegan:Connect(function(input, processed)
    add("UIS.InputBegan:" .. tostring(processed))
end)
UserInputService.InputChanged:Connect(function(input, processed)
    add("UIS.InputChanged:" .. tostring(processed))
end)
UserInputService.InputEnded:Connect(function(input, processed)
    add("UIS.InputEnded:" .. tostring(processed))
end)
```

Host events:

```text
mouse move 50 50 d=0,0 t=0
mouse down Left t=10
mouse up Left t=20
mouse move 450 25 d=400,-25 t=30
mouse down Left t=40
mouse up Left t=50
```

Expected sequence:

```text
frame.InputChanged:MouseMovement
UIS.InputChanged:false
frame.InputBegan:MouseButton1
CAS:Begin
UIS.InputBegan:true
frame.InputEnded:MouseButton1
CAS:End
UIS.InputEnded:true
button.InputBegan:MouseButton1
UIS.InputBegan:true
button.InputEnded:MouseButton1
button.MouseButton1Click
button.Activated
UIS.InputEnded:true
```

Assertions:

- GUI events precede CAS, and CAS precedes `UserInputService` [C2];
- the frame is not active and has `InputSink.None`, so its press is unhandled
  by the GUI; CAS sinks it and UIS reports true;
- the button's `Activate` sink captures the press/release, so CAS does not run
  for the click and UIS reports true;
- the button click produces `MouseButton1Click` then `Activated`;
- `mouse move` over the button reports false for `InputChanged`: `Activate`
  does not sink movement;
- the initial `mouse move` over the frame produces a GUI `InputChanged` even
  though the frame does not sink it.

### V3. CAS priority, stack order and pass/sink

```lua
--!strict
local ContextActionService = game:GetService("ContextActionService")
local UserInputService = game:GetService("UserInputService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end
local function make(name: string, result: Enum.ContextActionResult?)
    return function(_, state: Enum.UserInputState)
        add(name .. ":" .. state.Name)
        return result
    end
end

ContextActionService:BindAction("mediumPass", make("mediumPass", Enum.ContextActionResult.Pass), false, Enum.KeyCode.F)
ContextActionService:BindAction("mediumSink", make("mediumSink", Enum.ContextActionResult.Sink), false, Enum.KeyCode.F)
ContextActionService:BindActionAtPriority("highPass", make("highPass", Enum.ContextActionResult.Pass), false, 3000, Enum.KeyCode.F)
ContextActionService:BindActionAtPriority("lowSink", make("lowSink", Enum.ContextActionResult.Sink), false, 1000, Enum.KeyCode.F)

UserInputService.InputBegan:Connect(function(_, processed)
    add("UIS.InputBegan:" .. tostring(processed))
end)

-- separate action name and key: default BindAction LIFO
ContextActionService:BindAction("lifoOld", make("lifoOld", Enum.ContextActionResult.Sink), false, Enum.KeyCode.G)
ContextActionService:BindAction("lifoNew", make("lifoNew", Enum.ContextActionResult.Sink), false, Enum.KeyCode.G)

-- a high-priority binding bound first beats a later default-priority binding
ContextActionService:BindActionAtPriority("highOld", make("highOld", Enum.ContextActionResult.Pass), false, 3000, Enum.KeyCode.H)
ContextActionService:BindAction("mediumNew", make("mediumNew", Enum.ContextActionResult.Sink), false, Enum.KeyCode.H)
```

Host events:

```text
key down F t=0
key up F t=10
key down G t=20
key up G t=30
key down H t=40
key up H t=50
```

Expected order for F:

```text
highPass:Begin
mediumSink:Begin
UIS.InputBegan:true
```

Expected order for G:

```text
lifoNew:Begin
UIS.InputBegan:true
```

Expected order for H:

```text
highOld:Begin
mediumNew:Begin
UIS.InputBegan:true
```

Assertions:

- highest priority runs first; `highPass` returns Pass, so `mediumSink` runs;
- `mediumPass` never runs because `mediumSink` is above it (same default
  priority and bound later) and sinks first;
- `lowSink` never runs;
- for equal priority, the most recently bound action is first (`lifoNew`);
- a higher-priority binding (`highOld`) beats a later default-priority binding
  (`mediumNew`) even though `highOld` was bound first;
- each `InputEnded` also invokes the same participants so cleanup is paired;
  the test may assert the End lines as well.

### V4. Cancellation of an in-progress action

```lua
--!strict
local ContextActionService = game:GetService("ContextActionService")
local UserInputService = game:GetService("UserInputService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end

local function handler(name: string)
    return function(_, state: Enum.UserInputState, input: InputObject)
        add(name .. ":" .. state.Name ..
            ":" .. input.UserInputType.Name .. ":" .. input.KeyCode.Name)
        return Enum.ContextActionResult.Sink
    end
end

ContextActionService:BindAction("hold", handler("hold"), false, Enum.KeyCode.F)
UserInputService.InputBegan:Connect(function(_, processed)
    add("UIS.InputBegan:" .. tostring(processed))
end)
UserInputService.InputEnded:Connect(function(_, processed)
    add("UIS.InputEnded:" .. tostring(processed))
end)
```

Host events:

```text
key down F t=0
```

Then, before the `Up`, the script runs:

```lua
ContextActionService:BindActionAtPriority("steal", handler("steal"), false, 3000, Enum.KeyCode.F)
```

Then:

```text
key up F t=100
```

Expected output:

```text
hold:Begin:Keyboard:F
UIS.InputBegan:true
hold:Cancel:None:None
steal:End:Keyboard:F
UIS.InputEnded:true
```

Assertions:

- binding "steal" above the in-progress "hold" sends exactly one `Cancel` to
  "hold", with `UserInputType.None` and `KeyCode.None`;
- the live physical `End` goes to "steal" (a `Change`/`End` without a synthetic
  `Begin` is the documented consequence of stealing an in-progress input);
- "hold" does not receive the `End`;
- the UIS `Begin`/`End` flags stay true because the input was claimed before
  the steal.

A separate run unbinds "hold" instead of binding "steal":

Expected:

```text
hold:Begin:Keyboard:F
UIS.InputBegan:true
hold:Cancel:None:None
UIS.InputEnded:true
```

The physical `Up` reaches no CAS handler because "hold" was removed.

### V5. `TextBox` focus consumes keyboard input

```lua
--!strict
local UserInputService = game:GetService("UserInputService")
local ContextActionService = game:GetService("ContextActionService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end

local box = Instance.new("TextBox")
box.Text = ""
box.Parent = game:GetService("Players").LocalPlayer.PlayerGui

box.Focused:Connect(function()
    add("TextBox.Focused")
end)
box.FocusLost:Connect(function(enterPressed)
    add("TextBox.FocusLost:" .. tostring(enterPressed))
end)
UserInputService.TextBoxFocused:Connect(function()
    add("UIS.TextBoxFocused")
end)
UserInputService.TextBoxFocusReleased:Connect(function()
    add("UIS.TextBoxFocusReleased")
end)
UserInputService.InputBegan:Connect(function(input, processed)
    add("UIS.InputBegan:" .. input.KeyCode.Name .. ":" .. tostring(processed))
end)
ContextActionService:BindAction("A", function()
    add("CAS.A")
    return Enum.ContextActionResult.Sink
end, false, Enum.KeyCode.A)

box:CaptureFocus()
```

Then:

```text
key down A t=0
key up A t=10
key down Return t=20
key up Return t=30
key down B t=40
key up B t=50
```

Expected output:

```text
TextBox.Focused
UIS.TextBoxFocused
UIS.InputBegan:A:true
TextBox.FocusLost:true
UIS.TextBoxFocusReleased
UIS.InputBegan:Return:true
UIS.InputBegan:B:false
```

Assertions:

- focus gain fires `TextBox.Focused` before `UIS.TextBoxFocused`;
- both keys while focused are processed and CAS never runs for A;
- `Return` releases focus and reports `enterPressed = true`;
- the focus-release pair runs before the `Return` key's UIS `Begin`, because
  the `TextBox` handles the key and releases focus before the ordinary UIS
  event for that initiating key (section 3.8.3, a deliberate ordering
  Decision);
- after release, B is unprocessed and would reach CAS if bound.

### V6. Keyboard mapping

The harness injects each key down/up pair independently and prints
`KeyCode.Name`, `UserInputType.Name` and whether an event was produced.

| Host event | Expected `KeyCode` | Expected `UserInputType` |
|:-----------|:-------------------|:-------------------------|
| `key down KeyA` | `A` | `Keyboard` |
| `key down Digit1` | `One` | `Keyboard` |
| `key down ShiftLeft` | `LeftShift` | `Keyboard` |
| `key down ControlRight` | `RightControl` | `Keyboard` |
| `key down AltLeft` | `LeftAlt` | `Keyboard` |
| `key down MetaRight` | `RightMeta` | `Keyboard` |
| `key down Numpad7` | `KeypadSeven` | `Keyboard` |
| `key down NumpadEnter` | `KeypadEnter` | `Keyboard` |
| `key down Enter` | `Return` | `Keyboard` |
| `key down F12` | `F12` | `Keyboard` |
| `key down F16` | no event | no event |
| `key down PrintScreen` | `Print` | `Keyboard` |
| `key down IntlBackslash` | `BackSlash` | `Keyboard` |
| `key down MediaPlayPause` | no event | no event |
| `key repeat KeyA` while A is held | no event | no event |

Assertions:

- the physical position decides the code, not the active layout;
- F16 and media keys are dropped rather than mapped to `None`;
- auto-repeat produces no `InputBegan` and does not change the held object;
- `KeyCode.None` is never produced for a real key event.

Between the `KeyA` down and up, `IsKeyDown(KeyCode.A)` is true and
`GetKeysPressed()` returns exactly one object whose `KeyCode` is `A`; after the
up, `IsKeyDown(KeyCode.A)` is false and `GetKeysPressed()` is empty. The same
queries are unaffected by whether the `InputBegan` handler saw
`gameProcessedEvent = true`.

### V7. Mouse lock, delta and sensitivity

```lua
--!strict
local UserInputService = game:GetService("UserInputService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end

local function dump(tag: string)
    local loc = UserInputService:GetMouseLocation()
    local delta = UserInputService:GetMouseDelta()
    add(tag .. ":loc=" .. tostring(loc) .. ":delta=" .. tostring(delta))
end

UserInputService.InputChanged:Connect(function(input, processed)
    if input.UserInputType == Enum.UserInputType.MouseMovement then
        add("UIS.InputChanged:pos=" .. tostring(input.Position) ..
            ":delta=" .. tostring(input.Delta) .. ":p=" .. tostring(processed))
    end
end)

UserInputService.MouseBehavior = Enum.MouseBehavior.LockCenter
UserInputService.MouseDeltaSensitivity = 2
dump("locked1")
```

Host: `mouse move 960 540 d=10,20 t=0` and the harness calls `dump("locked2")`
after the batch. Then:

```lua
UserInputService.MouseDeltaSensitivity = 0
```

Host: `mouse move 960 540 d=10,20 t=16`, then `dump("zeroSens")`.
Then:

```lua
UserInputService.MouseBehavior = Enum.MouseBehavior.Default
UserInputService.MouseDeltaSensitivity = 1
```

Host: `mouse move 970 560 d=10,20 t=32`, then `dump("free")`.
Then create a visible `TextButton` with `Modal = true`, set
`MouseBehavior = LockCenter`, host `mouse move 980 570 d=5,5 t=48`, then
`dump("modal")`; hide the button and repeat.

Expected key values:

```text
locked1:loc=(960, 540):delta=(0, 0)
UIS.InputChanged:pos=(960, 504, 0):delta=(20, 40):p=false
locked2:loc=(960, 540):delta=(20, 40)
UIS.InputChanged:pos=(960, 504, 0):delta=(0, 0):p=false
zeroSens:loc=(960, 540):delta=(0, 0)
UIS.InputChanged:pos=(970, 524, 0):delta=(10, 20):p=false
free:loc=(970, 560):delta=(0, 0)
```

Assertions:

- `GetMouseLocation` is full-window space (960, 540); `InputObject.Position`
  is GUI space (960, 504) with the 36 px inset;
- sensitivity 2 doubles the reported delta but not the position;
- sensitivity 0 keeps events and position but zeroes delta and
  `GetMouseDelta`;
- `Default` keeps `InputChanged` firing but `GetMouseDelta` returns zero;
- while the visible modal button is up and the right button is not down,
  `GetMouseDelta` is zero and the reported position follows the free cursor;
  hiding it restores the locked position on the next motion.

### V8. Touch tap and gesture sequence

```lua
--!strict
local UserInputService = game:GetService("UserInputService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end

UserInputService.InputBegan:Connect(function(input, processed)
    add("InputBegan:" .. input.UserInputState.Name .. ":" .. tostring(processed))
end)
UserInputService.TouchStarted:Connect(function(_, processed)
    add("TouchStarted:" .. tostring(processed))
end)
UserInputService.InputEnded:Connect(function(input, processed)
    add("InputEnded:" .. input.UserInputState.Name .. ":" .. tostring(processed))
end)
UserInputService.TouchEnded:Connect(function(_, processed)
    add("TouchEnded:" .. tostring(processed))
end)
UserInputService.TouchTap:Connect(function(positions, processed)
    add("TouchTap:" .. #positions .. ":" .. tostring(processed))
end)
UserInputService.TouchTapInWorld:Connect(function(_, processedByUI)
    add("TouchTapInWorld:" .. tostring(processedByUI))
end)
```

Host events:

```text
touch start 1 300 400 t=0
touch end 1 t=100
```

Expected output:

```text
InputBegan:Begin:false
TouchStarted:false
InputEnded:End:false
TouchEnded:false
TouchTap:1:false
TouchTapInWorld:false
```

Assertions:

- the tap is within `TAP_MAX_DURATION` and `TOUCH_SLOP`, so it completes;
- tap positions contain one point;
- the tap is in the 3D world, so `TouchTapInWorld` follows with
  `processedByUI = false`;
- all low-level events use the same `InputObject` even though the vector's
  handlers do not print identity.

Repeat the vector with a visible `TextButton` under the touch and connect its
`Activated`. Expected:

```text
InputBegan:Begin:true
TouchStarted:true
button.Activated
InputEnded:End:true
TouchEnded:true
TouchTap:1:true
```

`TouchTapInWorld` does not fire. The button's `Activated` is a GUI-layer event:
it runs before the `UserInputService.InputEnded`/`TouchEnded` for that release,
and `TouchTap` follows those low-level events. `MouseButton1Click` is not part
of a touch activation; only `Activated` fires for touch.

### V9. Multi-touch pinch

```lua
--!strict
local UserInputService = game:GetService("UserInputService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end
local ids: {[InputObject]: number} = {}
local nextId = 0

UserInputService.InputBegan:Connect(function(input)
    nextId += 1
    ids[input] = nextId
    add("begin:" .. nextId)
end)
UserInputService.InputEnded:Connect(function(input)
    add("end:" .. ids[input])
end)
UserInputService.TouchPinch:Connect(function(positions, scale, velocity, state, processed)
    add("pinch:" .. state.Name .. ":" .. #positions .. ":" .. tostring(processed))
end)
UserInputService.TouchRotate:Connect(function(positions, rotation, velocity, state, processed)
    add("rotate:" .. state.Name .. ":" .. #positions .. ":" .. tostring(processed))
end)
```

Host events:

```text
touch start 1 400 400 t=0
touch start 2 500 400 t=10
touch move  1 300 400 t=20
touch move  2 600 400 t=30
touch move  2 500 500 t=40
touch end   1 t=50
touch end   2 t=60
```

Expected order (pinch begins at the first spread, rotate begins when the line
tilts):

```text
begin:1
begin:2
pinch:Begin:2:false
pinch:Change:2:false
pinch:Change:2:false
rotate:Begin:2:false
end:1
pinch:End:2:false
rotate:End:2:false
end:2
```

Assertions:

- the two contacts have distinct `InputObject`s;
- the pinch begins when the distance changes by more than 2%; it is not a
  tap or swipe;
- `touchPositions` has two entries, oldest contact first;
- once the first finger lifts, the two-finger gesture ends with state `End`
  in that batch and does not produce a one-finger tap; the remaining contact's
  `InputEnded` arrives in the next batch;
- with no GUI under the contacts, gesture `gameProcessedEvent` is false;
- the engine does not emit `TouchTap` for the released contacts.

### V10. Gamepad connect, buttons, trigger and disconnect

```lua
--!strict
local UserInputService = game:GetService("UserInputService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end

UserInputService.GamepadConnected:Connect(function(pad)
    add("connected:" .. pad.Name)
end)
UserInputService.GamepadDisconnected:Connect(function(pad)
    add("disconnected:" .. pad.Name)
end)
UserInputService.InputBegan:Connect(function(input, processed)
    add("begin:" .. input.KeyCode.Name .. ":" .. input.UserInputState.Name ..
        ":" .. tostring(processed))
end)
UserInputService.InputChanged:Connect(function(input, processed)
    add("change:" .. input.KeyCode.Name .. ":" .. input.UserInputState.Name ..
        ":" .. tostring(processed) .. ":" .. tostring(input.Position))
end)
UserInputService.InputEnded:Connect(function(input, processed)
    add("end:" .. input.KeyCode.Name .. ":" .. input.UserInputState.Name ..
        ":" .. tostring(processed))
end)
```

Host events:

```text
pad connect 1 t=0
pad button 1 A 1 t=10
pad button 1 A 0 t=20
pad axis   1 Thumbstick1 0.8 t=30
pad axis   1 Thumbstick1 0 t=40
pad button 1 L2 0.5 t=50
pad button 1 L2 0.8 t=55
pad button 1 L2 0 t=60
pad button 1 A 1 t=70
pad disconnect 1 t=80
```

Expected relevant order:

```text
connected:Gamepad1
begin:ButtonA:Begin:false
end:ButtonA:End:false
change:Thumbstick1:Change:false:(0.8, 0, 0)
change:Thumbstick1:Change:false:(0, 0, 0)
begin:ButtonL2:Begin:false
change:ButtonL2:Change:false:(0, 0, 0.8)
end:ButtonL2:End:false
begin:ButtonA:Begin:false
end:ButtonA:Cancel:false
disconnected:Gamepad1
```

Assertions:

- `ButtonA` is a digital Begin/End with no Change;
- `Thumbstick1` has no Begin/End, reports Change with X = 0.8, and returns
  to zero when the axis returns inside the deadzone;
- `ButtonL2` begins at the 0.5 threshold, reports pressure in `Position.Z` and
  its change in `Delta.Z` when it moves to 0.8, then ends below the threshold;
- `GetConnectedGamepads()` returns `{Enum.UserInputType.Gamepad1}` while
  connected and `{}` after disconnect;
- `IsGamepadButtonDown(Gamepad1, ButtonA)` is true between the two A events;
- a disconnect while A is held emits `end:ButtonA:Cancel:false` before
  `disconnected:Gamepad1`.

### V11. Window focus loss cancels held input

```lua
--!strict
local UserInputService = game:GetService("UserInputService")
local ContextActionService = game:GetService("ContextActionService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end

ContextActionService:BindAction("F", function(_, state)
    add("CAS.F:" .. state.Name)
    return Enum.ContextActionResult.Sink
end, false, Enum.KeyCode.F)
UserInputService.InputEnded:Connect(function(input, processed)
    add("UIS.End:" .. input.KeyCode.Name .. ":" .. input.UserInputState.Name ..
        ":" .. tostring(processed))
end)
UserInputService.WindowFocusReleased:Connect(function()
    add("WindowFocusReleased:keys=" .. #UserInputService:GetKeysPressed() ..
        ":mouse=" .. #UserInputService:GetMouseButtonsPressed())
end)
```

Host events:

```text
key down F t=0
mouse down Left t=10
focus lost t=20
focus gained t=30
```

Expected output:

```text
CAS.F:Begin
CAS.F:Cancel
UIS.End:F:Cancel:true
UIS.End:MouseButton1:Cancel:false
WindowFocusReleased:keys=0:mouse=0
```

Assertions:

- hold F and the left mouse button through the focus loss;
- the keyboard and mouse objects are cancelled with state `Cancel`, not `End`;
- the CAS owner receives `Cancel` with the synthetic `None`/`None` object;
- the UIS `End` events preserve the processed flag from their press: F was
  claimed by CAS and reports true, the mouse press was unclaimed and reports
  false;
- `WindowFocusReleased` sees empty held queries;
- `focus gained` produces no `InputBegan`; a subsequent physical release of F
  produces no CAS/UIS event, and a fresh press creates a new object.

### V12. Deferred input signals observe the live object

```lua
--!strict
workspace.SignalBehavior = Enum.SignalBehavior.Deferred

local UserInputService = game:GetService("UserInputService")
local log: {string} = {}

UserInputService.InputBegan:Connect(function(input, processed)
    table.insert(log, "Began handler:state=" .. input.UserInputState.Name ..
        ":pos=" .. tostring(input.Position) .. ":gpe=" .. tostring(processed))
end)
UserInputService.InputEnded:Connect(function(input, processed)
    table.insert(log, "End handler:state=" .. input.UserInputState.Name ..
        ":gpe=" .. tostring(processed))
end)
```

Host events in one batch:

```text
mouse move 100 100 d=0,0 t=-1
mouse down Left t=0
mouse up Left t=5
```

Then, at the deferred drain:

```lua
print(table.concat(log, "\n"))
```

Expected (the `Begin` handler is deferred until after the release; the
`InputObject` reference is live):

```text
Began handler:state=End:pos=(100, 64, 0):gpe=false
End handler:state=End:gpe=false
```

Assertions:

- the `InputBegan` invocation is enqueued at the press with
  `gameProcessedEvent = false`, but its handler observes the object after the
  release;
- `UserInputState` is `End` in both handlers because the live object advanced;
- the captured `gameProcessedEvent` does not change;
- the enqueue order is `InputBegan` then `InputEnded`; the deferred handlers
  run in that order at the drain.

### V13. `LastInputType` and `PreferredInput`

```lua
--!strict
local UserInputService = game:GetService("UserInputService")

UserInputService.LastInputTypeChanged:Connect(function(t)
    print("last", t.Name)
end)
UserInputService:GetPropertyChangedSignal("PreferredInput"):Connect(function()
    print("preferred", UserInputService.PreferredInput.Name)
end)
print("initial", UserInputService.PreferredInput.Name,
    UserInputService:GetLastInputType().Name)
```

Host events on a touch-capable test device with no gamepad initially:

```text
touch start 1 100 100 t=0
touch end 1 t=10
```

Then connect a gamepad and press A:

```text
pad connect 1 t=20
pad button 1 A 1 t=30
pad button 1 A 0 t=40
pad disconnect 1 t=50
```

Expected:

```text
initial Touch None
last Touch
last Gamepad1
preferred Gamepad
preferred Touch
```

Assertions:

- `GetLastInputType` starts at `None`;
- touch updates it to `Touch` and `PreferredInput` to `Touch`;
- gamepad connection alone does not change `PreferredInput`; the first
  gamepad button does;
- disconnecting the last gamepad falls back to `Touch`;
- no `LastInputTypeChanged` is emitted for an unchanged repeated type.

### V14. Mouse buttons, wheel and mouse queries

```lua
--!strict
local UserInputService = game:GetService("UserInputService")

local log: {string} = {}
local function add(label: string) table.insert(log, label) end

UserInputService.InputBegan:Connect(function(input, processed)
    add("Began:" .. input.UserInputType.Name .. ":Z=" .. tostring(input.Position.Z) ..
        ":p=" .. tostring(processed))
end)
UserInputService.InputChanged:Connect(function(input, processed)
    add("Changed:" .. input.UserInputType.Name .. ":Z=" .. tostring(input.Position.Z) ..
        ":p=" .. tostring(processed))
end)
UserInputService.InputEnded:Connect(function(input, processed)
    add("Ended:" .. input.UserInputType.Name .. ":Z=" .. tostring(input.Position.Z) ..
        ":p=" .. tostring(processed))
end)
```

Host events:

```text
mouse move 100 100 d=0,0 t=0
wheel 1 t=10
wheel -2 t=20
mouse down Left t=30
mouse up Left t=40
```

Expected:

```text
Changed:MouseMovement:Z=0:p=false
Changed:MouseWheel:Z=1:p=false
Changed:MouseWheel:Z=-1:p=false
Changed:MouseWheel:Z=-1:p=false
Began:MouseButton1:Z=0:p=false
Ended:MouseButton1:Z=0:p=false
```

Assertions:

- the wheel produces only `InputChanged`, never `InputBegan`/`InputEnded`;
- a `Wheel` host event with `notches = 1` produces one event with Z = +1;
  `notches = -2` produces two events, each with Z = -1, not one event with
  Z = -2;
- the wheel and mouse-button `InputObject.KeyCode` is `None`;
- between the mouse down and up, `GetMouseButtonsPressed()` has one object and
  `IsMouseButtonPressed(Enum.UserInputType.MouseButton1)` is true; after the up
  both are empty/false;
- `IsMouseButtonPressed` is false for `MouseWheel`, `Touch` and `Keyboard`.

### V15. Gamepad GUI navigation

```lua
--!strict
local GuiService = game:GetService("GuiService")
local UserInputService = game:GetService("UserInputService")
GuiService.GuiNavigationEnabled = true

local screen = Instance.new("ScreenGui")
screen.Parent = game:GetService("Players").LocalPlayer.PlayerGui

local function button(name: string, x: number, y: number, order: number)
    local b = Instance.new("TextButton")
    b.Name = name
    b.Size = UDim2.fromOffset(100, 50)
    b.Position = UDim2.fromOffset(x, y)
    b.Selectable = true
    b.SelectionOrder = order
    b.Parent = screen
    b.SelectionGained:Connect(function(direction)
        print(name .. ":gained:" .. direction.Name)
    end)
    b.SelectionLost:Connect(function(direction)
        print(name .. ":lost:" .. direction.Name)
    end)
    b.Activated:Connect(function(input, clickCount)
        print(name .. ":activated:" .. input.UserInputType.Name .. ":" .. clickCount)
    end)
    return b
end

local a = button("a", 0, 0, 0)
local b = button("b", 200, 0, 10)
local c = button("c", 0, 100, 20)
a.NextSelectionRight = b

UserInputService.InputBegan:Connect(function(input, processed)
    print("uis:" .. input.KeyCode.Name .. ":" .. tostring(processed))
end)
UserInputService.InputEnded:Connect(function(input, processed)
    print("end:" .. input.KeyCode.Name .. ":" .. tostring(processed))
end)
GuiService.SelectedObject = a
```

Host events on pad one:

```text
pad connect 1
pad button 1 DPadRight 1 t=10
pad button 1 DPadRight 0 t=20
pad button 1 DPadDown 1 t=30
pad button 1 DPadDown 0 t=40
pad button 1 A 1 t=50
pad button 1 A 0 t=60
pad button 1 B 1 t=70
```

Expected:

```text
a:gained:None
a:lost:Right
b:gained:Right
uis:DPadRight:true
end:DPadRight:true
b:lost:Down
c:gained:Down
uis:DPadDown:true
end:DPadDown:true
c:activated:Gamepad1:0
uis:ButtonA:true
end:ButtonA:true
c:lost:None
uis:ButtonB:true
end:ButtonB:false
```

Assertions:

- `a.NextSelectionRight = b` overrides the spatial nearest right neighbour;
- the D-pad presses move the selection with the movement direction in the
  selection events and are reported as processed by `UserInputService`;
- the D-pad releases are consumed while a selection exists;
- `A` activates the selected button with the gamepad `InputObject` and a
  `clickCount` of `0`, and the press and release are processed;
- `B` clears the selection with direction `None` and the press is processed.
  The release is unprocessed because no selection remains.

This vector is asserted at the player layer by
`crates/player/tests/gui_navigation.rs`; the `rbx-input` vector file covers
V1–V14.

## 5. Open questions

Each item records the canonical decision made above and the source gap.

1. **Touch/button sink compatibility.** The 2019 report documented
   mouse/touch inconsistencies in the pre-`InputSink` engine [C4]. Canonical
   rustblox uses the current `InputSink` model uniformly for mouse and touch:
   `Activate` sinks primary press/release, `All` sinks everything over the
   object, and `None` sinks nothing. The original may preserve a compatibility
   switch. The exact switch names and defaults are not public.
2. **GUI event fan-out.** The docs say `InputBegan`/`InputChanged`/`InputEnded`
   fire regardless of `InputSink` [S8], while the 2019 observations show some
   objects suppressing lower overlapping objects. Canonical: every hittable
   object receives the GUI event; `InputSink` only decides whether the input
   continues to CAS/world. This is the current-documentation reading, not a
   guarantee of the original.
3. **`Active` versus `InputSink`.** Canonical: `InputSink` is primary; `Active
   = true` additionally behaves as `All`. The docs describe `Active` as a
   legacy sink-to-3D flag and `InputSink` as its granular successor. The
   precedence when a script sets `Active = false` but `InputSink = All` is
   decided as All; the original's exact precedence is unverified.
4. **`GuiButton` activation and `Active`.** The `GuiObject.Active` page says
   `Active` determines whether `Activated` fires on a `GuiButton`, but
   `GuiButton` input normally works with the default properties. Canonical:
   `Activated` is governed by `InputSink`/`Interactable`/visibility; `Active`
   is the legacy `All` sink. The original's default `Active` value on a
   `GuiButton` and the interaction with `Activated` are not public.
5. **`TextBox` default sink.** The `InputSink` docs say the default is `None`
   on non-`GuiButton` objects, yet a `TextBox` must capture a click to focus.
   Canonical: `TextBox` has an internal activation sink for the focusing
   press/touch and consumes all keyboard input while focused. Whether this is
   represented by `InputSink` or a separate focus path is unobservable except
   through `gameProcessedEvent`.
6. **Gesture thresholds.** The engine's tap, long-press, drag, swipe, pinch
   and rotate constants are not documented. Canonical values are in section
   3.11.2: 10 px slop, 500 ms tap/long-press, 50 px / 1000 px/s swipe, 2%
   pinch, 2° rotate, 100 ms end grace. The original may use different values;
   tests should use inputs far from the boundaries.
7. **Gesture `gameProcessedEvent`.** The documented rule for gesture events
   requires an `Active` element plus a gesture handler in the same `ScreenGui`
   [S22]. Canonical applies that rule to the gesture events but uses the
   ordinary UI-processed flag for `TouchTap`/`TouchTapInWorld`, and does not
   count a CAS touch sink as gesture processing. The original's exact
   bookkeeping is unverified.
8. **Mouse motion sampling.** Canonical coalesces mouse and touch motion into
   at most one `InputChanged`/`TouchMoved` per batch, sums the raw deltas and
   updates `GetMouseDelta` per rendered frame. The original may dispatch
   multiple motion events per frame, especially at high polling rates.
9. **Wheel quantization.** Canonical accumulates fractional notches and emits
   one `Change` per whole detent with `Position.Z = ±1`; horizontal wheel
   motion is dropped. The original's handling of high-resolution and
   horizontal wheels is not public.
10. **Mouse offset and DPI.** Canonical client pixels are the renderer's
    logical pixels after DPI scaling, and `InputObject.Position` is full-window
    minus the top-left inset. The original's handling of fractional DPI,
    window decorations and multiple monitors is platform-specific and not
    specified.
11. **Mouse lock and focus.** Canonical releases the effective lock while the
    window is unfocused and reapplies the configured value on focus, without
    synthetic motion. The original may keep the OS cursor hidden or warp it;
    the docs only guarantee the property value and the delta/attempted-motion
    behaviour.
12. **`MouseDeltaSensitivity` scale.** Canonical multiplies `InputObject.Delta`
    and `GetMouseDelta` by the clamped value `0..10` and leaves positions
    unscaled. The default is assumed to be `1`. The original's internal
    sensitivity curve, and whether the player's camera setting is applied on
    top, are not public.
13. **`GetMouseDelta` frame boundary.** Canonical resets the accumulator at
    frame start and returns the sum of all batches in the frame. The exact
    reset point relative to `RenderStepped`/`PreRender` is not documented.
14. **`GetMouseLocation` while disabled/offscreen.** Canonical returns the last
    known full-window position; the reference says the value is "undetermined"
    offscreen [S20]. A test must not assert a specific value in that state.
15. **`GetKeysPressed` ordering.** Canonical is press order, oldest first. The
    reference does not define the array order; scripts should treat it as an
    unordered set.
16. **`GetMouseButtonsPressed` ordering and duplicates.** Canonical is press
    order, one entry per held button. The reference does not define the order.
17. **`PreferredInput` initial value and transitions.** Canonical follows the
    scenarios in the documentation [S1]: touch-only is `Touch`, PC is
    `KeyboardAndMouse`, first gamepad input is `Gamepad`, disconnect falls
    back. The exact initial value on a hybrid device with several available
    classes is not public. `MicroGamepad` is out of scope.
18. **`LastInputType` values for text/IME/focus.** Canonical never reports
    `TextInput`, `InputMethod` or `Focus`; only the low-level pointer, key,
    touch and gamepad types are reported. The reference warns that the
    original can return these legacy values [S1]. Matching that would require
    a full text-input model.
19. **Keyboard international/layout keys.** Canonical maps `Intl1..Intl9` to
    `World5..World13` and drops unknown media/browser keys. The original's
    `World0..World95` allocation for international layouts is not public.
    Punctuation items that name shifted characters (`At`, `Tilde`, `Plus`,
    `QuotedDouble`, ...) are not produced by the physical mapping; whether the
    original reports a shifted character code for Shift+digit on a US layout
    is unverified. `KeyCode.Unknown` is not an enum item in the pinned dump;
    canonical uses `KeyCode.None` for "no key" and never produces an `Unknown`
    spelling.
20. **AltGr and modifier state.** Canonical reports AltGr as `RightAlt` and
    does not synthesize `LeftControl`. The original's Windows behaviour with
    AltGr (which is normally Ctrl+Alt) is platform-dependent.
21. **Gamepad deadzone and trigger thresholds.** Canonical uses a 0.15 radial
    thumbstick deadzone, 0.5 trigger activation and 0.01 pressure delta.
    The original's default deadzone is often described as 0.2 in game code,
    not necessarily in the engine; the threshold where a trigger becomes a
    `Begin` rather than a `Change` is not public.
22. **Analog trigger phases.** Canonical triggers have `Begin`/`Change`/`End`;
    thumbsticks have only `Change`. The reference documents `InputChanged`
    examples for both but does not explicitly state whether a trigger's first
    pressure produces `InputBegan`. The original may emit only `Change`.
23. **Gamepad slot assignment on reconnect.** Canonical assigns the lowest
    free slot and does not preserve a physical controller's slot across
    disconnects. The original's slot reuse policy is not public.
24. **Gamepad support matrix.** Canonical accepts the normalized control set
    for every recognized pad and reports unsupported controls through
    `GamepadSupports`/`GetSupportedGamepadKeyCodes`. The exact per-device
    support table (Xbox/PlayStation/Switch/unknown) is not public beyond the
    documented label mappings [S5][S23].
25. **Gamepad navigation algorithm.** Canonical uses the spatial
    nearest-in-direction search with `NextSelection*` overrides, group
    behavior and auto-selection described in section 3.10.5. The public
    pages document the properties and `Escape`/`Stop` but not the spatial
    search, the scoring weights, the centre-to-centre eligibility rule, the
    left-stick threshold/latch or the no-repeat rule. The original may use a
    different geometric test and may auto-repeat a held D-pad button. The
    player tests in `crates/player/tests/gui_navigation.rs` pin the canonical
    behaviour.
26. **CAS ownership model.** The original documents a per-event stack and says
    `Pass` continues; it does not state whether an action that did not receive
    `Begin` can receive `End`. Canonical uses the participant list from
    section 3.13.4, sends `Cancel` to the previous owner on steal/unbind, and
    does not synthesize a `Begin` for the stealing action. The original may
    re-traverse the whole stack on every event.
27. **CAS `Pass` on a later phase.** Canonical keeps the participant list and
    delivers all later phases to all participants even if a later return is
    `Pass`. The original's exact pairing is unverified.
28. **CAS yielding handlers.** The docs state that a callback which yields
    sinks the input [S7]. Canonical treats the yield as an immediate Sink but
    lets the handler's thread continue; the remaining handlers are not called.
    The point at which the sink is recorded and whether the physical input is
    still tracked for cancellation are not specified.
29. **CAS rebinding and duplicate names.** Canonical replaces an existing
    binding of the same name, including priority and input set. The docs
    describe actions as unique names but do not say whether a second
    `BindAction` replaces or shadows. Tests should assume replacement.
30. **CAS touch button count and geometry.** Canonical caps created buttons at
    seven and uses the documented `ContextActionGui`/`ContextButtonFrame`
    structure. The original's exact layout, order and overflow behaviour are
    not fully specified; the spec treats them as GUI presentation, not input.
31. **`TextBox` focus event order.** Canonical fires `TextBox.Focused` then
    `UserInputService.TextBoxFocused`, and `TextBox.FocusLost` then
    `UserInputService.TextBoxFocusReleased`, with `HasFocus` already updated.
    The original's order between the two layers is not explicitly documented;
    it is inferred from the general engine-before-service pattern.
32. **`TextBox` key consumption set.** Canonical consumes all keyboard input
    while focused, including modifiers and function keys, and lets
    `Escape`/`Enter` release focus. The original may pass some function keys
    (for example `F9` or media keys) to core services while a `TextBox` is
    focused. Tests should use ordinary characters and navigation keys.
33. **Window-focus cancellation versus `End`.** Canonical cancels held inputs
    with `UserInputState.Cancel` and preserves the processed flag; the
    original's documented events do not state whether a focus loss produces
    `End` or `Cancel`. The speculative physical-held set after focus regain is
    a Decision to prevent ghost input.
34. **Deferred input object mutability.** Canonical exposes the live
    `InputObject` to deferred handlers, so they can observe a later state.
    The original's deferred signal implementation may snapshot arguments or
    may defer only the handler; the docs describe the object as persistent but
    do not discuss deferred handlers.
35. **`PointerAction` and trackpad gestures.** The event exists in the pinned
    dump but its `wheel`/`pan`/`pinch` aggregation rules are not documented in
    the pages used here. Canonical maps one wheel detent to one event and
    leaves trackpad pan/pinch zero. The rest is out of scope.
36. **Touch when `TouchEnabled` is false.** Canonical delivers touch events
    only when `TouchEnabled` is true and uses `TouchScreenEnabled` for the
    hardware capability. The desktop profile boots with both false; a host
    that observes a touchscreen upgrades them, fires the property signals and
    then delivers the contact (section 3.12.1). The reference describes
    `TouchEnabled` as a UI/UX flag and `TouchScreenEnabled` as hardware truth;
    whether the original auto-enables touch after the first contact is not
    public.
37. **InputObject script writes.** Canonical accepts script property writes
    (the dump marks the properties `ReadWrite`) but the engine overwrites them
    on the next update and they never affect matching. The original may
    silently reject writes or let them persist until the next event; scripts
    should treat the properties as read-only.
38. **`InputObject.Name` and parent.** Canonical leaves the object detached and
    uses the class default name; scripts must not rely on a specific
    `Name`/`Parent`. The original's presentation is not part of the input
    contract.
39. **Touch alias ordering.** Canonical fires `InputBegan` before `TouchStarted`,
    `InputChanged` before `TouchMoved`, and `InputEnded` before `TouchEnded`.
    The reference lists the pairs but does not state their relative order; the
    original may fire the touch-specific name first.
40. **GUI keyboard fan-out.** Canonical delivers keyboard events only to the
    focused `TextBox` or the currently selected `GuiObject`. The `GuiObject`
    input example shows a `GuiObject` handling keyboard input without an
    explicit focus, which may mean the original fans keyboard events out to
    `Active` or otherwise eligible objects. The exact set is not documented.
41. **Mouse movement/wheel object identity.** Canonical keeps one persistent
    `InputObject` for mouse movement and one for the wheel per mouse. The
    original may create a fresh object per motion sample or per notch; the
    documentation only guarantees persistence for one logical input's
    lifetime.

## 6. Non-goals and compatibility notes

- This spec fixes the platform-neutral event vocabulary, the mapping and the
  script-visible ordering. It does not require a particular windowing library,
  polling strategy or event-loop implementation. The `player` binary is free
  to use a different backend as long as it produces the events in section 3.2.
- The GUI renderer owns hit-test geometry. This spec consumes an ordered hit
  list and defines the sink decisions, not clipping algorithms, text layout or
  `ZIndexBehavior` internals. Rotated and non-rectangular GUI hit testing must
  be supplied by the renderer's bounds, not re-derived here.
- Core UI is a black box. The top bar, menu, chat and core touch controls may
  change between platform versions; the contract is only that they run before
  player GUI and can set `gameProcessedEvent`.
- Character and camera control is a black box beyond its CAS sink result. The
  default movement, jump, tool and camera bindings are ordinary core actions;
  their presence, priorities and return values are not part of this spec
  except where a test explicitly binds its own action.
- The new Input Action System (`InputContext`, `InputAction`, `InputBinding`)
  is a separate, data-model-driven input model. It is not an alias of
  `ContextActionService` and is not implemented by the bindings in section
  3.13. Scripts that use it are outside this spec.
- VR, accelerometer, gyroscope, haptics and on-screen keyboard presentation
  are out of scope. The input pipeline may expose their `InputObject` shapes,
  but their sampling, calibration and event cadence are separate specs.
- `CreateVirtualInput`, `VirtualInput`, Studio controller emulation and plugin
  input are not covered. They must not be used to fake a physical event in a
  test of this spec; tests inject `HostEvent`s directly at the harness
  boundary.
- Network ownership, client prediction and server authority are not affected
  by this spec. Input is a client concern; the server never sees these
  `InputObject`s.
- The exact error messages for server-only access, invalid enum items and
  binding failures are not part of the contract. Tests assert the typed
  failure and the resulting state, never the message text.

## 7. Implementation notes (rustblox)

These notes record how `crates/rbx-input` realizes the contract above. They
are descriptive, not additional behaviour.

- **Dependencies.** The crate depends only on `rbx-math`. It does not depend on
  `rbx-dom` or any GUI crate. Geometry and the `GuiObject` tree enter through
  the `GuiHitTest` trait; the 3D interaction layer through the optional
  `WorldInput` trait.
- **Batch timestamp.** `HostEvent` values carry no per-event timestamp.
  `UserInputService::dispatch_batch(time_ms, events)` takes the batch time,
  which is what the gesture thresholds use. Cursor motion is accumulated over
  the whole batch and produces at most one `MouseMovement` `InputChanged`;
  each touch contact's motion is coalesced the same way.
- **World host keys.** `HostKey::World(u8)` represents the W3C `World0` ..
  `World95` names without a 96-variant enum. Values above 95 are dropped.
- **Input object identity.** `InputObject` is a shared handle to one mutable
  record. Clones compare equal exactly when they are the same logical input.
  Engine updates append `InputObjectChanged` entries to the event list before
  the phase's `InputBegan`/`InputChanged`/`InputEnded`; the list also carries
  the live handle, so a deferred consumer observes the later property values.
- **Script writes.** `InputObject` exposes setters for the five properties.
  They are the script-write path; the engine overwrites them on the next
  update and they never affect matching or hit testing.
- **Mouse delta.** The per-frame accumulator stores raw motion. `get_mouse_delta`
  scales it by the current sensitivity when queried and returns zero unless
  the mouse is effectively locked. This is what makes the V7
  `sensitivity = 0` expectation hold for motion accumulated earlier in the
  same frame. `begin_frame` resets the raw accumulator.
- **Touch delta.** A contact's `Delta` is reset to zero with a property-change
  entry on every batch in which the contact did not move, not only on release.
- **GUI deliveries.** `GuiHitTest::deliver` receives the GUI-layer sequence
  synchronously: `InputBegan` fan-out, button down/up, `InputEnded`, click and
  activation, `TextBox` focus changes. GUI events are not duplicated in the
  drainable list, which holds the engine signals that a script integration
  delivers according to the workspace signal behaviour.
- **`ContextActionService` handlers.** The typed handler returns
  `ContextActionResult` and runs synchronously. The Luau adapter maps a `nil`
  or yielded return to `Sink`; the Rust type has no nil. A handler cannot
  re-enter the binding table through the callback signature; the script layer
  queues `BindAction`/`UnbindAction` calls made inside a handler and applies
  them before the next batch, which preserves the rule that mutations do not
  affect the traversal in progress.
- **Gamepad support.** Every recognized pad reports the full normalized
  control set; per-device capability differences are represented by
  `GamepadSupports` returning false only for a control missing from the
  normalized set. Labels returned by `get_string_for_key_code` are the
  non-empty display strings described in 3.8.4.
- **Vectors.** `crates/rbx-input/tests/vectors.rs` translates V1–V14 to Rust
  and asserts the listed lines; V15 is asserted at the player layer because it
  needs the DOM-backed GUI scene and the script host. Two clarifications: V2's expected list omits
  the second movement's `UIS.InputChanged:false`, which section 3.6.3 requires
  and the test asserts; V11's script prints `input.KeyCode.Name` for a
  cancelled mouse button, while section 3.2.2 gives mouse and wheel inputs
  `KeyCode.None`, so the test uses the input type as the label for a `None`
  key code.
- **Script bridge.** `crates/rbx-script` cannot depend on `rbx-input`, so it
  defines the provider trait `rbx_script::InputProvider`. The player installs
  an implementation over its `rbx_input::UserInputService` with
  `ScriptContext::set_input_provider`. The trait passes raw numeric enum
  values and shared `Rc<dyn InputObjectView>` handles; the script layer turns
  them into `EnumItem` userdata and the `InputObject` userdata lazily, so the
  engine enum tables stay in one place.
- **`InputObject` userdata.** `crates/rbx-script/src/datatypes/input_object.rs`
  caches one userdata per live view identity in a weak-valued Lua table, so an
  object no script retains can be collected while identity is preserved for
  every object still referenced. All five properties read the
  live record; script writes go through the view's setters and are overwritten
  by the engine on the next update. `Changed` and
  `GetPropertyChangedSignal(name)` are named signals on the
  `UserInputService` identity; the `InputObjectChanged` entries produced by
  the pipeline fire `Changed` first and then the per-property signal, matching
  section 3.4.3.
- **Client frame position.** The player engine queues `HostEvent` values with
  `Engine::push_input`; the client frame dispatches the queue as one batch at
  row 10 of `docs/spec/frame-pipeline.md`, immediately after replication send,
  then delivers the ordered signals and drains deferred work. The phase also
  resets the per-frame `GetMouseDelta` accumulator before the batch, so the
  value covers the current frame's batches and returns to zero on a frame with
  no input. A server engine installs no provider and the phase is a no-op.
- **GUI sink input.** The player input runtime rebuilds `GuiScene` and its
  layout from the DOM for each batch and hands the resulting
  `PlayerGuiHitTest` to `rbx-input`. `rbx-input` already converts pointer
  coordinates to GUI space, so the layout viewport uses zero insets; the
  configured `GuiService` inset is applied only by the input service. The
  scene mapper reads stored enum values only, so the player input runtime
  patches a target whose instance never assigned `InputSink` with the
  reflection class default; a plain `GuiButton` therefore sinks as
  `Activate` without a fixture assigning the property.
- **Query mirror.** Scripts running inside a `ContextActionService` handler
  execute while the service is mutably borrowed by the dispatch traversal. The
  player runtime answers their `UserInputService` queries from a mirror
  refreshed after the batch, so such a handler observes the state from before
  its own event; signal handlers run after the batch and see the current
  state. This corner is unobservable in the vectors and is recorded as the
  canonical implementation choice.
- **CAS binding from handlers.** `BindAction`, `BindActionAtPriority`,
  `BindActionToInputTypes`, `UnbindAction` and `UnbindAllActions` made inside a
  handler are queued; the script bridge applies them after the dispatch
  traversal and before the next event, as section 3.13.7 requires. A queued
  mutation that triggers a synthetic `Cancel` may enqueue further mutations;
  the loop applies them in order.
- **Luau handler returns.** The bridge invokes a CAS handler through a wrapped
  Lua thread. A normal return of `Enum.ContextActionResult.Pass` continues the
  traversal; `Sink`, any other value, `nil`, an error and a yield all sink the
  input. A yielded handler thread continues under the normal scheduler, but
  its eventual return does not change the already-recorded sink.
- **Synchronous GUI signals.** `rbx-input` exposes `GuiLayerObserver`; the
  service calls it for every pointer hit test and every `GuiDelivery` from
  inside `dispatch_batch`. The player installs one observer and installs a
  `GuiSignalSink` on the provider for the duration of the dispatch. The
  observer translates each delivery immediately and fires its class signals
  through the sink, so section 3.6.4's per-event order holds: GUI handler,
  then `ContextActionService`, then `UserInputService`. A handler that changes
  a GUI object or binds an action affects later events only; service
  mutations made from a handler are queued by the existing rule.
  `PlayerGuiHitTest` still records the deliveries, and any that arrive outside
  the dispatch (for example a queued focus pair applied after the batch) are
  translated by the player after the input row. Signals still fire in the
  relative order section 3.10.4 gives for button activation.
- **Sink plumbing.** `rbx_script::InputProvider::set_gui_signal_sink` is the
  additive bridge (`gui_api::GuiSignalSink`); the client input row installs
  the host sink before `dispatch_frame` and clears it afterwards. The sink
  fires signals with the normal named-event path and flushes the DOM
  occurrences caused by the same action; deferred handlers still wait for the
  frame's deferred drain, and a handler error is reported without aborting
  the input dispatch.
- **Hover.** A mouse hit test updates the hover set for every batch, including
  a hit test with an empty list. The first object in each set difference gets
  `MouseEnter` and the last gets `MouseLeave` at the current GUI-space
  pointer, which is what makes leaving all GUI objects observable when no
  `InputChanged` fan-out exists. `MouseMoved` follows the movement fan-out
  for each hit object.
- **Button visuals.** `GuiState` is written as `Press` before the button
  signal pair, then `Hover` or `Idle` on release (and `NonInteractable` when
  `Interactable` is false). With `AutoButtonColor` on, the press stores the
  current `BackgroundColor3` and renders it at 70% brightness; the release
  restores the stored colour.
- **Text box editing.** Click focus, `CaptureFocus` and `ReleaseFocus` update
  `HasFocus`, `Text`, `CursorPosition` and `SelectionStart` before the
  corresponding signal runs. The keyboard edit path maps physical key codes to
  US-layout characters with Shift, inserts `\n` for Return in a multi-line box,
  implements Backspace/Delete/Left/Right/Home/End, and clamps the caret to
  UTF-8 byte offsets. `ClearTextOnFocus`, `TextEditable`, `MultiLine` and the
  placeholder rendering follow `docs/spec/gui-layout.md` section 7.7.
  A `CaptureFocus`/`ReleaseFocus` call reports its focus pair synchronously;
  the queued delivery from the same input service is suppressed so the pair
  fires once. `IsFocused` reads the input service's focused identity.
- **ScrollingFrame input.** A wheel notch over a scrollable frame moves
  `CanvasPosition` by 48 logical pixels on the Y axis, clamped to
  `AbsoluteCanvasSize - AbsoluteWindowSize`; the same clamp is computed from a
  fresh `GuiScene` layout when no window host has synced the absolute values.
  `AbsoluteCanvasSize` and `AbsoluteWindowSize` are written for observability.
  A primary mouse or touch drag over a scrollable frame scrolls by the
  negative pointer delta on the frame's enabled axes. The front-most
  scrollable frame in the hit list consumes each notch; nested frames behind
  it do not.
- **Button wheel signals.** A wheel over any hit object fires
  `MouseWheelForward`/`MouseWheelBackward` with the current GUI-space pointer
  before the scroll applies.
- **GuiService selection.** `GuiService.SelectedObject` is host-owned state,
  not a stored instance property: it accepts a `GuiObject` or `nil`, returns
  the object, and fires `SelectionLost` on the previous object before
  `SelectionGained` on the new one. Script writes use
  `GuiNavigationDirection.None`; gamepad navigation moves use the movement
  direction, and a cleared or automatic selection uses `None`. Script writes
  notify the input runtime through `GuiInteraction::set_selected_object` so
  the navigator starts from the new object. `GuiService.AutoSelectGuiEnabled`
  and `GuiService.GuiNavigationEnabled` are read from the service each batch.
- **Selection outline.** `GuiScene::draw_list_with_selection` appends one
  simple `DrawCommand::Stroke` band for the selected object, clipped to its
  layer; `Engine::selected_gui_object` exposes the referent to the overlay.
  See `docs/spec/gui-layout.md` section 13.18.
- **Core UI bindings.** The core UI modules are ordinary `LocalScript`s under
  the protected `CoreGui` service. `crates/rbx-script` marks their referents
  when the host installs them. When a marked script calls
  `ContextActionService:BindActionAtPriority`, the script host calls
  `rbx_input::ContextActionService::bind_core_action`, which installs the
  binding at the reserved `i32::MAX` priority regardless of the number the
  script passed. Core bindings take part in the ordinary traversal, are omitted
  from `GetBoundActionInfo`/`GetAllBoundActionInfo` and their stack ordering,
  survive `UnbindAction`/`UnbindAllActions`, and cannot be created by a place
  script. A core script removes its own binding through
  `ContextActionService:UnbindCoreAction`, the counterpart of
  `BindCoreAction`; place scripts cannot call it. Place-script priorities are
  clamped to `ContextActionPriority.High` (3000), so a core binding always
  runs first on a shared input. The player input runtime's built-in tester lays the GUI out
  with the top-left inset stored by `Engine::set_gui_inset` and gives
  `PlayerGuiHitTest` the same inset; a core layer that sets `IgnoreGuiInset`
  therefore hit-tests in window coordinates. `docs/spec/coregui.md` is
  canonical for the core surface itself.
