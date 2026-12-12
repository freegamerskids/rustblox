# Client frame and boot performance

How the client spends its frame and boot time, what the engine does to keep
that time small, and how to measure it. This spec covers the headless and
windowed `player play` paths with Roblox's own CoreScripts
(`--corescripts roblox`); the fallback chrome has the same architecture but a
much smaller tree.

## 1. Targets

Measured on the development machine (12-core x86-64, Vulkan adapter, headless
1280x720, release build, CoreScripts source tree cached):

| Metric | Target | Result |
|---|---|---|
| Warm boot to first frame | < 3 s | 2.8-2.95 s |
| Steady-state frame, release, excluding readback | < 8 ms CPU | 7.2-7.3 ms |
| Debug steady state, relative to the 1 fps baseline | at least 10x faster | 32.7 ms/frame (30x) |
| 120 frames + boot, wall clock | (baseline 25.9 s) | 4.0 s |

The steady and first-frame figures include the rbx-gui hidden-subtree paint
fix from the layout owner (`rbx-gui: resolve hidden subtrees for geometry
without paint work`); without it, the concurrent layout change described in
Section 5 costs about 7 ms of every frame.

The boot figure includes reading the place, constructing the in-process
server/client session, installing the CoreScripts source tree, running the
initial script resumption point and presenting frame 0. The steady figure is
the mean of frames after the CoreScripts UI has settled (frames 20 and later
in a 140-frame run); frames 0-2 still do the one-time UI construction the
scripts perform on their first frames and are excluded from the steady mean.

## 2. Measurement

### 2.1 Per-frame table

`player play --headless --profile-frames` (or `RUSTBLOX_PROFILE_FRAMES=1`)
prints two tables:

1. a boot breakdown (place, content, flags, session, server/client boot,
   source-tree load, tree install, script boot), and
2. one row per frame with these wall-clock columns, in milliseconds:

| Column | Phase |
|---|---|
| `total` | the whole frame, from queuing input to the end of the readback |
| `input` | queuing the frame's translated input |
| `engine` | the displayed client's `Engine::advance` |
| `sched` | the script scheduler frame |
| `sig` | `RunService` signal handlers and render bindings |
| `resume` | resumed coroutines, timers and deferred jobs |
| `phys` | the physics step and its tree writes |
| `audio` | the audio row |
| `net` | network receive and send |
| `anim` | animation and tween advancement |
| `inrow` | the client input row |
| `svc` | service frame phases |
| `fx` | the visual effects phase |
| `ctrl` | the native camera/control/animation controller |
| `hostx` | in-process server advance and any other clients |
| `eng_gui`, `eg_*` | engine-side GUI layout and computed-property write-back (only when the host has not installed its own GUI layout) |
| `style`, `st_*` | overlay style resolution and its walk/catalog/explicit/resolve/overlay parts |
| `map` | mapping the GUI tree into plain nodes |
| `layout` | GUI layout |
| `sync` | writing computed `Absolute*`/`TextBounds` values back to the tree |
| `draw` | flattening the layout into the draw list |
| `hit`, `install` | building and installing the hit tester |
| `core` | reading the core leave/mute flags |
| `scene`, `snap` | building the render input and its immutable snapshot |
| `overlay` | converting the draw list and preparing overlay geometry |
| `render` | submitting the render passes |
| `read` | reading the final image back (captured frames only) |

Profiling is cheap when off: every phase is an `Option<&mut …>` and no clock
is read unless the option is `Some`. With profiling on, the clock reads are
`Instant::now` pairs around phases, not per instance or per property.

The table also prints the DataModel size so a run can be compared with
another: CoreScripts create roughly 74,000 instances (of which about 3,100
are GUI nodes) from a 1 KB place file.

### 2.2 External profilers

This machine has no usable performance-monitoring unit and
`kernel.perf_event_paranoid=2`, so `perf record -g` cannot open call-graph
events. The following still work and were used:

- `perf record -e cpu-clock -F 500` for a flat self-time symbol profile
  (user-space only); it identifies the hot functions but not their callers.
- `gdb -p <pid> -batch -ex 'thread apply all bt 18'` sampling for caller
  attribution of the flat profile.
- The in-process phase table above for reliable proportions; it is the
  primary tool.

`cargo flamegraph`/`samply` require the same call-graph events and are not
usable here.

### 2.3 Reproducing

```sh
# Release, warm caches, headless. The first run populates the source-tree
# cache; later runs take the fast path.
cargo build --release -p player
env -u DISPLAY -u WAYLAND_DISPLAY \
    target/release/player play /tmp/demo.rbxlx --headless \
    --frames 140 --corescripts roblox --profile-frames > profile.txt

# Boot only.
env -u DISPLAY -u WAYLAND_DISPLAY \
    target/release/player play /tmp/demo.rbxlx --headless \
    --frames 0 --corescripts roblox --profile-frames

# Boot to first frame, wall clock.
env -u DISPLAY -u WAYLAND_DISPLAY /usr/bin/time -f '%e s' \
    target/release/player play /tmp/demo.rbxlx --headless \
    --frames 1 --corescripts roblox
```

## 3. Baseline evidence (commit c516021)

Before the fixes below, the same command took 25.9 s wall for 120 frames and
9.0 s to boot. The phase table (mean of 120 frames, release) was:

| Phase | ms/frame |
|---|---|
| total | 135.9 |
| engine | 84.4 |
| script scheduler | 72.2 |
| audio row | 55.2 |
| physics | 11.7 |
| signals | 2.6 |
| resume | 2.6 |
| effects | 11.6 |
| style resolution | 42.0 |
| GUI mapping | 6.4 |
| GUI layout | 1.3 |
| render submit | 0.5 |

A flat `perf` profile of the same run reported:

| Symbol | Self time |
|---|---|
| `__memmove_evex_unaligned_erms` | 25.6% |
| `Instance::class_name` | 19.8% |
| `Inner::preorder` | 7.2% |
| `ReflectionDatabase::class` | 5.5% |
| `__memcmp_evex_movbe` | 5.1% |
| hash a `&str` | 3.8% |
| SipHash | 2.9% |
| `Inner::level_order` | 1.9% |

`gdb` samples placed the audio and effects walkers, the style resolver and
the GUI mapper on those symbols. The top five costs were:

1. **Whole-DataModel audits every frame.** `AudioHost::sync` walked all
   74,000 instances seven times and built two 74,000-entry sets (55 ms);
   `EffectsHost::sync_instances`, including the explosion-membership refresh
   called from the physics blast phase, walked the tree twice more (11.6 +
   ~6 ms); `StyleResolver::from_tree` walked it again and then classified
   every GUI property (42 ms); physics and `player_gui_roots` also did
   whole-tree or breadth-first scans.
2. **Class names were cloned `String`s.** Every walk, mapping pass and
   reflection lookup copied the class name; `class_name` plus its memcpy was
   ~45% of the profile.
3. **Reflection lookups per instance/property.** Materializing class defaults,
   filtering non-scriptable properties and resolving style defaults consulted
   the reflection database with string hashing for each instance and each
   property read.
4. **Boot re-read the 326 MB / 61,000-file CoreScripts source tree** from disk
   on every launch: 5.3 s of the 8.0 s boot, plus 0.5 s to create the 68,000
   `ModuleScript`/`Folder` instances.
5. **Whole-tree lookups for stable roots and repeated hit-tester clones.**
   `player_gui_roots` did a breadth-first search of the DataModel for
   `PlayerGui`, and the 3,000-target hit tester was rebuilt and installed
   every frame.

## 4. What changed

### 4.1 Change tags in the instance tree

`rbx-dom` now exposes cheap change tags, maintained where occurrences are
already recorded (`Ops::emit`) or where a parenting change is committed:

- `Dom::change_epoch()`: every observable occurrence;
- `Dom::structure_epoch()`: parenting changes, i.e. the reachable set changed;
- `Dom::tags_epoch()`: tag lifetimes (collection-service occurrences are not
  attributed to an instance class);
- `Dom::class_change_epoch(class)`: last change to an instance of exactly that
  class;
- `Dom::interface_change_epoch(interface)`: last change to an instance of a
  class that is or inherits a reflected interface (`BasePart`, `GuiObject`,
  `UIComponent`, `LayerCollector`, `Attachment`, `JointInstance`,
  `Constraint`, `Terrain`; one cached bitmask per class);
- `Instance::last_change_epoch()`: last occurrence targeting one instance.

They are compared for equality only and wrap safely.

### 4.2 Revision-gated host mirrors

- **Audio**: the mirror walks only when the structure tag, a class in
  `AUDIO_CLASSES` (`Sound`, `SoundGroup`, `Wire`, `SoundService`, the wirable
  audio classes, legacy sound effects and `Workspace`) changed. Resolved
  assets force a walk through `invalidate_sync`.
- **World-space GUI canvases**: a `SurfaceGui`/`BillboardGui` canvas is
  rasterised into its own display-referred texture only when the newest
  `Instance::last_change_epoch()` in its own subtree or its physical pixel size
  changed. The layer list
  itself is cached on the structure tag, so a camera move over an
  offset-sized billboard costs one quad draw rather than a 2D layout and glyph
  rasterisation. Placement and cache keys are specified in
  `docs/spec/world-gui.md` §5.1.
- **Effects**: the mirror walks only when the structure tag, `Terrain`,
  `Workspace` or an effect class changed. A parent part or attachment moving
  does not force a walk: each effect's anchor dependencies (its parent, an
  attachment parent and both trail/beam attachments, with their epochs) are
  watched, and only the affected anchors are recomputed from the tree. The
  separate explosion-membership refresh is gated on the structure tag and
  `Explosion`. Resolved content invalidates the mirror.
- **Physics**: the mirror reconciles only when the structure tag, `Workspace`,
  the mirrored classes, or the `BasePart`/`Attachment`/`JointInstance`/
  `Constraint` interface tags changed. Write-back records the post-write
  revision, so a simulated frame does not force the next frame's walk. Terrain
  keeps its own revision check, and resolved mesh content invalidates the
  mirror.

The previous mirror state is exact when the tags are unchanged, so skipping
the walk is equivalent to walking and comparing.

### 4.3 Cheaper names and property access

- Class names are interned process-wide and stored as `&'static str`;
  `Instance::class_name` neither allocates nor copies.
- `Slot` mirrors `Name` beside the property map, so `find_first_child`,
  `find_first_child_of_class` and name comparisons do not do a map lookup per
  visited child.
- Property access tags are computed once per class: a class's declared names
  and the subset hidden from script reads (`NotScriptable`, `WriteOnly`) are
  cached, replacing a reflection lookup on every property read.
- Reflected default properties are materialized once per class and cloned for
  each new instance, replacing per-instance reflection work during boot and
  instance creation.

### 4.4 Incremental style resolution

`GuiSceneCache` keeps the resolved style across frames. It invalidates only
when:

- the structure or tag-lifetime tag changed;
- a watched instance was destroyed/reparented (structure) or changed;
- a watched GUI node's style inputs changed: name, tags, attributes, `GuiState`
  or its explicit property name set;
- a watched `StyleSheet`/`StyleRule`/`StyleLink`/`StyleQuery`/`StyleDerive`
  instance changed.

A streamed write to a property that stays explicit (a tween on `Size`, for
example) keeps the explicit set identical, so the cascade is reused while the
mapping and layout still run. The inactive (no style sheets) case falls back
to the global change tag; that path is only used by the small fallback chrome.

GUI roots (`PlayerGui`/`CoreGui`) are cached on the structure tag, removing
the breadth-first search from every frame.

### 4.5 CoreScripts source-tree cache

`rbx_coregui::source::load_with_cache` serializes the loaded
`RobloxSource` (normalized trees plus the module registry) with postcard to
`<content-cache>/<version>/cache/source-tree-v1.postcard`, beside the
translated bytecode cache. The cache is written atomically and its failures
are ignored. It is used only for the managed version cache and only when the
stamp matches: cache format version, origin (`studio`/`compiled`/`auto`,
because the tree differs), the length and modification time of every
`studio/*.zip` pack and of the compiled `InExperience.rbxm` patch. A source
root without those packs is always loaded fresh, so a hand-edited or
user-supplied source directory is never served stale.

Warm boot reads and decodes the ~108 MB cache in ~0.12 s instead of reading
61,000 files (5.3-6.3 s), then creates the 68,000 instances in ~0.5 s.

### 4.6 GUI frame work

- The frame driver claims the GUI layout before the first advance, and the
  engine-side layout and computed-property sync stays off from frame 0 on
  (both front ends lay the tree out and install a hit tester in the same
  frame). Without the claim, frame 0 mapped and laid the whole tree out
  twice; that was 34 ms of its cost.
- The style resolver is cached as described above.
- The overlay still maps, lays out, flattens the draw list and installs a hit
  tester every frame; these are the remaining steady costs (Section 6).
- World-space canvases add no steady layout work when their content and
  physical size are unchanged: `GuiOverlay::prepare_world` reuses the prepared
  frame and `WorldGuiPass` reuses the texture. Only the composite quad is
  submitted each frame.

## 5. Results

Warm release build, 1280x720 headless, CoreScripts from the version cache:

| Metric | Before (c516021) | After |
|---|---|---|
| Boot (`--frames 0`) | 9.0 s | 2.13 s |
| Boot to first frame (wall) | ~9.5 s | 2.81-2.95 s |
| 120 frames + boot (wall) | 25.9 s | 3.97-4.08 s |
| Steady frame (CPU, excl. readback) | ~136 ms | 7.2-7.3 ms |
| Debug steady frame | ~1000 ms | 32.7 ms |

The "after" column is this branch rebased onto `61cfe82` with the layout
owner's `fe2da96` paint fix applied for the measurement. Without that fix the
same branch measures 12.4 ms/frame: `61cfe82` had begun resolving every hidden
subtree through the full paint pipeline, which is a layout regression owned by
the rbx-gui layout work, not by this branch. With it, layout is 2.65 ms again
and the total is below the target.

Warm boot breakdown after the fixes:

| Phase | Time |
|---|---|
| place load + import | 6-7 ms |
| content host, flags, localizations, fonts | 38-46 ms |
| session (both boots + join) | 2.08 s |
| — server boot | < 1 ms |
| — client core install | 0.64 s |
| — — source load (cached) | ~0.12 s |
| — — tree install | ~0.51 s |
| — client script boot | 1.41 s |
| process/`main` overhead and frame 0 | remainder of 2.81 s |

Steady frame after the fixes (mean of frames 20-139, release, 140-frame run):

| Phase | ms/frame |
|---|---|
| total | 7.3 |
| engine | 0.66 |
| — signals | 0.40 |
| — physics | 0.14 |
| — audio | ~0 |
| — in-process server | 0.63 |
| style resolution | 0.46 |
| GUI mapping | 2.0 |
| GUI layout | 2.65 |
| computed-property sync | 0.22 |
| hit tester + install | 0.21 |
| scene + snapshot | 0.07 |
| overlay preparation | 0.04 |
| render submit | 0.31 |

The remaining steady costs are layout (text shaping, including rich-text
parsing), mapping (about 3,100 GUI nodes with property reads and style
overlay checks), the CoreScripts' own signal handlers, and render submission.
None of them requires whole-DataModel scans.

Capturing a frame adds the readback, which the table reports separately; it
is not part of the "excluding readback" target.

## 6. Correctness and verification

The caches are observational optimizations: every gate answers "did anything
the consumer reads change?" using the tags above, and a false positive only
does the old work. A false negative would be a correctness bug; the watched
inputs are the complete set of fields each consumer reads:

- audio reads only its classes, `Workspace`, parenting and resolved assets;
- effects read effect instances, the parent/attachment instances their
  anchors depend on, `Workspace` and resolved textures;
- physics reads `Workspace`, mirrored part/joint/attachment/constraint
  classes, the same interfaces, terrain state and resolved mesh content;
- style resolution reads GUI node identity/name/tags/attributes/`GuiState`/
  explicit property set, the style instances, and the structure.

Verification performed:

- The full workspace test suite and `scripts/check.sh` pass.
- Targeted tests: DOM change tags (`dom_handles.rs`), interface tags
  (`dom_handles.rs`), style-cache reuse and invalidation (`engine::style`),
  source-tree cache round-trip and stamp rejection (`rbx_coregui::source`),
  property access and default caching (existing `rbx-dom` reflection tests).
- The ignored real-CoreScripts tests pass: `player` CoreScripts boot/escape/
  screenshot, GUI icon ligatures, localization; `rbx-coregui` source tree;
  `rbx-clientpack` real packs; `rbx-bytecode` real modules; `rbx-assets`
  translations.
- Headless captures are pixel-identical before and after the change. The
  escape-menu timeline (400 ms Escape press, mark at 500 ms, capture frame 30)
  produced the same PNG from the unmodified `61cfe82` main and from this
  branch with the layout fix applied (`sha256
  045dd4a8bb43e89a21fcdb83e7194ad0674b52755d78c8fcc28d75e7a5bfa7da`), at
  23.0 s vs 4.0-5.0 s wall; against `c516021` the same frame was also
  identical (`sha256 fe4da6d6...4e78`) at 27.4 s vs 3.7 s.

## 7. Remaining work

- GUI layout is still the largest single steady cost (2.65 ms). Rich-text
  parsing and text shaping dominate it; caching shaped text by (text, font,
  size) and flattening the layout tree are the next wins, owned by the
  rbx-gui layout work.
- GUI mapping still reads every mapped property through `EffectiveProperties`
  and clones `Variant`s into plain nodes. A property-versioned map cache would
  cut the 1.7-1.9 ms.
- Frames 0-2 spend 0.4-0.5 s each building the CoreScript UI. That work is
  script-driven; the bridge cost (property reads/writes, instance creation) is
  the place to look, not the engine frame loop.
- The source-tree cache is a 108 MB file. A compact encoding or compression
  would reduce cold-cache memory pressure at some decode cost.
