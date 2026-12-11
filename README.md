# rustblox

An independent, MIT-licensed reimplementation of the Roblox engine in Rust.

rustblox reads Roblox place and model files (`.rbxl`, `.rbxlx`, `.rbxm`, `.rbxmx`), builds a live
instance tree, runs Luau scripts against a reimplemented engine API, simulates physics, terrain,
audio and networking, and renders the result — headlessly, in a server/client session, or in a
window.

It is not affiliated with, endorsed by, or connected to Roblox Corporation. See
[Clean room](#clean-room) and [NOTICE.md](NOTICE.md).

**Status:** early and incomplete. Subsystems land continuously behind one gate; treat everything as
subject to change. See [Limitations](#limitations).

Parity target: the official client at version `0.750.0.7502041`. The client application layer is our
own Luau (core scripts plus a PlayerModule), never Roblox's; `--corescripts-dir` can load a
user-supplied copy. Coverage is measured in [`docs/spec/script-api.md`](docs/spec/script-api.md).

Drop-in means behaviour, script surface, wire protocol and file formats — not Roblox's look. The
chrome is rustblox's own design system (`docs/spec/ui-design.md`); place content in the viewport is
whatever the place defines.

## Quick start

Requirements: Rust 1.100 (pinned in `rust-toolchain.toml`, edition 2024), and on Linux a C compiler
plus ALSA development headers for audio output (`libasound2-dev` on Debian/Ubuntu,
`alsa-lib-devel` on Fedora), plus `libwayland-dev` and `libxkbcommon-dev` on Linux. A GPU and a
display are needed only for `play`.

```sh
cargo build --release

# Run a place headlessly for 120 frames with a server script context.
cargo run -p player -- run place.rbxlx --frames 120

# Run an in-process server plus two clients and interleave their output.
cargo run -p player -- session place.rbxlx --clients 2 --frames 300

# Open a window with 3D, GUI, input and audio.
cargo run -p player -- play place.rbxlx --width 1280 --height 720
```

Every mode takes `--content-dir <DIR>` for local assets (default `<place-dir>/content`), and the
server modes take `--data-dir <DIR>` for persistent service state (default `./rbx-data`).
`player <mode> --help` lists all options.

## The gate

Every change must pass, and CI runs the same script:

```sh
scripts/check.sh
```

It runs `cargo fmt --check`, clippy with `-D warnings`, the workspace tests and rustdoc with
`-D warnings`, and fails if the proprietary `RobloxPlayer` reference binary is ever tracked.

## Workspace

| Crate | Role |
|---|---|
| `player` | Binary and library: CLI, engine wiring, headless runner, sessions, windowed client |
| `rbx-math` | Value types: `Vector2`/`Vector3`, `CFrame`, `Color3`, `BrickColor` palette, `UDim2`, sequences, rays, regions |
| `rbx-variant` | `Variant` property-value model and `Ref` instance ids |
| `rbx-reflection` | Class, property, event and enum database, generated from a pinned API dump plus curated, cited defaults |
| `rbx-reflection-gen` | Development-time generator for the reflection database |
| `rbx-dom` | Instance tree: parenting, destruction, cloning, attributes, tags, ordered change signals |
| `rbx-formats` | Binary and XML place/model readers and writers, plus conversion to and from the live tree |
| `rbx-script` | Luau host: scheduler, signals, `require`, datatypes, and the script-facing services |
| `rbx-physics` | Mass and assemblies, spatial queries, constraints, solver, mesh collision, terrain collider |
| `rbx-render` | Camera and lighting math, primitive meshes, wgpu backend, GUI overlay, system-font text |
| `rbx-audio` | Sound playback state, rolloff and distance models, effect chains, offline mixer, audio graph |
| `rbx-input` | Platform-neutral input pipeline, `UserInputService`/`ContextActionService` model |
| `rbx-gui` | 2D GUI layout, paint order and hit testing |
| `rbx-anim` | Tween timelines and easing, keyframe animation, pose blending |
| `rbx-terrain` | Smooth voxel terrain: fill primitives, voxel I/O, meshing, queries, serialization |
| `rbx-effects` | Particles, beams, trails, legacy effects, explosions |
| `rbx-assets` | Offline content store and decoders (PNG/JPEG/TGA, glTF/OBJ, WAV/Ogg/FLAC/MP3) |
| `rbx-services` | Local DataStore, MemoryStore, Messaging, teleport and marketplace backends |
| `rbx-net` | Replication and remotes over the Roblox protocol |

Layering rules and ownership live in [AGENTS.md](AGENTS.md).

## Documentation

Behaviour is specified before it is implemented. Specs live in [`docs/spec/`](docs/spec/) and carry
test vectors and open questions:

| Area | Specs |
|---|---|
| Value types | `math-vectors`, `math-cframe`, `math-color-udim`, `math-geometry` |
| Instance tree and metadata | `dom-instance`, `reflection` |
| File formats | `formats-binary`, `formats-xml`, `formats-attributes` |
| Scripting | `script-host`, `script-datatypes`, `frame-pipeline` |
| World simulation | `physics`, `terrain`, `effects`, `humanoid-character`, `tween-animation` |
| Presentation | `rendering`, `gui-layout`, `input`, `audio` |
| Content and persistence | `assets`, `server-services` |
| Networking | `net-replication` and the Roblox-protocol transport and application specs |
| Player binary | `player-run`, `player-play` |

[`docs/spec/README.md`](docs/spec/README.md) describes the required shape of a spec.

## Clean room

rustblox is an independent reimplementation. It does not contain Roblox's code, scripts, shaders or
assets, and nothing here is translated from decompiled or disassembled Roblox code.

- Roblox's own binary is not tracked; the `RobloxPlayer` file in a checkout is ignored by git and is
  only ever used to write behavioural specs, never implementation.
- Roblox's documentation is CC BY 4.0 and some facts (the BrickColor palette, material properties,
  curated defaults) are re-expressed from it with attribution in [NOTICE.md](NOTICE.md). The
  reflection database holds interface facts only, with no description text.
- Content resolves from `--content-dir` first, then a local cache; with fetching enabled, `rbxassetid://`
  references are requested from Roblox's asset delivery service at runtime. Fetched content is
  third-party material: it lives in a gitignored cache and is never committed or bundled.
- Default assets that the original engine ships — the default character, its animations, particle
  textures — are replaced by original designs; nothing is bundled into the repository.

[AGENTS.md](AGENTS.md) is the full policy, including the list of allowed reference sources.

## Limitations

- **Networking has gaps inside the compatible protocol.** `player session` and `player play` run over
  the Roblox protocol: RakNet transport, the join handshake with ticket carriage, `0x0B` join data,
  the `0x83` application chain, remote events and functions, physics uploads and specialised visual
  properties. Steady-state instance and property changes use join-data creation records, and
  attributes, tags and the `0x85` server pose stream are not carried yet.
- **Live-service joins are not wired end to end.** The ticket provider and the `player auth-ticket`
  diagnostic obtain a place ticket from a caller-supplied session cookie; a client mode that joins
  Roblox's servers and builds the world from join data is the next step. Credentials are never
  logged or stored.
- **Engine parity is partial.** Mesh LODs are decoded but the renderer submits the full index buffer;
  mesh collision decomposition is approximate; some property defaults remain zero-fallbacks; audio
  device loss is not recovered until restart. Each spec's open-questions section lists the rest.
- Formats: binary `String`/`ProtectedString`/`ContentId` are distinguished only when the declared
  property type is known; XML cannot carry an `AssetContentMap` bundle id.
- Audio device loss is not recovered until restart; audio is mixed at 48 kHz and linearly resampled
  to the device rate.

## Licence

MIT — see [LICENSE](LICENSE). Third-party data and dependencies are credited in [NOTICE.md](NOTICE.md).
"Roblox" is a trademark of Roblox Corporation; rustblox is not affiliated with or endorsed by it.
