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
- **Off-limits:** `shaders/`, `scripts/`, `LuaPackages/`, `BuiltInPlugins/`, `BuiltInStandalonePlugins/`, `CompiledPackages/`, `textures/`, `avatar/`, `studio-svg-textures/`, `QtResources/` and `translations/`. These hold Roblox's code and assets.

### Network protocol target (owner decision, 2026-12-11)

`rbx-net` speaks Roblox's own client/server wire protocol. Roblox account authentication and connections to Roblox's live services are outside its scope.

- **Sources:** public protocol documentation and community write-ups, plus black-box observation. Never decompiled or disassembled client code, and never copied protocol-implementation source.
- **Migration:** complete. The interim protocol was deleted when the compatible transport became the default; no dual-protocol shims remain.

### Asset fetching (owner decision, 2026-12-11)

`rbx-assets` may fetch content from Roblox's asset delivery service at runtime.

- **Never commit fetched content.** The cache directory is gitignored; no asset bytes land in git, in test fixtures or in release bundles. Tests use synthetic fixtures or a fake transport.
- **Precedence:** a local `--content-dir` entry wins over the cache, and the cache wins over the network.
- **Injectable transport:** `rbx-assets` defines the request/response trait; the player supplies the HTTP client. No test touches the network.
- **Public assets only** until account authentication lands; `401`/`403` are typed failures, not retry targets.
- **Polite by default:** bounded concurrency, exponential backoff on `429`/`5xx`, a per-run request budget, and a user agent naming rustblox.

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
| `rbx-net` | replication over Roblox's wire protocol | raknet, dom, variant, reflection, formats, math |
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

## The gate

`scripts/check.sh` must pass before anything lands. It runs fmt, clippy with `-D warnings`, the tests and the docs, and it refuses a tracked `RobloxPlayer`. CI runs the same script.
