# Agent rules

Many agents work in this repository at the same time. Read this whole file before you change anything.

## Clean-room policy (non-negotiable)

This project is an independent reimplementation. Roblox's code is proprietary.

- **Never** translate or copy decompiled or disassembled Roblox code into this repository. That includes pseudocode, control flow, data tables, constants copied in bulk, shader sources, embedded scripts, strings and assets.
- `RobloxPlayer` (git-ignored) and binary-analysis tools may only be used to write **behavioural specs** in `docs/spec/`. A spec says *what* is observable, such as file layouts, wire formats, API semantics and edge cases. It never says *how* Roblox's code does it.
- Prefer public sources: Roblox's API documentation, the open-source Luau project (MIT), and community format documentation. Cite the source in the spec.
- Do not use Roblox trademarks or logos in user-facing output, and do not ship Roblox assets.

### Roblox-Client-Tracker (github.com/MaximumADHD/Roblox-Client-Tracker)

- **Allowed as reference:** `API-Dump.json`, `Mini-API-Dump.json`, `Full-API-Dump.json`, `ReflectionMetadata.xml`, `CppTree.txt`, `DeepStrings.txt` and `FVariables.txt`. Use them to learn names, types, flags, enum values and which features exist, and cite the file and tracker version in the spec.
- **Never vendor them:** do not commit these files or bulk copies of them, and never copy description text from `ReflectionMetadata.xml`. Our own module design comes from our specs; do not mirror `CppTree.txt` structure class-for-class.
- **One exception, approved by the owner:** `rbx-reflection` commits a database *generated* from a pinned `Full-API-Dump.json` by its own generator tool. The database holds functional facts only: class, member and enum names, types, tags, security, serialization flags, enum values and defaults. It records the tracker commit it came from and never includes description text. The raw dump itself stays uncommitted.
- **Off-limits for vendoring:** `shaders/`, `scripts/`, `LuaPackages/`, `BuiltInPlugins/`, `BuiltInStandalonePlugins/`, `CompiledPackages/`, `textures/`, `avatar/`, `studio-svg-textures/`, `QtResources/` and `translations/`. These hold Roblox's code and assets and are never committed. Reading `scripts/` and `LuaPackages/` is allowed only to learn which engine APIs the CoreScripts call (see "CoreScripts and LuaApp").

### Network protocol target (owner decisions, 2026-12-11, 2026-12-12)

`rbx-net` speaks Roblox's own client/server wire protocol. Roblox account authentication and connections to Roblox's live services are in scope (owner decision, 2026-12-12): the client signs in with an owner-supplied session cookie (`--credential-file`) or by redeeming a launch URI's one-time auth ticket exactly as the official client does, fetches join tickets, and joins live servers.

- **Credentials:** cookies and redeemed sessions live in memory for the run; never written to disk by rustblox, never logged, never committed (`.roblosecurity` is gitignored). Auth tickets are used once.
- **Account safety:** agents never purchase, post, send friend requests or change account settings; live joins in tests are short and leave cleanly.

- **Sources:** public protocol documentation and community write-ups, plus black-box observation. Never copy decompiled or disassembled client code or protocol-implementation source.
- **Join security handshake (owner decision, 2026-12-12):** the owner authorizes reverse-engineering the live join's protected steps (encrypted Open Connection Request 2 tail and its key derivation, `0x8A` sealing, the `0x9B` challenge VM, spawn attestation), accepting the legal, ToS and account-ban risk. Method stays clean-room: binary analysis produces a behavioural/algorithmic spec in `docs/spec/` (algorithms named, constants and data layouts recorded with evidence); a separate implementation step writes our own Rust from that spec, never by transcribing pseudocode. Standard primitives come from audited crates (one workspace dependency line each). Never ship or commit Roblox key material beyond what the spec must record to interoperate.
- **Migration:** complete. The interim protocol was deleted when the compatible transport became the default; no dual-protocol shims remain.

### Asset fetching (owner decision, 2026-12-11)

`rbx-assets` may fetch content from Roblox's asset delivery service at runtime.

- **Never commit fetched content.** The cache directory is gitignored; no asset bytes land in git, in test fixtures or in release bundles. Tests use synthetic fixtures or a fake transport.
- **Precedence:** a local `--content-dir` entry wins over the cache, and the cache wins over the network.
- **Injectable transport:** `rbx-assets` defines the request/response trait; the player supplies the HTTP client. No test touches the network.
- **Authenticated fetches** use the run's session (cookie or redeemed ticket) only on Roblox hosts; without one, public assets only. `401`/`403` are typed failures, not retry targets.
- **Polite by default:** bounded concurrency, exponential backoff on `429`/`5xx`, a per-run request budget, and a user agent naming rustblox.

### Parity target (owner decision, 2026-12-12)

The target is 1:1 observable behaviour with the official Roblox client, pinned to client version
`0.750.0.7502041` (the reflection dump commit). Parity is measured, not asserted:

- **Script API**: every reflected member present with the right kind and access rules (tracked in
  `docs/spec/script-api.md`); per-member behaviour tracked as implemented vs placeholder.
- **Lua app layer**: the client-side application is Lua in Roblox. The default is Roblox's own
  CoreScripts and LuaApp, loaded at runtime (see "CoreScripts and LuaApp"). Our original Luau
  (`rbx-corescripts` plus a PlayerModule) is the fallback when no Roblox copy is available and
  exposes the same script-visible surface.
- **Wire protocol, file formats, asset formats, rendering, physics**: each has a spec with
  confidence labels; gaps are listed there and in the parity table generated by the API harness.

**Chrome identity.** Applies to rustblox's own fallback chrome and to anything we draw natively
(launcher, error screens, debug overlays). Drop-in refers to behaviour, script surface, wire and files, not to Roblox's
trade dress. The client chrome (topbar, menus, chat, hotbar, dialogs, loading states) is rustblox's
own design system, defined in `docs/spec/ui-design.md`: neutral surfaces, one accent, consistent
type/spacing/radii, icons drawn by us. Never copy Roblox's logos, icons, textures, exact palette or
component measurements; keep the familiar affordances (Esc menu, Tab player list, chat keys, hotbar
digits, topbar inset) because games and players rely on them.

Changing the pinned client version is an integration-owner change: regenerate the reflection
database, re-run the coverage harness, and review every spec's open questions.

### CoreScripts and LuaApp (owner decision, 2026-12-12)

The client runs Roblox's own CoreScripts, CorePackages/LuaPackages and LuaApp so the UI is the
real one. The engine's job is to host them faithfully.

- **Never stored in the repo.** No Roblox Lua, `ExtraContent`, LuaPackages, fonts, textures or
  sprite sheets in git, test fixtures or release bundles. `scripts/check.sh` refuses them.
- **Runtime sources, in precedence order:** `--corescripts-dir` (a user-supplied `ExtraContent`
  root), a detected local install of the official client (including Sober's data directory),
  the gitignored `/rbx-corescripts-cache`, then Roblox's setup CDN packages for the pinned
  version, verified against the deploy manifest before use. The player ships its Lua only as
  compiled patches (`extracontent-models.zip`); the same-version Studio packages
  (`extracontent-scripts.zip`, `extracontent-luapackages.zip`) carry the in-experience
  CoreScripts, CorePackages and PlayerScripts as source and are the default for running them.
  Offline with no source: our fallback chrome.
- **How they work** is learned from behaviour: `RobloxPlayer` via the biara MCP tools and live
  observation of the official client (Sober) for boot order, DataModel layering, security
  identities, services, flags and visuals. Findings go into `docs/spec/` as behavioural specs; never
  transcribe decompiled code.
- **Engine APIs the scripts call** are implemented natively in our crates. Reading the Lua is
  allowed to discover which APIs and semantics are required; the Lua itself is never copied.
- **Tests** that need the real scripts are `#[ignore]`d with the reason "needs Roblox
  CoreScripts" and run locally; default tests use synthetic module trees.

### Roblox shaders (owner decision, 2026-12-12)

`shaders-from-roblox/` (gitignored, owner-supplied GLSL extracted from the pinned client's shader
pack) is a rendering reference: pass structure, inputs, lighting/tonemap/fog models and their
parameters may inform our WGSL so output matches. Never commit the files or mechanical
translations of them; our shaders stay our own code, with the reference shader name cited in
`docs/spec/render.md`.

## Layout and layering

| Crate | Owns | May depend on |
|---|---|---|
| `rbx-math` | value types | nothing internal |
| `rbx-variant` | `Variant` property values, `Ref` instance ids | math |
| `rbx-reflection` | class/property metadata (embedded generated database) | math, variant |
| `rbx-reflection-gen` | dev-time generator for the reflection database | reflection |
| `rbx-dom` | instance tree | math, variant, reflection |
| `rbx-formats` | rbxl/rbxm I/O, plus `Tree` <-> dom conversion | math, variant, reflection, dom |
| `rbx-script` | Luau host + engine API; world services reached through traits it defines | dom, variant, math |
| `rbx-physics` | mass, assemblies, queries, simulation (plain ids, dom-independent) | math |
| `rbx-render` | rendering | dom, math |
| `rbx-raknet` | RakNet transport: offline handshake, datagrams, reliability, ordering, splits, MTU (no sockets) | nothing internal |
| `rbx-rtcio` | RbxTransport transport: RUPP envelope, QUIC/TLS client with certificate pinning, RtcIo channels and control (owns its socket thread) | nothing internal |
| `rbx-net` | replication over Roblox's wire protocol | raknet, rtcio, dom, variant, reflection, formats, math |
| `rbx-audio` | sound engine (plain ids, dom-independent) | math |
| `rbx-input` | input pipeline (plain structs, dom-independent) | math |
| `rbx-gui` | 2D GUI layout, paint order, hit testing (plain nodes, dom-independent) | math |
| `rbx-coregui` | core GUI host: protected CoreGui service, core-script boot, inset and core registry | dom, script, gui, corescripts, math |
| `rbx-corescripts` | original Luau core UI modules (topbar, player list, backpack, chat, health, notifications, escape menu) | nothing internal |
| `rbx-anim` | tween timelines, easing, keyframe pose evaluation and blending (dom-independent) | math |
| `rbx-assets` | local content store, URI resolution, open-format decoding (dom-independent) | math |
| `rbx-services` | local DataStore/MemoryStore/Messaging/teleport/marketplace backends (dom-independent) | math |
| `rbx-terrain` | voxel terrain storage, fill primitives, meshing, queries (dom-independent) | math |
| `rbx-effects` | particles, beams, trails, legacy effects, explosions simulation (dom-independent) | math |
| `player` | engine wiring: maps the dom onto subsystems, implements rbx-script's service traits, CLI | all |

- Never add an edge that goes up a row or between peer subsystems. If two subsystems need to talk, put the shared type in a lower crate or connect them in `player`.
- Adding a new crate or changing the layering is an integration change. Only the integration owner does it, never a swarm worker.

## Concurrency rules

- Work in your own isolated checkout (an ovnfs checkout or a branch). Never work directly in the shared folder.
- Stay inside the crate(s) your task names. Touching another crate's public API needs its owner's agreement.
- Shared files have conflict hot spots: the root `Cargo.toml`, `Cargo.lock`, `AGENTS.md` and `.github/`. Keep edits there minimal. Declare external dependencies once under `[workspace.dependencies]` and use them with `dep.workspace = true`; workers may add one line there per dependency they need, and nothing else in the root manifest. Prefer pure-Rust, widely used, MIT/Apache-compatible crates. Rebase before landing and regenerate `Cargo.lock` rather than hand-merging it.
- Shared contracts (`rbx-variant`, the `rbx-formats` `Tree`, and the `rbx-math` type fields) change only through the integration owner. If you need a change, report it instead of making it.
- Keep commits small and focused on one crate. Use the subject format `<crate>: <imperative summary>`.

## Code rules

- Edition 2024, toolchain pinned in `rust-toolchain.toml`.
- `unsafe` is denied workspace-wide. A crate that genuinely needs it (FFI, GPU, audio) adds `#![allow(unsafe_code)]` at the narrowest scope with a `// SAFETY:` comment on every block. Such changes need review.
- No `todo!()`, `unimplemented!()`, `dbg!` or placeholder stubs in landed code.
- Public items get doc comments. Docs build with `-D warnings`.
- Tests sit next to the code (`#[cfg(test)]`) or in the crate's `tests/`. Use deterministic tests only: no network, no wall-clock timing.

## Testing rendering without the desktop

Never open a window on the user's desktop and never touch their `DISPLAY`
(`:0`) or Wayland session while testing. Use the headless player instead: it
runs the same client stack (server and client sessions, CoreScripts, physics,
render passes, post, GUI overlay) into an offscreen texture.

```sh
# One command: captures target/headless/{escape,players,chat}.png.
scripts/headless.sh /tmp/demo.rbxlx target/headless

# Or drive it directly; no display environment is needed.
env -u DISPLAY -u WAYLAND_DISPLAY target/debug/player play /tmp/demo.rbxlx \
    --headless --size 1280x720 --mute \
    --input-script target/headless/escape.input \
    --capture-on-input-mark --capture-dir target/headless
```

Write an input timeline (text or JSON; see `docs/spec/client-app.md` §3.6 for
the grammar and the full event list). A `mark <name>` line captures
`<capture-dir>/<name>.png` when `--capture-on-input-mark` is set; a key or
mouse `press`/`click` is down on its frame and up on the next.

```
300ms key Escape press
400ms mark escape
```

Rules:

- `--frames N` and `--dt S` are valid only together with `--headless`; the
  fixed timestep is what makes captures reproducible. The same place, script,
  timestep and adapter hash identically.
- Captures are the final image the window would present (post-tonemap plus
  GUI), written as RGBA PNGs. `--capture <frame>:<path>` is repeatable and
  `--capture-every N --capture-dir DIR` captures frames `0, N, 2N, …`.
- Input goes through the window translator (`client::input`), not a side
  channel, so it exercises `UserInputService`, `ContextActionService`,
  `GuiService` and `TextBox` focus exactly as hardware would.
- The GPU path needs a Vulkan adapter but no display. On a machine without an
  adapter, parser and GPU-free loop tests still run normally; the deterministic
  capture test is `#[ignore]`d as a GPU test.
- Live `play --join` stays windowed. Do not use `gamescope --backend headless`
  as a substitute; its Xwayland socket was unreachable from outside the
  process. See `docs/spec/client-app.md` §3.6.3.

## The gate

`scripts/check.sh` must pass before anything lands. It runs fmt, clippy with `-D warnings`, the tests and the docs, and it refuses a tracked `RobloxPlayer`. CI runs the same script.
