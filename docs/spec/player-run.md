# Headless player runner

Behavioural specification for the `player` binary and its reusable
`player::engine` library module. This document describes observable behaviour
only: what a place author, a test or a later front end can rely on. The
underlying scheduling, import and script semantics belong to the specs named in
section 2.

## 1. Scope

This spec covers:

- the `player run <place> [options]` command line: options, defaults,
  validation, help, and exit statuses;
- container sniffing for `.rbxl`, `.rbxlx`, `.rbxm` and `.rbxmx` input;
- the loading pipeline: serialized `Tree` decoding, the reflection-backed
  `DataModel` import, the metadata adapter, and import diagnostics;
- the script-context boot and frame loop, including the number of frames and
  the simulated time each frame advances;
- where captured `print`, `warn` and uncaught-error records go and in what
  order;
- `--strict` and `--verbose` behaviour;
- the `player::engine` API surface that later client, GUI and render work
  reuses.

Out of scope:

- the Luau host, script lifecycle, `require`, signals and the scheduler
  (`docs/spec/script-host.md`);
- per-frame phase order and delta quantisation
  (`docs/spec/frame-pipeline.md`);
- class, property and enum facts (`docs/spec/reflection.md`);
- the binary and XML wire formats and their value canonicalisation
  (`docs/spec/formats-binary.md`, `docs/spec/formats-xml.md`);
- attribute and tag blobs (`docs/spec/formats-attributes.md`);
- physics, rendering, audio, input and replication. The runner creates none of
  those systems; the chosen context only boots the script host.

## 2. Sources

This is a rustblox tool rather than a reimplementation of an observable
original-engine surface. Its behaviour is defined by the project specs it
wires together:

| Key | File | Used for |
|---|---|---|
| R1 | `docs/spec/script-host.md` | context kinds, script eligibility, boot, `advance`, captured output and error records |
| R2 | `docs/spec/frame-pipeline.md` | what one scheduler frame does and the server/client phase sets |
| R3 | `docs/spec/reflection.md` | class, property and enum facts; the loader construction rule |
| R4 | `docs/spec/formats-binary.md` | binary container magic and string-family canonicalisation |
| R5 | `docs/spec/formats-xml.md` | XML root element, document encodings and diagnostic behaviour |
| R6 | `docs/spec/formats-attributes.md` | the XML storage form of `Tags` and `AttributesSerialize` |

No proprietary source, decompiled output or tracker data is used by this spec.
The defaults and exit statuses below are rustblox decisions.

## 3. Behaviour

### 3.1 Command line

```
player run <place> [--frames N] [--dt SECONDS] [--context server|client]
                    [--strict] [--verbose]
player --help
```

- `run` is the only command. `help`, `-h` and `--help` print the help text to
  stdout and exit with status 0; they are accepted as the first argument or
  anywhere among the `run` options.
- `<place>` is one positional path. A missing path, a second positional
  argument or an unknown option is a usage error (status 2).
- `--frames N` takes a non-negative decimal integer. The default is **60**.
  `--frames 0` boots the host and advances no frames.
- `--dt SECONDS` takes a finite, non-negative decimal number of seconds. The
  default is **1/60**. `nan`, `inf` and negative values are usage errors.
  `--dt 0` keeps the simulated clock still while still running scheduler
  frames.
- `--context server|client` chooses the script context. The match is
  case-insensitive; the default is `server`. `plugin` is not a CLI choice.
- `--strict` and `--verbose` take no value. Writing `--strict=...` is a usage
  error.
- Options accept both `--name value` and `--name=value`. `--` ends option
  parsing, so a place path that begins with `--` can follow it.
- Option names and their values must be valid UTF-8. The place path itself may
  be an arbitrary OS path.

### 3.2 Container sniffing

The format is decided by the leading bytes; the file extension is irrelevant.

| Leading bytes | Format |
|---|---|
| `<roblox!` | binary |
| optional UTF-8 BOM, optional ASCII whitespace, then `<roblox` | XML |
| optional UTF-8 BOM, optional ASCII whitespace, then `<?xml` | XML |
| anything else | unrecognized (load failure, status 1) |

The binary magic is checked first because both containers begin with
`<roblox`. The XML reader itself validates the document; sniffing only selects
the reader.

### 3.3 Loading

1. The file is read as bytes. An I/O failure is a load failure.
2. The matching reader decodes the container into `rbx_formats::Tree`.
   - Binary decoding uses `rbx_formats::binary::read`.
   - XML decoding uses `rbx_formats::xml::XmlReader` with the reflection
     adapter as its `PropertyTypes` provider. Known classes therefore decode
     properties by their declared type; unknown classes fall back to the
     element tag. Non-fatal XML diagnostics are kept for `--verbose`.
3. A new `DataModel` is created. Its class registry answers class facts,
   inheritance, service flags, property defaults and property validation from
   the compiled-in reflection database. It permits a file reader to construct
   classes tagged `NotCreatable` (for example `Terrain`, which a save contains
   as a child of `Workspace`), because place files legitimately contain them;
   the `DataModel` itself and services are still special. Script-facing
   `Instance.new` continues to use the strict reflection answer.
4. `rbx_formats::dom::tree_to_dom` imports every root under the `DataModel`.
   Root services are resolved through `GetService`, so a serialized
   `Workspace` becomes the singleton `Workspace` service.
5. Import does not abort on unknown classes or rejected properties. Each skip
   or note is recorded in the import report. A file that decodes but whose
   contents are all skipped still loads.

`player::engine::LoadedPlace` exposes the live `Dom`, the import report, the
detected format and the XML diagnostics. `player::engine::import_tree` performs
step 4 for an already decoded `Tree`.

### 3.4 Metadata adapter

The adapter lives in `player::engine::ReflectionMetadata`; `rbx-script` never
depends on `rbx-reflection`. It answers:

- every `ClassRegistry` method from `ReflectionClasses`;
- `default_property` from the effective reflection default;
- `enum_names` and `enum_items` from the declared enumerations, in declaration
  order;
- `property_type` from the property descriptor's value type;
- `property_enum` from the descriptor's enumeration name;
- `has_event` and `has_function` from the declared members;
- the XML reader's `knows_class` and `property_type` (section 3.3).

Structural properties are special-cased for the XML reader: `Name` decodes as
a string, `Archivable` as a boolean, and `Tags` and `AttributesSerialize` as
Base64 `BinaryString` blobs regardless of their declared engine carriers.

### 3.5 Booting and frames

The context is booted first. Boot queues one start job per eligible enabled
script in `DataModel` preorder and drains the initial resumption point, exactly
as R1 specifies. The runner then advances exactly `--frames` frames; frame `i`
advances simulated time by `--dt` and fires the phase set for the chosen
context (R2):

- **server**: `PreAnimation`, `Stepped`, `PreSimulation`, `PostSimulation`,
  due timers, `Heartbeat`;
- **client**: the same simulation phases followed by due task timers,
  `Heartbeat`, render-step bindings, `RenderStepped`, `PreRender`, due legacy
  timers.

A client context with no `LocalPlayer` still boots eligible `LocalScript`s and
`RunContext.Client` scripts exactly as the host defines; the runner does not
create players or replicate anything.

Waiting threads resume only at the host's scheduling points, so `task.wait(d)`
resumes on the first frame whose cumulative simulated time reaches `d` (see
R1). A zero-duration wait resumes on the following frame, not inside the call.

### 3.6 Output streams

The host captures records in two ordered streams: output (`print`, `warn`) and
uncaught errors. The runner drains both after boot and after every frame, so
records are streamed rather than held until exit.

| Record | Stream | Format |
|---|---|---|
| `print` | stdout | the joined text, one trailing newline |
| `warn` | stderr | `warning: ` followed by the joined text, one trailing newline |
| uncaught error | stderr | `error: ` followed by the message, then the stack trace lines when non-empty |

Ordering rule: within one drain point, every output record is written in host
capture order, then every error record in host capture order. The host stores
the two streams separately, so a `print` and an error raised in the same frame
cannot be interleaved more precisely than that; the error always follows that
frame's output. Records produced by an earlier step are never reordered with a
later step's records.

The `--verbose` diagnostics go to stderr before boot: first import skips and
notes, then XML reader diagnostics. Each import line is prefixed with
`import: `; XML diagnostics start with `xml line L, column C:`. Import lines
include the referent of the affected item so an author can locate it.

### 3.7 Exit statuses

| Status | Meaning |
|---|---|
| 0 | The place loaded, booted and ran for the requested frames. Uncaught errors are reported on stderr but do not change the status unless `--strict` is given. |
| 1 | The file could not be read, the container was malformed, the format was unrecognized, or the script host could not be created. |
| 2 | The command line was invalid. |
| 3 | `--strict` was given and at least one uncaught script error was reported during boot or the frame run. |

Usage errors print the message and the help text to stderr. Load failures
print `error: <detail>` to stderr.

### 3.8 Library API

`player::engine` is the reusable surface; the binary is a thin wrapper.

- `PlaceFormat::sniff(&[u8]) -> Option<PlaceFormat>`;
- `load_place(&[u8]) -> Result<LoadedPlace, EngineError>` and
  `load_place_file(&Path) -> Result<LoadedPlace, EngineError>`;
- `import_tree(&Tree, PlaceFormat) -> LoadedPlace`;
- `PlaceClasses`, the loader class registry;
- `ReflectionMetadata`, the `ScriptMetadata` and XML `PropertyTypes` adapter;
- `import_report_lines(&ImportReport)` and `diagnostic_lines(&[Diagnostic])`
  for text front ends;
- `write_output` and `write_error` for the stream policy above;
- `Engine::new(dom, kind)`, `Engine::with_metadata`, `boot`, `advance`,
  `run(frames, dt)`, `take_output`, `take_errors`, `output`, `errors`, plus
  `context`/`context_mut` for later host-side systems;
- `EngineError`, a typed load/boot error with `std::error::Error::source`.

`Engine` never reads a wall clock and holds no process-wide state; two engines
in one process are independent. It is `!Send` (the Luau VM is single-threaded).

## 4. Test vectors

The integration test `crates/player/tests/runner.rs` builds the fixture
`DataModel` in memory, exports it through `dom_to_tree` and the binary and XML
writers, and runs both the library entry point and the `player` binary.

### V1. Fixture place, both containers

`ServerScriptService` contains, in child order:

- `Greeter` (`ModuleScript`): `print("module loaded")` then
  `return { greeting = "hello" }`;
- `Main` (`Script`): `print("script start")`, requires `Greeter`, prints
  `module says hello`, creates a `Part` with `Size = Vector3.new(4, 2, 1)`,
  parents it to `Workspace`, prints `part size 4 2 1`, `task.wait(0.5)`, then
  prints `after wait`.

Run options: `--frames 2 --dt 0.5`. Expected stdout, in order:

```
script start
module loaded
module says hello
part size 4 2 1
after wait
```

Expected stderr: empty. Expected status: 0. The import report has no skips and
no notes. Both `.rbxl` and `.rbxlx` produce exactly the same output.

### V2. Unrecognized input

Input bytes `this is not a place` through `player run --frames 0`: status 1 and
stderr contains `unrecognized place format`.

### V3. `--strict`

A `Script` printing `before error` then raising `error("boom")`:

| Arguments | Status | stdout | stderr |
|---|---|---|---|
| `--frames 0` | 0 | `before error` | contains `boom` |
| `--frames 0 --strict` | 3 | `before error` | contains `boom` |

### V4. `--verbose` import reporting

A binary model whose only root is class `Unobtainium`:

- without `--verbose`: status 0, stderr empty;
- with `--verbose`: status 0, stderr contains
  `skipped class Unobtainium`.

### V5. Format sniffing

| Bytes | Result |
|---|---|
| `<roblox!` followed by a valid binary header | binary |
| `<roblox version="4"></roblox>` | XML |
| `\xEF\xBB\xBF  <roblox ...>` | XML |
| `<?xml version="1.0"?><roblox ...>` | XML |
| `not a place` | none |

## 5. Live client join (2026-12-11)

The live path is additive to the local runner. It is opt-in and never changes
the default `run`/`session` load path.

### 5.1 Command line

```
player join <PLACE_ID> [--credential-file F] [--frames N]
player join <PLACE_ID> --headless [--size WxH] [--input-script F]
                       [--capture N:PATH] [--corescripts roblox]
player join --place <PLACE_ID> [...]
player run|session|play --join <PLACE_ID> [options]
```

- `join` takes the place id as its one positional argument or through
  `--place`; both spellings are equivalent. `--credential-file` overrides
  `RUSTBLOX_ROBLOX_COOKIE`. `--job` and `--teleport` are forwarded to the
  ticket target.
- Local `run`, `session` and `play` also accept `--credential-file <FILE>`.
  It authenticates the asset-delivery, thumbnail and avatar-API fetches for
  that run: the cookie goes only to `roblox.com` hosts, is held in memory and
  is never printed or cached. No flag means anonymous, public-only fetching;
  `401`/`403` are typed terminal failures.
- `--frames N` is the number of client scheduler frames advanced after the
  join, default **60**, each advancing **1/60 s**. For `player play --join`
  it instead bounds the presented window frames and defaults to "until the
  window closes"; `play --join` opens its window (see 5.7 and
  `player-play.md` section 5).
- `--join` with a local place path remains a usage error. `--frames` is
  rejected by `auth-ticket` and by `play` unless `--join` selected the live
  invocation.

### 5.2 Join and build

1. The production provider acquires one place ticket (section 4 of
   `auth-ticket.md`). The ticket is not printed.
2. When the response carries a 16-byte `TokenValue` and a
   `UdmuxEndpoints` entry, the client dials the relay and wraps every datagram
   in the RUPP envelope (`net-transport-roblox.md` 5.6a); otherwise it dials
   `MachineAddress`/`ServerPort`, then `ServerConnections`, then
   `UdmuxEndpoints`, directly. The client binds a local UDP socket and runs
   `rbx-net`'s `ClientSession`. A plaintext client reaches Open Connection
   Reply 1 against the live edge; the encrypted OCR2 tail of 5.6a.1 is the
   remaining transport wall. A `0x9B` challenge is reported as unsupported.
3. The server's `0x97` schema is decoded, the received `0x0B` bodies are
   decoded against it, and the resulting `rbx_formats::Tree` is imported into a
   `Dom` whose roots resolve through `GetService` with
   `rbx_formats::dom::tree_to_dom_with_refs`. The returned serialized-referent
   to live-referent map is the binding used for `0x85`, `0x03` and remote
   instance referents. Import skips are available from
   `LiveClient::import_report`.
4. The client `Engine` boots with `ScriptContextKind::Client`. The local
   `Player` is matched by replicated `UserId`; a single `Player` child is the
   fallback. `StarterPlayer.StarterPlayerScripts` contents are copied into the
   local `Player.PlayerScripts` before boot when the template is present in the
   replica. `ReplicatedFirst` scripts need no copy and boot in the same
   preorder pass.

### 5.3 Per-frame behaviour and API

`player::engine::live` exposes `PendingJoin` (connect, poll, ready, finish)
and `LiveClient` (advance, run, engine access, output/errors/network-error
drains, place/player/peer ids, MTU, local player, root child count).

- **Receive** runs at frame-pipeline row 1, before `PreAnimation`. The bridge
  polls the session, applies `0x85` physics entries and `0x03` specialised
  property updates to the replica, and queues remote deliveries; the script
  host dispatches them immediately after receive, which is the published
  pre-`PreAnimation` order.
- **Send** runs at row 9 after the `Heartbeat` drain: queued remote events and
  function calls are released, then the local character's current root
  transform is uploaded as a client `0x85` body when the controller emitted an
  intent.
- The clock is caller-owned. `LiveClient::advance(seconds)` adds the rounded
  milliseconds to the session clock before the engine runs; no wall clock is
  read after `LiveClient::connect`.

### 5.3a Headless boot configuration

`join --headless` builds the client with `LiveBootConfig` so the replica runs
the same core UI as `play --headless`: the Studio source packages (or a
`--corescripts-dir`), the `CoreScriptOrigin` selection, the client locale,
core localization tables loaded from the content host, merged client flags
(`--fflag` plus the cached desktop settings), the Luau bytecode cache, the
touch capability and the scripted `PlayerModule` are all installed before
`Engine::boot`. `LiveClient::connect_with_content_and_boot_config` is the
wall-clock entry point; `PendingJoin::finish_with_boot_config` is the
deterministic one.

`client::run_join_headless` installs the package fonts, resolves GUI images
through the live content host and drives the same `run_headless_host` loop as
`play --headless`: fixed `--dt`, `--input-script` timelines, `--capture`,
`--capture-every`, `--capture-on-input-mark`, `--frames` or
`--until-input-done`. A capture is the same post-tonemap plus GUI image a
window would present.

### 5.4 Output and statuses

| Record | Stream | Format |
|---|---|---|
| `print` | stdout | `[client1] <text>` |
| `warn` | stderr | `warning: [client1] <text>` |
| uncaught error | stderr | `error: [client1] <message>`, then the trace lines |
| network failure | stderr | `warning: [client1] network: <error>` |

`join` prints one `joined: place_id=... player_id=... peer_id=... mtu=...`
line before draining boot output. A successful run exits 0; ticket, join,
schema or import failures print `error: <redacted text>` and exit 1. Uncaught
script errors are reported but do not change the status; the live command has
no `--strict`.

### 5.5 Test coverage

`crates/player/tests/live_join.rs` starts a `ServerSession` on a loopback UDP
socket, joins a client through a synthetic `PlaceTicket`, sends a snapshot
with a Part, a RemoteEvent, a ReplicatedFirst LocalScript and a
StarterPlayerScripts template, answers the client's remote event, and streams
a `0x85` CFrame change. It asserts the exact captured lines
(`client Player1`, `starter`, `reply pong`, `pos 10.00 20.00 30.00`) and that
the replica Part CFrame is the server transform within quantisation. A second
test is `#[ignore = "needs network and a credential"]`: it reads
`RUSTBLOX_LIVE_PLACE_ID`, acquires a real ticket, joins, runs 30 frames and
prints the replica root child count.

### 5.6 Not yet exercised against a stock server

- decoding the stock server's `0x97` schema and its full value-type set;
- `0x10` tag body byte order (the chain layer fixes four bytes; this client
  accepts either order of the value 13);
- `StarterPlayerScripts` presence in a stock replica and the absence of a
  `DataModel.Loaded` script-facing signal;
- incremental `0x0B`/`0x02` creation, streaming, ordinary `0x03` property
  updates, and character spawning after the join;
- the ticket routes themselves remain the unverified surface recorded in
  `auth-ticket.md` sections 12 and 14.5.

### 5.7 Windowed `play --join` (2026-12-11)

`player play --join <PLACE_ID>` now presents the joined replica. The command
acquires the ticket, joins with `LiveClient::connect`, prints the `joined:`
line, drains boot output and enters the window loop in `player::client`. Input,
the client controller and camera, the render snapshot, the GUI overlay, the
stereo audio output, the FPS cap and resize handling are the same window host
as `player play <place>`; the displayed client is the live replica instead of
an in-process session client.

The window host is split around `player::client::PlayHost`, implemented by a
`SessionClientView` for client 1 of a `Session` and by `LiveClient` itself.
`FrameDriver` owns the window-independent per-frame work (input queue, host
advance, GUI layout and hit tester, `FrameInput`), so the live play frame path
is covered headlessly. A closed live transport fails the host health check
with `error: the live connection closed` and status 1.

The live replica still uses the engine's empty content host, so
`--content-dir`, `--fetch-assets` and `--asset-cache-dir` do not resolve image
or sound content for a live window in this revision; the options are accepted
and ignored. `--session-clients` above one is a usage error with `--join`.

`crates/player/tests/play_live.rs` joins a loopback `ServerSession` and drives
the live replica through `FrameDriver`, asserting the replicated Part, the
camera, the `ScreenGui` draw list and one input-driven camera move. Its
`a_windowed_live_play_presents_frames` test is `#[ignore]`d and needs a window
system and a GPU adapter. No default test contacts Roblox's servers; the
stock-server gaps in 5.6 remain unverified.

## 6. In-process session transport (2026-12-11)

`player session` and the local `player play` path run over the same Roblox
protocol as the live client. `player::engine::Session` owns one server engine
and one client engine per player:

1. The server opens one UDP `ServerSession` per client on `127.0.0.1`; each
   client opens a `ClientSession` whose socket talks to that server address.
2. The server joins the client, sends a `0x97` schema and a `0x0B` initial
   snapshot built from its own tree, and the client imports the snapshot into
   a reflection-backed replica.
3. The server scripts boot only after every client has joined, so remote
   handlers and callbacks cover the whole session. The client scripts then
   boot over their replica with `StarterPlayerScripts` copied into a
   client-only `PlayerScripts` container.

Steady-state traffic follows the application spec. New instances and ordinary
replicated property changes travel as further `0x0B` creation-record batches;
destroys travel as `0x01` delete records; `BasePart.Size` uses the specialised
`0x03` visual channel; remote events and functions use the `0x07` service;
`BasePart.CFrame` carries the authoritative poses exactly. A client's
character intent is carried as a host-private unreliable remote event, because
the protocol has no intent message; the server validates it and resolves the
target from the sender's own `Player.Character`.

Joining and every later frame use a caller-owned simulated millisecond clock.
The network receive point is the start of `ScriptContext::advance` and the send
point follows the `Heartbeat` drain, so no wall clock and no background thread
is involved. `crates/player/tests/session.rs` and
`crates/player/tests/network_movement.rs` cover the join, remote traffic,
property replication, player lifecycle, character movement and the CLI.
