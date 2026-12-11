# Frame pipeline and task scheduler

Behavioural specification for the per-frame order of engine work. This document
describes only what scripts and tooling can observe. It contains no engine code,
no decompiled material and no implementation detail from the proprietary engine.

## 1. Scope

This spec covers:

- the scheduler frame as seen by tasks and signals, for a client and for a
  server;
- the order of `RunService.PreRender`, `RenderStepped`, `PreAnimation`,
  `PreSimulation`, `Stepped`, `PostSimulation`, `Heartbeat` and
  `BindToRenderStep` callbacks within a frame;
- the resumption points at which the deferred-event queue and waiting threads
  run, including `task.wait`, `task.delay`, `task.defer`, `task.spawn` and the
  legacy `wait`/`spawn`/`delay` functions;
- physics stepping: fixed versus adaptive timestepping, the 240 Hz base
  timestep, per-frame substep limits, and the delta values reported to events;
- the points at which replication is received and sent;
- the differences between a client frame and a server frame;
- the frame-rate cap and how it relates to event frequency and physics.

Out of scope:

- rendering internals: draw submission, interpolation, GPU work and the
  contents of the render phase;
- physics solver mathematics, collision detection, sleeping and network
  ownership, except where they change the step schedule;
- client prediction, rollback and resimulation under the server-authority model
  (`RunService.Rollback` and `RunService.Misprediction` only mark their place in
  the frame in this document);
- the replication wire format and transport policy, except for the scheduler
  points at which received data is applied and outbound data is flushed;
- input device semantics and the contents of input events;
- `BindToClose` teardown ordering beyond its position as a final resumption
  point;
- Studio-only pause/step behaviour, except where it clarifies which events
  belong to the simulation phase;
- `BindToAnimation`, `BindToSimulation` and the `Workspace.UseFixedSimulation`
  rollout, beyond the scheduling notes in section 3.7.

## 2. Sources

The specification was written from public documentation and public observations.
No decompiled or disassembled output was used. Where a source describes the
original engine's internals, only the observable ordering was taken from it.

### 2.1 Documentation

Snapshot for every `creator-docs` source: commit
`8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10), the same snapshot used
by the other specs in this directory.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, *Task scheduler*: <https://create.roblox.com/docs/performance-optimization/microprofiler/task-scheduler> | Scheduler phase order, the priority diagram, and the footnote about `Heartbeat` script execution |
| S2 | Roblox Creator Hub, `RunService` class reference: <https://create.roblox.com/docs/reference/engine/classes/RunService> | Event meanings and arguments, `BindToRenderStep` priority and client-only rule, `UnbindFromRenderStep`, `Heartbeat`, `PostSimulation`, `PreRender`, `PreAnimation`, `PreSimulation`, `RenderStepped`, `Stepped` |
| S3 | Roblox Creator Hub, *Deferred engine events*: <https://create.roblox.com/docs/scripting/events/deferred> | `SignalBehavior`, the resumption-point list, FIFO queue, disconnect rules, re-entrancy depth |
| S4 | Roblox Creator Hub, `task` library: <https://create.roblox.com/docs/reference/engine/libraries/task> | `task.wait`, `task.delay`, `task.defer`, `task.spawn`, `task.cancel` |
| S5 | Roblox Creator Hub, `RobloxGlobals` reference: <https://create.roblox.com/docs/reference/engine/globals/RobloxGlobals> | Legacy `wait`, `spawn` and `delay`, including the 29 ms minimum |
| S6 | Roblox Creator Hub, *Adaptive timestepping*: <https://create.roblox.com/docs/physics/adaptive-timestepping> | 240 Hz base rate, 60/120/240 Hz solver islands, fixed-mode guidance |
| S7 | Roblox Creator Hub, *Improve performance*: <https://create.roblox.com/docs/performance-optimization/improve> | Adaptive stepping as the default and the four-worldsteps-per-frame description of fixed mode |
| S8 | Roblox Creator Hub, *Identify performance issues*: <https://create.roblox.com/docs/performance-optimization/identify> | Server heartbeat capped at 60 FPS; default client cap of 60 FPS; 240 FPS cap available on Windows; servers do not render |
| S9 | Roblox Creator Hub, `Workspace` class reference: <https://create.roblox.com/docs/reference/engine/classes/Workspace> | `PhysicsSteppingMethod`, `UseFixedSimulation`, `GetRealPhysicsFPS`, `GetPhysicsThrottling` |
| S10 | Roblox Creator Hub, `PhysicsSteppingMethod` enum: <https://create.roblox.com/docs/reference/engine/enums/PhysicsSteppingMethod> | Enum values; `Default` currently resolves to `Adaptive`; `Fixed` is 240 Hz |
| S11 | Roblox Creator Hub, `EnviromentalPhysicsThrottle` enum: <https://create.roblox.com/docs/reference/engine/enums/EnviromentalPhysicsThrottle> | Environmental skip fractions, including the groups-of-four rule in adaptive mode |
| S12 | Roblox Creator Hub, `RenderPriority` enum: <https://create.roblox.com/docs/reference/engine/enums/RenderPriority> | `First = 0`, `Input = 100`, `Camera = 200`, `Character = 300`, `Last = 2000` |
| S13 | Roblox Creator Hub, *Studio testing modes*: <https://create.roblox.com/docs/studio/testing-modes> | Confirms that `PreAnimation`, `PreSimulation`, `PostSimulation` and `Stepped` belong to the simulation phase, while `PreRender`, `RenderStepped` and `Heartbeat` keep firing independently of a paused simulation |
| S14 | Roblox Creator Hub, *Client-server model*: <https://create.roblox.com/docs/projects/client-server> | Replication logic exists on both sides of the boundary |

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4cb17f21dbb5156b97916f0dba420c6fca705927`, client version `0.749.0.7491426` | Exact event signatures and argument names, hidden `UserGameSettings.FramerateCap`, and `RenderPriority`/`StepFrequency` values |
| T2 | `MaximumADHD/Roblox-Client-Tracker`, `FVariables.txt`, same commit | Corroborates that scheduler target rate and physics step limit are engine settings (`DFIntTaskSchedulerTargetFps`, `DFIntPhysicsStepLimitMaxFPS`, `FFlagGameBasicSettingsFramerateCap5`). Their values are not public and are not part of this contract |

Only the allowed tracker files were consulted. No tracker assets, scripts or
other directories were used.

### 2.3 Public observations

These are used only where the reference documentation is silent, ambiguous or
known to have been wrong. They are not treated as guarantees.

| Key | Observation |
|:---:|:------------|
| C1 | Roblox staff reply, *`DeltaTime` is extremely inaccurate / unreliable at lower framerates*, 2025-09-09: `PreSimulation.deltaTimeSim` is the time the frame advances simulation (not the wall-clock frame delta); fixed mode uses 1/240 s steps; a single frame is capped at 16 physics steps; `PreRender.deltaTime` is the wall-clock inter-frame time. <https://devforum.roblox.com/t/deltatime-is-extremely-inaccurate-unreliable-at-lower-framerates/3311797> |
| C2 | Measured event order at 60 FPS, 2024-03-10: render-step bindings in ascending priority, then `RenderStepped`, then `PreRender`; `Stepped` immediately before `PreSimulation`; at that time `Heartbeat` still ran before `PostSimulation` (the engine bug tracked in C3). <https://devforum.roblox.com/t/what-comes-after-what-runservice-events/2871496> |
| C3 | Microprofiler measurements and a staff reply, 2025-03-28 to 2025-05-08: the engine fired `Heartbeat` before `PostSimulation`; a fix restored the documented order (`PostSimulation` before `Heartbeat`). <https://devforum.roblox.com/t/the-documentation-about-the-ordering-of-runservice-events-is-incorrect/3579327> |
| C4 | Roblox staff summary, 2024-10-04: high-level event order is `PreRender`/`RenderStepped`, `PreAnimation`, `PreSimulation`/`Stepped`, `PostSimulation`, `Heartbeat`; the new names are not all one-to-one replacements. <https://devforum.roblox.com/t/heartbeat-and-postsimulation-have-the-same-exact-description/3174953> |
| C5 | Deferred-event beta announcement, 2021-05-20: the deferred queue is drained until empty at an invocation point; handlers triggered by handlers are appended and run in the same point; re-entrancy is limited to depth 10. <https://devforum.roblox.com/t/beta-deferred-lua-event-handling/1240569> |
| C6 | Deferred-mode timing report, 2025-11-04: `task.wait`/`PostSimulation`/`Heartbeat` resumption order is subtle; under some conditions a `task.wait` thread resumed between `PreSimulation` and `PostSimulation`, and deferred `PostSimulation` and `Heartbeat` handlers ran together after both signals. Captured as open questions. <https://devforum.roblox.com/t/postsimulation-and-heartbeat/4046296> |
| C7 | Server has no render step: `RenderStepped` does not fire and `BindToRenderStep` is not usable on the server, 2018-2019. <https://devforum.roblox.com/t/bindtorenderstep-doesnt-work-on-a-server-side-script-during-online-game-play/182636>, <https://devforum.roblox.com/t/runservicebindtorenderstep-only-working-on-run/290798> |

Where this document says **Decision**, the sources do not define the behaviour,
or define it only as unspecified/implementation-defined. The decision is the
canonical rustblox behaviour; the alternative observed in the original engine,
if any, is recorded under section 5.

## 3. Behaviour

### 3.1 Terms and the ordering model

- **Scheduler frame**: one iteration of the engine's task loop. A client frame
  is one achieved rendered frame; a server frame is one server tick. Both run
  the same phase structure with the render and input phases removed on the
  server.
- **Frame boundary**: this document numbers a client frame from the end of the
  previous frame's asynchronous render, i.e. the frame starts at replication
  receive. A server frame starts at replication receive too. The sequence is a
  closed cycle; rotating the starting point does not change the relative order.
  The documentation summaries often start at the render phase, which is the
  same cycle rotated.
- **`frameDelta`**: wall-clock time between the starts of two consecutive
  scheduler frames, in seconds. It is what `Heartbeat`, `PreRender`,
  `RenderStepped` and the `BindToRenderStep` callback receive. It is not
  clamped to the frame-rate cap, so a late frame reports its full lateness.
- **`simDelta`**: the amount of simulation time the frame advances, in seconds.
  In fixed stepping this is `worldsteps * (1/240)`, where `worldsteps` is an
  integer in `0..=16`; in adaptive stepping the frame still advances world time
  in 1/240 s units, while individual solver islands advance at 1/240, 1/120 or
  1/60 s. `simDelta` is what `PreAnimation`, `PreSimulation`, `PostSimulation`
  and the `deltaTime` argument of `Stepped` receive. It is quantised to 1/240 s
  and is independent of `frameDelta`.
- **Worldstep**: one advance of the physics world by the base timestep,
  1/240 s. A scheduler frame performs zero or more worldsteps. The word "step"
  alone is avoided below because the legacy `Stepped` event and the term
  "frame" have historically both been called a step.
- **Signal dispatch**: emitting a signal and running its connections. With
  `Immediate` signal behaviour this completes inside the emitting operation.
  With `Deferred` behaviour the engine enqueues invocations and runs them at a
  resumption point.
- **Resumption point**: a scheduler phase at which queued Luau work is run: the
  deferred-event queue, `task.defer` threads, due `task.wait`/`task.delay`
  threads, and legacy waiting threads. The complete list and its order are in
  section 3.4.

The order of the current and legacy signals is part of the contract:

- within the simulation pre-phase, `Stepped` is dispatched before
  `PreSimulation`;
- within the render phase, `RenderStepped` is dispatched before `PreRender`;
- after the physics phase, `PostSimulation` is dispatched before the waiting
  threads, and `Heartbeat` after them.

`Heartbeat` is not an alias of `PostSimulation`. Both exist, both fire each
frame, and they carry different deltas. [S2][C3][C4]

### 3.2 Event and callback catalogue

| Event or callback | Arguments | Client | Server | Position in the frame | Status |
|:------------------|:----------|:------:|:------:|:----------------------|:-------|
| `RunService.PreAnimation` | `deltaTimeSim: number` | yes | yes (Decision) | first phase of the simulation group, after replication receive | Current |
| `RunService.Stepped` | `time: number`, `deltaTime: number` | yes | yes | immediately before `PreSimulation` | Deprecated; superseded by `PreSimulation` |
| `RunService.PreSimulation` | `deltaTimeSim: number` | yes | yes | after animation/Humanoid updates, before physics | Current |
| `RunService.PostSimulation` | `deltaTimeSim: number` | yes | yes | immediately after physics | Current |
| `RunService.Heartbeat` | `deltaTime: number` | yes | yes | after waiting threads, before replication send | Legacy but still supported; not a 1:1 replacement |
| `RunService.RenderStepped` | `deltaTime: number` | yes | no | immediately before `PreRender` | Deprecated; superseded by `PreRender` |
| `RunService.PreRender` | `deltaTimeRender: number` | yes | no | last signal before the frame is rendered | Current; client-only |
| `RunService:BindToRenderStep` | callback receives `deltaTime: number` | yes | no | render phase, ordered by priority | Current; client-only method |
| `RunService:BindToClose` | callback | yes | yes | shutdown, after the last frame | Outside the frame cycle |

Argument names and types above match the API dump [T1] and the reference
descriptions [S2]. `Stepped`'s first argument is the scheduler's elapsed
simulation time as a `double`; its second argument is `simDelta` (Decision, see
section 5).

The pairs are not aliases that suppress one another. Connecting to both
`Stepped` and `PreSimulation`, or to both `RenderStepped` and `PreRender`, runs
both callbacks, with the legacy one first. Likewise, `Heartbeat` and
`PostSimulation` are both dispatched on every frame; `Heartbeat` is not a
synonym for `PostSimulation`. [S2][C3][C4]

`PreRender` can only be used from client code: a `LocalScript`, a `ModuleScript`
required by one, or a `Script` with `RunContext.Client`. `BindToRenderStep` can
only be called from client code. On the server those render-phase signals never
fire; calling `BindToRenderStep` on the server raises a script error.
[S2][C7]

**Decision:** `PreAnimation` runs on the server as well as the client. It is a
simulation-phase event, not a render event; Studio's pause control treats it
together with `PreSimulation`, `PostSimulation` and `Stepped`. [S13] The public
reference does not state server availability explicitly, so this is also listed
as an open question.

### 3.3 Signal behaviour and the deferred queue

`Workspace.SignalBehavior` selects how engine signals reach Luau: [S3]

| Value | Behaviour |
|:------|:----------|
| `Immediate` | Connections run synchronously, in connection order, inside the operation that emits the signal. |
| `Deferred` | The invocation is appended to a FIFO queue and runs at the next resumption point. |
| `Default` | Currently equivalent to `Immediate`. Template places are set to `Deferred` explicitly. |

The canonical rules for deferred work are:

- The queue is FIFO. An event fired by a queue handler is appended to the back
  of the same queue and runs later in the same resumption point, not in a later
  frame. The queue is drained until it is empty. [S3][C5]
- A deferred handler observes the state after the triggering operation. For
  example, a deferred `Destroying` handler sees the instance already detached.
  [S3]
- `Disconnect()` removes invocations that are still pending. `Destroy()`
  disconnects the signal immediately but does not cancel invocations that were
  already queued; those still run. [S3]
- Re-entrancy is limited to depth 10. A chain that exceeds the limit raises the
  engine's re-entrancy error and does not run the excess invocation. Tests must
  assert failure, not message text. [S3][C5]
- **Decision:** deferred handlers see the signal arguments captured at emission
  time, not values recomputed when the handler finally runs.

**Decision:** a legacy signal shares the resumption point of the signal that
superseded it. Handlers queued by `Stepped` are drained at the `PreSimulation`
point; handlers queued by `RenderStepped` are drained at the `PreRender` point.
Within a point, the synchronous dispatch of the legacy signal, the synchronous
dispatch of the modern signal, and then the FIFO drain happen in that order.
This keeps one drain per phase and matches the measured back-to-back dispatch of
each pair [C2].

**Decision:** replication receive is not itself a Luau resumption point. Data
and remote-event arrivals are applied during receive, but handlers queued by
`Deferred` signals do not run until the following `PreAnimation` point. The
scheduler diagram has no "run scripts" box after replication receive, unlike the
simulation and render phases. [S1]

### 3.4 Resumption points and waiting threads

The resumption points of one frame, in the order in which the engine reaches
them, are the following. The list is circular because the frame is circular.

1. **`PreAnimation`**: after its synchronous dispatch.
2. **`PreSimulation`**: after `Stepped` and `PreSimulation` dispatch.
3. **`PostSimulation`**: after its synchronous dispatch.
4. **Waiting threads**: after the queue drain, resume `task.wait` and
   `task.delay` threads whose delay has expired. This phase is the "resume
   delayed threads" box that precedes `Heartbeat`. [S1][S4]
5. **`Heartbeat`**: after its synchronous dispatch.
6. **Input processing** (client only): once per input batch to be processed.
7. **`PreRender`**: after `RenderStepped` and `PreRender` dispatch.
8. **Legacy waiting scripts** (client only): legacy `wait`, `spawn` and `delay`
   threads. This point follows the render events in the current documentation
   list. [S3]
9. **`BindToClose`** (shutdown only): after all other work.

**Decision:** on a server, which has no render event, the legacy waiting point
is placed immediately after the task waiting-thread point and before
`Heartbeat`. The legacy waiters are resumed first within that combined point.

The thread functions behave as follows:

| Function | Scheduling |
|:---------|:-----------|
| `task.spawn(f, ...)` | Resumes the new thread immediately and synchronously at the call site. It is not queued and does not wait for a resumption point. [S4] |
| `task.defer(f, ...)` | Appends the thread to the current resumption point's queue. It runs after work already queued at that point, in the same frame. [S4] |
| `task.wait(seconds)` | Yields until `seconds` have elapsed, then resumes at the next **waiting threads** phase. The return value is the actual elapsed time. With no argument or `0`, it uses the very next waiting-threads phase: if it was called before that phase in the current frame it resumes later in the same frame, otherwise in the next frame. This is the same frame in which `Heartbeat:Wait()` resumes. [S4] |
| `task.delay(seconds, f, ...)` | Starts a thread at the first waiting-threads phase after `seconds` have elapsed. A zero duration therefore uses the next waiting-threads phase, in the same frame when that phase has not yet passed. [S4] |
| `task.cancel(thread)` | Prevents a not-yet-resumed thread from running. Cancelling a running or currently-resuming thread fails. [S4] |
| `wait(seconds)` | Legacy; minimum wait is 29 ms (default 0.03 s) and may be longer under load. Resumes at the legacy waiting-script point. Returns elapsed time and engine run time. [S5] |
| `spawn(f)` | Legacy; the thread starts at the next legacy waiting-script point, with the same minimum delay. [S5] |
| `delay(seconds, f)` | Legacy; the thread starts at the first legacy waiting-script point after the delay, with the same minimum. [S5] |

**Decision:** `task.wait` and `task.delay` resume in the waiting-threads phase,
which is immediately before the `Heartbeat` signal of that frame. A
`Heartbeat:Wait()` connection is therefore woken after any `task.wait` thread
that is due in the same frame. The documentation describes `task.wait(0)` as
equivalent to `Heartbeat:Wait()` for *which frame* it resumes in, not for the
ordering within that frame. [S1][S4]

**Decision:** `task.defer` and deferred signal invocations share one FIFO
resumption queue. The queue is ordered by the time each item was appended, so a
`task.defer` called from a deferred signal handler can run before a signal
invocation that was queued later in the same drain. `task.spawn` bypasses the
queue entirely.

### 3.5 Ordered timeline of one client frame

The table starts at replication receive, immediately after the previous frame's
asynchronous render. Each row is reached only after the previous row's deferred
drain has finished (if that row has one). Signals listed on one row are
dispatched in the order shown.

| # | Phase | Signals and callbacks, in dispatch order | Deferred queue and waiting threads | Notes |
|:-:|:------|:------------------------------------------|:-----------------------------------|:------|
| 0 | Previous frame ends | none | none | The previous frame's row 13 (asynchronous render) has been issued and may still be completing. This is the arbitrary frame boundary. |
| 1 | Replication receive | Inbound data and remote-event signals | Only enqueue; no drain | Received property changes are applied before any simulation work. Deferred handlers wait for the `PreAnimation` point. |
| 2 | `PreAnimation` | `PreAnimation(simDelta)` | Drain after dispatch | Begin the simulation group. Animation and Humanoid work uses `simDelta`. |
| 3 | Animation and Humanoid | none | none | Animators, Humanoid state and joint targets advance. |
| 4 | Pre-simulation | `Stepped(stepTime, simDelta)` then `PreSimulation(simDelta)` | Drain after `PreSimulation` dispatch | Last Luau point before physics; velocity and force changes here affect this frame's worldsteps. |
| 5 | Physics | `Touched` / `TouchEnded` after the worldsteps (see physics.md §5.17) | Drain after touch dispatch | Zero to sixteen worldsteps of 1/240 s (fixed mode); adaptive islands step at their own rate. `simDelta` counts the base worldsteps. Contact transitions accumulated over the worldsteps are dispatched once, before `PostSimulation`. |
| 6 | `PostSimulation` | `PostSimulation(simDelta)` | Drain after dispatch | Read the simulation result. |
| 7 | Waiting threads | none | Drain; resume due `task.wait`/`task.delay` threads | "Resume delayed threads". `Heartbeat:Wait()` is still blocked. |
| 8 | `Heartbeat` | `Heartbeat(frameDelta)` | Drain after dispatch | Most scripts run here. The frame's simulation work is complete. |
| 9 | Replication send | Outbound data and remote-event dispatch to the transport | none | Flushed after `Heartbeat` handlers and their drain. |
| 10 | Input processing | Input signals, once per input batch | Drain after each batch | Client only. Input may produce zero, one or many batches in a frame. |
| 11 | Render step | `BindToRenderStep` callbacks ascending by priority, then `RenderStepped(frameDelta)`, then `PreRender(frameDelta)` | Drain after `PreRender` dispatch | Client only. All rendering waits for these callbacks. |
| 12 | Legacy waiting scripts | none | Drain; resume due legacy `wait`/`spawn`/`delay` threads | Client only. Follows the render events. |
| 13 | Asynchronous render | none | none | Client only. The scheduler may continue into the next frame while the render completes. |

Notes on the table:

- Row 10 is the input phase. The deferred documentation lists input first in
  its circular resumption-point list; in a linearised frame it sits after
  replication send and before the render step. [S1][S3]
- `BindToRenderStep` callbacks are ordered by ascending integer priority. The
  documented control-script priorities are input at 100 and camera at 200;
  `Enum.RenderPriority` supplies `First = 0`, `Input = 100`, `Camera = 200`,
  `Character = 300` and `Last = 2000`. Equal priorities have no specified
  order; tests must not rely on one. The priority argument is an integer:
  passing the enum item itself instead of its `.Value` does not bind the
  callback. [S2][S12]
- All registered render-step bindings run before `RenderStepped` and
  `PreRender`, regardless of their numeric priority (Decision; see section 5).
  The measured order at 60 FPS was `First`, `Input`, `Camera`, `Character`,
  `Last`, `RenderStepped`, `PreRender`. [C2]
- `PreAnimation` appears before the render phase in wall-clock time within this
  table's numbering, but the reference prose says it runs "after rendering".
  Both statements describe the same closed cycle: it is after the previous
  frame's render and before this frame's physics. [S2]
- A client frame with no rendering (for example a host running the scheduler
  without a display) still runs rows 1 to 9 and omits rows 10 to 13.
- The audio mixer is advanced once per frame with the frame's wall-clock
  `frameDelta`, after the physics work in row 5 and before the
  `PostSimulation` dispatch in row 6. It keeps its own monotonic clock and is
  not limited by the physics 16-step cap, so `simDelta` does not move it.
  Audio is not a Luau signal and adds no row of its own; see `audio.md`
  §12.1.
- Row 5 also contains the `Explosion` blast phase. It runs after the frame's
  worldsteps and write-back and before the `Touched`/`TouchEnded` dispatch, on
  both peers (`effects.md` §3.1, §3.10). `Hit` emissions raised by it are
  dispatched before the touch transitions.
- Row 13 contains the client visual effects phase immediately before the
  immutable render snapshot is built. It runs after the `PreRender` dispatch
  and its deferred drain, uses `frameDelta`, and runs no scripts; this is the
  cross-reference from `effects.md` §3.1. A client host without a renderer,
  and a server, run no visual effects phase.

### 3.6 Ordered timeline of one server frame

The server runs the simulation group of the client frame and omits the input and
render groups. Its tick target is 60 Hz. [S8][S13]

| # | Phase | Signals and callbacks, in dispatch order | Deferred queue and waiting threads | Notes |
|:-:|:------|:------------------------------------------|:-----------------------------------|:------|
| 0 | Previous frame ends | none | none | The server tick boundary. |
| 1 | Replication receive | Inbound data and remote-event signals from clients | Only enqueue | Applied before simulation. |
| 2 | `PreAnimation` | `PreAnimation(simDelta)` | Drain after dispatch | Decision: fires on the server. |
| 3 | Animation and Humanoid | none | none | Server-side Animators and Humanoid state advance. |
| 4 | Pre-simulation | `Stepped(stepTime, simDelta)` then `PreSimulation(simDelta)` | Drain after `PreSimulation` dispatch | Last Luau point before physics. |
| 5 | Physics | `Touched` / `TouchEnded` after the worldsteps (see physics.md §5.17) | Drain after touch dispatch | Zero to sixteen worldsteps of 1/240 s; server-owned assemblies simulate here. Contact transitions are dispatched once, before `PostSimulation`. |
| 6 | `PostSimulation` | `PostSimulation(simDelta)` | Drain after dispatch | Read simulation results. |
| 7 | Waiting threads | none | Drain; resume due task and legacy waiters, legacy first | Combined point; see the decision in section 3.4. |
| 8 | `Heartbeat` | `Heartbeat(frameDelta)` | Drain after dispatch | End of the server simulation work. |
| 9 | Replication send | Outbound data and remote-event dispatch to clients | none | Flushed after `Heartbeat` handlers and their drain. |
| 10 | Idle | none | none | Wait for the next 60 Hz tick. The server never renders. |

The server never dispatches `PreRender`, `RenderStepped` or
`BindToRenderStep`; it has no input phase and no asynchronous render. It does
have both replication phases, because replication logic exists on both sides of
the boundary. [S2][S8][S14][C7]

The server's row 5 includes the authoritative `Explosion` blast phase after
the worldsteps and before touch dispatch, but no visual effects phase: it
stores effect properties, applies blast physics and replication, and never
creates particles, beams, trails, legacy or burst geometry (`effects.md`
§3.1).

The server advances the audio mixer in the same place as the client: after the
physics worldsteps in row 5 and before the `PostSimulation` dispatch in row 6,
using `frameDelta`. Playback and graph state still advance on the server even
though no samples reach hardware. See `audio.md` §12.1.

### 3.7 Physics stepping and delta reporting

#### 3.7.1 Stepping methods

`Workspace.PhysicsSteppingMethod` selects the solver schedule. It is not
scriptable; it is set in Studio and serialized with the place. [S9]

| Value | Behaviour |
|:------|:----------|
| `Default` (0) | Currently resolves to `Adaptive`. |
| `Fixed` (1) | Every simulated assembly advances in 1/240 s worldsteps. |
| `Adaptive` (2) | Each assembly is assigned to a 240 Hz, 120 Hz or 60 Hz solver island. |

The base worldstep is always 1/240 s. An adaptive island uses a multiplier of
one, two or four base steps:

| Island rate | Timestep | Multiplier | Steps per 60 Hz frame |
|:------------|:---------|:-----------|:----------------------|
| 240 Hz | 1/240 s | 1 | 4 |
| 120 Hz | 1/120 s | 2 | 2 |
| 60 Hz | 1/60 s | 4 | 1 |

**Decision:** when a `Default` place is loaded, rustblox uses `Adaptive`, matching
the current enum documentation and the performance guide. The adaptive
timestepping article still says "by default ... 240 Hz", which appears to
predate the default switch; this conflict is listed in section 5.

**Decision:** when assemblies of different island rates become connected by a
constraint or a collision, the combined mechanism uses the highest rate involved
(240 Hz), as the reference states for the connection case. [S9]

#### 3.7.2 Worldsteps per frame

A frame accumulates `frameDelta` of simulation time and runs worldsteps of
1/240 s. The frame's `simDelta` is the number of worldsteps actually scheduled
multiplied by 1/240 s, not `frameDelta`.

**Decision:** a frame runs at most 16 worldsteps, independent of `frameDelta`.
Any accumulated time left after the sixteenth step is discarded, not carried
into the next frame; this models the observed "abandon real time at very low
frame rates" behaviour. The cap is a per-frame step-count limit, not a
per-second rate. [C1]

The resulting values for fixed mode are:

| Achieved frame rate | Wall time per frame | Worldsteps wanted | Worldsteps run | `simDelta` |
|--------------------:|--------------------:|------------------:|---------------:|-----------:|
| 240 Hz | 1/240 s | 1 | 1 | 1/240 s |
| 120 Hz | 1/120 s | 2 | 2 | 1/120 s |
| 60 Hz | 1/60 s | 4 | 4 | 1/60 s |
| 30 Hz | 1/30 s | 8 | 8 | 1/30 s |
| 12 Hz | 1/12 s | 20 | 16 | 1/15 s |
| 5 Hz | 1/5 s | 48 | 16 | 1/15 s |

The 30 Hz row is the staff-described case of eight 1/240 s steps in one frame;
the 5 Hz row is the staff-described 16-step cap where `simDelta` is much smaller
than the wall-clock interval. [C1]

The same accounting applies to adaptive mode at the worldstep level: `simDelta`
is the number of base worldsteps scheduled by the frame, and an island that is
not due on a particular worldstep simply does not advance on it. The per-island
multiplier changes when the island advances, not the reported frame total.
(Decision; the public sources do not give a formula for adaptive `simDelta`.)

**Decision:** `PreSimulation` and `PostSimulation` fire once per scheduler frame
even when the frame runs zero worldsteps. `simDelta` may therefore be `0`. This
can happen on a frame shorter than 1/240 s, which the 240 FPS cap normally
prevents; it is still a valid value for hosts that drive the scheduler faster or
with jitter.

#### 3.7.3 Reported deltas

| Event | Argument value |
|:------|:---------------|
| `PreAnimation` | `simDelta` for the frame about to be simulated. |
| `PreSimulation` | `simDelta` for the frame about to be simulated. |
| `PostSimulation` | `simDelta` for the frame just simulated. |
| `Stepped` | `time` = scheduler simulation time at the start of the frame; `deltaTime` = `simDelta` (Decision). |
| `Heartbeat` | `frameDelta`, the wall-clock time since the previous frame. |
| `PreRender` | `frameDelta`, the wall-clock time since the previous render frame. |
| `RenderStepped` | `frameDelta`, the wall-clock time since the previous render frame. |
| `BindToRenderStep` callback | Time between the start of the previous render step and the start of the current one. |

The reference descriptions distinguish the simulation delta from the frame
delta: `PreSimulation` reports the time the frame will advance physics, while
`PreRender` reports the time elapsed since the previous frame. The staff reply in
C1 confirms that at low frame rates `PreSimulation.deltaTimeSim` can be smaller
than the wall-clock gap, while `PreRender.deltaTime` remains the wall-clock gap.
[S2][C1]

The reference says the simulation delta is reported "not accounting for physics
throttling". Environmental throttling deliberately skips whole steps (section
3.7.4); those skipped steps are not subtracted from `simDelta`. The 16-step
per-frame limit, by contrast, is reflected in `simDelta`. [S2][C1][S11]

#### 3.7.4 Throttling and diagnostics

`PhysicsSettings.PhysicsEnvironmentalThrottle` can skip simulation work when set
away from `Disabled`: half, a quarter, an eighth or a sixteenth of the steps run,
depending on the value. In adaptive mode the skip unit is a group of four base
steps. The default automatic mode chooses a level from the engine's load. [S11]

Observable diagnostics:

- `Workspace:GetRealPhysicsFPS()` returns the measured physics step rate.
- `Workspace:GetPhysicsThrottling()` returns the percentage of real time that
  physics is being throttled to.
- `Workspace.PhysicsSteppingMethod` reports the configured method, but cannot
  be written from ordinary scripts. [S9]

#### 3.7.5 Fixed simulation rollout

`Workspace.UseFixedSimulation` is a separate rollout that makes character
controller updates, joint transforms, `BindToAnimation` and `BindToSimulation`
run at a fixed frequency, and makes the legacy `time()` global return the fixed
stepped frame time. It is not scriptable and defaults to a rollout state. Its
detailed interaction with the 240 Hz solver is out of scope. The relevant
scheduling statement is that `BindToSimulation` callbacks are not per-frame
events: they run at their requested `StepFrequency` (60, 30, 15, 10, 5 or 1 Hz)
within the fixed simulation phase, independent of the render frame rate. [S9][T1]

### 3.8 Replication send and receive

Replication has two scheduler points:

- **Receive**, at the start of the frame, before `PreAnimation`. Inbound
  property updates are applied here; inbound remote events and data signals are
  dispatched here. [S1][S2]
- **Send**, after `Heartbeat` handlers and their drain. Outbound property
  changes, remote events and physics state are handed to the transport here.
  [S1][S2]

The engine may coalesce or delay outbound data; the scheduler only fixes the
point at which the network layer is offered the frame's changes. Received data
is applied at the next receive phase; the scheduler does not guarantee that a
change sent in frame N is received in frame N+1 or in any particular frame.
[S2][S14]

**Decision:** the send and receive phases exist on both client and server. The
published scheduler diagram is a client frame, but replication is bidirectional
and both sides need a receive point before simulation and a send point after it.
On the server, receive accepts client property changes and remote calls; send
distributes state to clients. [S14]

**Decision:** a handler for a remote event that arrives during receive runs
inline during receive under `Immediate`, and at the `PreAnimation` resumption
point under `Deferred`. Receive itself does not drain the deferred queue. This
matches the absence of a "run scripts" box after receive in the scheduler
diagram. [S1][S3]

Physics network ownership is out of scope. On a client, locally owned assemblies
still advance in the same row-5 physics phase; results for server-owned
assemblies arrive through replication receive. Under the server-authority
rollout, prediction and resimulation add `Rollback` and `Misprediction` events
around the affected simulation work; those are not part of the base pipeline
described here. [S2]

### 3.9 Client and server differences

| Aspect | Client | Server |
|:-------|:-------|:-------|
| Frame driver | Achieved rendered frame rate; display refresh and user frame-rate cap | Fixed 60 Hz timer target |
| `PreRender`, `RenderStepped`, `BindToRenderStep` | Yes | No; `BindToRenderStep` errors |
| Input processing | Yes, before the render step | No |
| Asynchronous render | Yes | No |
| `PreAnimation` | Yes | Yes (Decision) |
| `Stepped`, `PreSimulation`, `PostSimulation`, `Heartbeat` | Yes | Yes |
| Replication receive | From the server, at frame start | From clients, at frame start |
| Replication send | To the server, after `Heartbeat` | To clients, after `Heartbeat` |
| Physics | 240 Hz base; predicts locally owned assemblies | 240 Hz base; authoritative for server-owned assemblies |
| Frame-rate cap | Default 60 FPS, up to 240 FPS on Windows | Heartbeat capped at 60 FPS |
| Legacy waiting-script resumption | After the render events | Combined with the task waiting point, before `Heartbeat` (Decision) |

A server does not have a frame rate in the rendering sense; its heartbeat is the
number of simulation ticks per second, and the reference describes it as capped
at 60 FPS. A heavily loaded server can fall below 60. [S8]

### 3.10 Frame-rate cap

- The default client frame-rate cap is 60 FPS. On Windows the user can raise it
  to as much as 240 FPS. [S8]
- The server's heartbeat is capped at 60 FPS. It does not render frames. [S8]
- The cap limits the scheduler frame rate on the client. Because every
  RunService event fires once per scheduler frame, the cap also sets the
  maximum frequency of `PreRender`, `RenderStepped`, `PreAnimation`,
  `PreSimulation`, `PostSimulation` and `Heartbeat`: approximately 60 Hz at the
  default cap, up to approximately 240 Hz at the maximum.
- The cap does **not** change the physics base timestep. At a 60 FPS cap, fixed
  mode runs four 1/240 s worldsteps per frame; at 120 FPS, two; at 240 FPS, one.
  The physics rate remains 240 worldsteps per second while the client keeps up.
  [S6][C1]
- If the achieved frame rate is below the cap, `frameDelta` grows and the frame
  runs more worldsteps, up to the 16-step ceiling. Above the ceiling the
  simulation deliberately falls behind wall-clock time (section 3.7.2).
- The cap is not a script execution budget. A frame that takes longer than the
  cap interval lowers the achieved frame rate; subsequent frames report the
  larger `frameDelta`, and the sum of `frameDelta` over time still tracks wall
  time unless the process is paused.
- `UserGameSettings.FramerateCap` exists but is hidden, `RobloxScriptSecurity`
  and not replicated. It is not a portable script API. A host should expose its
  own setting and apply it to the scheduler; tests must not depend on the hidden
  property. [T1]
- `DFIntTaskSchedulerTargetFps` and `DFIntPhysicsStepLimitMaxFPS` exist as
  engine settings in the allowed variables file. Their values are not public
  and they are not part of the compatibility contract. [T2]

**Decision:** rustblox models the cap as a maximum scheduler frame rate in the
range 1-240 Hz with a default of 60 Hz on every platform. A host may impose a
lower platform cap. The Windows-only 240 FPS claim in the reference is treated
as the currently documented original-client limit, not as a reason to forbid
240 Hz on other platforms.

### 3.11 Pause, shutdown and edge conditions

- Calling `RunService:Pause()` stops simulation time from advancing but the task
  scheduler continues to run; render and heartbeat activity can continue in
  Studio while simulation events are paused. This is a Studio-facing behaviour
  and is otherwise out of scope. [S13]
- `DataModel:BindToClose` is a final resumption point after the last frame. Its
  callbacks run before the process exits and the deferred queue is drained
  there. [S3]
- If a script errors inside an event handler, the error is reported to the
  script context and the remaining connections for that signal invocation still
  run. A failed connection does not abort the frame. (Decision; standard signal
  dispatch semantics from the DOM spec.)
- A `BindToRenderStep` callback that yields is a render-step edge case. The
  public reference only says that rendering waits for render-step code, and
  does not say whether a yield delays the rest of the render callbacks or only
  the yielded thread. The behaviour is listed as an open question rather than
  fixed here.

## 4. Test vectors

The event-order vectors are deterministic: they record the observable sequence,
not clock values. The physics vector requires a harness that fixes the scheduler
frame delta; the original's Studio frame-rate cap provides the same control. All
vectors assume `SignalBehavior = Immediate` unless stated.

### V1. Client event order, immediate signals

Connects every frame event, starts recording after one `Heartbeat`, stops at the
next `Heartbeat`, and prints one full inter-Heartbeat interval.

```lua
--!strict
local RunService = game:GetService("RunService")

local log: {string} = {}
local recording = false

local function add(name: string)
    if recording then
        table.insert(log, name)
    end
end

RunService:BindToRenderStep("v1:first", Enum.RenderPriority.First.Value, function()
    add("bind:First")
end)
RunService:BindToRenderStep("v1:input", Enum.RenderPriority.Input.Value, function()
    add("bind:Input")
end)
RunService:BindToRenderStep("v1:camera", Enum.RenderPriority.Camera.Value, function()
    add("bind:Camera")
end)
RunService:BindToRenderStep("v1:character", Enum.RenderPriority.Character.Value, function()
    add("bind:Character")
end)
RunService:BindToRenderStep("v1:last", Enum.RenderPriority.Last.Value, function()
    add("bind:Last")
end)

RunService.RenderStepped:Connect(function() add("RenderStepped") end)
RunService.PreRender:Connect(function() add("PreRender") end)
RunService.PreAnimation:Connect(function() add("PreAnimation") end)
RunService.Stepped:Connect(function() add("Stepped") end)
RunService.PreSimulation:Connect(function() add("PreSimulation") end)
RunService.PostSimulation:Connect(function() add("PostSimulation") end)
RunService.Heartbeat:Connect(function() add("Heartbeat") end)

local heartbeats = 0
RunService.Heartbeat:Connect(function()
    heartbeats += 1
    if heartbeats == 1 then
        recording = true
        log = { "Heartbeat" } -- marker for the previous frame boundary
    elseif heartbeats == 2 then
        print(table.concat(log, "\n"))
        recording = false
    end
end)
```

Expected output:

```text
Heartbeat
bind:First
bind:Input
bind:Camera
bind:Character
bind:Last
RenderStepped
PreRender
PreAnimation
Stepped
PreSimulation
PostSimulation
Heartbeat
```

Assertions:

- the five bindings appear in ascending priority order;
- `RenderStepped` appears before `PreRender`;
- `Stepped` appears before `PreSimulation`;
- `PostSimulation` appears before `Heartbeat`;
- the second `Heartbeat` is the last recorded line; no later event leaks into
  the recording.

### V2. Render-step priority and name replacement

```lua
--!strict
local RunService = game:GetService("RunService")

local log: {string} = {}
local function add(label: string)
    table.insert(log, label)
end

RunService:BindToRenderStep("First", Enum.RenderPriority.First.Value, function() add("First") end)
RunService:BindToRenderStep("Input", Enum.RenderPriority.Input.Value, function() add("Input") end)
RunService:BindToRenderStep("Camera", Enum.RenderPriority.Camera.Value, function() add("Camera-old") end)
RunService:BindToRenderStep("Character", Enum.RenderPriority.Character.Value, function() add("Character") end)
RunService:BindToRenderStep("Last", Enum.RenderPriority.Last.Value, function() add("Last") end)

-- Rebinding the same name replaces the previous callback.
RunService:BindToRenderStep("Camera", Enum.RenderPriority.Camera.Value, function() add("Camera-new") end)

RunService.PreRender:Once(function()
    print(table.concat(log, ","))
end)
```

Expected output:

```text
First,Input,Camera-new,Character,Last
```

Assertions:

- `Camera-old` does not appear;
- `Camera-new` appears exactly once, at the camera priority position;
- `UnbindFromRenderStep` on an unused name does not raise an error;
- the vector does not register two bindings at the same priority; that relative
  order is unspecified and must not be asserted.

### V3. Deferred queue: FIFO drain and nested enqueue

```lua
--!strict
workspace.SignalBehavior = Enum.SignalBehavior.Deferred

local RunService = game:GetService("RunService")
local part = Instance.new("Part")
part.Name = "A"

local log: {string} = {}

part:GetPropertyChangedSignal("Name"):Connect(function()
    table.insert(log, "NameChanged")
end)

RunService.PreSimulation:Connect(function()
    table.insert(log, "PreSimulation:start")
    part.Name = "B" -- queues NameChanged behind the current handler
    table.insert(log, "PreSimulation:end")
end)

RunService.PostSimulation:Once(function()
    table.insert(log, "PostSimulation")
    print(table.concat(log, ","))
end)
```

Expected output:

```text
PreSimulation:start,PreSimulation:end,NameChanged,PostSimulation
```

Assertions:

- the nested `NameChanged` handler observes `part.Name == "B"`;
- `NameChanged` runs at the same `PreSimulation` resumption point, after the
  handler that queued it, not in a later frame;
- `PostSimulation` is a separate resumption point and runs later in the frame.

### V4. Waiting-thread resumption relative to `PostSimulation` and `Heartbeat`

```lua
--!strict
workspace.SignalBehavior = Enum.SignalBehavior.Immediate

local RunService = game:GetService("RunService")
local log: {string} = {}
local started = false

RunService.PostSimulation:Connect(function()
    table.insert(log, "PostSimulation")
    if not started then
        started = true
        task.spawn(function()
            task.wait(0)
            table.insert(log, "task.wait")
        end)
    end
end)

RunService.Heartbeat:Connect(function()
    table.insert(log, "Heartbeat")
    if log[#log - 1] == "task.wait" then
        print(table.concat(log, ","))
    end
end)
```

Expected output:

```text
PostSimulation,task.wait,Heartbeat
```

The `task.wait` thread is created inside the `PostSimulation` handler, which
runs before the waiting-threads phase of the same frame. It yields and is
resumed by that phase, then `Heartbeat` fires. Assertions:

- `task.wait` resumes in the same frame, after `PostSimulation` and before
  `Heartbeat`;
- the returned elapsed time is greater than zero;
- the three events occur in that order exactly once.

### V5. Physics substep count and `simDelta`

Run with `PhysicsSteppingMethod = Fixed` and a harness that fixes the scheduler
frame delta. The script prints the number of 1/240 s worldsteps reported by
`PreSimulation` for each of ten frames.

```lua
--!strict
local RunService = game:GetService("RunService")
local counts: {number} = {}

RunService.PreSimulation:Connect(function(deltaTimeSim: number)
    table.insert(counts, math.floor(deltaTimeSim * 240 + 0.5))
end)

local printed = false
RunService.Heartbeat:Connect(function()
    if #counts >= 10 and not printed then
        printed = true
        print(table.concat(counts, ","))
    end
end)
```

Expected output by harness frame rate, with fixed 240 Hz stepping:

| Harness rate | Expected output (ten frames) |
|:-------------|:-----------------------------|
| 60 Hz | `4,4,4,4,4,4,4,4,4,4` |
| 30 Hz | `8,8,8,8,8,8,8,8,8,8` |
| 12 Hz | `16,16,16,16,16,16,16,16,16,16` |
| 5 Hz | `16,16,16,16,16,16,16,16,16,16` |

Assertions:

- every count is in `0..=16`;
- `deltaTimeSim` is always an exact multiple of 1/240 within floating-point
  tolerance;
- over 60 frames at 60 Hz the counts sum to 240;
- at 12 Hz and below the counts stay at 16 and the simulation deliberately runs
  slower than wall time.

### V6. Server event availability and order

Run this on the server. The script records one inter-Heartbeat interval and
checks that `BindToRenderStep` fails.

```lua
--!strict
local RunService = game:GetService("RunService")

local log: {string} = {}
local recording = false
local heartbeats = 0

local function add(name: string)
    if recording then
        table.insert(log, name)
    end
end

RunService.RenderStepped:Connect(function() add("RenderStepped") end)
RunService.PreRender:Connect(function() add("PreRender") end)
RunService.PreAnimation:Connect(function() add("PreAnimation") end)
RunService.Stepped:Connect(function() add("Stepped") end)
RunService.PreSimulation:Connect(function() add("PreSimulation") end)
RunService.PostSimulation:Connect(function() add("PostSimulation") end)
RunService.Heartbeat:Connect(function() add("Heartbeat") end)

local ok = pcall(function()
    RunService:BindToRenderStep("server-check", 0, function() end)
end)

RunService.Heartbeat:Connect(function()
    heartbeats += 1
    if heartbeats == 1 then
        recording = true
        log = { "Heartbeat" }
    elseif heartbeats == 2 then
        recording = false
        print(table.concat(log, "\n"))
        print(ok)
    end
end)
```

Expected output on the server:

```text
Heartbeat
PreAnimation
Stepped
PreSimulation
PostSimulation
Heartbeat
false
```

Assertions:

- `RenderStepped` and `PreRender` never appear;
- `PreAnimation`, `Stepped`, `PreSimulation`, `PostSimulation` and `Heartbeat`
  do appear, in that order;
- `BindToRenderStep` returns `false` through `pcall`; tests assert failure, not
  the error message.

On the client the same script prints `true` for `ok` and includes
`RenderStepped` and `PreRender` between the initial `Heartbeat` and the next
`PreAnimation`, following the client cycle in V1.

### V7. Inbound replication arrives before `PreAnimation`

Server script, firing a remote event once per second:

```lua
--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local remote = Instance.new("RemoteEvent")
remote.Name = "FramePipelinePing"
remote.Parent = ReplicatedStorage

while true do
    remote:FireAllClients()
    task.wait(1)
end
```

Client script:

```lua
--!strict
workspace.SignalBehavior = Enum.SignalBehavior.Immediate

local ReplicatedStorage = game:GetService("ReplicatedStorage")
local RunService = game:GetService("RunService")
local remote = ReplicatedStorage:WaitForChild("FramePipelinePing")

local frame: {string} = {}
local arrived = false

remote.OnClientEvent:Connect(function()
    arrived = true
    table.insert(frame, "RemoteEvent")
end)

RunService.PreAnimation:Connect(function()
    if not arrived then
        frame = {} -- discard frames on which no delivery arrived
        return
    end
    table.insert(frame, "PreAnimation")
    arrived = false
    print(table.concat(frame, ","))
    frame = {}
end)
```

Expected output on the arrival frame:

```text
RemoteEvent,PreAnimation
```

Assertions:

- the remote handler runs during replication receive, before the same frame's
  `PreAnimation`;
- frames on which no delivery arrives print nothing and are ignored;
- under `SignalBehavior = Deferred` the same `RemoteEvent,PreAnimation` order
  is observed at the `PreAnimation` point: the remote invocation was queued
  during receive, ahead of the `PreAnimation` handlers, and the FIFO drain runs
  it first. This relative order is listed as an open question because the
  public sources do not describe how a queued receive handler interleaves with
  a signal's own deferred handlers.

### V8. Frame-rate cap and physics rate

This is a measurement vector, not a deterministic CI test. It is run manually
with the client frame-rate cap set to 60 and then to 240.

```lua
--!strict
local RunService = game:GetService("RunService")
local renderFrames = 0
local physicsFrames = 0

RunService.PreRender:Connect(function()
    renderFrames += 1
end)

RunService.PostSimulation:Connect(function()
    physicsFrames += 1
end)

local start = os.clock()
task.wait(2)
local elapsed = os.clock() - start

print(renderFrames, physicsFrames, workspace:GetRealPhysicsFPS(), elapsed)
```

Expected approximate results over a two-second sample:

| Cap | `renderFrames` | `physicsFrames` | `GetRealPhysicsFPS()` |
|:----|:---------------|:----------------|:----------------------|
| 60 FPS | about 120 | about 120 | about 240 |
| 240 FPS | about 480 | about 480 | about 240 |

Assertions:

- `renderFrames` and `physicsFrames` track the cap, not the physics rate;
- `GetRealPhysicsFPS()` stays near 240 while the simulation is not throttled;
- `elapsed` is at least 2 seconds and close to it.

## 5. Open questions

1. **Default stepping method.** The adaptive-stepping article says physics is
   simulated at 240 Hz by default and describes enabling adaptive mode in
   Studio; the `PhysicsSteppingMethod` enum and the performance guide say the
   default is adaptive. Canonical: `Default` resolves to `Adaptive`. If the
   original's default changes, the enum documentation is the authoritative
   signal.
2. **Adaptive per-frame accounting.** The 16-step cap and `simDelta` are
   documented only for fixed mode. Canonical: the cap counts base 1/240 s
   worldsteps and `simDelta` is the base-step total even when islands use 2dt or
   4dt. The exact behaviour of a 60 Hz island when a frame runs an odd number of
   worldsteps is unverified.
3. **Leftover accumulated time.** Canonical: the accumulator is reset after the
   16-step ceiling, so the simulation permanently falls behind rather than
   catching up. Whether the original discards or retains the remainder is not
   public.
4. **Zero-worldstep frames.** Canonical: events still fire with
   `simDelta == 0` if a frame is shorter than 1/240 s. The original's 240 FPS
   cap normally prevents this.
5. **`PreAnimation` on the server.** Canonical: yes. The reference never says
   client-only, and Studio's pause grouping treats it as simulation work, but
   there is no explicit statement that the server fires it.
6. **Order within the legacy/current pairs.** Canonical: legacy first, then the
   current event, with one shared resumption point. The measured order in 2024
   was `RenderStepped` before `PreRender` and `Stepped` before `PreSimulation`;
   the current documentation does not state an order between each pair.
7. **Equal `BindToRenderStep` priorities.** The reference says the choice is
   random/unspecified. Canonical: a stable insertion order for deterministic
   testing, but scripts must not rely on it. The original may genuinely vary
   between runs.
8. **Duplicate binding names.** The reference does not say whether rebinding an
   existing name replaces, adds a second callback, or errors. Canonical:
   replace. `UnbindFromRenderStep` on an unused name is documented as a no-op.
9. **Bindings versus `RenderStepped`/`PreRender`.** Canonical: every registered
   binding runs first, even a binding with a priority greater than 2000. Tests
   only assert the documented priorities 0, 100, 200, 300 and 2000.
10. **Server legacy waiting point.** Current documentation places legacy
    waiting-script resumption after the render events; the server has no render
    events. Canonical: legacy waiters run with the task waiters, before
    `Heartbeat`, legacy first.
11. **Deferred `PostSimulation` and `Heartbeat` drains.** The resumption-point
    list names both events separately, but a 2025 deferred-mode report observed
    their queued handlers running together after both signals. Canonical:
    separate drains. The original's exact grouping may have changed with the
    2025 ordering fix.
12. **`task.wait` position.** The scheduler diagram and the task documentation
    put waiting threads before `Heartbeat`; a 2025 report observed a
    `task.wait` thread resuming between `PreSimulation` and `PostSimulation`
    under some conditions. Canonical: after `PostSimulation`, before
    `Heartbeat`, on the first frame where the delay is due.
13. **Replication receive as a resumption point.** Canonical: receive applies
    state but does not drain the deferred queue; queued remote handlers run at
    `PreAnimation`. Because they were queued first, the FIFO order puts them
    ahead of `PreAnimation`'s own deferred handlers. The documentation lists
    neither receive nor send as a resumption point, and the scheduler diagram
    has no "run scripts" box after either, but the original may drain at receive
    or may run a signal's own deferred handlers before older queued work.
14. **Network cadence.** Canonical: the scheduler offers sends after every
    `Heartbeat` and applies receives at every frame start; the transport may
    coalesce, delay or drop unreliable traffic. No fixed network tick rate is
    part of the contract.
15. **`Stepped.time`.** Canonical: accumulated simulation time
    (`sum(simDelta)`), so it pauses when simulation pauses and lags wall time
    when the 16-step cap is hit. The reference only calls it the duration that
    `RunService` has been running.
16. **Frame caps on non-Windows platforms.** The reference states a 240 FPS cap
    on Windows and does not describe the cap on other platforms. Canonical:
    host-configurable 1-240 Hz with a 60 Hz default everywhere.
17. **`SignalBehavior.Default`.** Canonical: currently `Immediate`, matching
    the reference and the DOM spec. The documentation says `Default` will
    eventually become `Deferred`; the default must be rechecked when that
    changes.
18. **Hidden scheduler settings.** `DFIntTaskSchedulerTargetFps` and
    `DFIntPhysicsStepLimitMaxFPS` appear in the tracker variables file, but
    their values are not observed publicly. Canonical: do not expose or test
    them; use the documented cap and the observed 16-step limit.
19. **Minimised or backgrounded clients.** Render events can stop while the
    application is not visible, and the scheduler may continue at a reduced
    rate. This is not specified publicly and is outside the frame contract.
20. **Error types and texts.** Server `BindToRenderStep`, deferred re-entrancy
    overflow and failed `task.cancel` are typed script errors. Tests assert
    failure and the resulting state, never the message text.
21. **Yielding in a render-step callback.** A `BindToRenderStep` callback that
    yields may suspend only its own thread or may delay the remaining bindings
    and rendering. The public reference says rendering waits for render-step
    code but does not describe yields. Canonical: do not yield there; the
    behaviour is unspecified.

## 6. Non-goals and compatibility notes

- This spec fixes event ordering and delta semantics, not exact wall-clock
  timing. A frame may be late; the ordering of phases within a frame still holds.
- The render phase is a black box after `PreRender`: this document does not
  require a particular renderer, interpolation strategy or GPU submission.
- The physics solver is a black box: this document fixes the step schedule and
  the reported delta, not integration order, collision resolution or sleeping
  heuristics.
- Client prediction, rollback and resimulation are layered on top of the base
  frame only when the server-authority rollout is enabled; they are not part of
  the compatible default pipeline.
- The 240 Hz base rate is the only fixed constant in the physics schedule. All
  other rates (frame-rate cap, server tick rate, adaptive island rates) are
  configuration or measured values.
- Implementations that cannot render can still run the scheduler: the client
  table without rows 10-13 remains valid, and the server table is the reference
  for such a host.

## 7. Engine physics wiring (this revision)

This section records how `crates/player` fills the physics row of section 3.5
and 3.6. It complements section 3.7 and changes no delta semantics.

- **Hook and placement.** The engine installs a physics step on the script
  host; the host calls it at row 5 exactly between the `PreSimulation` drain
  and the `PostSimulation` dispatch. Without an installed hook the row does no
  work, which is how a host without a physics world runs the same scheduler.
- **Delta.** The hook receives the frame's `simDelta` unchanged. The world
  accumulates it at 1/240 s resolution, floors it to whole worldsteps, applies
  the 16-step cap and discards the excess, so the number of worldsteps matches
  the `simDelta` the simulation signals report.
- **Row-5 order.** Within row 5 the engine runs, in order: the worldsteps;
  the write-back of simulated poses and assembly velocities to the tree (which
  dispatches the resulting property-change signals at the `Immediate` point or
  queues them under `Deferred`); the fall-plane parent removals; the
  `Touched`/`TouchEnded` dispatch; then the row-5 deferred drain. Touch
  handlers therefore observe the end-of-frame transforms, and deferred touch
  handlers run before `PostSimulation`, per the canonical decision in
  physics.md open question 17.
- **Zero-worldstep frames.** The hook still runs the tree reconciliation when
  `simDelta` is zero, so a property write from `PreSimulation` or an earlier
  deferral is applied to the world before `PostSimulation` reads it, without
  advancing the world.
- **Authority in a session.** Only a server (or plugin) host installs the step
  hook. A client host keeps the query provider so scripts can query the
  replicated world, but never advances it; in `Session`, `Session::advance`
  runs the server first and the clients' replication receive then observes the
  server's write-back as ordinary replicated property changes. This makes the
  server authoritative in this revision; client prediction and rollback are
  not implemented.
- **Fall-plane removal at row 5.** A removed part and any `Model` it emptied
  are detached at this row, before touch dispatch. They produce ordinary
  ancestry-change signals, not `Destroying`.
- **Determinism.** The frame performs the same tree walk in the same order on
  every run; frame timing never enters the simulation because the hook only
  sees `simDelta`.

## 8. Windowed client host (this revision)

This section records how `player play` drives the same scheduler from a winit
window. It adds no events and changes no ordering.

- **Frame driver.** Each presented window frame calls the server's `advance`
  first and then every client's `advance` in connection order, with the real
  wall-clock seconds measured since the previous frame start. This is the same
  order `Session::advance` uses; the window host advances the engines itself
  only so it can pass the measured delta instead of the session's fixed
  configured delta. The first frame reports `0.0`.
- **Frame cap.** The redraw loop waits until `1 / fps_cap` seconds after the
  previous frame start, and `0` disables the cap. The cap decides when a frame
  starts; it never scales the delta handed to the scheduler. A late frame still
  reports its full lateness, as section 3.1 requires.
- **Input row.** Window events accumulate between frames and are pushed for
  client 1 immediately before that client's `advance`. They are therefore
  dispatched at row 10 of the client table, after `Heartbeat` and replication
  send, exactly once per client frame. Additional session clients receive no
  window input.
- **Render rows.** After all advances of the frame the host rebuilds client
  1's GUI layout at the logical viewport with system-font metrics, syncs the
  computed `Absolute*` properties, installs the layout's hit tester for the
  next input batch and converts the draw list into the 2D overlay. It then
  builds the immutable render snapshot, so `PreRender`, `RenderStepped` and
  `BindToRenderStep` writes and the same frame's GUI script writes are visible
  to the presented image. Rows 10-13 run inside the client `advance`; the
  combined 3D-plus-GUI present follows the scheduler frame.
- **Resize.** A resize is not a scheduler event. The host reconfigures the
  surface, writes the new logical size to client input layout and to
  `Camera.ViewportSize`, and lets the next capped frame use the new viewport.
- **Failure before the loop.** The place is loaded and the session is built
  before the window is opened. A missing display or GPU adapter then stops the
  host with a typed error before any scheduler frame runs; the session has
  booted but no `advance` is performed.

The scheduling contract is unchanged: the window host is another way to call
`Engine::advance(measured_delta)` once per client frame, not a new scheduler
mode.
