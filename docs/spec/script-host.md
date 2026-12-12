# Luau script host

Behavioural specification for `rbx-script`: the Luau virtual machine, the engine
API exposed to scripts, the script and module lifecycle, signals, scheduling and
error reporting. It describes only behaviour observable from a script; it does
not describe the host's internal implementation.

## 1. Scope

This spec covers:

- the `Script`, `LocalScript` and `ModuleScript` lifecycle: when a script starts,
  `Enabled`/`Disabled`, `RunContext`, container eligibility, re-parenting,
  destruction, and the `script` environment binding;
- `require`: module execution and caching, return-value rules, error propagation,
  cycles, concurrent requirements, and require-by-string resolution;
- `RBXScriptSignal` and `RBXScriptConnection`: `Connect`, `Once`, `Wait`,
  `Disconnect`, `Connected`, connection identity, invocation order, one-shot
  semantics, and errors raised by handlers;
- `Workspace.SignalBehavior`: `Default`, `Immediate`, `Deferred` and
  `AncestryDeferred`, including the deferral queue, resumption points and the
  re-entrancy limit;
- the `task` library (`spawn`, `defer`, `delay`, `wait`, `cancel`,
  `synchronize`, `desynchronize`) and the scheduling points at which suspended
  threads resume, plus the deprecated `wait`/`spawn`/`delay` globals;
- the global environment: `game`, `workspace`, `script`, `Instance.new`,
  `typeof`, `Enum`, the datatype constructors, `_G`/`shared`, and the standard
  libraries (with a provider marking for every item);
- error reporting: compile errors, uncaught runtime errors, errors in handlers
  and deferred callbacks, `pcall`/`xpcall`, `ScriptContext.Error`, and `warn`.

Out of scope:

- the instance tree, `Instance` properties/methods/events and their firing order
  (`docs/spec/dom-instance.md` owns those; this spec only defines how the host
  turns their occurrences into signal invocations);
- reflection metadata, class availability and property types
  (`docs/spec/reflection.md`);
- the arithmetic and value semantics of `Vector2`, `Vector3`, `CFrame`, `Color3`,
  `UDim`, `UDim2`, `Rect`, sequences and the other math types; their own specs
  own those, and this spec only defines constructor names, `typeof` names and
  argument-to-value conversion at the host boundary;
- the rbxl/rbxm representation of scripts (`Source`, `Disabled`) and of assets
  (`docs/spec/formats-binary.md`, `docs/spec/formats-xml.md`);
- replication across the client-server boundary, `RemoteEvent`/`RemoteFunction`
  transport and asset-backed `require`;
- plugin permissions, sandboxing capabilities and parallel execution
  performance (only the observable phase transitions of
  `task.synchronize`/`task.desynchronize` are covered);
- the Studio command bar, the Luau execution API and script editing tools;
- clean-up of weak tables, garbage-collector timing, and memory accounting.

## 2. Sources

Public documentation:

| Key | Source |
|---|---|
| S1 | Roblox Creator Hub, `Script` class: <https://create.roblox.com/docs/reference/engine/classes/Script> |
| S2 | Roblox Creator Hub, `LocalScript` class: <https://create.roblox.com/docs/reference/engine/classes/LocalScript> |
| S3 | Roblox Creator Hub, `ModuleScript` class: <https://create.roblox.com/docs/reference/engine/classes/ModuleScript> |
| S4 | Roblox Creator Hub, `BaseScript` class (`Enabled`, `Disabled`, `RunContext`): <https://create.roblox.com/docs/reference/engine/classes/BaseScript> |
| S5 | Roblox Creator Hub, `ScriptContext` class and `ScriptContext.Error`: <https://create.roblox.com/docs/reference/engine/classes/ScriptContext> |
| S6 | Roblox Creator Hub, `RunContext` enum: <https://create.roblox.com/docs/reference/engine/enums/RunContext> |
| S7 | Roblox Creator Hub, "Script types and locations": <https://create.roblox.com/docs/scripting/locations> |
| S8 | Roblox Creator Hub, "Data model" (ServerStorage and client containers): <https://create.roblox.com/docs/projects/data-model> |
| S9 | Roblox Creator Hub, `RBXScriptSignal` datatype: <https://create.roblox.com/docs/reference/engine/datatypes/RBXScriptSignal> |
| S10 | Roblox Creator Hub, `RBXScriptConnection` datatype: <https://create.roblox.com/docs/reference/engine/datatypes/RBXScriptConnection> |
| S11 | Roblox Creator Hub, "Events" guide: <https://create.roblox.com/docs/scripting/events> |
| S12 | Roblox Creator Hub, "Deferred engine events": <https://create.roblox.com/docs/scripting/events/deferred> |
| S13 | Roblox Creator Hub, `SignalBehavior` enum: <https://create.roblox.com/docs/reference/engine/enums/SignalBehavior> |
| S14 | Roblox Creator Hub, `task` library: <https://create.roblox.com/docs/reference/engine/libraries/task> |
| S15 | Roblox Creator Hub, Luau globals: <https://create.roblox.com/docs/reference/engine/globals/LuaGlobals> |
| S16 | Roblox Creator Hub, Roblox globals (`game`, `workspace`, `script`, `typeof`, `warn`, deprecated scheduling functions): <https://create.roblox.com/docs/reference/engine/globals/RobloxGlobals> |
| S17 | Roblox Creator Hub, "Parallel Luau": <https://create.roblox.com/docs/scripting/multithreading> |
| S18 | Roblox Creator Hub, "Task scheduler": <https://create.roblox.com/docs/performance-optimization/microprofiler/task-scheduler> |
| S19 | Roblox Creator Hub, `RunService` class: <https://create.roblox.com/docs/reference/engine/classes/RunService> |
| S20 | Roblox Creator Hub, "Bindable events and callbacks": <https://create.roblox.com/docs/scripting/events/bindable> |
| S21 | Roblox Creator Hub, `Instance` datatype constructors: <https://create.roblox.com/docs/reference/engine/datatypes/Instance> |
| S22 | Roblox Creator Hub, `Enum` and `EnumItem` datatypes: <https://create.roblox.com/docs/reference/engine/datatypes/Enum>, <https://create.roblox.com/docs/reference/engine/datatypes/EnumItem> |
| S23 | Roblox Creator Hub, `Ray`, `Region3` and `BrickColor` datatypes: <https://create.roblox.com/docs/reference/engine/datatypes/Ray>, <https://create.roblox.com/docs/reference/engine/datatypes/Region3>, <https://create.roblox.com/docs/reference/engine/datatypes/BrickColor> |

Luau (open source, MIT):

| Key | Source |
|---|---|
| L1 | Luau standard library: <https://luau.org/library> |
| L2 | Luau compatibility with Lua (libraries that are absent or restricted): <https://luau.org/compatibility> |
| L3 | Luau repository, pinned at `5d0e79e61d11ac01888802afabf2476d4e18a0f4` (2026-12-04); the `typeof` and base-library bindings are read from this snapshot: <https://github.com/luau-lang/luau> |

Tracker reference (allowed file only):

| Key | Source |
|---|---|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Mini-API-Dump.json`, commit `4cb17f21dbb5156b97916f0dba420c6fca705927`, tracker version `0.750.0.7502041` (2026-12-08). Used only to confirm the existence, serialization flags and enum values of script, signal and scheduling members. No data is vendored. |

Public community observations (used only where the official reference is silent
or contradicts itself):

| Key | Source |
|---|---|
| C1 | Roblox staff and engineers, "[Beta] Deferred Lua Event Handling": queue drained until empty, nested events appended, events resumed in fire order, depth limit 10: <https://devforum.roblox.com/t/beta-deferred-lua-event-handling/1240569> |
| C2 | Intended-behaviour reply that `task.defer` chains from inside a resumption queue hit the same re-entrancy limit as self-triggering events: <https://devforum.roblox.com/t/taskdefer-errors-with-re-entrancy-depth-exceeded-but-the-equivalent-taskspawn-does-not/1688115> |
| C3 | Community reports that modern `require` cycles raise "Requested module was required recursively" instead of hanging: <https://devforum.roblox.com/t/requested-module-was-required-recursively/1292666> |
| C4 | Community reports that script startup order is not guaranteed: <https://devforum.roblox.com/t/thread-execution-order/4272490> |

Cross-references inside this repository:

| Key | File |
|---|---|
| R1 | `docs/spec/dom-instance.md`: instance identity, parenting, destruction, attributes, tags, and canonical event occurrence order |
| R2 | `docs/spec/reflection.md`: class metadata, members, enums, scriptability and security |
| R3 | `docs/spec/math-vectors.md`, `docs/spec/math-cframe.md`, `docs/spec/math-color-udim.md`: constructor and value semantics for the math datatypes |

Where this document says **Decision**, the sources do not define the behaviour,
or define it only as "unspecified" or contradict each other. The decision is the
canonical rustblox behaviour. Section 12 lists the alternatives.

## 3. Runtime model

### 3.1 Script contexts

A running place has one or more **script contexts**. Each context is an
independent Luau VM with its own globals, module cache, signal connections,
scheduler queues and timers:

| Context | Contents | `game` |
|---|---|---|
| Server | server scripts and shared modules | the server `DataModel` |
| Client (one per player) | `LocalScript`s, client `RunContext`, client copies of shared modules | the player's client `DataModel` |
| Plugin | plugin-context scripts | the plugin's `DataModel` |

This spec assumes one server context and, in single-player mode, one client
context. Replication is owned by `rbx-net`; the host only needs to create and
destroy client contexts at the points replication defines.

Values never move between contexts by themselves. A table returned by a module
is shared by every requester **in the same context** and is a different table in
another context. Cross-context communication goes through replication
(`rbx-net`) and is out of scope.

### 3.2 Threads and scheduling

A **thread** is a Luau coroutine. Every script entry point, every signal handler
invocation, and every `task.spawn` callback runs on its own thread. A context
runs one thread at a time (cooperative). A thread runs until it returns, raises
an error, or yields.

The host keeps these per-context queues:

- **deferred queue**: FIFO entries for deferred signal invocations and
  `task.defer` jobs;
- **runnable queue**: FIFO threads made ready to resume by something other than
  a timer (for example a module finishing and releasing its requiring threads);
- **timer queue**: entries ordered by `(due time, registration sequence)` for
  `task.wait`, `task.delay`, the legacy waiting globals, and any host facility
  that resumes a thread after a deadline.

A **resumption point** hands control to the context and processes work in this
canonical order:

1. drain the deferred queue until it is empty; entries appended while draining
   (including by handlers that fire further events) run in the same drain;
2. resume the runnable queue until it is empty; after each resumption, drain a
   non-empty deferred queue again before the next runnable thread;
3. at a Heartbeat point, move every timer whose due time has been reached to the
   runnable queue, ordered by due time and then registration sequence, and
   resume it;
4. repeat steps 1 to 3 until all three queues are empty.

This order is the canonical choice for the points the public sources leave open
(12.3). It makes the observable consequences in section 7.4 deterministic:
deferred handlers queued before a `task.wait` resume before the waiter, and a
handler that defers more work appends to the same drain.

`task.spawn` is the exception: it resumes its thread **immediately**, nested
inside the caller's slice, not through the runnable queue. A `task.spawn` from a
deferred handler therefore runs before the next deferred entry.

The engine loop produces resumption points at these points (S12, S18, S19):

- initial place start and each Heartbeat;
- `RunService.PreRender` (client), `PreAnimation` (client),
  `PreSimulation`, `PostSimulation` and `Heartbeat`;
- input processing on a client;
- `DataModel:BindToClose` at shutdown;
- legacy and modern waiting-script resumption (`wait`, `task.wait`,
  `task.spawn`, `delay`, `task.delay`);
- an explicit host step in tests.

`Default` behaviour is currently `Immediate` (S12, S13). The host reads
`Workspace.SignalBehavior` when an occurrence is produced; changing it later
does not reclassify entries already queued.

### 3.3 Per-chunk environment

Every compiled `Script`, `LocalScript` and `ModuleScript` chunk gets its own
environment table. The table contains the host globals (`game`, `workspace`,
`Enum`, `Instance`, datatype constructor tables, `task`, `warn`, `require` and
the Luau libraries) and a `script` field bound to the owning
`LuaSourceContainer`. Global assignments in one chunk are therefore invisible to
other chunks; `_G` and `shared` are the explicit cross-script tables.

`script` is lexical: a function defined in a `ModuleScript` sees that module as
`script` even when a `Script` calls the function later, and a signal handler
defined in a module keeps the module binding. Closures, `task.spawn` threads and
handler threads inherit their defining chunk's environment.

`game` is the context's `DataModel`; `workspace` is the same object as
`game:GetService("Workspace")`. The host may resolve the service lazily, but the
first read of `workspace` must create it and both routes must return the same
instance. Service creation follows `docs/spec/dom-instance.md` section 3.5.

On a client, `Workspace.CurrentCamera` names a `Camera` before the first client
chunk is compiled. A client host creates the default `Camera` (`CameraType =
Custom`) and parents it to the `Workspace` when the place has no current camera,
so the first line of a `LocalScript` can read `workspace.CurrentCamera` as a
`Camera` instance. The native controller then drives that same instance.

## 4. Script lifecycle

### 4.1 Classes and properties

The class hierarchy is fixed by reflection:

```
Object
└── Instance
    └── LuaSourceContainer
        ├── BaseScript (NotCreatable)
        │   ├── Script
        │   │   └── LocalScript
        │   └── ...
        └── ModuleScript
```

`ModuleScript` is not a `BaseScript`; it has no `Enabled` and no `RunContext`
(S3). `BaseScript` declares `Enabled`, `Disabled`, `RunContext` and the
deprecated `LinkedSource` (S4, T1). `Script` adds `Source` (S1). `LocalScript`
inherits `Source` from `Script` (S2).

Property facts:

| Property | Class | Type | Serialized | Read/write from a game script |
|---|---|---|---|---|
| `Source` | `LuaSourceContainer` descendants | ProtectedString | yes | reading or writing raises (S1, decision 12.2) |
| `Disabled` | `BaseScript` | boolean | yes | yes |
| `Enabled` | `BaseScript` | boolean | no (`NotReplicated`, not saved) | yes |
| `RunContext` | `BaseScript` | `RunContext` | yes | yes on `Script`; non-`Legacy` write on `LocalScript` raises |
| `LinkedSource` | `BaseScript`, `ModuleScript` | ContentId | yes | deprecated; ignored by this host |

`Enabled` and `Disabled` are inverse views of one state: `Enabled == not
Disabled`. Writing either changes both readings. The initial state is
`Disabled == false`, `Enabled == true`. `Enabled` is not serialized; when a place
is loaded, `Disabled` decides the starting state. Writing the value it already
has is a no-op (no restart, no signal).

`Source` is the executable text. A host/tool may read and write it; a game
script cannot. Changing `Source` invalidates the compiled chunk but does not stop
or restart a running thread: the next start uses the new text.

`RunContext` values (S6, T1): `Legacy = 0`, `Server = 1`, `Client = 2`,
`Plugin = 3`. `LocalScript` has no independent run context; its value is always
`Legacy`, and assigning a non-`Legacy` value raises. `ModuleScript` has no
`RunContext`.

### 4.2 Eligibility

A `BaseScript` instance can start only when it is **eligible** in the current
context. Eligibility is evaluated when the start is considered; `ModuleScript`
never starts automatically.

`Script`:

| Run context | Context | Eligible when |
|---|---|---|
| `Legacy` | server | descendant of `Workspace` or `ServerScriptService` (S1) |
| `Legacy` | client | never (client code uses `LocalScript` or `RunContext.Client`) |
| `Server` | server | descendant of the `DataModel`, except inside `ServerStorage` (S7, S8) |
| `Server` | client | never |
| `Client` | client | descendant of the client `DataModel` (S7) |
| `Client` | server | never |
| `Plugin` | plugin | descendant of a `Plugin` instance (S6) |
| other values | any | never; loading such a value is a data error |

`LocalScript` (client context only):

- descendant of `Players.<LocalPlayer>.PlayerScripts`;
- descendant of `Players.<LocalPlayer>.PlayerGui`;
- descendant of `Players.<LocalPlayer>.Backpack`;
- descendant of `Players.<LocalPlayer>.Character`;
- descendant of `ReplicatedFirst`;
- in the edit tree, descendant of a `Starter*` container whose contents are
  copied to one of the places above. The runtime copies are what run.
- `LocalScript` anywhere else, including `Workspace`, `ReplicatedStorage` and
  `ServerScriptService`, does not run (S7, S8).

`ServerStorage` never hosts a running script, regardless of `RunContext` (S8).
A detached script never starts.

**Decision:** eligibility is a start condition, not a keep-alive condition. A
thread that has started continues after its script is detached or moved into an
ineligible container, until it returns, errors, is disabled, is destroyed, or
its `RunContext` changes. This follows the explicit statement that a script
continues to run when its `Parent` is set to `nil` without destroying it (S1) and
is listed with the conflicting "until the conditions are not met" wording in
12.1.

**Decision:** a script instance runs at most once per enable epoch. Once it has
started, re-parenting it into another eligible container does not restart it.
Toggling `Enabled` or changing `RunContext` begins a new epoch.

### 4.3 Starting

A start is not executed inside the property assignment or `Instance.new` call
that made the script eligible. The host appends a **start job** to the deferred
queue; the job runs at the next resumption point.

At place load, the host:

1. loads the `DataModel` and its scripts;
2. walks the tree in preorder (child order from
   `docs/spec/dom-instance.md` section 3.7), ignoring detached roots;
3. appends one start job for every eligible, enabled `BaseScript`, in that
   order;
4. runs the initial resumption point.

Consequences:

- initial scripts start in deterministic preorder, although the engine's order
  is documented as unspecified (C4, decision 12.1);
- each start job runs its script until the script yields or terminates before
  the next start job is considered;
- a script created or enabled during another script's slice starts after the
  current slice yields, never synchronously inside the creating script;
- start jobs do not survive destruction or disabling: if the script stops being
  eligible or enabled before its job runs, the job is dropped.

When a `Script`'s `Source` fails to compile, the start job reports a compile
error (section 10) and the script has no thread; it is treated as finished. The
script does not retry until a new enable epoch or a `Source` change followed by
an enable transition.

### 4.4 Enabled, Disabled and RunContext changes

Setting `Enabled = false` (or `Disabled = true`) while a script is running:

- the host drops its reference to the script's thread and to every queued job,
  timer or runnable entry belonging to that thread;
- a thread that is currently suspended is never resumed;
- a thread that is actively executing (the script disabled itself) continues
  until its next yield or return, then is never resumed;
- connections the script created to other instances' signals are **not**
  disconnected by disabling; they keep running when they fire;
- no new start occurs while the script is ineligible or disabled.

Setting `Enabled = true` (or `Disabled = false`) from the false state starts a
fresh run if the script is eligible, using the current `Source`. The fresh run
is a new thread and a new compiled chunk; state stored in the old thread's
locals is gone. Setting the already-true value does nothing.

Changing `RunContext` follows the same drop-then-start rule (S4): the old thread
is dropped (or abandoned at its next yield if it is executing), and a fresh run
starts under the new context if the script is eligible there. Assigning the same
value is a no-op.

`Enabled`, `Disabled` and `RunContext` changes to a script that has never started
just update eligibility and the pending start.

**Decision:** `GetPropertyChangedSignal` and `Changed` follow the normal DOM
rules: a real state change fires them for the property that was written.
Because the two boolean properties are views of one value, a write that changes
the state also changes the other view and fires `GetPropertyChangedSignal` for
both names, in the order `Changed(written name)`, then the written property's
signal, then the alias property's signal. The public reference does not describe
the alias signalling (section 12.1, item 9).

### 4.5 Destruction and removal

`Destroy` on a `BaseScript` or `ModuleScript` stops its lifecycle permanently:

- the instance is detached and parent-locked by `docs/spec/dom-instance.md`;
- all of its own threads are cancelled: suspended threads are dropped, an
  actively executing destroy-self thread runs to its next yield or return;
- queued signal invocations, `task.defer` jobs and timers belonging to those
  threads are removed;
- connections attached **to the script's own signals** are disconnected at
  destroy time; with `SignalBehavior = Deferred`, invocations already queued for
  those connections still run unless `Disconnect` removed them (S12);
- connections the script created to **other** instances' signals are not
  disconnected. Their handlers continue to exist and run, keeping the script's
  closures alive.

A running `ModuleScript` that is destroyed while executing causes its require
threads to be stopped and every requester waiting on it to receive an error
(section 5.6). A loaded module's cached value is not erased by destruction;
existing holders keep their reference, but a later `require` of the destroyed
instance raises (decision in item 29).

Removing a script from the tree without `Destroy` (setting `Parent = nil` or
re-parenting it) does not stop its thread; see 4.2.

### 4.6 LocalScript and ModuleScript specifics

`LocalScript` starts only in a client context and only in the containers in 4.2.
It has no independent `RunContext`. A `LocalScript`'s `Source` is protected like
a `Script`'s.

`ModuleScript` never starts by itself and is never enabled or disabled. It runs
only when required (section 5), in the context of the requester. A module can be
required while detached, while in `ServerStorage`, or while in a container that
would not run a `Script`; the tree position does not restrict `require`. The
module executes on the requiring context's thread, but with its own chunk
environment (`script` is the module).

A `ModuleScript`'s `Source` is protected from game scripts, like a `Script`'s
(decision 12.2).

### 4.7 Default player scripts (`PlayerModule`)

The host may add a `PlayerModule` `ModuleScript` and a `PlayerScriptsLoader`
`LocalScript` to the local player's `PlayerScripts` before the client boot.
They are ordinary instances in a normal client container; the script host has
no special case for them. `PlayerScriptsLoader` starts through normal
`LocalScript` eligibility, requires the sibling module, and calls
`GetControls`, `GetCameras` and `GetClickToMoveController`. `require` caches
the module table per script host (section 5.2), so a place `LocalScript` that
requires the same module shares the controllers. The observable contract and
the injection policy are in `docs/spec/client-app.md`; the native controller
that remains in headless sessions is described in
`docs/spec/humanoid-character.md` section 8.5.

**Decision:** the host, not `rbx-script`, decides whether the pair exists. A
script context booted without the pair behaves exactly as before this feature.

## 5. `require`

### 5.1 Accepted arguments

`require` accepts:

- a `ModuleScript` instance: run it or return its cached value;
- a string path: resolve it to a `ModuleScript` relative to the caller's
  `script`, then behave as above;
- a number (asset ID): out of scope for this host. The canonical host raises a
  script error saying asset-backed modules are unsupported. The public
  reference says this form is server-only and loads an uploaded `MainModule`
  (S3, S15); network asset loading belongs to `rbx-net` or a later host.

Any other value, including a destroyed or non-`ModuleScript` instance, raises a
script error. Type checking happens before any module code runs.

### 5.2 Execution and caching

The module cache is keyed by the `ModuleScript` instance within a context. Path
resolution happens first; two different paths that reach the same instance share
one cache entry.

A module is in one of four states:

| State | Meaning |
|---|---|
| `NotRequired` | no execution has started |
| `Running` | the module thread has started but has not returned |
| `Loaded(value)` | the module returned exactly one value; `value` is cached |
| `Failed` | the last execution raised an error; nothing is cached |

Rules:

- `Loaded`: every later `require` returns the cached value by identity, without
  re-running the code. This is true across requesters and across paths to the
  same instance, within one context (S3, S15).
- `NotRequired`: the module runs on a new thread. Its caller yields for the
  whole execution, even if the module yields immediately. When it returns, the
  caller receives the value.
- `Running`: a require from any thread is a **concurrent require**. The caller
  yields and is queued behind the module. When the module loads, every waiter
  receives the same value, in require order, at the module's resumption point.
  If the module fails or is destroyed, every waiter receives the error.
- `Failed`: not cached. A later `require` starts a fresh execution.
- Cycles are handled by the `Running` rule plus cycle detection. Re-entering a
  module that is already on the current require stack is a **cycle** and raises
  a script error immediately. The public `ModuleScript` page says cyclic
  requires "hang and never halt" (S3), while modern community reports describe a
  "Requested module was required recursively" error (C3). The canonical
  behaviour is the error, never a hang (decision 12.5).

Exactly one return value is required (S3):

- `return value` (including `return nil`) is one value and is cached;
- falling off the end, `return` with no value, or returning two or more values
  raises the canonical error "Module code did not return exactly one value" and
  leaves the module `Failed`; the caller receives the error.

A module error propagates to the requiring thread as a normal Luau error. It can
be caught with `pcall`/`xpcall` around `require`. The error object is preserved
unchanged: if the module raised a table, the requirer's `pcall` receives that
table. The host only converts an uncaught error to text when it reports it.

`require` is forbidden in a desynchronized parallel phase and raises (S17).

### 5.3 Require-by-string

A string is resolved relative to the calling chunk's `script` (the `script` of
the environment in which the call executes; a function defined in a module uses
the module). Resolution follows S15:

| Prefix | Base |
|---|---|
| `./` | `script.Parent` |
| `../` | `script.Parent.Parent`; each additional `../` removes one more parent |
| `@self/` | `script` itself |
| `@game/` | the `DataModel` |

After the prefix, path components are separated by `/`. Each component is
matched exactly against a child's `Name`:

- an ordinary component selects the child of the previous instance whose `Name`
  equals the component; no case folding, no trimming, no recursive search;
- `..` selects the parent of the previous instance;
- `.` selects the previous instance unchanged;
- an empty component, or a final component that is not a `ModuleScript`, is an
  error;
- each intermediate resolved object must be an `Instance`, otherwise the path
  fails;
- the final object must be a live `ModuleScript`; a missing or destroyed module
  is an error.

Resolution is non-blocking: it never waits for an instance to appear (S15). A
path that would name an asset rather than a tree path is not resolved.

A string with no recognised prefix, an empty string, and a path with a leading
component that is empty raise. Asset-ID strings are not paths. Custom aliases
other than `@self` and `@game` are outside this host.

### 5.4 Requiring through a detached module

Tree position does not matter for `require`; a detached `ModuleScript` with a
valid `Source` can be required, and its module cache entry is keyed by that
instance. Destroying it follows 5.6. Re-parenting a loaded module does not clear
or duplicate its cache entry.

### 5.5 Requester identity and `script`

`require` uses the caller's lexical environment to resolve `./`, `../` and
`@self/`. It does not use the dynamic call stack: if a function returned by a
module is called from a `Script`, a `require("./X")` inside that function still
resolves from the module's `script`, not from the caller's script. This follows
from the per-chunk environment in 3.3 (decision in item 58).

### 5.6 Module destruction and failure

- Destroying a module while it is `Running` stops its thread at the next yield
  (or after the current slice if it is executing), removes its queued work, and
  sends an error to every waiter. No value is cached.
- Destroying a `Loaded` module leaves the cached value readable by holders;
  `require` on the destroyed instance raises. The cache entry stays in case
  identity-based host code needs it, but is unreachable through the public
  `require`.
- Destroying a `Failed` or `NotRequired` module has no further effect.
- A module whose `Source` is changed remains `Loaded(value)` if it had already
  loaded; the cache is keyed by instance and is not invalidated by source
  changes. A `NotRequired` or `Failed` module compiles the new source on its next
  run. If the module is `Running`, the current execution continues with the old
  chunk; the change takes effect on a future run.

## 6. Signals

### 6.1 Objects and identity

`RBXScriptSignal` is the event datatype and `RBXScriptConnection` is the handle
returned by `Connect`/`Once` (S9, S10). Neither is an `Instance` and neither can
be constructed by a script:

- `typeof(signal) == "RBXScriptSignal"`;
- `typeof(connection) == "RBXScriptConnection"`;
- a signal's metatable is locked; unknown fields raise.

Signal identity follows `docs/spec/dom-instance.md` section 8.4: the same event
on the same instance is the same signal object, and
`GetPropertyChangedSignal(name)`/`GetAttributeChangedSignal(name)` return the
same object for repeated calls with the same name. `Changed`, `AttributeChanged`,
the tree signals, `Destroying`, and service signals each have one object per
instance (or per tag for `CollectionService`).

`RBXScriptConnection` has one readable property and one method:

| Member | Behaviour |
|---|---|
| `Connected` | `true` while the connection is live; `false` after `Disconnect`, after `Once` has fired, or after the owning instance is destroyed and its connections are disconnected (S10) |
| `Disconnect()` | removes the connection; idempotent; no error on a second call or on an already-dead connection |

`Connected` is read-only. A connection object is not an `Instance`; it has no
`Destroy` method.

### 6.2 Connecting

`Connect(func)`:

- `func` must be a function, otherwise a type error is raised and no connection
  is created;
- creates a connection at the end of the signal's current connection order and
  returns it;
- the handler runs on a new Luau thread for each occurrence (S11, S20);
- the handler's return values are ignored.

`Once(func)` is like `Connect` but the connection is marked one-shot:

- it is removed from the connection list **before** the handler runs (S9);
- exactly one occurrence is delivered, even if several occurrences are queued
  before the handler gets to run;
- an explicit `Disconnect` before any occurrence still cancels it;
- `Connected` is `false` inside and after the handler.

`ConnectParallel(func)` connects a handler that starts in a desynchronized
parallel phase (S9). The canonical host enforces the public requirement that the
connecting script be rooted under an `Actor`; connecting otherwise raises. The
handler's execution follows the parallel phase rules in 8.3. Parallel
performance is out of scope.

Connections created during an occurrence do not receive that occurrence. They
are considered for later occurrences only.

### 6.3 Invocation order and mutation during dispatch

Within one signal occurrence, handlers run in **connection order**: the order in
which `Connect`/`Once`/`Wait` registered them. The public BindableEvent guide
says the order is unpredictable (S20); connection order is the canonical,
deterministic choice (decision in item 33). This applies to every signal, including
property-change signals.

The occurrence takes a snapshot of the connection list at the moment it is
produced:

- a connection removed by `Disconnect` before its turn is skipped;
- a connection created after the snapshot is not called for this occurrence;
- a `Once` connection is removed as it fires, so it cannot fire twice for the
  same occurrence;
- `Wait` participates as a hidden one-shot connection (6.4).

`Disconnect` called from inside an earlier handler skips the later handler for
the current occurrence (and, when deferred, removes its pending invocations).
`Destroy` on the signal's owning instance disconnects its connections but does
not cancel invocations already queued; see 7.5 and S12.

### 6.4 `Wait`

`Wait()`:

1. registers a hidden one-shot connection at the end of the signal's current
   connection order;
2. yields the calling thread;
3. resumes it with every argument of the first occurrence, as multiple return
   values;
4. removes the hidden connection.

If the occurrence has no arguments, `Wait()` returns no values (which a single
assignment sees as `nil`). The waiting thread's position in connection order
determines when it resumes relative to ordinary handlers: with `Immediate`
signals it resumes nested in the occurrence; with `Deferred` signals its
resumption entry is drained FIFO with the other queued handlers (decision
in item 36).

Cancelling the waiting thread (`task.cancel`, script destruction, disable)
removes the hidden connection. If the signal never fires, `Wait()` never
returns. `Wait()` on a destroyed instance's signal waits forever unless the
thread is cancelled; a destroyed signal does not fire.

### 6.5 Errors in handlers

Each handler is a separate thread, so its error is isolated:

- an uncaught error terminates only that handler thread;
- the error is reported through the error path in section 10
  (`ScriptContext.Error` and the host log);
- remaining handlers of the same occurrence still run, and the code that
  produced the occurrence continues normally;
- an uncaught error in a `Wait` resumption or in a handler resumed later is
  reported when it happens, not to the code that fired the signal;
- a handler may yield; a yield does not block the rest of the occurrence. The
  dispatcher resumes the handler, and if it yields, it continues with the next
  connection.

`pcall`/`xpcall` inside a handler catches errors normally. Errors in
`ScriptContext.Error` handlers are logged but do not recursively re-fire
`Error` (decision in item 71).

### 6.6 Signal argument capture

An occurrence captures its arguments at production time:

- engine objects are held by reference; a later `Destroy` does not null them;
- immutable value types (`Vector3`, `CFrame`, ...) are copied by value;
- for `BindableEvent`/`BindableFunction`, tables are copied at the boundary and
  metatables are dropped (S20); engine signals do not copy table-valued
  arguments beyond the host's normal value conversion.

A deferred invocation observes the argument values as they were when the event
was produced, not as the property looks when the handler runs (C1). This is why
a deferred `Destroying` handler sees a `Parent == nil` instance: the occurrence
argument is the instance reference, and the tree has already changed (S12).

## 7. Signal behaviour and deferral

### 7.1 `SignalBehavior` values

`Workspace.SignalBehavior` is a `SignalBehavior` enum (S12, S13, T1):

| Value | Number | Meaning |
|---|---|---|
| `Default` | 0 | currently equivalent to `Immediate` (S12) |
| `Immediate` | 1 | handlers run inside the occurrence |
| `Deferred` | 2 | every signal occurrence is queued and drained at a resumption point |
| `AncestryDeferred` | 3 | like `Deferred`, but only for signals caused by ancestry changes |

**Decision:** the canonical host pins `Default` to the current meaning,
`Immediate`. If the upstream default changes, this is a documented compatibility
switch (item 42).

Under `AncestryDeferred`, the deferred class is exactly these tree signals:
`AncestryChanged`, `ChildAdded`, `ChildRemoved`, `DescendantAdded` and
`DescendantRemoving`. Every other signal, including `Changed`,
`GetPropertyChangedSignal`, `AttributeChanged`, `Destroying` and `task.defer`,
behaves as under `Immediate`/normal scheduling. Tag membership and service
signals follow their own documented deferral rules. This set is a decision
(item 43).

### 7.2 Immediate dispatch

`Immediate` means:

- the occurrence is delivered inside the operation that produced it;
- handlers are resumed in connection order, each on a fresh thread;
- a handler that fires another event nests that occurrence immediately, before
  the outer handler continues, subject to the depth limit;
- a handler that yields returns control to the dispatcher, which continues with
  the next connection; the yielded handler resumes later at its own scheduling
  point;
- the code that produced the occurrence resumes after all handlers that did not
  yield.

For example, a property write returns after its `Changed` handlers have either
run to completion or yielded.

### 7.3 Deferred dispatch and the queue

`Deferred` means:

- when an occurrence is produced, the host appends one entry per live connection
  to the per-context deferred queue, in connection order; `Once` removes its
  connection at this point and appends at most one entry;
- the code that produced the occurrence continues immediately; no handler runs;
- the queue is FIFO across all signals; occurrences produced by different
  threads are appended in production order ("deferred threads are accumulated",
  C1);
- at the next resumption point the queue is drained to exhaustion. Entries
  appended by a running handler (another event, another `task.defer`) go to the
  back of the same drain and run before the resumption point ends (C1, C2);
- a deferred handler sees the world after the triggering change, because the
  state change completed before the queue was drained (S12);
- `Disconnect` removes the connection's pending entries; `Destroy` on the
  signal's instance disconnects the connection but does **not** remove pending
  entries, which still run (S12);
- a `Once` invocation already queued still runs even though `Once` disconnected
  the connection at enqueue time. Explicit `Disconnect` is the only operation
  that cancels queued invocations (decision in item 35).

Signal occurrences and `task.defer` jobs share the deferred queue. Within one
resumption point they run in the order they were appended. If a `task.defer` is
called while the queue is being drained, its job runs later in the same drain
(C2).

### 7.4 Resumption points and waiting threads

Waiting threads resume only at a resumption point. The public list of example
points is (S12):

- input processing;
- `RunService.PreRender` (client);
- `RunService.PreAnimation` (client);
- `RunService.PreSimulation`;
- `RunService.PostSimulation`;
- `RunService.Heartbeat`;
- `DataModel:BindToClose`;
- waiting-script resumption: `wait`, `task.wait`, `spawn`, `task.spawn`,
  `delay`, `task.delay`, and module-completion requester resumption.

A `task.wait(0)` and a `task.delay(0, f)` resume at the **next** Heartbeat, not
inside the current slice (S14). A `task.spawn` is not a wait; it resumes its
thread immediately.

At a resumption point the canonical order is section 3.2: deferred queue first,
then runnable threads, then due timers; after each thread yields, a non-empty
deferred queue is drained before the next thread. Consequently:

- a deferred handler queued before a `task.wait` return runs before the waiter
  returns, matching the documented advice to yield until the event has fired
  (S12);
- a handler resumed from the deferred queue can itself defer more work, and that
  work runs before the waiter if it was appended during the same drain;
- immediate handlers can run inside the deferred drain (for example a
  non-ancestry signal under `AncestryDeferred`), nesting inside the current
  drain entry.

### 7.5 Destruction, disconnection and queued work

The connection lifecycle in deferred mode is a frequent source of differences:

| Action | Connection list | Already-queued invocations |
|---|---|---|
| `Disconnect` | removed | removed |
| `Once` fires | removed at occurrence time | its one invocation remains and runs |
| owning instance `Destroy` | disconnected | still run |
| signal/instance destruction with immediate signals | disconnected synchronously | not applicable |
| context shutdown | disconnected | dropped |

This follows S12's explicit statement that only `Disconnect` drops pending
handler invocations while `Destroy` still runs them. The DOM spec records the
same rule for instance signals (`docs/spec/dom-instance.md` section 8.5).

### 7.6 Re-entrancy limit

The engine limits chained event dispatch and deferred resumption to depth 10;
exceeding it produces the error "Maximum re-entrancy depth (10) exceeded"
(S12, C1). The canonical model is a **generation depth**, not a call-stack
depth:

- each thread carries a current generation depth; a script's main thread starts
  at depth 0, a signal-handler thread starts at the occurrence's stamp, a
  deferred job starts at its stamp, and `task.spawn` inherits the caller's
  depth; a `task.wait`/`task.delay` resumption keeps the thread's existing
  depth;
- producing a signal occurrence or calling `task.defer` from code at depth `d`
  stamps the new unit at depth `d + 1`. This stamp is carried by the queued
  entry, even if the producer yields or returns before the entry runs;
- every handler of one occurrence runs at the occurrence's stamped depth, so a
  signal with many connections does not consume the limit by itself;
- immediate dispatch runs the handlers at `d + 1`; if a handler fires another
  event, that occurrence is stamped `d + 2`, and so on;
- a deferred handler that fires another event or defers more work stamps the
  new entry at its own depth plus one; the stamp survives the yield and the
  queue drain. This is why a `task.defer` chain that yields between steps still
  reaches the limit (C2);
- `task.spawn` does not stamp a new generation: the spawned thread runs at the
  caller's current depth. If it dispatches an event, that occurrence is stamped
  one deeper; a script start job also does not add a generation;
- a `task.defer` or signal occurrence that would be stamped at depth 11 raises
  immediately in the code attempting it; the occurrence is not delivered and
  the defer is not queued;
- the error is a normal script error: it can be caught by `pcall`; if uncaught,
  it terminates the current thread and is reported by section 10.

Depth 10 is allowed; only attempts to create a depth-11 unit fail. The exact
engine attribution of the error (producer versus queue) is listed in item 45.

## 8. The `task` library

`task` is a host-provided table (S14). Its functions are ordinary functions;
`task` itself is not an `Instance`. `typeof(task) == "table"` and
`type(task.spawn) == "function"`.

### 8.1 `task.spawn`

`task.spawn(functionOrThread, ...)` returns the thread (S14):

- a function is wrapped in a new thread; a thread is resumed directly;
- the call resumes the thread immediately, nested inside the caller;
- arguments after the first become the function's arguments or the resume
  values;
- if the spawned thread yields, control returns to the caller; the thread stays
  suspended;
- an error in the spawned thread is reported and terminates only that thread;
  the caller continues;
- resuming a dead thread raises;
- the spawned thread runs in the caller's serial/parallel phase (S14); in a
  serial-only host it is always serial.

### 8.2 `task.defer`

`task.defer(functionOrThread, ...)` returns a thread and appends a job to the
deferred queue (S14):

- the job does not run until the queue is drained;
- it is appended at the back, after any signal occurrences already queued;
- if called from inside a deferred drain, the job runs later in the same drain
  (C2);
- otherwise it runs at the end of the current resumption point, after the
  calling script yields or returns;
- errors are reported when the job runs and do not propagate to the deferring
  code;
- the re-entrancy rules of 7.6 apply.

`task.defer` is not `task.spawn`: the caller continues before the job runs.

### 8.3 `task.delay`

`task.delay(duration, functionOrThread, ...)` returns a thread and schedules it
for the first Heartbeat at which at least `duration` seconds have elapsed since
the call (S14):

- `duration = 0` means the next Heartbeat, not the current slice;
- there is no legacy throttling; the function is guaranteed to run on that
  Heartbeat if it is still alive;
- negative durations are treated as zero;
- a non-number duration or a non-function/non-thread target raises;
- cancelling the returned thread before it runs prevents it;
- errors are reported at the delayed resumption; they do not propagate to the
  scheduling code.

The actual elapsed time can be measured with `os.clock()`; this host uses the
context's monotonic simulated time.

### 8.4 `task.wait`

`task.wait(duration?)` yields the current thread and returns the actual elapsed
time in seconds (S14):

- the default duration is 0;
- the thread resumes at the first Heartbeat at or after `duration` seconds have
  elapsed since the call;
- duration 0 resumes at the next Heartbeat, never in the current slice;
- negative durations are treated as zero;
- a non-number duration raises; NaN is an error and positive infinity never
  resumes (decision in item 52);
- the return value is the measured elapsed time, including any scheduling
  lateness; it is a number and never carries extra values;
- cancelling the thread or destroying its script prevents the resume.

`task.wait` does not throttle and does not return the engine uptime (unlike the
legacy `wait`).

### 8.5 `task.cancel`

`task.cancel(thread)` cancels a thread (S14):

- the thread is closed: `coroutine.status(thread)` becomes `"dead"`, and neither
  the scheduler nor `coroutine.resume` may resume it;
- pending timers, runnable entries and deferred jobs for the thread are removed;
- a thread that is currently running, or that is an ancestor of the currently
  running thread through a resume chain, cannot be cancelled and raises;
- cancelling an already-finished or already-cancelled thread is a no-op; the
  engine's own cleanup paths cancel a saved thread unconditionally;
- cancelling a suspended thread succeeds; its stack is discarded and any
  `pcall`/`xpcall` frames it was inside never return;
- cancelling a signal-handler thread that is currently queued removes its
  invocation;
- cancelling a `Wait`ing thread removes the hidden connection.

The exact error object is a script error; tests assert failure, not text.

### 8.6 `task.synchronize` and `task.desynchronize`

These functions switch between the serial and parallel phases of an Actor-owned
script (S14, S17):

- only scripts descending from an `Actor`, or modules required by such a script,
  may call them; otherwise they raise;
- `task.desynchronize()` in a serial phase yields until the next parallel phase
  and returns immediately in a parallel phase;
- `task.synchronize()` in a parallel phase yields until the next serial phase
  and returns immediately in a serial phase;
- `require` in a parallel phase raises;
- the phase change is a scheduling point, not a new thread: the same thread
  resumes later.

A host that runs phases sequentially still exposes the transitions; the phase
boundaries are deterministic, but no concurrency is promised by this spec.

### 8.7 Legacy scheduling globals

The deprecated `wait`, `spawn` and `delay` globals remain available for
compatibility (S16):

| Global | Behaviour |
|---|---|
| `wait(seconds?)` | yields; throttled to the engine's minimum scheduler interval (at least 29 ms); returns the actual elapsed time and the total engine uptime, in that order |
| `spawn(callback)` | runs `callback` on a new thread at a later scheduler update, not immediately; passes elapsed time since the call and total engine uptime |
| `delay(seconds, callback)` | schedules `callback` after the delay, with the same minimum interval; the callback gets no extra arguments |

They map to the same timer and runnable machinery as `task.delay`/`task.wait`,
with the documented throttling. New code should use the `task` library. The
legacy functions do not participate in the `SignalBehavior` queue except through
the events they fire.

## 9. Global environment

### 9.1 Provider marking

The host must expose the standard Luau libraries and globals unchanged except
where S15/S16 describe a Roblox difference. The following table marks the
provider. "Luau" means the open-source VM supplies the implementation and this
host only exposes it; "Host" means `rbx-script` supplies it; "Luau + host" means
the Luau implementation is used with a host-provided value or override.

| Name | Provider | Notes |
|---|---|---|
| `game` | Host | the context's `DataModel` |
| `workspace` | Host | same object as `game:GetService("Workspace")` |
| `script` | Host | owning chunk's `LuaSourceContainer` (3.3) |
| `_G`, `shared` | Host | VM-wide shared tables, one pair per context |
| `Enum` | Host | enum lookup (9.3) |
| `Instance` | Host | `Instance.new`, `Instance.fromExisting` (9.4) |
| `typeof` | Luau + host | Luau's `luaB_typeof`; the host sets `__type` on its userdata (9.5) |
| `print`, `warn` | Luau + host | `print` is Luau's; the host overrides output format; `warn` is host-added (S16) |
| `require` | Host | section 5 |
| `task` | Host | section 8 |
| `tick`, `time`, `elapsedTime`, `ypcall`, `settings`, `UserSettings`, `version`, `plugin` | Host | `plugin` only in a plugin context; `settings`/`UserSettings` are minimal settings objects; `version` is the reflection client version. `time` and `elapsedTime` are simulated uptime, `tick` is the simulated Unix timestamp (fixed epoch plus uptime). `ypcall` is `pcall` that returns every result |
| `assert`, `error`, `pcall`, `xpcall`, `next`, `pairs`, `ipairs`, `select`, `type`, `tostring`, `tonumber`, `rawequal`, `rawget`, `rawlen`, `rawset`, `unpack`, `newproxy`, `gcinfo` | Luau | L1 |
| `getmetatable`, `setmetatable` | Luau + host | Luau's implementation for every value. An instance gets a per-instance metatable table whose `__index`, `__newindex` and `__tostring` are consulted after ordinary member lookup; see `docs/spec/script-api.md` |
| `_VERSION` | Luau | `"Luau"` (S15) |
| `getfenv`, `setfenv`, `collectgarbage` | Luau | present but deprecated/restricted; no `__gc`, no finalizers |
| `loadstring` | Luau + host | disabled unless the server enables it; never loads bytecode (S15) |
| `math`, `table`, `string`, `coroutine`, `bit32`, `utf8`, `buffer`, `vector` | Luau | L1; the host may sandbox individual members |
| `os` | Luau + host | `time`, `date`, `clock` and `difftime` only; no process or file operations (L2). `clock` is simulated uptime; `time` and `date` use the fixed simulated epoch plus uptime |
| `debug` | Luau | `debug.info`, `debug.traceback` and the library's sandboxed members; used by error reporting |
| `io`, `package`, `dofile`, `loadfile` | absent | removed by Luau for sandboxing (L2) |
| `string.dump` | absent | bytecode exposure is removed (L2) |

`game`, `workspace`, `script`, `Enum`, `Instance` and the datatype constructor
tables are ordinary fields of each chunk's environment; a script may shadow or
overwrite them in its own environment, which does not affect other chunks. The
host itself always uses its own references.

The simulated epoch for `os.time` and `os.date` is `2026-12-11T00:00:00Z`
(Unix `1796947200`). Two runs with the same frame schedule produce the same
timestamps; the host never reads a wall clock.

Every class member in the reflection database is present in the environment
even when its engine behaviour is not implemented. A declared function or
callback without a dedicated implementation is a Luau function that raises
`<Class>.<Member> is not implemented`; a declared property with no stored value
reads its default or declared-type fallback. The access rules, globals and
coverage harness are specified in `docs/spec/script-api.md`.

### 9.2 `_G` and `shared`

Each context has one `_G` table and one `shared` table. Both persist for the
lifetime of the context and are visible to every script in it. `_G` and `shared`
are separate tables: writing one does not write the other. They start empty;
they do not expose the host globals through indexing. Values stored in them are
kept alive by the table. This is a canonical decision because the public
reference only says that both are shared and serve the same purpose (S15, S16;
decision in item 59).

### 9.3 `Enum`

`Enum` is a host datatype namespace:

- `Enum.<EnumName>` returns the enum object; an unknown name raises;
- `Enum.<EnumName>.<ItemName>` returns the `EnumItem`; an unknown item raises;
- `EnumItem.Name` is a string, `EnumItem.Value` is an integer, and
  `EnumItem.EnumType` is its enum object (S22);
- `Enum:GetEnumItems()` returns the items in the reflection database's declared
  order; `FromName`/`FromValue` return `nil` for an absent item;
- enum names and item names are case-sensitive;
- `typeof(enumItem) == "EnumItem"`; the enum object's own type name is `"Enum"`;
- `Enum` values are immutable and compare by identity (the same item object is
  returned for repeated lookups).

The concrete enum set comes from `rbx-reflection`; this spec only defines the
script-visible access rules.

### 9.4 `Instance`

`Instance.new(className, parent?)` (S21):

- `className` must be a string naming a class that exists and is creatable
  (`NotCreatable` and service classes are refused);
- the new instance has the class's defaults, no children, and `Parent == nil`;
- when `parent` is supplied, the standard `Parent` assignment runs, including
  its signals; the returned instance is the new object;
- an invalid class, a service, an abstract class, or a non-`Instance` parent
  raises and creates nothing;
- extra arguments raise.

`Instance.fromExisting(existingInstance)` creates a new object of the same class
with the existing object's property values, no descendants, and regardless of
the source's `Archivable` (S21). `Instance.new` and `fromExisting` cannot create
`DataModel`, services, or classes not present in reflection.

DOM construction details, defaults, and parent-assignment signals are owned by
`docs/spec/dom-instance.md`.

### 9.5 `typeof`

`typeof` is Luau's standard function (L1, L3): for host-defined userdata it
returns the metatable's `__type` string, except that `newproxy` userdata always
reports `"userdata"`. The host must set `__type` on every Roblox datatype. The
canonical names are:

| Value | `typeof` |
|---|---|
| `nil` | `"nil"` |
| boolean | `"boolean"` |
| number | `"number"` |
| string | `"string"` |
| table | `"table"` |
| function | `"function"` |
| thread | `"thread"` |
| buffer | `"buffer"` |
| vector | `"vector"` |
| `Instance` | `"Instance"` |
| `RBXScriptSignal` | `"RBXScriptSignal"` |
| `RBXScriptConnection` | `"RBXScriptConnection"` |
| `Enum` object / `EnumItem` | `"Enum"` / `"EnumItem"` |
| `Vector2`, `Vector3` | `"Vector2"`, `"Vector3"` |
| `Vector2int16`, `Vector3int16` | `"Vector2int16"`, `"Vector3int16"` |
| `CFrame` | `"CFrame"` |
| `Color3` | `"Color3"` |
| `UDim`, `UDim2` | `"UDim"`, `"UDim2"` |
| `Rect` | `"Rect"` |
| `NumberRange` | `"NumberRange"` |
| `NumberSequence`, `ColorSequence` | `"NumberSequence"`, `"ColorSequence"` |
| `Ray` | `"Ray"` |
| `Region3`, `Region3int16` | `"Region3"`, `"Region3int16"` |
| `Faces`, `Axes` | `"Faces"`, `"Axes"` |
| `BrickColor` | `"BrickColor"` |
| `Font`, `Content` | `"Font"`, `"Content"` |
| `SharedString` | `"SharedString"` |
| `UniqueId` | `"UniqueId"` |
| `CustomPhysicalProperties` | `"CustomPhysicalProperties"` |

`ProtectedString` and `ContentId` values are presented to scripts as ordinary
strings (`typeof` returns `"string"`). `Color3uint8`, `EnumValue`,
`SecurityCapabilities`, `Tags` and `Attributes` are storage/property forms, not
script-visible datatypes. `type(instance)` remains `"userdata"` and
`type(enumItem)` remains `"userdata"`; only `typeof` differentiates them (S16).

### 9.6 Datatype constructors

These globals are tables with constructor functions. The owning spec defines
value behavior, coercion, rounding, equality and errors; this section defines
the host surface and defaults.

| Global | Canonical constructors | Owner |
|---|---|---|
| `Vector2` | `new(x?, y?)`, `zero`, `one`, `xAxis`, `yAxis` | R3 (`math-vectors.md`) |
| `Vector3` | `new(x?, y?, z?)`, `zero`, `one`, `xAxis`, `yAxis`, `zAxis` | R3 |
| `Vector2int16` | `new(x?, y?)` | R3 |
| `Vector3int16` | `new(x?, y?, z?)` | R3 |
| `CFrame` | `new(...)`, `lookAt`, `fromMatrix`, `fromEulerAnglesXYZ`, `fromEulerAnglesYXZ`, `Angles`, `fromOrientation`, `fromAxisAngle` | R3 (`math-cframe.md`) |
| `Color3` | `new(r?, g?, b?)`, `fromRGB`, `fromHSV`, `fromHex` | R3 (`math-color-udim.md`) |
| `UDim` | `new(scale?, offset?)` | R3 |
| `UDim2` | `new(xScale?, xOffset?, yScale?, yOffset?)`, `fromScale`, `fromOffset`; two-`UDim` form | R3 |
| `Rect` | `new(minX?, minY?, maxX?, maxY?)`, two-`Vector2` form | R3 |
| `NumberRange` | `new(min, max?)` | R3 |
| `NumberSequence` | `new(constant)`, `new(endpoint0, endpoint1)`, `new(keypoints)` | R3 |
| `ColorSequence` | `new(constant)`, `new(endpoint0, endpoint1)`, `new(keypoints)` | R3 |
| `Ray` | `new(origin?, direction?)`, defaults `Vector3.zero` | S23 |
| `Region3` | `new(min?, max?)`, defaults `Vector3.zero`; `Size`, `CFrame` | S23 |
| `Region3int16` | `new(min?, max?)`, integer vectors | S23 + R1 |
| `Faces` | `new(...NormalId)`, bit set | R1 (`formats-binary.md` for bits) |
| `Axes` | `new(...Axis)`, bit set | R1 |
| `BrickColor` | `new(number)`; string and RGB forms require the palette | S23 (open item 63) |
| `Instance` | `new(className, parent?)`, `fromExisting(instance)` | 9.4 |
| `Enum` | not constructible | 9.3 |

Constructor rules shared by the table:

- omitted optional arguments take the documented default (usually zero);
- missing required arguments raise a Luau argument-count error;
- a value of the wrong type raises; no constructor silently coerces a string to
  a number except through Luau's ordinary numeric rules where the owning spec
  says so;
- constructors return new immutable values; they never return `nil`;
- `BrickColor.new(number)` stores the number in the `BrickColor` value; an
  unknown number yields the default "Medium stone grey" value (194) per S23;
  the name/RGB forms need the palette table and are not part of the initial
  host (item 63);
- `Faces`/`Axes` reject duplicate or unknown enum items by the rules in R1;
- math value constructors convert Luau `number` (f64) to the stored width
  defined by the owning spec.

`Font`, `Content`, `TweenInfo`, `DateTime`, `Random`, `SharedTable`, `Vector3`
library functions and other datatypes not listed here are present only when
their owning subsystem implements them; their absence must not be emulated by a
placeholder constructor. `typeof` names for the contract's value types are
reserved as in 9.5.

### 9.7 Output functions

`print(...)` writes one output line. Arguments are converted with `tostring`
semantics (including `__tostring`), `nil` prints as `nil`, and adjacent values
are separated by a single space. `print` returns nothing. Luau's implementation
uses a tab separator (L1); the host uses a space to match the documented Roblox
example `Hello 42 true nil` (S15). The host's output sink is deterministic and
does not include timestamps for `print`.

`warn(...)` uses the same conversion and joining rule, but writes a warning
record: it has no return value and the host log marks it as a warning (S16). In
Studio the text is yellow and timestamped; the timestamp and styling are host
metadata, not part of the Luau value stream.

## 10. Error reporting

### 10.1 Error values and location

Luau's `error(value, level?)` keeps the error object unchanged. When `value` is
a string and `level` is not 0, Luau prepends the call-site location; level 1 is
the caller of `error`, level 2 the caller's caller, and level 0 adds no location
(S15, L1). `assert(false, message)` raises the same way with the default
`"assertion failed!"` message.

A script error object can be any Luau value. `pcall` returns `false` plus that
object; `xpcall` passes it to the handler and returns the handler's first result.
The host does not stringify error objects that are caught.

When the host reports an uncaught error, it produces a **message string** and a
**stack trace string**:

- if the error object is a string, the message is that string;
- otherwise the message is `tostring(errorObject)` (a table prints as
  `table: 0x...`);
- a source location has the canonical form `<full name>:<line>: <message>`,
  where `<full name>` is the failing chunk's `LuaSourceContainer:GetFullName()`;
  the public examples show this shape (S5, S15);
- the stack trace lists the call frames from the innermost frame outward,
  separated by newlines; the exact frame formatting is host-defined and tests
  must only assert that it is non-empty and mentions the failing script.

### 10.2 What is reported

| Failure | Thread effect | Reported to host log | `ScriptContext.Error` |
|---|---|---|---|
| compile error in a script's `Source` | no thread is created | yes, with script and location | yes (decision in item 67) |
| uncaught error in a script's main thread | that thread terminates; script becomes finished | yes | yes |
| uncaught error in a signal handler | only that handler thread terminates; other handlers continue (S20) | yes | yes |
| uncaught error in `task.spawn` | only the spawned thread terminates | yes | yes |
| uncaught error in `task.defer`/`task.delay`/`task.wait` resumption | that thread terminates | yes | yes |
| error in a module | propagates to the requirer; if uncaught there, the requirer's thread terminates | yes, when uncaught | yes |
| watchdog timeout | the running thread is aborted | yes | **no** (S5) |
| error in a `ScriptContext.Error` handler | that handler terminates | yes | no recursive `Error` fire |

`ScriptContext.Error(message, stackTrace, script)` is an ordinary signal:

- `message` is the message string;
- `stackTrace` is the formatted trace;
- `script` is the `LuaSourceContainer` whose chunk was executing (the module for
  an error inside module code, not the requirer);
- it follows `Workspace.SignalBehavior` like every other signal, so under
  `Deferred` the error report itself is queued (decision in item 48);
- errors raised by the execution watchdog do not fire it (S5).

The event is not fired for caught errors. Merely calling `pcall` or
`xpcall` and handling the error produces no report.

### 10.3 Watchdog

The host may expose `ScriptContext:SetTimeout(seconds)` (S5). A positive value
sets a per-slice execution budget; a thread that runs longer than the budget
without yielding is aborted with the canonical message
`Script timeout: exhausted allowed execution time`. A value of 0 disables the
watchdog. The default is 0. Watchdog aborts do not fire `ScriptContext.Error`
(S5). The exact checkpoint granularity is host-defined (item 72).

### 10.4 Error isolation

An uncaught error never unwinds past the thread in which it occurred:

- a script error does not stop other scripts;
- a handler error does not stop the occurrence or the producing code;
- a deferred handler error does not stop the rest of the deferred drain;
- a `task.spawn` error does not propagate to the spawning code;
- a module error does propagate through the `require` call in the same thread,
  because `require` is an ordinary Luau call; it becomes isolated only at the
  next thread boundary.

The engine continues running after uncaught errors. Scripts that did not fail
are unaffected by the failure except through the state the failing script had
already changed.

## 11. Test vectors

The vectors are small Luau scripts with a host fixture. They assume the
following harness:

- a server context is booted with the listed instances already in the tree;
- `boot` runs the initial-resumption point; `advance(t)` advances simulated time
  by `t` seconds and runs the Heartbeat resumption point(s). Control operations
  between scripts are host-side property writes or destroys;
- `print` output is captured in order, joined with one space per argument; host
  error records go to a separate channel and are asserted separately;
- unless a vector sets `SignalBehavior`, the default is `Immediate`;
- names such as `ServerScriptService.S` are illustrative full names; the
  fixture names the instances exactly as shown;
- equality of a signal object is object identity, not a structural comparison;
- `BindableEvent` is used as a convenient script-visible signal source: its
  `Event` follows the same signal rules and `Fire(...)` produces one occurrence
  under the current `SignalBehavior`; table arguments are copied at the boundary
  and metatables are dropped (S20);
- an "error" assertion means `pcall` returned `false` or the host reported an
  error; tests do not assert exact engine message text unless stated.

### T1. Start is queued, not synchronous

Fixture: `ServerScriptService.Controller` and `ServerScriptService.S`, both
`Script`, both present at boot, in that child order. `S` is created with
`Disabled = true`; its source is `print("S start")`. `Controller` source:

```lua
print("controller before")
game:GetService("ServerScriptService").S.Enabled = true
print("controller after")
```

Expected output order:

```
controller before
controller after
S start
```

Assertions: `S` had not run when the `Enabled = true` assignment returned; its
start job ran at the next resumption point, after `Controller` finished its
slice. Setting `Enabled = true` again later does not start it a second time.

### T2. `Disabled`/`Enabled` restarts

Fixture: `ServerScriptService.A`, source:

```lua
print("A", "start", script.Enabled)
local n = 0
while true do
    n += 1
    print("A", "tick", n)
    task.wait(1)
end
```

Driver: boot; `advance(1)`; `A.Disabled = true`; `advance(5)`;
`A.Disabled = false`; `advance(1)`; `advance(1)`.

Expected output order:

```
A start true
A tick 1
A tick 2
A start true
A tick 1
A tick 2
```

Assertions: while disabled, `A.Enabled == false` and no ticks occur; enabling
does not resume the old thread, it creates a fresh run (the first `A tick 1`
after the second `start`); setting `Disabled` to its current value emits no
signals and does not restart.

### T3. Destroy stops threads; detaching does not

Fixture: two `Script`s in `Workspace`, child order `A` then `B`.

```lua
-- A
print("A start")
workspace.ChildRemoved:Connect(function(c) print("removed", c.Name) end)
task.wait(10)
print("A resumed")
```

```lua
-- B
print("B start")
task.wait(10)
print("B must not print")
```

Driver: boot; `A.Parent = nil`; `B:Destroy()`; `advance(10)`.

Expected output order:

```
A start
B start
removed A
A resumed
```

Assertions: `B`'s thread never resumes; its queued timer and handler invocations
are gone. `A`'s thread continues after detaching; no `A start` occurs a second
time. `A`'s connection to `workspace.ChildRemoved` still exists (it is
disconnected only when `workspace` itself is destroyed, not when `A` moves).

### T4. Container and `RunContext` matrix

Fixture, services created in this order: `Workspace`, `ServerScriptService`,
`ReplicatedFirst`, `ReplicatedStorage`.

| Instance | Class | Context | Source |
|---|---|---|---|
| `Workspace.Legacy` | `Script` | `Legacy` | `print("legacy-workspace")` |
| `Workspace.Local` | `LocalScript` | — | `print("local-workspace")` |
| `ServerScriptService.Legacy` | `Script` | `Legacy` | `print("legacy-sss")` |
| `ReplicatedStorage.Legacy` | `Script` | `Legacy` | `print("legacy-rs")` |
| `ReplicatedStorage.ServerCtx` | `Script` | `Server` | `print("server-rs")` |
| `ReplicatedStorage.ClientCtx` | `Script` | `Client` | `print("client-rs")` |
| `ReplicatedStorage.Local` | `LocalScript` | — | `print("local-rs")` |
| `ReplicatedFirst.Local` | `LocalScript` | — | `print("local-rf")` |

Server expected output order:

```
legacy-workspace
legacy-sss
server-rs
```

Client expected output order:

```
local-rf
client-rs
```

Assertions: `Workspace.Local`, `ReplicatedStorage.Local`,
`ReplicatedStorage.Legacy`, `ReplicatedStorage.ClientCtx` (server) and
`ReplicatedStorage.ServerCtx` (client) produce no server/client output
respectively; a `LocalScript` in `ReplicatedStorage` does not run. Setting
`ReplicatedStorage.Local.RunContext = Enum.RunContext.Server` raises and leaves
the value `Legacy`.

### T5. `script` is lexical

Fixture: `ReplicatedStorage.M` (`ModuleScript`) and
`ServerScriptService.S` (`Script`).

```lua
-- M
print("M chunk", script:GetFullName())
return function()
    print("M fn", script:GetFullName())
end
```

```lua
-- S
print("S chunk", script:GetFullName())
local f = require(script.Parent.Parent.ReplicatedStorage.M)
f()
```

Expected output order:

```
S chunk ServerScriptService.S
M chunk ReplicatedStorage.M
M fn ReplicatedStorage.M
```

Assertions: the returned function keeps the module's `script` and environment;
reassigning `script` inside the module would affect only the module's chunk.

### T6. Module caching and identity

Fixture: `ReplicatedStorage.M`, `ServerScriptService.S1`, `ServerScriptService.S2`,
in child order `S1`, `S2` under the service.

```lua
-- M
print("M run")
return { n = 0 }
```

```lua
-- S1
local M = require(game.ReplicatedStorage.M)
M.n += 1
print("S1", M.n, rawequal(M, require(game.ReplicatedStorage.M)))
```

```lua
-- S2
local M = require(game.ReplicatedStorage.M)
M.n += 1
print("S2", M.n, rawequal(M, require(game.ReplicatedStorage.M)))
```

Expected output order (server):

```
M run
S1 1 true
S2 2 true
```

Assertions: `M` runs once for the whole context; both scripts receive the same
table identity; the client context runs its own copy of `M` once.

### T7. A yielding module and concurrent requires

Fixture: `ReplicatedStorage.M`, `ServerScriptService.S1`, `S2`.

```lua
-- M
print("M start")
task.wait(1)
print("M end")
return "value"
```

```lua
-- S1 and S2, with the label substituted
print(label, "before")
local v = require(game.ReplicatedStorage.M)
print(label, v)
```

Driver: boot; `advance(1)`.

Expected output order:

```
S1 before
M start
S2 before
M end
S1 value
S2 value
```

Assertions: both requesters receive the same cached value; `S2` did not re-run
`M`; requesters resume in require order.

### T8. Require cycle

Fixture: `ReplicatedStorage.A`, `ReplicatedStorage.B`, `ServerScriptService.S`.

```lua
-- A
print("A start")
local B = require(script.Parent.B)
print("A end")
return "A"
```

```lua
-- B
print("B start")
local A = require(script.Parent.A)
print("B end")
return "B"
```

```lua
-- S
print("S before")
local ok, err = pcall(require, game.ReplicatedStorage.A)
print("S after", ok, typeof(err))
```

Expected output order:

```
S before
A start
B start
S after false string
```

Assertions: neither `A end` nor `B end` prints; no hang; the module cache has no
value for `A` or `B`; a later require retries. The public page's "hang" wording
is a known divergence (12.5).

### T9. Module errors are not cached; arity is enforced

Fixture: `ReplicatedStorage.E`, `ReplicatedStorage.Z`, `ServerScriptService.S`.

```lua
-- E
print("E run")
error("boom")
```

```lua
-- Z
print("Z run")
return
```

```lua
-- S
local E = game.ReplicatedStorage.E
local Z = game.ReplicatedStorage.Z
local ok, err = pcall(require, E)
print("E1", ok, tostring(err):find("boom") ~= nil)
ok, err = pcall(require, E)
print("E2", ok, tostring(err):find("boom") ~= nil)
ok, err = pcall(require, Z)
print("Z", ok, tostring(err):find("exactly one value") ~= nil)
```

Expected output order:

```
E run
E1 false true
E run
E2 false true
Z run
Z false true
```

Assertions: each failed require of `E` re-runs it; `Z` raises the arity error;
neither failure is cached. A module that does `return nil` is valid and is
cached as the value `nil`.

### T10. Require-by-string resolution

Fixture: `ReplicatedStorage.Shared.Sibling`, `ReplicatedStorage.Shared.Nest.Child`,
`ReplicatedStorage.Shared.Nest.Deep.Target` (all `ModuleScript`), and
`ReplicatedStorage.S` (`Script`, `RunContext = Server`) with a child
`SelfMod` containing the same kind of source. Each module prints `load <name>`
and returns its name; `S` prints its own output.

```lua
-- S
print("S")
print(require("./Shared/Sibling"))
print(require("@game/ReplicatedStorage/Shared/Sibling"))
print(require("./Shared/Nest/Child"))
print(require("../ReplicatedStorage/Shared/Nest/Deep/Target"))
print(require("@self/SelfMod"))
local ok = pcall(require, "./Shared/Nope")
print("missing", ok)
```

Expected output order:

```
S
load sibling
sibling
sibling
load child
child
load target
target
load self
self
missing false
```

Assertions: `./`, `../`, `@self/` and `@game/` resolve as in 5.3; resolution is
case-sensitive and non-blocking; the same instance reached by two paths is
cached.

### T11. Connection order, `Once`, `Disconnect`, `Connected`, new connections

```lua
local be = Instance.new("BindableEvent")
local sig = be.Event
local c1 = sig:Connect(function(x) print("A", x) end)
local c2 = sig:Connect(function(x) print("B", x) end)
be:Fire(1)
c1:Disconnect()
c1:Disconnect()
be:Fire(2)
print("conn", c1.Connected, c2.Connected)
local c3 = sig:Once(function(x) print("C", x) end)
be:Fire(3)
print("once", c3.Connected)
be:Fire(4)
local c4 = sig:Connect(function(x)
    print("D", x)
    if x == 5 then
        sig:Connect(function(y) print("E", y) end)
    end
end)
be:Fire(5)
be:Fire(6)

local be2 = Instance.new("BindableEvent")
local cB
be2.Event:Connect(function()
    print("A2")
    cB:Disconnect()
end)
cB = be2.Event:Connect(function() print("B2") end)
be2:Fire()
print("after2")
```

Expected output order:

```
A 1
B 1
B 2
conn false true
B 3
C 3
once false
B 4
B 5
D 5
B 6
D 6
E 6
A2
after2
```

Assertions: handlers run in connection order; `Disconnect` is idempotent;
`Once` disconnects before its handler and never fires twice; a connection made
during an occurrence (`E`) does not receive that occurrence but does receive the
next; a connection disconnected by an earlier handler (`B2`) is skipped.
`Connected` is `false` for the disconnected and once-fired connections.

### T12. Handler errors are isolated and reported through `ScriptContext.Error`

Fixture: `ServerScriptService.ErrHost`, `SignalBehavior = Deferred` set at the
top of the script.

```lua
workspace.SignalBehavior = Enum.SignalBehavior.Deferred
local ScriptContext = game:GetService("ScriptContext")
ScriptContext.Error:Connect(function(message, trace, script)
    print("error signal", script.Name,
        tostring(message):find("handler boom") ~= nil,
        #trace > 0)
end)
local be = Instance.new("BindableEvent")
be.Event:Connect(function()
    print("h1 before")
    error("handler boom")
end)
be.Event:Connect(function() print("h2 ran") end)
be:Fire()
print("after fire")
```

Expected print order:

```
after fire
h1 before
h2 ran
error signal ErrHost true true
```

Assertions: `h2` still runs after `h1` errors; the error is reported as its own
deferred occurrence, queued behind the two handlers; the producing script
continues after `Fire`; the error log has a message containing `handler boom`
and a non-empty trace. Replacing `Deferred` with `Immediate` moves `h1`, the
error signal and `h2` before `after fire`, in that order.

### T13. `Wait` and resumption order

Immediate variant:

```lua
local be = Instance.new("BindableEvent")
print("before")
task.spawn(function()
    local a, b = be.Event:Wait()
    print("wait1", a, b)
end)
task.spawn(function()
    print("wait2", be.Event:Wait())
end)
print("firing")
be:Fire(10, 20)
print("after")
```

Expected output order with `Immediate`:

```
before
firing
wait1 10 20
wait2 10
after
```

Expected output order with `Deferred` (set before the script starts or at its
top):

```
before
firing
after
wait1 10 20
wait2 10
```

Assertions: `Wait` returns all event arguments; waiters resume in registration
order; immediate waiters resume inside `Fire`, deferred waiters after the
producer yields. A waiting thread cancelled by `task.cancel` never resumes.

### T14. Deferred signal order and nested deferral

```lua
workspace.SignalBehavior = Enum.SignalBehavior.Deferred
local folder = Instance.new("Folder")
folder.Name = "F"
folder.ChildAdded:Connect(function(c)
    print("child1", c.Name, #folder:GetChildren())
end)
folder.ChildAdded:Connect(function(c)
    task.defer(function() print("child2 deferred", c.Name) end)
end)
print("before")
local p = Instance.new("Part")
p.Name = "P"
p.Parent = folder
print("after")
task.wait()
print("resumed")
```

Expected output order:

```
before
after
child1 P 1
child2 deferred P
resumed
```

Assertions: both handlers are queued by the parent assignment, not run inside
it; they see the post-change state (`#folder:GetChildren() == 1`); the
`task.defer` appended by the second handler runs in the same drain and before
the waiter resumes. `task.wait` resumes at the next Heartbeat.

### T15. `AncestryDeferred` defers only ancestry events

```lua
workspace.SignalBehavior = Enum.SignalBehavior.AncestryDeferred
local folder = Instance.new("Folder")
folder.ChildAdded:Connect(function(c) print("added", c.Name) end)
folder:GetPropertyChangedSignal("Name"):Connect(function() print("name") end)
print("before")
local p = Instance.new("Part")
p.Name = "P"
folder.Name = "Renamed"
p.Parent = folder
print("after")
task.wait()
print("resumed")
```

Expected output order:

```
before
name
after
added P
resumed
```

Assertions: the name change runs its handler immediately; the ancestry change
is deferred to the resumption point; the deferred handler sees the final name
and parent state.

### T16. `task.spawn`, `task.defer`, `task.delay`, `task.wait` ordering

```lua
print("one")
task.defer(function(x) print("defer", x) end, "d")
task.spawn(function() print("spawn") end)
print("two")
task.wait()
print("wait")
task.defer(function() print("defer2") end)
task.delay(0, function() print("delay0") end)
print("three")
```

Driver: run to completion of the script's first slice, then `advance(0)` to
process the next Heartbeat, then `advance(1)` to make the zero delay due.

Expected output order:

```
one
spawn
two
defer d
wait
three
defer2
delay0
```

Assertions: `task.spawn` is nested and runs before `two`; `task.defer` waits
until the current slice yields; the pre-existing deferred entry runs before the
`task.wait` timer; a `task.delay(0, ...)` scheduled after the wait is due on the
following Heartbeat.

### T17. `task.cancel`

```lua
local t = task.delay(1, function() print("must not run") end)
print("scheduled", coroutine.status(t))
task.cancel(t)
print("cancelled", coroutine.status(t))
print("self", pcall(task.cancel, coroutine.running()))
print("again", pcall(task.cancel, t))
```

Expected output order:

```
scheduled suspended
cancelled dead
self false
again true
```

Assertions: a cancelled thread is dead and never runs; cancelling the current
thread raises; cancelling an already-dead thread succeeds and changes nothing (item 50);
a `Wait`/handler thread cancelled while suspended is removed from its queue.

### T18. `synchronize`/`desynchronize`

Outside an Actor:

```lua
local ok1 = pcall(task.desynchronize)
local ok2 = pcall(task.synchronize)
print("outside", ok1, ok2)
```

Expected output:

```
outside false false
```

Inside an `Actor` in `Workspace`:

```lua
print("serial")
task.desynchronize()
print("parallel")
task.synchronize()
print("serial2")
```

Expected output order:

```
serial
parallel
serial2
```

Assertions: the functions raise outside an Actor; inside they yield to the next
phase of the requested kind and behave as no-ops in the matching phase. A
`require` while desynchronized raises.

### T19. Global environment and `typeof`

```lua
print(type(game), typeof(game))
print(game == workspace.Parent, workspace == game:GetService("Workspace"))
print(typeof(script), typeof(Instance.new("Folder")))
print(type(Instance.new), type(task.spawn))
local be = Instance.new("BindableEvent")
print(typeof(be.Event), typeof(be.Event:Connect(function() end)))
print(typeof(Vector2.new(1, 2)), typeof(Vector3.new(1, 2, 3)))
print(typeof(CFrame.new()), typeof(Color3.new(1, 0, 0)))
print(typeof(UDim.new(1, 2)), typeof(UDim2.new(1, 2, 3, 4)))
print(typeof(Rect.new(0, 0, 1, 1)), typeof(NumberRange.new(1, 2)))
print(typeof(NumberSequence.new(0)), typeof(ColorSequence.new(Color3.new(1, 0, 0))))
print(typeof(Ray.new()), typeof(Region3.new()))
print(typeof(Enum.Material.Plastic), Enum.Material.Plastic.Name,
    Enum.Material.Plastic.Value)
print(typeof(_G), typeof(shared), _G ~= nil)
```

Expected output order:

```
userdata Instance
true true
Instance Instance
function function
RBXScriptSignal RBXScriptConnection
Vector2 Vector3
CFrame Color3
UDim UDim2
Rect NumberRange
NumberSequence ColorSequence
Ray Region3
EnumItem Plastic 256
table table true
```

Assertions: `typeof` differentiates host userdata while `type` reports
`userdata`; `game`, `workspace` and `script` are the expected objects; `Enum`
items expose `Name`/`Value`; `_G` and `shared` are tables.

### T20. Uncaught error reporting and `warn`

Fixture, child order `C`, `A`, `B` under `ServerScriptService`:

```lua
-- C
local ScriptContext = game:GetService("ScriptContext")
ScriptContext.Error:Connect(function(message, trace, script)
    print("error", script.Name, tostring(message):find("boom") ~= nil, #trace > 0)
end)
print("C ready")
warn("warming up")
```

```lua
-- A
print("A before")
error("boom")
print("A after")
```

```lua
-- B
print("B before")
local ok = pcall(function() error("caught") end)
print("B caught", ok)
print("B after")
```

Expected print order:

```
C ready
A before
error A true true
B before
B caught false
B after
```

The output channel also has one `WARN warming up` record; the error log has one
record for `A` with a message containing `boom` and a non-empty trace.
Assertions: `A after` does not print; `A`'s error does not stop `B`; the caught
error in `B` produces no `ScriptContext.Error`; `warn` does not raise.

Compile-error follow-up: a script whose `Source` contains a syntax error produces
no `print` from that script, produces one host error record with the script's
name, and (canonically) one `ScriptContext.Error` with the same script.

### T21. `RunContext` change drops and restarts the thread

Fixture: `ReplicatedStorage.T` and `ReplicatedStorage.C`, both `Script` with
`RunContext = Server`, in that child order. Placing them in the same service
makes the start order independent of service creation order.

```lua
-- T
print("T", script.RunContext.Name)
task.wait(5)
print("T done")
```

```lua
-- C
print("C start")
local T = script.Parent.T
T.RunContext = Enum.RunContext.Plugin
print("C changed")
task.wait(1)
T.RunContext = Enum.RunContext.Server
print("C back")
```

Driver: boot; `advance(1)`; `advance(5)`.

Expected server output order:

```
T Server
C start
C changed
C back
T Server
T done
```

Assertions: assigning a new `RunContext` while `T` was suspended dropped its
thread, so the original five-second wait never printed `T done`; `Plugin` is not
eligible in the server context, so no new run started; returning to `Server`
started a fresh run, which printed `T Server` again and completed after its own
five seconds. The client context must not print `T` for `Plugin`.

### T22. Deferred `Disconnect` drops pending work; `Destroy` does not

```lua
workspace.SignalBehavior = Enum.SignalBehavior.Deferred
local be = Instance.new("BindableEvent")
local c1 = be.Event:Connect(function() print("c1") end)
local c2 = be.Event:Connect(function() print("c2") end)
be:Fire()
c1:Disconnect()
be:Fire()
be:Destroy()
print("connected", c2.Connected)
```

Expected output order:

```
connected false
c2
c2
```

Assertions: `c1` never runs and `c2` runs twice. The first `Fire` queued `c1`
then `c2`; `Disconnect` removed the pending `c1`. The second `Fire` queued only
`c2`. `Destroy` disconnected `c2` and set `Connected == false`, but the already
queued `c2` invocations still ran (S12, section 7.5). One `Destroying`
occurrence for the `BindableEvent` is produced if a listener is connected; this
vector has none.

## 12. Open questions

Each item names the canonical decision so an implementation can proceed. If new
public evidence appears, the decision should be revisited rather than treated as
an observed fact.

### 12.1 Startup and lifecycle

1. **Script execution order.** The engine does not document a start order (C4).
   Canonical: deterministic preorder over the `DataModel` with the child order
   of `docs/spec/dom-instance.md`, with one start job per script.
2. **Start timing.** Does a newly eligible script start inside the parenting
   call or at the scheduler? Canonical: a start job is queued and runs at the
   next resumption point.
3. **Losing eligibility.** The `Script` page says both that a script runs until
   its conditions are not met and that it keeps running after `Parent = nil`
   (S1). Canonical: eligibility is a start condition; a running thread continues
   until completion, disable, destroy or `RunContext` change.
4. **Re-entering an eligible container.** Canonical: no automatic restart; a
   script instance runs once per enable epoch.
5. **`Source` writes while running.** Canonical: no stop/restart; the next run
   compiles the new text.
6. **`RunContext = Server` outside `Workspace`/`ServerScriptService`.** S7 says
   it can run in `ReplicatedStorage`; the full set is undocumented. Canonical:
   anywhere under the `DataModel` except `ServerStorage`.
7. **`LocalScript` container set.** S7/S8 list the important containers but not
   every service. Canonical list in 4.2; `Workspace` and `ReplicatedStorage` do
   not run a `LocalScript`.
8. **Starter containers.** Do the edit-tree originals of `Starter*` copies run,
   or only the copies? S7 warns that a `RunContext.Client` script can run twice.
   Canonical: the runtime copies run; a client-context `Script` in a starter
   container may also run from its original if it is present in the client
   `DataModel`.
9. **`Enabled`/`Disabled` alias signalling.** S4 documents both properties but
   not whether changing one signals the other. Canonical order in 4.4.
10. **`LocalScript.RunContext`.** S4 says only `Script` supports non-`Legacy`
    values. Canonical: writing a non-`Legacy` value raises; reading is always
    `Legacy`.
11. **`BaseScript.Disabled` save rule.** T1 says `Disabled` is saved and
    `Enabled` is not. Canonical: loading uses `Disabled`; `Enabled` is a
    computed inverse.

### 12.2 Source protection

12. **`Source` access.** S1 says reading `Source` on `Script`/`LocalScript`
    raises. The `ModuleScript` page is silent. Canonical: all
    `LuaSourceContainer.Source` is host/tool-only; game-script access raises.
    Serialization and tooling do not use the ordinary property path.
13. **`Source` change during a run.** Canonical: old chunk keeps running; next
    start uses the new source.

### 12.3 Scheduling order

14. **Deferred queue versus waiting resumption.** The Beta thread says the queue
    is drained to exhaustion at an invocation point and events run in fire
    order (C1), but does not give a total order against `task.wait`. Canonical:
    deferred drain first, then runnable threads, then due timers (3.2).
15. **`task.defer` versus signal occurrences.** Both share one FIFO queue.
    Canonical: append order decides; a defer appended during a drain runs in the
    same drain.
16. **Post-yield drain.** Canonical: after a runnable thread yields or returns,
    a non-empty deferred queue is drained before the next runnable thread.
17. **Timer ties.** Canonical: due time first, registration sequence second.
18. **Heartbeat requirement.** `task.wait` and `task.delay` resume only at a
    Heartbeat, even if their deadline passed earlier in the frame.
19. **Engine event order.** The canonical frame phases are `PreRender`,
    `PreAnimation`, `PreSimulation`, `PostSimulation`, `Heartbeat`, with
    `BindToClose` at shutdown and input before the render phases on a client.
    The public Task Scheduler page does not publish a complete ordered list.

### 12.4 Script contexts

20. **Number of client contexts.** Canonical: one per player, created and
    destroyed by replication. Single-player tests have exactly one.
21. **Globals across contexts.** Canonical: `_G`, `shared`, module caches and
    signal connections are per context; nothing is shared without replication.
22. **Plugin context.** Included for `RunContext.Plugin` eligibility, but plugin
    permissions and the `plugin` global's object surface are out of scope.
23. **`workspace` service creation.** Canonical: reading `workspace` creates the
    `Workspace` service if absent, like `GetService`.

### 12.5 `require`

24. **Cycle handling.** S3 says a cycle hangs; modern community reports say it
    raises (C3). Canonical: detect the cycle and raise immediately.
25. **Failure caching.** Canonical: a failed module is `Failed`, not cached, and
    the next `require` retries.
26. **Concurrent require failure.** Canonical: every waiter receives the same
    error; no waiter re-runs the module automatically.
27. **Requester resumption order.** Canonical: waiters resume in require order at
    the module's completion point.
28. **Return arity.** Canonical: zero returns and multiple returns both raise;
    `return nil` is valid and cached.
29. **Destroyed module.** Canonical: a `Running` module is stopped and waiters
    error; a `Loaded` module's cached value remains for holders, but requiring
    the destroyed instance raises.
30. **Require-by-string edge cases.** Canonical: no unprefixed paths, `.`/`..`
    components as in 5.3, only `@self`/`@game` aliases, no asset strings; the
    full grammar is in 5.3.
31. **Parallel `require`.** Canonical: raises in a desynchronized phase (S17).
32. **Asset-ID require.** Out of scope; canonical host raises "unsupported" for
    number arguments and never loads from the network.

### 12.6 Signals

33. **Handler order.** S20 says BindableEvent order is unpredictable. Canonical:
    registration order for every signal.
34. **Disconnect during dispatch.** Current docs and S12 say `Disconnect` drops
    pending invocations. Canonical: an earlier handler's `Disconnect` skips a
    later handler in the same occurrence and removes queued entries. This
    differs from the historical beta behaviour discussed in C1.
35. **`Once` and queued occurrences.** Canonical: the one-shot connection is
    removed at occurrence time; its single queued invocation still runs.
36. **`Wait` position.** Canonical: a hidden one-shot connection at the end of
    the current registration order; it resumes at its position during dispatch.
37. **Handler yields.** Canonical: dispatch continues when a handler yields; it
    does not wait for the handler to finish. The handler resumes at its own
    scheduling point.
38. **Same-occurrence connection changes.** Canonical: snapshot at production;
    new connections wait for the next occurrence; disconnected connections are
    skipped.
39. **Destroy versus pending invocations.** S12 explicitly says `Destroy`
    disconnects immediately but still runs pending invocations; canonical.
40. **`ConnectParallel` without an Actor.** Canonical: raises at connect time.
41. **Signal argument copying.** Engine signals pass references; BindableEvents
    copy tables and drop metatables (S20). Canonical.

### 12.7 Deferral and re-entrancy

42. **`Default` meaning.** S12/S13 say it is currently `Immediate`; canonical pin.
43. **`AncestryDeferred` set.** S13 defines it only as "only for events triggered
    by changes in ancestry". Canonical set in 7.1.
44. **Depth counting.** Canonical: occurrences and `task.defer` jobs carry a
    generation depth equal to the producer's depth plus one; the stamp survives
    yields and queueing; `task.spawn` alone does not add a generation.
45. **Depth failure attribution.** Canonical: the operation that would create
    depth 11 raises immediately; the occurrence is not delivered and the defer
    is not queued.
46. **Queue draining without limit.** C1 says drain until empty; the watchdog is
    the only bound on long independent chains. Canonical: no extra queue cap.
47. **Behaviour change mid-queue.** Canonical: `SignalBehavior` is read at
    occurrence time; queued entries keep their classification.
48. **Deferred error reports.** Canonical: `ScriptContext.Error` is itself a
    signal and follows the same behaviour, so error reports can be deferred.

### 12.8 Task library

49. **Dead-thread `task.spawn`.** Canonical: raises (Luau resume rules).
50. **Dead-thread `task.cancel`.** S14 does not say; observed CoreScript
    behaviour does: `FocusNavigationUtils` cancels every saved thread in an
    effect cleanup, including one that has already finished, without a `pcall`.
    Canonical: a no-op; the thread stays dead.
51. **Cancel granularity.** Canonical: removes timers, runnable entries, queued
    handler invocations and hidden `Wait` connections for that thread.
52. **`task.wait` durations.** Canonical: negative = 0; NaN = error; +infinity =
    never resumes.
53. **Return value of `task.wait`.** Canonical: exactly one number, simulated
    elapsed time, not engine uptime.
54. **`task.delay` tie with `task.wait`.** Canonical: same timer ordering.
55. **Legacy throttling.** S16 gives a minimum of 29 ms; the actual scheduler
    interval is host-defined. Canonical: next scheduler slot at or after the
    delay, never earlier.
56. **Legacy return values.** S16 defines `wait`'s two returns and `spawn`'s two
    callback arguments. Canonical: exactly as documented; `delay` passes none.
57. **`task.synchronize` in a serial-only host.** Canonical: still validates
    Actor ancestry and yields to a deterministic phase boundary; no concurrency
    is promised.

### 12.9 Environment and values

58. **Per-chunk versus shared globals.** Canonical: each chunk has its own
    environment; `_G`/`shared` are the only implicit cross-script tables.
59. **`_G` versus `shared`.** S15/S16 say both serve the same purpose but do not
    state identity. Canonical: two separate tables, both starting empty.
60. **`print` formatting.** Luau separates with a tab (L1); the Roblox example
    shows spaces (S15). Canonical: single space, `nil` as `nil`,
    `__tostring` respected.
61. **`typeof` for new host types.** Add a name only with the type's owning spec;
    the reserved names are in 9.5.
62. **Enum unknown access.** Canonical: unknown enum or item names raise, per
    community error text observed for real enums; `FromName`/`FromValue` return
    `nil` (S22).
63. **`BrickColor` palette.** S23 publishes the palette, but the project has not
    sourced a licensed table. Canonical: numeric constructor stored directly,
    invalid number falls back to 194; name/RGB forms raise until a palette owner
    exists.
64. **`Font`/`Content` constructors.** Not specified here; their owning value-type
    work must define argument validation and `typeof` names. Until then the host
    must not expose placeholder constructors.
65. **`loadstring` enablement.** Canonical: disabled unless the server enables
    it through the reflection-level setting; bytecode input is always refused
    (S15, L2).
66. **`os`/`debug` member restrictions.** Canonical: expose only the members
    Luau lists for a sandbox (L1, L2); file/process members stay absent.

### 12.10 Errors and reporting

67. **Compile errors and `ScriptContext.Error`.** S5 says "while running a
    script". Canonical: compile failures produce an error report with the script
    and no thread, and fire `Error`.
68. **`script` argument for module errors.** Canonical: the module's instance,
    not the requirer's.
69. **Error message text.** Only the `<full name>:<line>: ` prefix and the
    original message are fixed; engine-internal errors may use their own text.
    Tests match substrings, never entire engine messages.
70. **Error object reporting.** Canonical: preserved through `pcall`; uncaught
    non-strings are reported with `tostring`.
71. **`ScriptContext.Error` recursion.** Canonical: an error inside an `Error`
    handler is logged but does not fire `Error` again.
72. **Watchdog.** S5 specifies `SetTimeout` and the message; canonical default 0,
    coarse checkpoints, no `Error` signal. The exact budget granularity is
    host-defined.
73. **Error in a destroyed script's queued handler.** Canonical: destroy removes
    queued work for that script's own threads; handlers attached to other
    instances keep their own lifetimes.
74. **`warn` record format.** Canonical: warning channel with the joined text;
    timestamps/styling are host metadata, not part of the value stream.

## 13. Non-goals and compatibility notes

- This spec does not redefine DOM event occurrence order. The host consumes the
  ordered occurrence records described in `docs/spec/dom-instance.md`; the tests
  here use only occurrences whose order that spec pins.
- It does not define property access, `Instance` methods, attributes, tags or
  `CollectionService` queries; those are DOM behaviour.
- It does not define network replication or remote-event argument transport.
  The client context is a separate VM; merging client and server state is
  `rbx-net`'s responsibility.
- It does not define parallel execution performance or thread-safety of API
  members. It only fixes the observable phase transitions and the `require`
  prohibition.
- It does not reproduce the historical cyclic-require hang or the historical
  "Disconnect does not cancel queued invocations" behaviour. Those are recorded
  as divergences in 12.5 and 12.6.
- The tracker facts (member names, serialization flags, enum numbers) are cited
  only to make the interface concrete. Where the tracker and the public
  reference disagree, the public reference wins for behaviour and the
  disagreement is an open question.

## 14. Host implementation notes (rustblox)

This section records choices the implementation had to make where sections
1-13 leave an option open, plus three misprints found in the vectors. It is
part of the canonical rustblox behaviour.

### 14.1 Integration surfaces

- **Metadata.** `rbx-script` cannot depend on `rbx-reflection`, so the host
  takes a `ScriptMetadata` object that extends `rbx_dom::ClassRegistry`. It
  supplies class defaults, enum declarations, property enum names and declared
  property types, and forwards `ClassRegistry::property_registry` so a
  reflection-backed tree keeps its default materialisation and write
  validation. Tests use a fixed fixture with only the classes and enums the
  vectors name.
- **One VM per context.** `ScriptContext` owns one `mlua::Lua` created with the
  safe standard libraries and puts it in sandbox mode after the host globals
  are installed: the shared global table is read-only, and each chunk gets a
  writable environment table whose `__index` is that global table. Global
  assignments therefore stay per chunk, while `_G` and `shared` are separate
  per-context tables.
- **Datatype bridge.** `convert::variant_to_lua` and `convert::lua_to_variant`
  handle nil, booleans, numbers, strings, `Ref` and enum items themselves. Every
  other `Variant` type is delegated to `crate::datatypes`, whose constructor
  tables are registered once per VM. The Lua-to-variant direction uses the
  declared property type when metadata supplies one and otherwise infers the
  type from the userdata's `__type` name.
- **Scheduler driver.** `ScriptContext::boot` queues one start job per eligible
  enabled script in `DataModel` preorder and runs the initial resumption point.
  `ScriptContext::advance(seconds)` adds `seconds` to the simulated clock and
  runs exactly one scheduler frame. A frame computes
  `simDelta = min(round(frameDelta * 240), 16) / 240` and fires the phases in
  the order of section 3.5 (or the server order of that section), draining the
  deferred and runnable queues after each phase.
- **Timer snapshot.** Due timers are snapshotted when the waiting phase starts.
  A timer registered during an earlier phase of the same frame therefore runs
  in that frame's waiting phase, while a `task.wait(0)` or `task.delay(0)`
  registered *during* the waiting phase runs at the next frame. This is what
  T16's driver relies on.
- **Zero-duration elapsed time.** A `task.wait(0)` resumed in the same
  scheduler point as its call reports `1e-6` seconds rather than exactly zero.
  The observable contract is that elapsing is greater than zero (V4); the
  simulated clock has no finer resolution in this host.
- **Nested execution.** `task.spawn` and the module thread started by `require`
  are resumed nested inside the caller's slice, as sections 8.1 and 5.2
  describe. A module that yields leaves its requester suspended; a module that
  returns synchronously hands its value back without a scheduler round-trip.
- **Legacy scheduling.** `wait`, `spawn` and `delay` share the timer machinery
  and use the documented 29 ms minimum. On a server their timers run at the
  combined waiting phase before task waiters; on a client they run after the
  render events.
- **Depth limit.** The generation depth is stored on each thread and each
  queued entry. A depth-11 occurrence or `task.defer` raises before anything is
  delivered or queued. The limit is checked only when an occurrence has at
  least one live connection; an occurrence with no listeners is a no-op rather
  than an error.
- **Errors.** `ScriptContext.Error` is an ordinary named signal, so it obeys
  `SignalBehavior`. Handler threads for `Error` are marked so an error raised
  inside the handler is logged without re-firing `Error`. Compile failures push
  an error record and fire `Error` with the failing container, and create no
  thread.
- **Watchdog.** `ScriptContext:SetTimeout` is not exposed in this revision. The
  spec says the host *may* expose it; no vector depends on it.
- **Optional globals.** `settings`, `UserSettings`, `plugin` and `loadstring`
  are not exposed by this revision. They are outside the host vectors; the
  provider table in 9.1 still records who would own them.

### 14.2 Known vector misprints

Three vectors in section 11 are inconsistent with Luau semantics or with
`docs/spec/dom-instance.md`. Tests in `crates/rbx-script/tests/` assert the
following canonical behaviour and the deviations are recorded here.

1. **T3** omits `removed B`. `B:Destroy()` detaches `B` from `Workspace`, and
   `docs/spec/dom-instance.md` section 8.3 and its V6 vector require
   `Workspace.ChildRemoved(B)` for that removal. A's listener on `workspace` is
   not attached to `B`'s signals, so it survives and prints `removed B`. The
   host follows the DOM contract; the test expects
   `A start, B start, removed A, removed B, A resumed`.
2. **T13** expects `wait2 10` for
   `print("wait2", be.Event:Wait())`. `Wait` returns every event argument and a
   call in the last argument position expands to all its results, so the line
   is `wait2 10 20`. The test asserts `10 20`.
3. **T17** writes `print("self", pcall(task.cancel, coroutine.running()))`.
   `pcall` returns `false` plus the error object, and because the call is the
   last argument its results expand, so the engine would print the error text
   as well. The test parenthesises the `pcall` calls
   (`print("self", (pcall(...)))`) so the vector's expected `self false` line
   is meaningful.

### 14.3 Resolved limitations and remaining open questions

1. **Immediate `Destroying` state (resolved).** The DOM now exposes a
   synchronous emission observer, and the host dispatches every occurrence at
   its emission point (14.4). Immediate handlers therefore observe the
   mid-operation state of `dom-instance.md` V5: a `Destroying` handler still
   reads the old `Parent`. Deferred handlers keep the post-operation state.
2. **Module error attribution (resolved).** The uncaught report carries the
   module instance whose chunk raised the error, including across nested
   `require` calls (14.5).
3. **Deferred `Error` recursion.** The suppression flag lives on the handler
   thread, so an immediate `Error` handler cannot recurse. A deferred `Error`
   handler that yields and later raises is still suppressed, but a *new*
   occurrence enqueued from it would not be distinguishable. No vector covers
   this.

### 14.4 Immediate emission dispatch (`rbx-script`)

`ScriptContext::new` registers a DOM emission observer after constructing the
VM. For every occurrence the observer converts the arguments and calls the
normal `dispatch_dom_event` path at that moment:

- under `Immediate`/`Default`, handlers run inside the tree operation, before
  its next state change; a `Destroying` handler sees the instance still
  parented, and a property handler sees the new value already stored;
- under `Deferred`/`AncestryDeferred`, `fire_signal` still classifies the
  occurrence at emission time and appends the same FIFO entries; handlers run
  at the next resumption point and see the completed operation;
- `Disconnect`, `Once`, `Wait` and the depth counter behave exactly as before,
  because the observer uses the existing signal dispatcher.

`flush` drains the DOM queue without re-delivering when the observer is
installed, because the observer already saw every occurrence. The queue is
still populated for consumers that do not install an observer. The only
suppression point is the `Enabled`/`Disabled` alias write, which records its
tree occurrences without observation and then fires the canonical alias
sequence itself.

Re-entrant mutations follow the DOM rules in `dom-instance.md` section 15.3.
The host tests cover the observable cases: `Destroying` reparenting the doomed
instance, a nested `Destroy` being a no-op, a rejected `Parent` write during
`DescendantRemoving`, and a child added during `Destroying` surviving the
call.

### 14.5 Module error attribution

A failure that crosses `require` carries its provenance:

- every module failure records both the error value and the innermost module
  that raised it; a synchronous requirer is given the same origin, and a
  waiting requirer is resumed with it;
- a failing module thread forwards a nested origin through
  `finish_module`, so `Outer requires Inner` attributes Inner's error to
  Inner even when Outer does not catch it;
- the origin is accepted only when the raised error value still equals the
  failing module's stored error. A requester that catches the module error and
  then raises an unrelated error is reported with its own instance.

`ScriptContext.Error` therefore receives the module instance for both direct
and nested module failures, matching decision 68. The host tests are
`uncaught_module_error_reports_the_module_instance`,
`async_module_error_reports_the_module_instance` and
`caught_module_error_does_not_rebind_a_later_failure` in
`crates/rbx-script/tests/script_host.rs`.

### 14.6 World services and the physics provider (`rbx-script`)

`rbx-script` owns the script-facing side of the world APIs but no physics
world. The two sides meet at the `WorldQueries` trait exported by `rbx-script`
(`crate::world`); `player::engine` installs an implementation over
`rbx-physics`.

**Provider surface.** The trait covers `Raycast`, `Blockcast`, `Spherecast`,
`Shapecast`, `GetPartsInPart`, `GetPartBoundsInBox`, `GetPartBoundsInRadius`
and the derived `BasePart` members `AssemblyMass`, `AssemblyCenterOfMass`,
`AssemblyRootPart`, `Mass` and `GetMass`. It also covers the constraint and
inverse-kinematics members: `Constraint:GetDebugAppliedForce` and
`GetDebugAppliedTorque` read the impulse the solver recorded for the latest
worldstep (`rbx-physics` keeps it per constraint), `IKControl` resolves its
chain through `WorldQueries::ik_chain` and solves it through
`WorldQueries::solve_ik`, and `WorldQueries::world_frame` supplies the world
frame of a target or pole instance. The host solves every enabled `IKControl`
once per frame, after the animation pass and before the physics step. Filter
roots travel as `Ref`s; the provider resolves them to its own part ids. The
host unions the new and legacy lists before the call:

- an include restriction exists when `IncludeInstances` is not `nil` or when
  the legacy `FilterType` is `Include`; an empty include list permits nothing;
- `IncludeInstances` and a legacy include list are unioned, and
  `ExcludeInstances` and a legacy exclude list are unioned;
- exclusion wins over inclusion;
- a `nil` include list with a non-`Include` legacy filter imposes no include
  restriction.

**Missing provider.** A context created with `ScriptContext::new` has no
provider. Every world member then raises the typed
`WorldQueryError::NoProvider`; `ScriptError::WorldQuery` carries it through
the host. The message names the missing physics provider. Installing a
provider with `ScriptContext::set_world_provider`, or clearing it with
`clear_world_provider`, changes the behaviour of all later calls.

**Datatypes.** `RaycastParams` and `OverlapParams` are mutable, reusable
userdata snapshots whose fields and defaults are those of
`docs/spec/physics.md` section 3.11.5. Both expose `ExcludeInstances`,
`IncludeInstances`, `FilterDescendantsInstances`, `FilterType`,
`CollisionGroup`, `RespectCanCollide`, `BruteForceAllSlow` and
`AddToFilter`; `RaycastParams` adds `IgnoreWater`, `Margin` and
`SizeGradient`, while `OverlapParams` adds `MaxParts` and `Tolerance`.
`FilterType` accepts `RaycastFilterType.Exclude`/`Include` (or their numeric
values) and reads back as the enum item when the metadata declares
`RaycastFilterType`, otherwise as an integer. Instance lists store the
script's instance objects, so reading a list back returns the same objects;
`AddToFilter` appends without duplicates. Non-instance elements, unknown
fields and non-boolean/non-string/non-number writes raise at the assignment.

`RaycastResult` is read-only with `Instance`, `Position`, `Normal`,
`Distance` and `Material`. `Material` is the `Enum.Material` item of the hit
part. A nil hit is Lua `nil`, and an overlap query returns a one-based array
of instances in the provider's order (ascending creation order for the
`rbx-physics` provider). `typeof` reports `RaycastParams`, `OverlapParams`
and `RaycastResult` respectively.

**Derived properties.** `Mass`, `AssemblyMass`, `AssemblyCenterOfMass` and
`AssemblyRootPart` are provider-backed and read-only; writing one raises a
read-only-property error. `GetMass` is available on every `BasePart`.
Reading a derived property or calling `GetMass` for a part the provider does
not know raises a typed world-query error rather than returning `nil`.

**Wiring.** `player::engine::Engine` installs a `PhysicsWorldProvider` over
the same tree at construction, so a loaded place can issue world queries
without further setup. Tests clear the provider to exercise the typed error.

### 14.7 Network service boundary (`rbx-script::net`)

`rbx-script` owns the script-facing half of replication through the
`NetworkService` trait. A context with no installed service still resolves the
remote members and signals, but calling a remote method raises
`ScriptError::Network(NetworkError::NoService)`; the `Players` signals simply
never fire.

**Value model.** `RemoteArgs` is a host-neutral tuple of `RemoteValue`s plus a
`RemoteGraph` arena of `RemoteTable`s. The host converts Luau values in
`values_to_remote` and back in `remote_args_to_values`: nil, booleans, numbers,
strings, buffers, tables, instance references, enum items and datatype
userdata cross; functions, threads, native vectors, light userdata,
`RBXScriptSignal`/`RBXScriptConnection` userdata and unknown values become
`nil`. Table conversion preserves alias identity, rejects cycles with
`NetworkError::CyclicTable`, rejects `nil` keys, and omits entries whose value
converted to `nil`. The depth limit is `MAX_REMOTE_TABLE_DEPTH` (128). The
service (not the host) converts the graph to and from its wire model.

**Members and signals.** `RemoteEvent` and `UnreliableRemoteEvent` get
`FireServer`, `FireClient` and `FireAllClients`; `RemoteFunction` gets
`InvokeServer` and `InvokeClient`, implemented by a Lua prelude wrapper that
parks the calling thread on the `remote_call` yield after the Rust begin helper
queued the invocation and returned its token. `OnServerInvoke` and
`OnClientInvoke` are host-owned callback properties (they are `Callback`
members in the API dump, not reflected properties): reading returns the
assigned function or `nil`, assigning stores it and tells the service whether
the matching side has a callback, and `nil` clears it. `OnServerEvent` and
`OnClientEvent` use the ordinary named-signal path; connecting or
disconnecting the signal re-evaluates the live handler count and tells the
service, so its missing-handler queue follows script connections.

**Players.** `Players.LocalPlayer` is a host-owned read-only property: on a
client it returns the service's local player handle, on the server it is
`nil`. Assigning it raises a read-only error. `Players.PlayerAdded` and
`Players.PlayerRemoving` are the ordinary named signals; the integration layer
fires them with `NetworkEvent::PlayerAdded`/`PlayerRemoving`, the latter with a
`PlayerExitReason` item.

**Callbacks and results.** An incoming invocation starts a fresh host thread
with the callback and the converted argument tuple (the sending `Player` is
prepended on the server). The thread records the invocation token; when the
callback returns, the host converts the return tuple and answers the service;
when it raises, the host sends the error text. The caller's parked thread is
resumed with the result tuple, or failed with the error text. Callback threads
may yield (`task.wait`, for example) because the response is sent at their
completion rather than at dispatch. Cancelling or disabling a script drops its
parked call, so a late result is ignored.

**Frame hooks and tree occurrences.** `frame::run_frame` calls the service's
`receive` before `PreAnimation` and `send` after the `Heartbeat` drain. A
service that reports `consumes_dom_events` (the replication server does) makes
`host::flush` leave tree occurrences in the `Dom` queue after the emission
observer dispatched them; that service drains the queue at its send point.
The default is `false`, so a client context or a context without a network
service keeps the previous flush behaviour.

### 14.8 Instance waits, player references and the `StarterGui` copy

The live-GUI gaps closed on 2026-12-11 are recorded here as canonical host
behaviour. Test coverage is `crates/player/tests/script_api_gaps.rs`.

**`Instance:WaitForChild(name, timeout?)`.** A child with an exact,
case-sensitive name that already exists is returned immediately and the thread
does not yield, including when the timeout is zero or negative. Otherwise the
calling thread parks on a host-owned child wait:

- a non-positive timeout returns `nil` without yielding;
- a positive timeout registers a timer in the ordinary task timer queue, so it
  is measured on the simulated clock and expires in the waiting phase of the
  frame whose simulated time reaches the deadline (the deterministic harness
  therefore measures it in frames);
- an omitted or infinite timeout parks the thread with no timer;
- a NaN timeout raises an argument error.

When a `ChildAdded` occurrence names the waited-for child, the waiter is
removed, its timeout timer is cancelled, and the resumption is appended to the
deferred queue as a runnable thread. The waiter therefore resumes at the next
resumption point, never nested inside the parenting operation; the same rule
applies under `Immediate` and `Deferred` signal behaviour. This is what makes a
creation-then-`WaitForChild` sequence see the completed tree state.

`Instance:WaitForDescendant(name, timeout?)` uses the same machinery over
`DescendantAdded`: a matching node anywhere below the receiver satisfies it,
closest in the tree's occurrence order. Its immediate search is the canonical
breadth-first `FindFirstChild(name, true)`.

**Destroy and boot order.** Destroying the waited-on instance does not resume
an infinite wait, matching the reference behaviour that `WaitForChild` keeps
yielding; a waiter with a timeout still times out. Destroying or disabling the
waiting script removes its parked wait, its timer and any queued resumption.
Because a wait is registered only after the immediate lookup fails, a child
created before the calling script starts (the `PlayerGui` of a client, for
example) never yields. A child added by a delayed callback, another thread or
replication wakes the waiter through the occurrence path above.

**Lookup family.** `FindFirstChild` (with the recursive form),
`FindFirstChildOfClass`, `FindFirstChildWhichIsA` (with the recursive form) and
`GetChildren` were already present and delegate to the DOM queries of
`docs/spec/dom-instance.md` section 5; the new tests pin their return values and
child order from a script.

**Player references.** `Player.PlayerGui` is a host-owned, read-only property
that resolves the player's `PlayerGui` child by class and returns `nil` when the
container has not arrived yet; assigning it raises a read-only-property error.
It is not a reflected property in the pinned API dump, so without this special
case the name was not a valid member. `Player.Character` is the ordinary
reflected `Ref` property: it reads `nil` before a character is assigned and the
player's current `Model` afterwards. The engine stores the link before it emits
`CharacterAdded` and `Changed("Character")`, so a handler or a
`CharacterAdded:Wait` resumption always observes `Player.Character ==
character`; the model is still unparented at that point, as
`docs/spec/humanoid-character.md` section 3.10.3 requires. Character assignment
remains supported through the ordinary property write.

**`StarterGui` copy.** A server session now creates one `PlayerGui` per `Player`
when the player joins and clones every direct `StarterGui` child (with
descendants and reference properties remapped) into it. This happens before the
initial join snapshot, so the owner's client replica already carries
`PlayerGui` and its screens at boot; the container replicates only to its owner,
as `docs/spec/net-replication.md` section 3.4 requires. `LoadCharacterAsync`
still empties `PlayerGui` as part of its container reset, then repopulates it
from `StarterGui` with fresh clones for the new spawn. `PlayerGui` remains the
preferred GUI scene root (`player::engine::gui::player_gui_roots`), with
`StarterGui` as the headless fallback.

### 14.9 The native core UI host

The client core UI is original Luau, not Rust drawing. The host support lives
in `crates/rbx-coregui` and the sources in `crates/rbx-corescripts`.

**Install and boot order.** `Engine::boot` on a client installs the core UI
before calling `ScriptContext::boot`. The host creates the `CoreGui` service
when it is absent, creates a `CoreScripts` folder and one `LocalScript` per
module, sets each `Source` from the embedded modules or a user-supplied
`--corescripts-dir`, and marks every script with
`ScriptContext::mark_core_script`. `ScriptContext::boot` starts marked core
scripts before place scripts, keeping the tree order inside each group.
`ScriptContext::protect_subtree(&CoreGui)` protects the service and every
descendant from place-script `Destroy` and reparenting; a core script may still
edit its own tree. `GetService("CoreGui")` is allowed only while a marked core
script runs; `FindService` returns `nil` to place scripts.

**Registry.** The host installs one `CoreGuiService` registry on the client
context. `StarterGui:SetCoreGuiEnabled`/`GetCoreGuiEnabled`,
`StarterGui:SetCore`/`GetCore`, `GuiService:GetGuiInset`,
`GuiService.TopbarInset`, `GuiService.MenuIsOpen` and
`GuiService:SetMenuIsOpen` read and write it. `GuiService:SetTopbarInset` is
available only to marked core scripts. The default topbar height is 40 logical
pixels; the topbar module reports the laid-out rectangle. The public order and
remaining gaps are specified by `docs/spec/coregui.md`.

**Draw order and input.** Core `ScreenGui`s are ordinary layers mapped by the
player's `GuiScene`. Their `DisplayOrder` receives the reserved
`1_000_000_000` offset so they paint and hit-test above `PlayerGui`; they
remain children of `CoreGui`, not of `PlayerGui`. Core `ScreenGui`s set
`IgnoreGuiInset = true` and position against the full client area. Place
scripts see the topbar inset through `GuiService:GetGuiInset` and the
`ScreenGui` layout origin, and pointer input keeps the GUI-space conversion of
`docs/spec/input.md` section 3.5. The core modules bind Escape, Tab and the
chat openers through the reserved `ContextActionService` priority described in
that spec's implementation notes.
