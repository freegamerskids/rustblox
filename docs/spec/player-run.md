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
