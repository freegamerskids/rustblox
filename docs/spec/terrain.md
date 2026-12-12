# Smooth terrain: voxel grid, API, water, queries and place-file storage

Behavioural specification of the `Terrain` class that `rbx-physics`,
`rbx-render` and the place-file reader must agree on. It records observable
behaviour only. It contains no implementation, no decompiled material and no
bulk-copied text from the proprietary engine.

## 1. Scope

This spec covers:

- the `Terrain` instance: its parent, its relation to `Workspace`, its bounds
  and the inherited `BasePart` properties that have a terrain meaning;
- the smooth voxel grid: 4-stud cells, cell coordinates, world conversions,
  extents and operation volume limits;
- the voxel value model: a solid material and solid occupancy, a separate
  liquid occupancy, material slots, quantisation and the empty-cell rules;
- the terrain material palette and the `MaterialColors` table;
- the fill primitives `FillBlock`, `FillBall`, `FillCylinder`, `FillWedge` and
  `FillRegion`, with the exact cell-selection and occupancy math;
- `Clear`, `ReplaceMaterial`, `CountCells` and the deprecated legacy methods;
- `ReadVoxels`, `WriteVoxels`, `ReadVoxelChannels`, `WriteVoxelChannels` and
  the 3-D array layout;
- `CopyRegion`, `PasteRegion` and the `TerrainRegion` in-memory object;
- `CellCenterToWorld`, `CellCornerToWorld`, `WorldToCell` and the two
  preference variants;
- the water appearance properties and the water/fluid query hooks consumed by
  `humanoid-character.md` and `physics.md`;
- collision, touch events, raycasts, shape casts and overlap queries against
  terrain;
- serialisation of terrain in `.rbxl`, `.rbxm`, `.rbxlx` and `.rbxmx` place
  and model files: `SmoothGrid`, `PhysicsGrid`, `MaterialColors`, the
  Expanded-Terrain `VoxelGridAssetContentMap`, and `TerrainRegion`;
- a **rustblox choice** for the render mesh: Surface Nets over the occupancy
  field, with per-vertex isosurface projection;
- test vectors for the grid, the fill primitives, the read/write API, water,
  raycasts and serialisation.

Out of scope:

- the Studio Terrain Editor's brushes, its 1–64-stud brush sizes, the import of
  heightmaps and colour maps, and the Generate tool. This spec describes the
  runtime API those tools ultimately call, not their UI;
- the exact proprietary meshing algorithm, its material blending, its LOD
  scheme and its collision mesh. Our meshing algorithm is a labelled choice;
- terrain network replication, streaming and the client's partial view of a
  place. `rbx-net` owns those. This spec fixes the server-side value model;
- the visual shader of water and grass (wave shading, refraction, absorption,
  screen-space reflections, animated grass). The renderer may use the
  properties of 3.8 as inputs; their shading is not fixed here;
- Expanded Terrain's full storage and custom material system. The property
  names and the compatibility rule are described; the byte layout of
  `VoxelGridAssetContentMap` is an open question;
- `TerrainDetail`, `MaterialVariant` and other custom-material objects beyond
  the slot indirection named in 3.4.5;
- terrain in other `WorldRoot`s. This spec assumes one `Workspace` and its
  `Terrain`; `WorldModel`-local terrain is an open question;
- the physics solver's contact and fluid integration. This spec supplies the
  geometry, materials and quantities; `physics.md` and
  `humanoid-character.md` consume them.

## 2. Sources

### 2.1 Documentation

Snapshot for every Creator Hub source: commit
`8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10), the same snapshot used
by the other specs in this directory. Pages were read as the site's Markdown
rendition, `last_updated` 2026-12-10.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, `Terrain` class: <https://create.roblox.com/docs/reference/engine/classes/Terrain> | Voxel model, property meanings and defaults, every method signature, `MaxExtents`, fill descriptions, `ReadVoxels`/`WriteVoxels`, `ReadVoxelChannels`/`WriteVoxelChannels`, slots, `CountCells`, deprecated methods |
| S2 | Roblox Creator Hub, *Environmental terrain*: <https://create.roblox.com/docs/parts/terrain> | 4×4×4 cells, the default terrain material list, water properties, the material colour table used for heightmap colour maps |
| S3 | Roblox Creator Hub, *Materials*: <https://create.roblox.com/docs/parts/materials> | Material names, default base colours and the distinction between part materials and terrain materials |
| S4 | Roblox Creator Hub, *Collisions*: <https://create.roblox.com/docs/workspace/collisions> | `Terrain` inherits `BasePart`, collision groups apply to terrain voxels, `Touched`/`TouchEnded` fire for terrain contacts and ignore `CanCollide` |
| S5 | Roblox Creator Hub, *Raycasting*: <https://create.roblox.com/docs/workspace/raycasting> | Raycasts hit `BasePart` or `Terrain` cells, result fields, `CanQuery` exemption and streaming caveats |
| S6 | Roblox Creator Hub, `RaycastParams`: <https://create.roblox.com/docs/reference/engine/datatypes/RaycastParams> | `IgnoreWater`, filters, `RespectCanCollide`, `BruteForceAllSlow`, `Margin`, `SizeGradient` |
| S7 | Roblox Creator Hub, `Terrain:ReadVoxels`, `Terrain:ReadVoxelChannels`, `Terrain:WriteVoxels`, `Terrain:WriteVoxelChannels` (rendered from the class page): <https://create.roblox.com/docs/reference/engine/classes/Terrain> | Region alignment, `resolution = 4`, 4,194,304-voxel limit, channel identifiers, `Size` key, array dimensionality |
| S8 | Roblox Creator Hub, `TerrainRegion`: <https://create.roblox.com/docs/reference/engine/classes/TerrainRegion> | Copy/paste semantics, `SizeInCells`, `ExtentsMin`/`ExtentsMax`, non-replication |
| S9 | Roblox Creator Hub, `Region3` and `Region3int16`: <https://create.roblox.com/docs/reference/engine/datatypes/Region3>, <https://create.roblox.com/docs/reference/engine/datatypes/Region3int16> | `ExpandToGrid`, `Min`/`Max`, cell-coordinate interpretation |
| S10 | Roblox Creator Hub, `BasePart`: <https://create.roblox.com/docs/reference/engine/classes/BasePart> | `CanCollide`, `CanQuery`, `CanTouch`, `CollisionGroup`, `Material`, `Touched`/`TouchEnded` |
| S11 | Roblox Creator Hub, *Custom terrain materials*: <https://create.roblox.com/docs/parts/custom-terrain-materials> | The Expanded Terrain switch, slots, invalid-slot rendering and the limited public storage description |
| S12 | Roblox Creator Hub, `Material` enum: <https://create.roblox.com/docs/reference/engine/enums/Material> | Numeric enum values and which materials are terrain materials |
| S13 | Roblox Creator Hub, `CellMaterial`, `CellBlock`, `CellOrientation`, `WaterForce` and `WaterDirection` enums: <https://create.roblox.com/docs/reference/engine/enums/CellMaterial>, <https://create.roblox.com/docs/reference/engine/enums/CellBlock>, <https://create.roblox.com/docs/reference/engine/enums/CellOrientation>, <https://create.roblox.com/docs/reference/engine/enums/WaterForce>, <https://create.roblox.com/docs/reference/engine/enums/WaterDirection> | Enum items, values, the legacy-to-smooth `CellMaterial` conversion table and the "no longer does anything" wording |

CC BY 4.0 applies to the prose and tables of the Creator Documentation
(<https://creativecommons.org/licenses/by/4.0/>). The material colour table of
3.4.2 is a re-expression of functional numeric facts from [S2]; see
`NOTICE.md` for the project's attribution policy.

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2` (2026-12-08), client version `0.750.0.7502041`, dump schema `1`, SHA-256 `4ba1d54b7202feecee68ccdaefea31ee2bb3bc7a24b02f94b7e6e6b937a6f2d1`, 8,879,055 bytes | Exact `Terrain` and `TerrainRegion` members, value types, tags, security, serialisation flags, defaults, and the `Material`, `CellMaterial`, `CellBlock`, `CellOrientation`, `TerrainAcquisitionMethod`, `WaterForce` and `WaterDirection` enum values |

Only the allowed dump file was read. No other tracker directory, and no asset
or script, was used. The raw dump is not committed.

### 2.3 Public engineering write-ups

| Key | Source | Used for |
|:---:|:-------|:---------|
| C1 | Arseny Kapoulkine, *Voxel terrain: storage*, 2017-03-27: <https://zeux.io/2017/03/27/voxel-terrain-storage/> | Occupancy meaning, 8-bit quantisation `(value + 1) / 256`, the Air invariant, the sparse 32³-chunk model, the run-length record shape and the 32-voxel chunk size |
| C2 | Roblox, *Voxel Terrain: Physics*, 2018-01-23: <https://about.roblox.com/newsroom/2018/01/voxel-terrain-physics> | Physics uses a polygon mesh produced by the mesher; 8³-voxel physics chunks; solid and water contacts; buoyancy from primitive–water contacts; raycasts against mesh triangles; full-solid/full-air chunk special cases |
| C3 | rbx-dom, *Roblox Binary Model Format, Version 0*: <https://github.com/rojo-rbx/rbx-dom/blob/master/docs/binary.md> | `AssetContentMap` type and the fact that Expanded-Terrain places keep only a header in `SmoothGrid` and store voxels in `VoxelGridAssetContentMap` |
| C4 | RobloxAPI/spec, `properties/MaterialColors.md`: <https://github.com/RobloxAPI/spec/blob/master/properties/MaterialColors.md> | Exact 69-byte `MaterialColors` layout, reserved bytes, slot order and byte offsets |
| C5 | RobloxAPI/spec issue #7, *SmoothGrid property*: <https://github.com/RobloxAPI/spec/issues/7> | The public format specification for `Terrain.SmoothGrid` is an open question; `TerrainRegion.SmoothGrid` shares the format |
| C6 | Community reverse-engineering report, rbx-native pull request #154, 2026-10-05: <https://github.com/chteau/rbx-native/pull/154> | Community-observed SmoothGrid v1 framing: 32³ chunks, sorted offsets, interleaved big-endian i32 deltas, X-fastest/Z/Y run records, optional occupancy and count bytes, a count-zero liquid byte, and the derived `PhysicsGrid` 8³ region set. Unverified against an official specification; used only for the high-level layout and labelled as such |

### 2.4 Public observations

These sources are used only where the reference documentation is silent,
ambiguous or incomplete. They are not treated as guarantees.

| Key | Observation |
|:---:|:------------|
| O1 | Roblox staff reply in a 2025 DevForum alignment thread: non-aligned `Region3`s used to be snapped by an old oversight with inconsistent rounding towards zero in negative octants; the current documented requirement is alignment and `ExpandToGrid` performs floor/ceil expansion. <https://devforum.roblox.com/t/terrainreadvoxels-writevoxels-replacematerial-suddenly-error-from-not-being-aligned-to-grid-4302025/3633317> |
| O2 | Roblox staff reply in a 2023 DevForum report: any terrain operation is limited to a volume of 67,108,864 voxels (1024 × 64 × 1024); a `FillBall` radius of 812 passes and 813 throws `Extents are too large`, because the operation's bounding box at 4 studs per voxel exceeds that volume. <https://devforum.roblox.com/t/terrainfillball-has-an-arbitrary-radius-limit-of-812/2542324> |
| O3 | 2019 Roblox staff announcement, *Changes to water and collisions*: water obeys `Terrain.CollisionGroup`; a part whose group does not collide with the Terrain group ignores both ground and water; a `CanCollide = false` part does not collide with water or contribute buoyancy. <https://devforum.roblox.com/t/changes-to-water-and-collisions/339395> |
| O4 | Community explanation of `FillBlock` stair-stepping: a 1×1×1 fill only touches part of a voxel and produces terraced results; expanding the fill box by about 2 studs on each side makes consecutive fills overlap and smooths the result. This is consistent with fills operating on whole voxels at cell granularity, not with a continuous partial-occupancy brush. <https://devforum.roblox.com/t/questions-about-fillblock-and-terrain-generation/1326343> |
| O5 | Community answer confirming that a `ReadVoxels` array is 1-indexed per axis, `materials[1][1][1]` is the cell at the region's minimum corner, and region corners must be multiples of 4. <https://devforum.roblox.com/t/using-readvoxels-with-terrain-previously-generated-with-fillblock/246187> |
| O6 | 2018 community description of old water: a cell has one material; water expands into partially occupied neighbouring cells for rendering and physics, so a cell can visually contain both water and a non-water material. The modern API exposes this directly as `LiquidOccupancy`. <https://devforum.roblox.com/t/how-does-water-work-with-partial-occupancy-terrain/106622> |

Where this document says **Decision**, the sources do not fix the behaviour
and the stated rule is the canonical rustblox rule. Where it says **rustblox
choice**, the rule is a deliberate implementation choice for a visible feature
whose original behaviour is not publicly specified.

## 3. Behaviour

### 3.1 The Terrain instance

`Terrain` is a class tagged `NotCreatable` that inherits `BasePart` [T1][S10]. Each
`Workspace` has exactly one `Terrain` child [S1][S2]. `Workspace.Terrain` is a
read-only reference to it. A place file may omit the `Terrain` item; loading
such a place creates an empty one. A place file that contains more than one
`Terrain` item is malformed for this spec: the loader keeps the first in
document order and reports a diagnostic.

- `Terrain` has no meaningful `CFrame`, `Size` or `PivotOffset` for voxel
  geometry. Its collision and rendering geometry is the union of its voxels.
  Writing an inherited transform property does not move, rotate or resize the
  terrain. **Decision:** the inherited properties are stored and replicated
  like any other `BasePart` property but terrain geometry ignores them; the
  reported `CFrame` is the identity and the reported `Size` is `(0, 0, 0)`.
  See open question 1.
- `Terrain` is not a rigid body. It never forms an assembly, never sleeps and
  never has a network owner. It is effectively anchored.
- The inherited `CanCollide`, `CanQuery`, `CanTouch`, `CollisionGroup` and
  `Material` properties are meaningful:
  - `CanQuery` gates whether terrain is considered by spatial queries
    (3.7.2);
  - `CanCollide` is used only when `RespectCanCollide` is set on a query or by
    the physics contact filter; terrain remains a solid surface regardless
    (3.7.1);
  - `CanTouch` gates `Touched`/`TouchEnded` events for terrain contacts
    (3.7.4);
  - `CollisionGroup` selects the collision group of every solid and water
    voxel (3.7.1, 3.8.4);
  - `Material` has no effect on voxel appearance or physics; the material of
    each voxel is authoritative. **Decision.**
- `Terrain` is `NotCreatable` but `CanLoad` and `CanSave` in the reflection
  database. `Instance.new("Terrain")` is rejected; a script cannot make a
  second Terrain. The loader may materialise the singleton from a place file
  (3.10).
- `Terrain` does not replicate its voxel data through the ordinary property
  replication of `SmoothGrid` and `PhysicsGrid`; both are `NotReplicated`
  [T1]. Terrain replication is a separate `rbx-net` topic and out of scope.

### 3.2 The voxel grid and coordinates

Terrain is a cubic voxel grid. One cell is 4 studs on a side [S1][S2]. Cell
coordinates are integers `(x, y, z)`. The cell `c` occupies the world-space
half-open box

```text
cellBox(x, y, z) = [4x, 4x + 4) × [4y, 4y + 4) × [4z, 4z + 4)
```

so the world axes and cell axes are parallel and the grid is not rotated.

| Method | Result |
|:-------|:-------|
| `CellCornerToWorld(x, y, z)` | `(4x, 4y, 4z)` — the lower-left-forward corner of the cell. |
| `CellCenterToWorld(x, y, z)` | `(4x + 2, 4y + 2, 4z + 2)` — the centre of the cell. |
| `WorldToCell(p)` | `(floor(p.X / 4), floor(p.Y / 4), floor(p.Z / 4))`, componentwise. The result is a `Vector3` whose components are integral-valued floats. |
| `WorldToCellPreferSolid(p)` | `WorldToCell(p)`, except on a grid boundary, where a cell touching `p` with **solid occupancy greater than zero** is preferred (3.2.1). |
| `WorldToCellPreferEmpty(p)` | `WorldToCell(p)`, except on a grid boundary, where a cell touching `p` with **zero solid occupancy** is preferred (3.2.1). |

`floor` is the mathematical floor, so `WorldToCell((-0.001, 3.999, 4))` is
`(-1, 0, 1)`. The methods accept non-finite input at the script boundary; the
script layer rejects it with an invalid-argument error before the call
(3.2.3).

#### 3.2.1 Preference on a cell boundary

A point whose coordinate is an exact multiple of 4 lies on a boundary. It
touches two cells along each such axis (four on an edge, eight at a corner).
The preference methods choose among those touching cells:

1. List the touching cells in ascending lexicographic `(x, y, z)` order.
2. `WorldToCellPreferSolid` returns the first cell whose solid occupancy is
   greater than zero.
3. `WorldToCellPreferEmpty` returns the first cell whose solid occupancy is
   zero.
4. If no touching cell has the requested property, return `WorldToCell(p)`.

The preference considers solid occupancy only; liquid does not make a cell
"solid" for these methods. The ordinary `WorldToCell` always uses the floor
rule, so a point exactly on a positive boundary selects the cell on the
positive side, while a point exactly on a negative boundary selects the cell
whose box starts at the point.

#### 3.2.2 `MaxExtents` and the editable grid

`Terrain.MaxExtents` is a read-only `Region3int16` with

```text
Min = (-32000, -32000, -32000)
Max = ( 32000,  32000,  32000)
```

in **cell coordinates** [S1]. The covered cell range on each axis is
`Min` inclusive to `Max` exclusive, i.e. `-32000 ≤ c < 32000`, which is 64,000
cells, or 256,000 studs, per axis (`-128,000` to `+128,000` studs). The
half-open interpretation is a **Decision**; it makes
`CopyRegion(Terrain.MaxExtents)` a well-defined 64,000 × 64,000 × 64,000 cell
region without an extra cell. See open question 2.

- Cell coordinates outside `[-32000, 32000)` are not stored. A fill or write
  that would address such a cell clips the operation to the editable grid and
  raises a diagnostic; if the operation's whole shape lies outside, the call
  fails with an invalid-argument error. **Decision.**
- Reads of a region that is not wholly inside `MaxExtents` are invalid
  arguments. They do not return synthetic air cells.
- `MaxExtents` does not change, and terrain never auto-expands. The 4,194,304
  and 67,108,864 voxel limits of 3.2.3 are independent of it.

#### 3.2.3 Volume limits and invalid arguments

| Operation family | Limit |
|:-----------------|:------|
| `FillBlock`, `FillBall`, `FillCylinder`, `FillWedge`, `FillRegion` | The shape's cell-bounding box may contain at most **67,108,864** candidate cells [O2]. |
| `ReadVoxels`, `WriteVoxels`, `ReadVoxelChannels`, `WriteVoxelChannels`, `ReplaceMaterial` | The target region may contain at most **4,194,304** cells [S7]. |
| `CopyRegion`, `PasteRegion` | No explicit cell-count limit; the copy is sparse and the destination is bounded by `MaxExtents` (3.9). **Decision.** |

The candidate-cell count is computed before any per-cell shape test (3.5.1).
A `FillBall` with radius 812 at the origin passes; radius 813 fails [O2].

The following are invalid-argument errors for every API in this spec:

- a non-finite vector, size, height, radius, `CFrame` component or
  `resolution`;
- a `size` component, `height` or `radius` that is zero or negative for a
  fill primitive;
- a region whose minimum is greater than or equal to its maximum on any axis;
- `resolution` other than exactly `4` for a region API;
- a region API whose minimum and maximum components are not multiples of 4
  (3.6.1);
- a region or fill whose candidate volume exceeds the table above;
- a `Material` value that is not a valid `Enum.Material` item;
- a material slot index outside `0..63` where a slot is accepted;
- a `TerrainRegion` that is nil or belongs to another world for `PasteRegion`.

**Decision:** a non-aligned region is rejected rather than silently snapped.
The original historically snapped with inconsistent rounding and later added a
Studio warning [O1]; requiring alignment is clearer and matches the documented
contract. See open question 3.

### 3.3 The voxel value model

A voxel cell stores:

| Channel | Range | Meaning |
|:--------|:------|:--------|
| `solid_material` | `Enum.Material` | The cell's solid material. `Air` means no solid matter. |
| `solid_occupancy` | `[0, 1]` | How much solid matter the cell contains. `0` is empty, `1` is full. |
| `liquid_occupancy` | `[0, 1]` | How much water the cell contains. Water is not a solid material. |
| `solid_slot` | `0..63` or absent | An Expanded-Terrain material-slot reference (3.4.5). When absent, the material is given directly. |

The cell is **empty** when `solid_material = Air`, `solid_occupancy = 0` and
`liquid_occupancy = 0`. An empty cell is not stored in the sparse grid.

The following invariants hold after every public write and after every load:

1. `0 ≤ solid_occupancy ≤ 1` and `0 ≤ liquid_occupancy ≤ 1`.
2. `solid_material = Air` implies `solid_occupancy = 0`.
3. `solid_occupancy > 0` implies `solid_material ≠ Air`.
4. If `solid_occupancy = 1` and `solid_material ≠ Air`, then
   `liquid_occupancy = 0`.
5. More generally, if `solid_material ≠ Air`, then
   `liquid_occupancy ≤ 1 - solid_occupancy`. A voxel's solid and liquid shares
   never sum to more than the cell's capacity. This generalisation of the
   documented `solid = 1` case is a **rustblox choice**; the public
   `LiquidOccupancy` page states only the `solid = 1` rule [S7]. See open
   question 4.
6. A non-`Air` material with `solid_occupancy = 0` is normalised to `Air` and
   `0` on write (3.6.4). A read never returns such a cell.

Water and solid matter can coexist in one cell: a partly filled sand voxel can
also contain water. The legacy model where water "expands" into a partially
occupied neighbour [O6] is represented directly by `liquid_occupancy`.

#### 3.3.1 Quantisation

The original stores occupancy as an 8-bit byte and decodes a non-air cell as

```text
occupancy = (q + 1) / 256        for q in 0..255
```

The decode formula is from [C1]. Air is always exactly `0`. The 256 representable non-zero values are
`1/256, 2/256, …, 256/256`; exact decimals such as `0.5` and `0.25` are
representable, while `0.3` is not.

The canonical write encoding is:

```text
if occupancy <= 0:  store Air, q = 0
else:               q = clamp(round_half_away_from_zero(occupancy * 256) - 1, 0, 255)
```

and the read value is `(q + 1) / 256`. `round_half_away_from_zero` is the
ordinary nearest-integer rounding with ties away from zero. This rule is a
**Decision**: the public engineering article gives the decode formula and
states that `value / 255` was deliberately avoided, but does not publish the
encode rounding [C1]. See open question 5.

Consequences used by the test vectors:

| Written occupancy | Stored byte | Read back |
|------------------:|------------:|----------:|
| `1` | 255 | `1` |
| `0.5` | 127 | `0.5` |
| `0.25` | 63 | `0.25` |
| `0.75` | 191 | `0.75` |
| `0.3` | 76 | `0.30078125` |
| `0.001` | 0 | `0.00390625` |
| `0` | 0 | `0` (Air) |
| `1/256` | 0 | `0.00390625` |

The same quantisation applies to `liquid_occupancy`.

#### 3.3.2 Sparse storage

Only non-empty cells exist. The grid is unbounded for reads (an absent cell is
empty) and bounded only by `MaxExtents` for writes. The original stores voxels
in sparse 32³-voxel chunks with a hash map from chunk coordinate to chunk [C1].
That internal layout is not observable except through memory use and the
place-file blob; implementations are free to use any sparse map with the same
value semantics.

### 3.4 Terrain materials and `MaterialColors`

#### 3.4.1 The terrain palette

The default terrain palette has 21 solid materials, plus `Air` and `Water`
[S2]. In the current engine, `Water` is represented by `liquid_occupancy`, not
by `solid_material`; `Air` is the empty material. The 21 solid palette
materials, in the colour-entry order used by `MaterialColors`, are:

| Colour index | Material | Enum value [S12] | Default RGB | Hex |
|-----:|:---------|-----------:|:------------|:----|
| 0 | Grass | 1280 | 106, 127, 63 | `6A 7F 3F` |
| 1 | Slate | 800 | 63, 127, 107 | `3F 7F 6B` |
| 2 | Concrete | 816 | 127, 102, 63 | `7F 66 3F` |
| 3 | Brick | 848 | 138, 86, 62 | `8A 56 3E` |
| 4 | Sand | 1296 | 143, 126, 95 | `8F 7E 5F` |
| 5 | WoodPlanks | 528 | 139, 109, 79 | `8B 6D 4F` |
| 6 | Rock | 896 | 102, 108, 111 | `66 6C 6F` |
| 7 | Glacier | 1552 | 101, 176, 234 | `65 B0 EA` |
| 8 | Snow | 1328 | 195, 199, 218 | `C3 C7 DA` |
| 9 | Sandstone | 912 | 137, 90, 71 | `89 5A 47` |
| 10 | Mud | 1344 | 58, 46, 36 | `3A 2E 24` |
| 11 | Basalt | 788 | 30, 30, 37 | `1E 1E 25` |
| 12 | Ground | 1360 | 102, 92, 59 | `66 5C 3B` |
| 13 | CrackedLava | 804 | 232, 156, 74 | `E8 9C 4A` |
| 14 | Asphalt | 1376 | 115, 123, 107 | `73 7B 6B` |
| 15 | Cobblestone | 880 | 132, 123, 90 | `84 7B 5A` |
| 16 | Ice | 1536 | 129, 194, 224 | `81 C2 E0` |
| 17 | LeafyGrass | 1284 | 115, 132, 74 | `73 84 4A` |
| 18 | Salt | 1392 | 198, 189, 181 | `C6 BD B5` |
| 19 | Limestone | 820 | 206, 173, 148 | `CE AD 94` |
| 20 | Pavement | 836 | 148, 148, 140 | `94 94 8C` |

The RGB values are the documented material-key colours used by terrain
colour-map import [S2]; the 21-entry colour order is the community-documented
`MaterialColors` order [C4]. The two sets describe the same default palette.
`Water`'s own appearance comes from `WaterColor` (3.8), and `Water` has no
`MaterialColors` entry. `Air` has no colour entry either.

`FillBlock`, `FillBall`, `FillCylinder`, `FillWedge`, `FillRegion`,
`WriteVoxels` and `WriteVoxelChannels` accept any valid `Enum.Material` other
than the special handling of `Air` and `Water`:

- `Air` clears the cell's solid and liquid content;
- `Water` writes the liquid channel (3.5.5);
- any other material writes the solid channel. Materials outside the 21-entry
  palette (for example `Marble`, `Granite`, `Pebble`, `Wood`, `Plastic`) are
  accepted and render using their ordinary part base colour. They have no
  `MaterialColors` entry and `GetMaterialColor`/`SetMaterialColor` reject them.
  **Decision.** See open question 6.

#### 3.4.2 `MaterialColors` defaults

`Terrain.MaterialColors` is a `BinaryString` that is not scriptable [T1]. Its
format is a fixed 69-byte array [C4]:

| Bytes | Contents |
|:------|:---------|
| 0–2 | Reserved; always `00 00 00` |
| 3–5 | Reserved; always `00 00 00` |
| 6–8 | Grass |
| 9–11 | Slate |
| 12–14 | Concrete |
| 15–17 | Brick |
| 18–20 | Sand |
| 21–23 | WoodPlanks |
| 24–26 | Rock |
| 27–29 | Glacier |
| 30–32 | Snow |
| 33–35 | Sandstone |
| 36–38 | Mud |
| 39–41 | Basalt |
| 42–44 | Ground |
| 45–47 | CrackedLava |
| 48–50 | Asphalt |
| 51–53 | Cobblestone |
| 54–56 | Ice |
| 57–59 | LeafyGrass |
| 60–62 | Salt |
| 63–65 | Limestone |
| 66–68 | Pavement |

Each group of three bytes is red, green, blue. The default blob (3.4.1 order)
is exactly:

```text
00 00 00 00 00 00
6A 7F 3F  3F 7F 6B  7F 66 3F  8A 56 3E  8F 7E 5F  8B 6D 4F
66 6C 6F  65 B0 EA  C3 C7 DA  89 5A 47  3A 2E 24  1E 1E 25
66 5C 3B  E8 9C 4A  73 7B 6B  84 7B 5A  81 C2 E0  73 84 4A
C6 BD B5  CE AD 94  94 94 8C
```

In Base64 (`BinaryString` XML form) this is:

```text
AAAAAAAAan8/P39rf2Y/ilY+j35fi21PZmxvZbDqw8faiVpHOi4kHh4lZlw76JxKc3trhHtagcLgc4RKxr21zq2UlJSM
```

`GetMaterialColor(material)` returns `Color3.fromRGB(r, g, b)`, i.e. the
components are `r/255`, `g/255`, `b/255`. It raises an error for `Air`,
`Water`, and materials outside the 21-entry palette.

`SetMaterialColor(material, value)` stores the colour with the same 8-bit
quantisation as `Color3.fromRGB` (round each component to the nearest integer,
ties away from zero, clamp to `0..255`), updates the blob and returns. It
raises for the same material set as `GetMaterialColor`.

`ReadVoxels` and `WriteVoxels` do not touch `MaterialColors`; `Clear` keeps it.
A place load that supplies a 69-byte blob replaces the default; a blob of any
other length is treated as the default and preserved verbatim on save with a
diagnostic. **Decision**; see open question 7.

#### 3.4.3 Material slots (Expanded Terrain)

The current API also has 64 material slots [S1][S11]: slot 0 is `Air`, slot 1
is `Water`, and slots 2–63 are writable. `SetMaterialSlot(slotIndex,
baseMaterial, materialVariant, color)`, `GetMaterialSlot(slotIndex)` and
`ResetMaterialSlot(slotIndex)` manage them:

- `SetMaterialSlot` raises for slot 0, slot 1, a slot outside `0..63`, an
  `Air`/`Water` base material, a non-terrain base material, or a non-empty
  variant name that does not exist for the base material.
- `GetMaterialSlot` returns `(baseMaterial, variantName, color)`, or `nil` if
  the slot is unset, and raises for an out-of-range index.
- `ResetMaterialSlot` clears a writable slot and raises for 0, 1 or an
  out-of-range index.
- A voxel that references a slot uses the slot's base material for physics and
  its variant/colour for appearance. A voxel referencing a cleared slot
  renders with the invalid-material indicator (magenta in Studio) until
  repainted [S11].
- `GetMaterialSlot(0)` and `GetMaterialSlot(1)` return `nil`: the reserved
  slots are not configuration entries.
- A non-empty `materialVariant` is accepted only when a `MaterialVariant`
  instance with that name and a matching `BaseMaterial` exists in the tree;
  otherwise the call is an invalid argument.
- Slot configurations live in the running terrain engine and are **not**
  serialized into the place in this revision, so they do not survive a
  save/load. **Decision**; the storage format is part of Expanded Terrain,
  which is otherwise out of scope.

The `SolidMaterialIndex` channel of 3.6.5 reads and writes the slot index.
`ReadVoxels` and `WriteVoxels` expose the base material only; a slot identity
is lost when voxels pass through the legacy array API. **Decision.**

The full custom-material appearance model (`MaterialVariant`, `TerrainDetail`,
texture packs) is out of scope. The slot indirection and its 0/1 reservations
are specified here because they are part of the voxel value model.

### 3.5 Fill primitives and the occupancy math

All five fill primitives have the same shape:

1. Validate the material and the shape parameters (3.2.3).
2. Compute the shape's world-space axis-aligned bounding box.
3. Convert that box to an inclusive candidate-cell range
   `lo..hi` (3.5.1).
4. Enforce the 67,108,864-candidate limit.
5. For each candidate cell, compute its **centre point** and test it against
   the exact shape in the shape's local frame (3.5.2–3.5.6). Matching cells
   are written at full occupancy; non-matching cells are untouched.
6. Apply the material-specific write rules (3.5.7).

The fill primitives are **whole-voxel** operations: they never create a
partial solid occupancy. A cell that matches is set to `solid_occupancy = 1`
with the given material. A cell that does not match keeps its previous value.
This is why a sequence of small `FillBlock` calls produces a terraced surface
[O4]. Smooth slopes require `WriteVoxels` or `WriteVoxelChannels`.

#### 3.5.1 Candidate range

For each world axis `i`, with the shape's world AABB bounds `min_i` and `max_i`
and cell size 4:

```text
lo_i = floor(min_i / 4)
hi_i = ceil(max_i / 4) - 1
```

The range is inclusive. `hi_i` uses `ceil(max/4) - 1`, so a box that ends
exactly on a cell boundary does not add the cell on the far side; a box whose
maximum falls inside a cell adds that cell. The candidate count is

```text
count = (hi_x - lo_x + 1) * (hi_y - lo_y + 1) * (hi_z - lo_z + 1)
```

If any dimension gives `hi_i < lo_i`, the operation has empty extents and is
an invalid-argument error (this happens for a negative size, an inverted
region, or a degenerate shape). The candidate range may extend one cell beyond
the cells actually selected; that is intentional, because the cell-centre test
decides membership and the limit counts the work the engine performs.

The world AABBs are:

| Primitive | World AABB |
|:----------|:-----------|
| `FillBlock(cframe, size)` | The 8 corners `cframe * (±X/2, ±Y/2, ±Z/2)`. |
| `FillBall(center, radius)` | `center ± radius` on every axis. |
| `FillCylinder(cframe, height, radius)` | Exact support of the cylinder: with unit axis `a = cframe.UpVector` (the local Y axis in world space), the half-extent along world axis `e_i` is `(height/2)·abs(a_i) + radius·sqrt(1 − a_i²)`. This is the support of a disc of radius `radius` perpendicular to `a`. |
| `FillWedge(cframe, size)` | The 6 vertices of the canonical wedge of 3.5.6: four bottom corners `(±X/2, −Y/2, ±Z/2)` and two top corners `(±X/2, +Y/2, +Z/2)`. |
| `FillRegion(region, resolution)` | `region.Min` and `region.Max` themselves. |

For a rotated box or wedge, the AABB is only the candidate range; the
membership test is the exact oriented one, so rotating a fill changes which
cells are selected even when the AABB does not change.

#### 3.5.2 Membership convention

Each shape is tested by transforming the cell centre `p` into the shape's local
frame:

```text
q = Rᵀ · (p − origin)
```

where `R` is the shape's 3×3 rotation and `origin` is its world position. A
cell is selected when its centre satisfies the predicate below. The boundary
convention is **minimum-inclusive, maximum-exclusive** for axis intervals, and
strictly inside for radial tests. **Decision.** This makes a grid-aligned box
of size `4n` select exactly `n` cells per axis and keeps the common cases
unambiguous. The original's boundary convention is not public; see open
question 8.

#### 3.5.3 `FillBlock`

`FillBlock(cframe: CFrame, size: Vector3, material: Material)`:

```text
select cell c iff
    −size.X/2 ≤ q.X < size.X/2
and −size.Y/2 ≤ q.Y < size.Y/2
and −size.Z/2 ≤ q.Z < size.Z/2
```

where `q = cframe:PointToObjectSpace(CellCenterToWorld(c))`. Every selected
cell becomes `(material, solid_occupancy = 1)`. The fill overwrites the
previous solid material and clears any liquid in those cells (3.5.7).

A zero or negative `size` component, or a non-finite `cframe`/`size`, is an
invalid-argument error.

#### 3.5.4 `FillBall`

`FillBall(center: Vector3, radius: float, material: Material)`:

```text
select cell c iff |CellCenterToWorld(c) − center| < radius
```

The comparison is strict. A cell whose centre is exactly on the sphere is not
selected. `radius` must be greater than zero. The ball's occupancy is always
full; it does not set fractional occupancy at the surface.

#### 3.5.5 `FillCylinder`

`FillCylinder(cframe: CFrame, height: float, radius: float, material:
Material)`:

```text
select cell c iff
    −height/2 ≤ q.Y < height/2
and q.X² + q.Z² < radius²
```

The cylinder axis is the CFrame's local **Y** axis. `q` is the cell centre in
the cylinder's local frame. `height` and `radius` must be greater than zero.
The axis choice is a **Decision**: the public page describes only "a CFrame,
height and radius" [S1]; local Y is the natural reading and matches a
vertical brush. See open question 9.

#### 3.5.6 `FillWedge`

`FillWedge(cframe: CFrame, size: Vector3, material: Material)` uses the same
canonical wedge solid as `WedgePart`:

```text
select cell c iff
    −size.X/2 ≤ q.X < size.X/2
and −size.Z/2 ≤ q.Z < size.Z/2
and −size.Y/2 ≤ q.Y < size.Y · q.Z / size.Z
```

The tall vertical face is at local `+Z` and the slope descends to local `−Z`,
matching the canonical wedge of `physics.md` 3.4. The upper surface itself is
excluded by the strict `<`. At `q.Z = −size.Z/2` the interval is empty (the
thin bottom edge contains no cell centre); at `q.Z` near `+size.Z/2` the
interval approaches the full height. The orientation inherits the
`WedgePart` decision of `physics.md`; see open question 10.

#### 3.5.7 `FillRegion`

`FillRegion(region: Region3, resolution: float, material: Material)`:

- `resolution` must be exactly `4`.
- `region.Min` and `region.Max` must be finite, representable multiples of 4,
  and strictly ordered on every axis.
- The region is converted to cells directly:
  `lo = region.Min / 4`, `hi = region.Max / 4`, and every cell
  `lo ≤ c < hi` is selected. No cell-centre test is needed because the region
  is axis-aligned and aligned to the grid.
- The candidate count is `(hi − lo)` product and is subject to the fill limit
  (67,108,864) and `MaxExtents`. **Decision:** `FillRegion` uses the fill
  limit, not the 4,194,304 region-API limit.

#### 3.5.8 Material-specific write rules

A fill selects cells first; writing the material then follows these rules:

| Fill material | Effect on a selected cell |
|:--------------|:--------------------------|
| `Air` | Clear the cell: `solid_material = Air`, `solid_occupancy = 0`, `liquid_occupancy = 0`. |
| `Water` | Set `liquid_occupancy = 1`; leave `solid_material` and `solid_occupancy` unchanged, then apply the capacity rule `liquid_occupancy = min(1, 1 − solid_occupancy)` when the solid material is not `Air`. In an empty cell this creates a full water cell. |
| Any other material | Set `solid_material` to it, set `solid_occupancy = 1`, and set `liquid_occupancy = 0`. Any previous water is displaced. |

Filling water into a cell that is already solid at occupancy 1 selects the
cell but leaves it fully solid and dry (the capacity rule gives liquid 0).
Filling solid into a cell that only contains water replaces the water with
solid.

A fill never changes a non-selected cell; it is not a region-wide reset. It
also never changes `MaterialColors`, water appearance or slots.

#### 3.5.9 `Clear`

`Terrain:Clear()` removes every voxel and frees the sparse storage. After it:

- `CountCells()` is `0`;
- every `ReadVoxels` and `ReadVoxelChannels` call returns empty cells;
- `MaterialColors`, the water properties, `Decoration` and `GrassLength` are
  unchanged;
- material slots are unchanged. **Decision:** `Clear` clears voxel data only;
  it does not reset appearance or slot configuration.

#### 3.5.10 Deprecated legacy methods

`GetCell`, `GetWaterCell`, `SetCell`, `SetCells`, `SetWaterCell`,
`AutowedgeCell`, `AutowedgeCells`, `ConvertToSmooth` and the legacy
`CellMaterial`/`CellBlock`/`CellOrientation` enums are deprecated and operate
on the removed legacy terrain engine [S1]. This spec does not implement their
legacy shapes. For compatibility:

- `AutowedgeCell` returns `true` and changes nothing.
- `AutowedgeCells` does nothing.
- `ConvertToSmooth` does nothing.
- `GetCell(x, y, z)` returns the nearest smooth material, `CellBlock.Solid`
  and `CellOrientation.NegZ` for a cell with solid occupancy greater than
  zero; for an empty or water-only cell it returns `CellMaterial.Empty`,
  `CellBlock.Solid` and `CellOrientation.NegZ`. **Decision.**
- `SetCell` and `SetCells` set the cells to full occupancy with the
  documented `CellMaterial` conversion, ignoring the block and orientation
  arguments. The conversion published on the `CellMaterial` enum page [S13]
  is: `Empty → Air`, `Grass → Grass`, `Sand → Sand`, `Brick → Brick`,
  `Granite → Slate`, `Asphalt → Asphalt`, `Iron/Aluminum/Gold → Concrete`,
  `WoodPlank/WoodLog → WoodPlanks`, `Gravel → Asphalt`,
  `CinderBlock/Cement → Concrete`, `MossyStone → Pavement`,
  `RedPlastic → Sandstone`, `BluePlastic → Ice`, `Water → Water`. The page
  describes the conversion for loading legacy places; `SetCell` uses the same
  table because no separate mapping is published.
- `GetCell` has no published inverse. It returns the first `CellMaterial` in
  enum order whose conversion names the stored solid material, so `Slate`
  reads `Granite`, `Concrete` reads `Iron`, `WoodPlanks` reads `WoodPlank`,
  `Pavement` reads `MossyStone`, `Sandstone` reads `RedPlastic`, and `Ice`
  reads `BluePlastic`. A solid material with no legacy equivalent reads
  `Empty`. **Decision.**
- `SetCells` treats the region as half-open: `Min` inclusive, `Max`
  exclusive, the same convention as `MaxExtents` (3.2.2). An unordered
  region and a region above the 4,194,304-cell limit are invalid arguments.
  **Decision.**
- `SetWaterCell` selects the cell and writes water at occupancy 1; the force
  and direction arguments are ignored.
- `GetWaterCell` returns `(liquid_occupancy > 0, WaterForce.None,
  WaterDirection.NegX)`. **Decision.**
- The streamed members `ReadVoxelsAsync_beta`, `WriteVoxelsAsync_beta`,
  `ModifyVoxelsAsync_beta`, `IterateVoxelsAsync_beta` and
  `ClearVoxelsAsync_beta` would return `Terrain*Operation` instances, whose
  behaviour is not documented publicly. This revision exposes each as a
  dedicated typed error (`streamed voxel operations are not available in this
  engine`); they are an explicit capability gap, not a silent no-op.

### 3.6 Region reads and writes

#### 3.6.1 Region rules

A `Region3` for a region API is converted to a cell box as follows [S9]:

- `region.Min` and `region.Max` must be finite.
- Every component of both corners must be an exact multiple of 4.
- `Min.X < Max.X`, `Min.Y < Max.Y`, `Min.Z < Max.Z`.
- `resolution` must be exactly `4`.
- `lo = Min / 4`, `hi = Max / 4`, and the region has
  `size = hi − lo` cells per axis.
- The region must lie wholly inside `MaxExtents`.
- `size.X · size.Y · size.Z ≤ 4,194,304` for `ReadVoxels`, `WriteVoxels`,
  `ReadVoxelChannels`, `WriteVoxelChannels` and `ReplaceMaterial`.

A non-aligned region is an invalid-argument error (3.2.3). The script layer
must not silently call `ExpandToGrid` on the caller's behalf.

#### 3.6.2 Array layout

`ReadVoxels` and `WriteVoxels` use two 3-D arrays, each indexed `[x][y][z]`,
1-based in Luau. In the Rust model they are nested slices or a flat buffer in
**x-major, then y, then z** order. The mapping is:

```text
array index (i, j, k), 1-based
    i = cell.X − lo.X + 1
    j = cell.Y − lo.Y + 1
    k = cell.Z − lo.Z + 1
```

`materials[1][1][1]` is the cell at `(lo.X, lo.Y, lo.Z)`. The `Size` member
equals `(size.X, size.Y, size.Z)` on both arrays [S7][O5]. The axis order is
`X`, then `Y`, then `Z`, not the order the components appear in a `Vector3`.

#### 3.6.3 `ReadVoxels`

`ReadVoxels(region, resolution)` returns `(materials, occupancies)`:

- `materials[x][y][z]` is:
  - `solid_material` when `solid_occupancy > 0`;
  - `Water` when `solid_occupancy = 0` and `liquid_occupancy > 0`;
  - `Air` otherwise.
- `occupancies[x][y][z]` is:
  - `solid_occupancy` when it is greater than zero;
  - `liquid_occupancy` when the cell is water-only;
  - `0` otherwise.

A cell that contains both solid and water reports only the solid material and
solid occupancy; the water is not visible through `ReadVoxels`. This is the
legacy single-material view. Callers that need both channels use
`ReadVoxelChannels`. **Decision**; see open question 11.

#### 3.6.4 `WriteVoxels`

`WriteVoxels(region, resolution, materials, occupancy)` replaces the whole
voxel value of every cell in the region from the two arrays:

1. Every array element is read and quantised (3.3.1).
2. Material `Air` clears the cell: solid and liquid both become zero.
3. Material `Water` clears any solid and stores the occupancy in
   `liquid_occupancy`.
4. Any other material sets `solid_material`, stores the occupancy in
   `solid_occupancy`, and clears `liquid_occupancy`.
5. A non-`Air` material with an occupancy that quantises to `0` is normalised
   to `Air`/`0`; the value `0` cannot produce a material-only cell. This is
   the no-op consequence of the `(q + 1)/256` encoding.
6. Both arrays must have exactly `size.X × size.Y × size.Z` entries. A wrong
   dimension, a missing row, a non-numeric occupancy or a `nil` material is an
   invalid-argument error and writes nothing (the call is atomic).

`WriteVoxels` is a replacement, not a merge: every cell in the region is
written, including cells whose new value is empty. This differs from
`WriteVoxelChannels`, which leaves omitted channels untouched.

#### 3.6.5 Channel API

`ReadVoxelChannels(region, resolution, channelIds)` returns a dictionary with
a `Size` key and one key per requested channel [S7]:

| Channel id | Value type | Meaning |
|:-----------|:-----------|:--------|
| `SolidMaterial` | `Material` array | The base solid material; `Air` for empty and water-only cells. |
| `SolidMaterialIndex` | number array | The slot index `0..63`; `0` for `Air`, `1` for a legacy water-as-solid cell, `2..63` for configured slots. |
| `SolidOccupancy` | number array | `solid_occupancy` exactly as stored (quantised). |
| `LiquidOccupancy` | number array | `liquid_occupancy` exactly as stored (quantised). |

The supported ids are exactly those four strings. An unsupported id is an
invalid-argument error. `ReadVoxelChannels` does not include unrequested
channels and does not return the legacy `Water` material for the liquid
channel.

`WriteVoxelChannels(region, resolution, channels)` writes only the named
channels:

- At least one supported channel must be present; an empty dictionary is an
  invalid-argument error.
- `SolidMaterial` and `SolidMaterialIndex` are mutually exclusive in one call.
- Every provided array must match the region's dimensions exactly.
- Omitted channels keep their previous values.
- After all channels are applied, the invariants of 3.3 hold:
  - setting `SolidMaterial` to `Air` forces `SolidOccupancy = 0`;
  - setting `SolidOccupancy` greater than 0 while the resulting solid
    material is `Air` leaves the cell `Air`/`0` (the occupancy is discarded
    with a diagnostic);
  - `LiquidOccupancy` is clamped to `1 − solid_occupancy` when the solid
    material is not `Air`;
  - a slot index outside `0..63` is an invalid-argument error; `0` selects
    `Air`, `1` selects the reserved water slot (stored in the liquid
    channel), and `2..63` select a configured slot.

`WriteVoxelChannels` with both channels can create a cell that contains a
partly solid and partly liquid share, up to the capacity rule.

#### 3.6.6 `CountCells`

`CountCells()` returns the number of cells that are non-empty: a cell counts
when `solid_occupancy > 0` or `liquid_occupancy > 0`. The public page calls the
result approximate and defines a non-empty cell as having a non-`Air` material
and occupancy greater than zero [S1]. This spec counts a water-only cell
(`solid_material = Air`, `liquid_occupancy > 0`) as non-empty as well, which
keeps the count useful after the liquid-channel split. **Decision.** Cells
with a non-`Air` material but zero occupancy do not exist under 3.3, so they
are not counted.

### 3.7 Collision, touch and spatial queries

#### 3.7.1 Solid and water as physics objects

- Solid terrain is a **static triangle mesh**. The mesh is the solid
  occupancy surface of 3.11. Each physics chunk covers an 8×8×8-voxel region
  [C2]. The chunk is static: it has infinite mass, never moves and never
  sleeps. A part collides with the mesh triangles; the contact normal is the
  triangle normal facing the part. The terrain triangle's material supplies
  the friction/elasticity row of `physics.md` 3.3 for the pair, blended with
  the part's material by the ordinary weight rule.
- Water is **not a collision object**. A part passes through water without
  contact response. Water participates in buoyancy and the water sensor
  (3.8), not in the solid collision solver.
- A part with `CanCollide = false` passes through solid terrain as well. It
  can still produce `Touched` events if `CanTouch` is true (3.7.4).
- Terrain's collision group gates both solid and water interactions [O3]. The
  part's `CollisionGroup` and `Terrain.CollisionGroup` must be collidable for
  any solid contact, touch contact or buoyancy contribution. `NoCollisionConstraint`
  is not consulted for terrain; terrain is not a part pair.
- Terrain is not included in `Workspace:GetPartBoundsInBox`,
  `GetPartBoundsInRadius` or `GetPartsInPart`. Those queries return
  `BasePart`s with finite oriented bounds; a terrain cell has no part
  identity. **Decision.** See open question 12.

#### 3.7.2 Raycasts and shape casts

`WorldRoot:Raycast(origin, direction, params?)` and the cast family may hit
terrain [S5]:

- `RaycastResult.Instance` is the `Workspace.Terrain` instance.
- `RaycastResult.Position` is the world-space intersection with the terrain
  surface mesh (solid or water).
- `RaycastResult.Normal` is the unit geometric normal of the hit triangle,
  oriented so that `Normal · Direction < 0`.
- `RaycastResult.Distance` is the distance from `origin` to `Position`.
- `RaycastResult.Material` is the hit triangle's dominant solid material, or
  `Water` for a water triangle.

The candidate set is the terrain mesh restricted to chunks whose AABB the cast
can reach. The hit test is the exact triangle intersection; the first travel
distance wins. When a terrain hit and a part hit are within `1e-4` studs, the
entity with the lower `Ref` wins, matching the `physics.md` 3.11.2 tie rule.
Terrain's `Ref` is the `Terrain` instance's `Ref`.

Camera-facing rules:

- A ray that starts strictly inside solid terrain does not report the terrain
  on entry. Only front-facing triangles (`Normal · Direction < 0`) are
  candidates, so the exit face of the solid the ray started inside is skipped.
  A farther terrain solid is still hit normally. This is the terrain
  counterpart of the part rule in `physics.md` 3.11.2. **Decision.**
- A ray that starts inside water and has `IgnoreWater = false` likewise does
  not report the water it starts in; it may report a farther water surface or
  solid terrain.
- `IgnoreWater` removes every `Water` triangle from the candidate set. The
  cast still tests solid terrain, including solid terrain behind the water.
- Query filtering uses `Terrain.CanQuery`: when it is `false`, terrain is
  excluded. With `RespectCanCollide = true`,
  `Terrain.CanCollide` is used instead. `BruteForceAllSlow = true` ignores
  both.
- `CollisionGroup` filtering compares `params.CollisionGroup` with
  `Terrain.CollisionGroup` through the collision-group matrix. A
  non-collidable pair excludes terrain entirely, water included.
- `ExcludeInstances`/`IncludeInstances`/`FilterDescendantsInstances` operate
  on the `Terrain` instance like any other instance. Excluding `Workspace` or
  `Workspace.Terrain` excludes terrain; including `Workspace` includes it.
- `Margin` and `SizeGradient` [S6] apply to terrain triangles exactly as to
  part surfaces: the cast shape is expanded and scaled, and the nearest
  contact with the mesh wins.
- `Blockcast`, `Spherecast` and `Shapecast` hit terrain by the same rules.
  `Shapecast`'s cast shape must be a part; `Terrain` itself is not a valid
  cast shape and raises an invalid-argument error [S1].
- A terrain chunk that is entirely solid or entirely empty has no interior
  triangles; a cast that starts inside a fully solid chunk sees only the
  chunk's boundary faces from the inside, which are back-facing and skipped
  (3.7.2). This matches the "chunk special-cased" note of [C2].

#### 3.7.3 Touch events

`Touched` and `TouchEnded` fire for a `BasePart` that contacts a filled
terrain voxel [S4]:

- A part is **touching terrain** when its collision geometry comes within
  `1e-4` studs of any solid or water voxel's occupied region. The contact
  test uses the same meshes as collision and raycasts; for a water-only cell
  the water isosurface is the contact surface.
- `part.Touched` fires with `otherPart = Workspace.Terrain` when the part
  begins touching. `part.TouchEnded` fires when the part's collision bounds
  leave the terrain contact (no solid and no water overlap).
- `CanTouch` on the part and on `Terrain` gates both events. `CanCollide` does
  not gate the events; a non-colliding part can still fire `Touched`
  [S4]. `CanCollide` does gate physical response and buoyancy.
- The event fires only as a result of physical simulation, not from an
  explicit `CFrame`/`Position` write [S4].
- `Terrain.Touched` and `Terrain.TouchEnded` do not fire. The `Terrain`
  instance is the `otherPart` argument, not an event source. **Decision**;
  see open question 13.
- A part that is touching both solid and water receives a single terrain
  contact, not two.

#### 3.7.4 `Terrain` as a query instance

`Workspace.Terrain` is a `BasePart`, so it can be passed in filter lists,
cached by scripts and compared by reference. It is not returned by overlap
queries, and `GetTouchingParts` reports it only for parts that are in contact
with the terrain mesh. **Decision** for `GetTouchingParts`; the public
collisions page describes terrain contact but not the array's exact contents
[S4].

### 3.8 Water and fluid queries

#### 3.8.1 Water appearance properties

Terrain water is rendered from the liquid occupancy field. The appearance
properties are [S1][S2]:

| Property | Type | Default | Range | Meaning |
|:---------|:-----|:--------|:------|:--------|
| `WaterColor` | `Color3` | `(0.05, 0.33, 0.36)` | each component `0..1` | Tint applied to the water body. |
| `WaterTransparency` | `float` | `0.3` | `0..1` | `0` fully opaque, `1` fully transparent. |
| `WaterReflectance` | `float` | `1` | `0..1` | `0` no reflections, `1` fully opaque reflections. |
| `WaterWaveSize` | `float` | `0.15` | `0..1` | Maximum wave height in studs. |
| `WaterWaveSpeed` | `float` | `10` | `0..100` | Wave cycles per minute. |
| `Decoration` | `bool` | `false` | — | Enables animated grass on the Grass material [S1]. |
| `GrassLength` | `float` | `0.7` | `0.1..1` | Animated-grass blade length [S1]. |

Writes clamp `WaterTransparency`, `WaterReflectance`, `WaterWaveSize` and
`GrassLength` to their ranges and `WaterWaveSpeed` to `0..100`. `WaterColor`
components are clamped by the `Color3` value type. Non-finite writes are
invalid arguments. **Decision:** clamping happens on assignment, so a
subsequent read returns the clamped value. The original's property pages state
the constraints but not the precise clamping moment; see open question 14.

`WaterColor` is separate from the `Water` key of the heightmap colour table.
The colour table's `12, 84, 92` is the documented colour-map key [S2];
`WaterColor`'s default is the exact float triple `0.05, 0.33, 0.36` from [T1].
They are close but not the same value and must not be aliased.

`WaterWaveSize` and `WaterWaveSpeed` affect the **rendered** water surface
only. They do not move the water query surface, the raycast surface, the
collision or the buoyancy volume. **Decision**; see open question 15. A
renderer may displace water vertices by

```text
wave(x, z, t) = WaterWaveSize · sin(2π · (WaterWaveSpeed / 60) · t + (x + z) / 32)
```

with the phase in radians and a 32-stud wavelength. This is a **rustblox
choice** for the visual detail; the renderer may use a richer superposition as
long as the peak displacement is `WaterWaveSize`. `rbx-render` implements this
exact single-wave model: `water_wave_height` is the CPU reference and
`terrain.wgsl` evaluates the same formula from the renderer's accumulated
frame clock. The implementation note in 8.4 records the shading details.

#### 3.8.2 The water field and the surface

The water field is the piecewise-trilinear interpolation of
`liquid_occupancy` sampled at voxel centres. Cells outside the terrain grid
have value 0. The water **isosurface** is the locus where the field equals
`0.5`. For a full water cell directly below an empty cell, the isosurface is
the horizontal plane at the cell's top face. For a partially filled cell it is
the position where the interpolated occupancy crosses `0.5`, not a flat level
at `4 · liquid_occupancy`. The original's occupancy-to-shape mapping is
material-shaped [C1]; the isosurface is the canonical geometry this spec uses.

The host predicate `WaterAt(point)` is used by `humanoid-character.md` 3.6.7.
It is an internal host hook, not a scriptable `Terrain` method:

```text
WaterAt(p) = finite(p) and trilinear_liquid(p) >= 0.5
```

The comparison is inclusive at the surface: a point exactly on the 0.5
isosurface counts as water. Points outside `MaxExtents` return `false`. This
is a **Decision** for the threshold and the boundary. See open question 16.

The host hook `WaterSurfaceY(x, z)` returns the highest `y` at which the water
field crosses `0.5` in the vertical column through `(x, z)`, or `nil` when the
column has no water. It is computed from the same trilinear field and is the
surface used by the humanoid's surface-jump rule and by buoyancy. It is **not**
moved by the wave shader. Like `WaterAt`, it is an internal hook, not a
scriptable `Terrain` method.

#### 3.8.3 Buoyancy hooks

Terrain supplies the following quantities to `rbx-physics`; the force
integration itself belongs to the physics worldstep:

| Hook | Definition |
|:-----|:-----------|
| `water_density` | `1.0` RMU/stud³, the `Water` row of `physics.md` 3.3 [S3]. |
| `submerged_fraction(part)` | The fraction of the part's collision volume whose points lie inside the water field (`trilinear_liquid > 0.5`). For a block, clip the box against the water isosurface. For a ball or cylinder, integrate the analytic shape against the piecewise-trilinear field by sampling or exact clipping. |
| `submerged_volume(part)` | `submerged_fraction(part) · part.volume`. |
| `center_of_buoyancy(part)` | The centroid of the submerged volume. |
| `water_surface_at(p)` | `WaterSurfaceY(p.X, p.Z)`. |

The canonical buoyant force on a part is

```text
F_buoy = water_density · Workspace.Gravity · submerged_volume(part)     (upward)
```

applied at `center_of_buoyancy(part)`. A part with density 1.0 exactly
displaces its own weight when fully submerged; density below 1.0 floats and
density above 1.0 sinks, matching the public behaviour that water density is
1.0 [S3]. For a fully submerged 4×4×4 block at `Gravity = 196.2`, the buoyant
force is `1.0 · 196.2 · 64 = 12556.8` in the engine's force unit; a density-0.5
block weighs `0.5 · 196.2 · 64 = 6278.4`, so the net force is `6278.4` upward.

Terrain does **not** apply buoyancy to a part when any of these holds:

- `part.CanCollide = false`;
- the part's collision group and `Terrain.CollisionGroup` are not collidable
  [O3];
- the part is anchored or part of an anchored assembly.

Water drag is a separate force. The public source does not publish the drag
coefficient; this spec requires only that a submerged or partly submerged
assembly receives a velocity-opposing drag proportional to
`submerged_fraction`, and marks the exact coefficient a **rustblox choice**
for `rbx-physics`. See open question 17.

#### 3.8.4 Water and the Humanoid

`humanoid-character.md` 3.6.7 currently reads a host `WaterAt(point)`
predicate. This spec supplies it:

- **Water sensor:** true when the `Head` centre (or the root centre when the
  character has no Head) satisfies `WaterAt(point)`.
- **Surface test:** the Humanoid is "at the surface" when its root centre is
  within `1.0` stud of `WaterSurfaceY(root.X, root.Z)` or above it while the
  Head centre is still in water. **Decision**; the original's exact
  hysteresis is not public. See open question 18.
- **Jump:** at the surface, the ordinary jump impulse applies; underwater the
  jump request is consumed and discarded, as `humanoid-character.md` 3.13.5
  already states.
- **Movement:** while `Swimming`, the Humanoid's 3-D camera-relative movement
  at `0.875 · WalkSpeed` and the state machine are owned by
  `humanoid-character.md`. This spec only supplies the water predicate and
  surface height. The character's assembly remains subject to the buoyancy
  and drag hooks of 3.8.3; the Humanoid controller may add its own vertical
  force, which is an integration point for `humanoid-character.md`.
- **No water in the place:** `WaterAt` is always false, so the existing
  no-water behaviour of `humanoid-character.md` is unchanged.

### 3.9 `ReplaceMaterial`, copy and paste

#### 3.9.1 `ReplaceMaterial`

`ReplaceMaterial(region, resolution, sourceMaterial, targetMaterial)` performs
a find-and-replace on the solid channel inside an aligned region:

- The region rules of 3.6.1 apply, with the 4,194,304-cell limit.
- A cell matches when `solid_occupancy > 0` and `solid_material == source`.
  A source of `Air` matches nothing. A source of `Water` matches cells with
  `liquid_occupancy > 0` and `solid_occupancy = 0` (the legacy water view).
  **Decision.**
- The replacement changes the material only; it does not change
  `solid_occupancy` or any other property, except where the target is `Air`
  or `Water` below.
- Target `Air` clears the solid share of matching cells: material becomes
  `Air`, `solid_occupancy` becomes 0, and the liquid share is left untouched.
  For a source of `Water`, target `Air` clears the liquid share instead.
- Target `Water`: a matching solid cell's solid occupancy and material are
  removed and its liquid occupancy becomes `min(1, previous solid + previous
  liquid)`; a matching water cell stays water.
- A source of `Water` with any solid target moves the liquid share into the
  solid channel: `solid_material = target`, `solid_occupancy = previous
  liquid`, `liquid_occupancy = 0`, then the capacity rule is applied.
- Target `Air` does not recursively match the newly emptied cells.

The operation is atomic per region: invalid arguments write nothing.

#### 3.9.2 `CopyRegion`

`CopyRegion(region: Region3int16)` copies cells in
`[region.Min, region.Max)` (cell coordinates, half-open) and returns a
`TerrainRegion` [S1][S8]:

- `TerrainRegion.ExtentsMin` and `ExtentsMax` are the region's cell corners.
- `TerrainRegion.SizeInCells = Max − Min`.
- `TerrainRegion.IsSmooth` is `true` and deprecated.
- `TerrainRegion.SmoothGrid` contains the same sparse voxel data as the
  copied cells.
- The object is not parented, is not a descendant of `Workspace`, and does
  not replicate to clients [S8].
- The copy is sparse: only non-empty cells and their material/slot/
  occupancy/liquid data are retained. `CopyRegion(MaxExtents)` is allowed
  because the copy stores only non-empty cells; it has no cell-count limit of
  its own. **Decision.**
- A region outside `MaxExtents` or with `Max <= Min` is an invalid-argument
  error.

#### 3.9.3 `PasteRegion`

`PasteRegion(region: TerrainRegion, corner: Vector3int16, pasteEmptyCells:
boolean)` writes the copied cells at `corner + (cell − region.ExtentsMin)`:

- `corner` is a cell coordinate, not a world position.
- For each source cell:
  - if the source cell is non-empty, copy its solid material/slot/occupancy
    and liquid occupancy into the destination cell, overwriting the
    destination completely;
  - if the source cell is empty and `pasteEmptyCells = true`, clear the
    destination cell;
  - if the source cell is empty and `pasteEmptyCells = false`, leave the
    destination cell unchanged.
- The destination must lie wholly inside `MaxExtents`; otherwise the call is
  an invalid-argument error and writes nothing. **Decision.**
- `PasteRegion` does not change `MaterialColors`, water properties or slots.
- A `TerrainRegion` from another world is an invalid-argument error. A
  `TerrainRegion` that is still available after its source `Terrain` is
  cleared remains valid; the copy is an independent snapshot. **Decision.**

### 3.10 Serialisation in place and model files

#### 3.10.1 Container encoding

The place-file container is specified in `formats-binary.md` and
`formats-xml.md`. The following properties are carried as `BinaryString`
values:

- in the binary format, a `String` (`0x01`) property value;
- in the XML format, a `<BinaryString name="…">` element whose text is
  standard Base64, whitespace-ignored on read.

The container does not interpret the bytes. `SmoothGrid`, `PhysicsGrid` and
`MaterialColors` are opaque binary properties as far as `rbx-formats` is
concerned [C3][C4]. The reflection metadata decides which property is a
`BinaryString` and what it means.

#### 3.10.2 Terrain properties

`Terrain` is not creatable, but a place file contains one as a child of
`Workspace`. The serialised terrain properties are [T1]:

| Property | Type | Load | Save | Replication | Notes |
|:---------|:-----|:-----|:-----|:------------|:------|
| `SmoothGrid` | `BinaryString` | yes | yes | not replicated | Authoritative solid and liquid voxel data. Hidden, not scriptable. |
| `PhysicsGrid` | `BinaryString` | yes | yes | not replicated | Derived collision broadphase data. Hidden, not scriptable. |
| `MaterialColors` | `BinaryString` | yes | yes | replicated | 69-byte palette of 3.4.2. Not scriptable. |
| `WaterColor` | `Color3` | yes | yes | replicated | Default `(0.05, 0.33, 0.36)`. |
| `WaterTransparency` | `float` | yes | yes | replicated | Default `0.3`. |
| `WaterReflectance` | `float` | yes | yes | replicated | Default `1`. |
| `WaterWaveSize` | `float` | yes | yes | replicated | Default `0.15`. |
| `WaterWaveSpeed` | `float` | yes | yes | replicated | Default `10`. |
| `Decoration` | `bool` | yes | yes | replicated | Default `false`. |
| `GrassLength` | `float` | yes | yes | replicated | Default `0.7`. |
| `AcquisitionMethod` | `TerrainAcquisitionMethod` | yes | yes | hidden, `RobloxScriptSecurity` | Editor metadata; default `None`. Ignored by terrain behaviour. |
| `MaxExtents` | `Region3int16` | no | no | not replicated | Read-only; always `(-32000, …, 32000, …)`. |
| `IsSmooth` | `bool` | no | no | not replicated | Deprecated, always `true`. |
| `Materials` | `SharedString` | yes | yes | hidden | Expanded-terrain data; out of scope. |
| `VoxelGridAssetContentMap` | `AssetContentMap` | yes | yes | not replicated | Hidden expanded-terrain voxel data; out of scope (3.10.5). |

The exact property order in a file is not significant. A missing terrain
property takes its reflection default: an absent `SmoothGrid` is an empty
terrain, an absent `MaterialColors` is the default blob, and absent water
properties are the defaults above. **Decision.**

`Terrain` is `NotCreatable`; a model file that contains a `Terrain` item still
round-trips as data. Loading that model does not create a second `Terrain` in
the `Workspace`; the loader may merge the blob into the existing singleton or
keep it as an unparented data item. **Decision:** merge when the target is the
workspace singleton and the target is empty; otherwise keep the item
unparented and report a diagnostic. See open question 19.

#### 3.10.3 `SmoothGrid`

`SmoothGrid` is the authoritative voxel store. The public format
specification for it is incomplete: the RobloxAPI/spec tracking issue is open
[C5]. The public engineering article describes the model the engine uses
(32³-voxel chunks, 8-bit material index + occupancy, run-length encoding
[C1]), and a community reverse-engineering report describes the on-disk v1
framing [C6]. Both are used here only at the level of the high-level layout:

- The blob is versioned. The community report places version 1 first and uses
  32×32×32-voxel chunks; other versions are not publicly documented [C6].
- Chunks are stored in ascending `(X, Y, Z)` chunk order. Each chunk's offset
  is delta-encoded from the previous chunk as three big-endian `i32`
  components with their bytes interleaved [C6]. The exact header bytes and
  the interpretation of the version field are **not** fixed by a public
  specification.
- Within a chunk, voxels are linearised X-fastest, then Z, then Y [C6].
- Each run starts with a lead byte carrying a 6-bit material index and two
  flags: one says an occupancy byte follows, one says a run-length byte
  follows. The occupancy byte decodes as `(q + 1)/256` for a non-air material
  [C1]. A single-voxel run sets no run-length flag; a longer run sets it and
  then stores `length − 1`, so the representable lengths are 2..256 [C1]. The
  community report additionally places a liquid byte on a count-zero record
  [C6]; this is unverified, and this spec does not rely on it.
- Air is material index 0 and occupancy 0. A non-air material uses the 6-bit
  index; the index-to-`Enum.Material` table is not publicly specified and is
  an open question [C5][C6].

**rustblox choice:** the reader implements the v1 layout described by the
community report to the extent it can be validated against test places. A
blob whose version, header or material table is not recognised is **opaque**:

- it is loaded as an empty terrain for editing purposes;
- it is preserved byte-for-byte on save;
- any terrain edit in that place is refused with a diagnostic rather than
  silently discarding the data.

An implementation that does not yet implement the v1 decoder must treat every
non-empty `SmoothGrid` as opaque under the same rule. This is the safe
clean-room behaviour and avoids claiming a byte compatibility the public
sources do not establish.

A zero-length `SmoothGrid` is an empty terrain. A writer that has full data
emits a valid v1 blob even when all cells are empty; a reader accepts both
forms.

#### 3.10.4 `PhysicsGrid`

`PhysicsGrid` is derived collision data, not a second source of voxel truth
[C2]. The community report describes it as the set of 8³-voxel physics chunks
that contain any solid or water voxel, grown by one voxel, with the same
delta-encoded chunk-offset idea [C6]. The broadphase dilation is independently
described by the physics article: a chunk's collision mask marks a voxel when
any neighbouring solid voxel can spill geometry into it, so it is dilated by
one [C2].

**rustblox choice:** `PhysicsGrid` is not required for correctness. On load it
may be ignored and rebuilt from `SmoothGrid`; on save the writer may emit an
empty blob, a derived blob, or preserve a loaded blob that was not modified.
A reader must never trust `PhysicsGrid` to contradict `SmoothGrid`. Terrain
edits invalidate and rebuild the physics chunks of the affected 8³ regions and
their one-voxel-grown neighbours [C2]. The exact byte layout is an open
question.

#### 3.10.5 Expanded Terrain

Places with **Expanded Terrain** store the voxels in
`Terrain.VoxelGridAssetContentMap`, an `AssetContentMap`, and keep only a
header in `SmoothGrid` [C3]. The map's values are opaque byte entries; its
internal voxel encoding is not publicly specified at the level this spec
needs. `Materials` is a `SharedString` used by the same feature [T1].

The formats layer now carries the map as `Variant::AssetContentMap`, preserving
its bundle id, entry keys, entry order and opaque payload bytes. This spec does
**not** implement Expanded Terrain voxel storage. A loaded place with a
non-empty `VoxelGridAssetContentMap` is treated as opaque terrain:

- the live instance property is never rewritten, so the map is preserved on
  save;
- the runtime exposes the terrain as empty unless a later spec implements the
  decoder;
- editing is refused with a diagnostic;
- `SmoothGrid`'s header-only blob is likewise preserved.

This is a compatibility limitation, not an observable rule of the original.
See open question 20.

#### 3.10.6 `TerrainRegion` serialisation

`TerrainRegion` is an in-memory object, not a creatable instance [S8]. Its
state is:

| Member | Type | Meaning |
|:-------|:-----|:--------|
| `ExtentsMin` | `Vector3int16` | Minimum copied cell. |
| `ExtentsMax` | `Vector3int16` | Maximum copied cell, exclusive. |
| `SizeInCells` | `Vector3` | `ExtentsMax − ExtentsMin`. |
| `SmoothGrid` | `BinaryString` | The copied sparse voxels, same blob model as 3.10.3. |
| `IsSmooth` | `bool` | Deprecated, always `true`. |
| `GridV3` | `BinaryString` | Write-only hidden legacy field; ignored. |

`CopyRegion` creates the object; it is never serialised as part of a place
unless a script or plugin stores the blob itself. It does not replicate [S8].
`PasteRegion` consumes it and does not modify it, so the same region may be
pasted repeatedly. **Decision.**

#### 3.10.7 Round-trip rules

- `SmoothGrid` must round-trip every cell's material, slot, solid occupancy
  and liquid occupancy exactly as quantised values.
- `MaterialColors` must round-trip its 69 bytes exactly. A shorter or longer
  blob is preserved as loaded and does not affect the default palette reads
  (3.4.2).
- Water appearance and decoration properties round-trip as ordinary typed
  properties; no terrain logic changes them on load.
- `PhysicsGrid` is allowed to be rebuilt; it need not round-trip
  byte-for-byte.
- An opaque `SmoothGrid` (3.10.3) or `VoxelGridAssetContentMap` (3.10.5) must
  round-trip byte-for-byte on save if the terrain was not edited.
- A place with no `Terrain` child loads as an empty terrain and saves with an
  empty `SmoothGrid` (zero bytes or a valid empty v1 blob) and the default
  `MaterialColors` blob.

### 3.11 Rendering mesh (rustblox choice)

The original meshing algorithm is not public; the public article calls it
involved and reserves it for a later article [C2]. Rustblox uses the following
algorithm. It is chosen for determinism, watertightness and compatibility with
the flat voxel faces that raycasts and collision expose.

#### 3.11.1 Fields

Two scalar fields are built over the voxel centres:

```text
solid(c) = solid_occupancy       if solid_material != Air
         = 0                     otherwise
liquid(c) = liquid_occupancy
```

The isovalue is `0.5`. A non-`Air` material with `solid_occupancy = 0` is
absent by 3.3. Cells outside the stored grid are 0.

For material assignment, every sample also carries its solid material (or
`Air`). Water triangles carry `Water`.

#### 3.11.2 Surface Nets

For each **dual cell** — an axis-aligned box whose 8 corners are the centres of
the 8 voxels of a 2×2×2 block — if the 8 corner values are not all on the same
side of `0.5`, the algorithm creates one vertex:

1. For each of the 12 dual-cell edges whose endpoint values straddle `0.5`,
   compute the crossing point by linear interpolation:

   ```text
   t = (0.5 − f0) / (f1 − f0)
   crossing = c0 + t · (c1 − c0)
   ```

   Skip an edge whose endpoint values are equal (no valid `t`).
2. Set `v0` to the arithmetic mean of the crossing points.
3. **Project onto the isosurface with one Newton step.** Evaluate the
   trilinear field `F` and its gradient `g = ∇F` at `v0` (central differences
   with a 1-stud step, or the analytic trilinear gradient). If `|g|² > 1e-12`,
   set

   ```text
   v = v0 − ((F(v0) − 0.5) / |g|²) · g
   ```

   and clamp `v` to the dual cell expanded by 1 stud. Use `v0` otherwise. The
   clamp prevents a nearly flat field from throwing a vertex far outside its
   cell. One step is enough; more iterations are allowed only if they produce
   the same result within `1e-5` studs.
4. Store `v` and the dual cell's material weights (3.11.3).

For each **voxel-lattice edge** whose two endpoint samples straddle `0.5`, the
four dual cells around that edge form a quad. Emit the quad as two triangles.
Order the four vertices so that the geometric normal points from the high
field side to the low side (from solid towards air). If the quad is
non-planar, split it along the shorter diagonal. Drop any triangle whose area
is below `1e-6` studs².

The algorithm is applied globally, or per chunk with one extra layer of
neighbouring samples. A chunked implementation must produce the same set of
triangles as the global algorithm; chunk boundaries may duplicate vertices but
must not leave cracks. Solid chunks are 16³ voxels for rendering; physics uses
8³-voxel chunks [C2], and both may share the same global mesh. **Decision:**
the render chunk size is not observable and may vary.

#### 3.11.3 Materials, normals and water

- For a vertex, each of the 8 dual-cell corners with `solid >= 0.5`
  contributes weight `max(solid − 0.5, 0)` to its material. Normalise the
  weights. The vertex's **dominant material** is the material with the
  largest weight; ties are broken by the lower `Enum.Material` numeric value,
  then by lexicographic corner coordinate. The full weight list is available
  to the renderer for material blending; collision and raycasts use the
  dominant material of the triangle, defined as the dominant material of its
  first vertex.
- Vertex normals are the normalised field gradient at the vertex. If the
  gradient is shorter than `1e-12`, use the area-weighted average of the
  triangle normals. Triangle winding is consistent with the high-to-low
  direction, so the geometric normal points out of the solid.
- The water mesh is generated by the same algorithm with the `liquid` field.
  A water triangle is emitted wherever the liquid field crosses `0.5`, even
  where the solid field is also present; the renderer may depth-test it
  against the solid mesh. Water triangles carry `Water` and are not part of
  the solid collision mesh.
- A cell with `solid_occupancy = 1` and a non-air neighbour produces the flat
  face at the shared cell boundary in the common case (a flat top or side).
  Isolated single voxels and thin spikes are rounded by Surface Nets because
  the isosurface is smoothed; this is a known consequence of the choice and
  is acceptable for a smooth-terrain renderer. The collision mesh uses the
  same geometry, so the two never disagree.

#### 3.11.4 Normals and casts

Raycasts and casts use the triangle's geometric normal, not the interpolated
vertex normal. For a flat top the two are both `+Y`. The returned normal is
flipped if necessary so that `Normal · Direction < 0`. The collision solver
uses the same geometric normal for contact generation; a contact normal points
from terrain towards the part.

### 3.12 Integration contract

This section names the data the surrounding subsystems consume. It is written
as a contract, not as an implementation.

- **`rbx-formats`** carries `SmoothGrid`, `PhysicsGrid` and `MaterialColors` as
  opaque `BinaryString` values and `VoxelGridAssetContentMap` as
  `Variant::AssetContentMap` (3.10.1). It does not parse voxels. The terrain
  subsystem is responsible for the blob codecs.
- **`rbx-physics`** receives a terrain snapshot with:
  - solid triangle meshes per 8³-voxel physics chunk, each triangle carrying a
    solid material;
  - the `Terrain` instance reference, its `CollisionGroup`, `CanCollide`,
    `CanQuery` and `CanTouch`;
  - the water field query and the water appearance values needed by buoyancy
    (density, submerged volume, centre of buoyancy);
  - the `MaxExtents` cell box for broadphase limits.
  It returns contact manifolds and applies the buoyancy force of 3.8.3. It
  must not treat water as a collider.
- **The script host** exposes the `Terrain` API of 3.5–3.9 and validates its
  arguments at the script boundary. It owns the Luau 3-D array conversion and
  the `Region3`/`Region3int16`/`Vector3int16` type checks. It must not snap
  unaligned regions.
- **`rbx-render`** consumes the solid and water meshes of 3.11, the
  `MaterialColors` palette, and the water properties of 3.8.1. It owns the
  shading model; it must not move the collision or query surface for waves.
- **`rbx-net`** owns terrain replication. The value model is the same sparse
  grid; the wire format is out of scope.
- **`humanoid-character.md`** supplies `WaterAt(point)` and the surface test
  from 3.8.4. **`physics.md`** supplies the water density and the force
  integration. Neither should duplicate the grid math.

## 4. Test vectors

Unless a vector says otherwise:

- `Air` means the empty cell `(Air, 0, 0)`;
- `Grass(n)` means `solid_material = Grass`, `solid_occupancy = n`;
- `Water(n)` means `solid_material = Air`, `solid_occupancy = 0`,
  `liquid_occupancy = n`;
- a cell reference `(x, y, z)` is a **cell coordinate**;
- occupancy comparisons use an absolute tolerance of `1e-6` and positions use
  `1e-4` studs;
- `CountCells` counts the cells defined in 3.6.6.

### 4.1 Coordinates and extents

| ID | Input | Expected |
|:---|:------|:---------|
| G1 | `CellCornerToWorld(0, 0, 0)` | `(0, 0, 0)` |
| G2 | `CellCornerToWorld(-1, 2, 3)` | `(-4, 8, 12)` |
| G3 | `CellCenterToWorld(0, 0, 0)` | `(2, 2, 2)` |
| G4 | `CellCenterToWorld(-1, 2, 3)` | `(-2, 10, 14)` |
| G5 | `WorldToCell((2, 2, 2))` | `(0, 0, 0)` |
| G6 | `WorldToCell((-0.001, 3.999, 4))` | `(-1, 0, 1)` |
| G7 | `WorldToCell((-4, 0, 8))` | `(-1, 0, 2)` |
| G8 | `MaxExtents.Min` and `.Max` | `(-32000, -32000, -32000)` and `(32000, 32000, 32000)` |
| G9 | `WorldToCellPreferSolid((4, 2, 2))` with cell `(0,0,0)` solid and `(1,0,0)` empty | `(0, 0, 0)` |
| G10 | `WorldToCellPreferEmpty((4, 2, 2))` in G9 | `(1, 0, 0)` |
| G11 | `WorldToCellPreferEmpty((0, 0, 0))` with cell `(0,0,0)` solid | `(-1, -1, -1)` (first empty in lexicographic order) |
| G12 | `WorldToCellPreferSolid((0, 0, 0))` in G11 | `(0, 0, 0)` |

The boundary case G9–G12 uses the lexicographic order of 3.2.1.

### 4.2 `FillBlock`

Start from empty terrain in every vector. The table lists the selected cells
after the call. `CountCells` is the count of selected cells unless stated.

| ID | Call | Selected cells | Count |
|:---|:-----|:---------------|------:|
| B1 | `FillBlock(CFrame.new(2,2,2), Vector3.new(4,4,4), Grass)` | `(0,0,0)` | 1 |
| B2 | `FillBlock(CFrame.new(2,2,2), Vector3.new(8,8,8), Grass)` | all `x,y,z ∈ {-1, 0}` | 8 |
| B3 | `FillBlock(CFrame.new(2,2,2) * CFrame.Angles(0, π/4, 0), Vector3.new(8,8,8), Grass)` | the five-cell cross `(0,0,0)`, `(±1,0,0)`, `(0,0,±1)` at `y = 0`, and the same five cells at `y = -1` | 10 |
| B4 | `FillBlock(CFrame.new(4,4,4), Vector3.new(5,5,5), Grass)` | all `x,y,z ∈ {0, 1}` | 8 |
| B5 | B1 then `FillBlock(CFrame.new(6,2,2), Vector3.new(4,4,4), Sand)` | `(0,0,0) = Grass(1)`, `(1,0,0) = Sand(1)` | 2 |
| B6 | B1 then `FillBlock(CFrame.new(2,2,2), Vector3.new(4,4,4), Sand)` | `(0,0,0) = Sand(1)` | 1 |
| B7 | B6 then `FillBlock(CFrame.new(2,2,2), Vector3.new(4,4,4), Air)` | empty | 0 |

For B1: the box is `[0,4]^3`; the cell centre `(2,2,2)` is inside and the
neighbours' centres are outside. B1 is the canonical one-voxel fill.

For B2: the box is `[-2,6]^3`; the centres at `-2` (lower boundary) and `2`
are inside, while `6` is excluded by the upper boundary. The filled cells span
world `[-4, 4]`, not the box `[-2, 6]`; this is the documented centre-selection
consequence.

For B3: the rotated box's local half-size is 4. The centre cell and the four
horizontal neighbours have local coordinates with each component in
`[-4, 4)`; the `-Y` neighbour has `q.Y = -4`, which is on the inclusive lower
boundary, so it is selected; the `+Y` neighbour has `q.Y = 4`, which is
excluded. Because the `y = 0` and `y = -1` layers are both selected, the
result is 10 cells: the five-cell cross `(0,0,0)`, `(±1,0,0)`, `(0,0,±1)` in
each layer. The diagonal neighbours have at least one local component at or
beyond `4` and are excluded.

For B4: the box is `[1.5, 6.5)^3` in world space; the cell centres `2` and `6`
are inside, and the next centres `-2` and `10` are outside. The result is the
8 cells `x,y,z ∈ {0,1}`, i.e. world `[0,8)^3`.

For B5: the two boxes are `[0,4]^3` and `[4,8]^3`; the selected cells are
disjoint, so the second fill does not overwrite the first.

#### 4.2.1 Occupancy samples

The following table gives the full voxel value at named cells after the
vector. It is the direct check for "occupancy after a fill" and is asserted in
addition to the selected-cell sets.

| After | Cell | Solid material | Solid occupancy | Liquid occupancy |
|:------|:-----|:---------------|----------------:|-----------------:|
| B1 | `(0,0,0)` | Grass | 1 | 0 |
| B1 | `(1,0,0)` | Air | 0 | 0 |
| B1 | `(0,1,0)` | Air | 0 | 0 |
| B2 | `(-1,-1,-1)` | Grass | 1 | 0 |
| B2 | `(0,0,0)` | Grass | 1 | 0 |
| B2 | `(1,1,1)` | Air | 0 | 0 |
| B4 | `(0,0,0)` | Grass | 1 | 0 |
| B4 | `(1,1,1)` | Grass | 1 | 0 |
| B4 | `(2,2,2)` | Air | 0 | 0 |
| L1 | `(0,0,0)` | Rock | 1 | 0 |
| L1 | `(1,0,0)` | Air | 0 | 0 |
| L2 | `(0,0,0)` | Rock | 1 | 0 |
| L2 | `(1,1,0)` | Rock | 1 | 0 |
| L2 | `(1,1,1)` | Air | 0 | 0 |
| C1 | `(0,0,0)` | Rock | 1 | 0 |
| C1 | `(1,0,0)` | Rock | 1 | 0 |
| C1 | `(-1,-1,0)` | Air | 0 | 0 |
| W1 | `(0,0,1)` | Grass | 1 | 0 |
| W1 | `(0,0,0)` | Air | 0 | 0 |
| W1 | `(1,1,0)` | Air | 0 | 0 |
| T (4.13) | `(0,0,0)` | Grass | 1 | 0 |
| T (4.13) | `(0,4,0)` | Air | 0 | 1 |

After B2, `ReadVoxels(Region3.new((-4,-4,-4), (4,4,4)), 4)` returns arrays of
size `(2,2,2)`; every entry is `Grass(1)`. `CountCells()` is 8.

### 4.3 `FillBall`

| ID | Call | Selected cells | Count |
|:---|:-----|:---------------|------:|
| L1 | `FillBall((2,2,2), 4, Rock)` | `(0,0,0)` | 1 |
| L2 | `FillBall((2,2,2), 6, Rock)` | all cells `x,y,z ∈ {-1,0,1}` except the 8 corners | 19 |
| L3 | `FillBall((4,4,4), 2, Sand)` | none | 0 |
| L4 | `FillBall((0,0,0), 812, Rock)` | operation is accepted; the candidate count is 406³ = 66,923,416 | — |
| L5 | `FillBall((0,0,0), 813, Rock)` | invalid-argument error ("extents too large") | — |

L2 sample entries: `(0,0,0)` = `Rock(1)`, `(1,1,0)` = `Rock(1)`,
`(1,1,1)` = `Air`, `(-1,0,0)` = `Rock(1)`.

L3 shows the strict radius: the nearest cell centres are at distance
`sqrt(12) ≈ 3.464`, so a radius-2 sphere at a grid corner selects nothing.
This is a consequence of centre selection; the original may round differently
(open question 8).

L4/L5 test the candidate-volume limit, not the number of selected cells. The
limit check happens before the sphere test (3.5.1).

### 4.4 `FillCylinder`

| ID | Call | Selected cells | Count |
|:---|:-----|:---------------|------:|
| C1 | `FillCylinder(CFrame.new(2,2,2), 8, 5, Rock)` | `y ∈ {-1,0}`, `(x,z) ∈ {(0,0),(±1,0),(0,±1)}` | 10 |
| C2 | `FillCylinder(CFrame.new(2,2,2), 4, 5, Rock)` | `y ∈ {0}`, the five cells of C1 | 5 |
| C3 | `FillCylinder(CFrame.new(2,2,2), 8, 4, Rock)` | `y ∈ {-1,0}`, `(x,z) = (0,0)` only | 2 |

C1 sample: `(0,0,0)` = `Rock(1)`, `(1,0,0)` = `Rock(1)`,
`(-1,-1,0)` = `Air` (radial distance `sqrt(32) > 5`). C3 shows the strict
radial test: a centre at radial distance exactly 4 is not selected.

### 4.5 `FillWedge`

| ID | Call | Selected cells | Count |
|:---|:-----|:---------------|------:|
| W1 | `FillWedge(CFrame.new(4,4,4), Vector3.new(12,12,12), Grass)` | `x ∈ {-1,0,1}`, `z ∈ {0,1}`, `y` as in the sample list | 9 |
| W2 | `FillWedge(CFrame.new(4,4,4), Vector3.new(8,8,8), Grass)` | `(0,0,1)`, `(1,0,1)` | 2 |
| W3 | `FillWedge(CFrame.new(4,3,4), Vector3.new(8,8,8), Grass)` | `(0,0,1)`, `(1,0,1)` | 2 |

W1 selected set:

```text
(-1,-1,0) (-1,-1,1) (-1,0,1)
( 0,-1,0) ( 0,-1,1) ( 0,0,1)
( 1,-1,0) ( 1,-1,1) ( 1,0,1)
```

Every selected cell is `Grass(1)`. Samples: `(0,0,1)` is selected; `(0,0,0)`
is not (its `q.Y = -2` equals the sloped upper bound at `q.Z = -2`); `(1,1,0)`
is not; `(-1,1,1)` is not.

W1's box spans `[-2, 10]` on each axis. The upper boundary `q.X = 6` excludes
the `x = 2` cells; `q.Z = 6` excludes the `z = 2` cells. The slope excludes
the thin `z = -1` layer at `y = 0` and the upper `y = 1` layer for `z = 0`.
The count is `3 × (0 + 1 + 2) = 9`.

### 4.6 `FillRegion` and `Clear`

| ID | Call | Expected |
|:---|:-----|:---------|
| R1 | `FillRegion(Region3.new((0,0,0), (8,8,8)), 4, Grass)` | 8 cells `x,y,z ∈ {0,1}`, all `Grass(1)`; `CountCells = 8` |
| R2 | Same with `resolution = 3` | invalid-argument error |
| R3 | `FillRegion(Region3.new((1,0,0), (9,8,8)), 4, Grass)` | invalid-argument error (unaligned minimum) |
| R4 | `FillRegion(Region3.new((0,0,0), (0,8,8)), 4, Grass)` | invalid-argument error (empty extent) |
| R5 | R1 then `Clear()` | every `ReadVoxels` cell `Air`; `CountCells = 0` |

### 4.7 `ReadVoxels` and `WriteVoxels`

Start from empty terrain.

| ID | Input | Expected |
|:---|:------|:---------|
| V1 | `WriteVoxels(Region3.new((0,0,0),(8,4,4)), 4, materials, occupancy)` with `materials[1][1][1] = Grass`, `materials[2][1][1] = Sand`, `occupancies[1][1][1] = 1`, `occupancies[2][1][1] = 0.5` | `(0,0,0) = Grass(1)`, `(1,0,0) = Sand(0.5)`; `CountCells = 2` |
| V2 | `ReadVoxels(Region3.new((0,0,0),(8,4,4)), 4)` after V1 | `Size = (2,1,1)`; `materials[1][1][1] = Grass`, `occupancies[1][1][1] = 1`; `materials[2][1][1] = Sand`, `occupancies[2][1][1] = 0.5` |
| V3 | Write a single cell `(0,0,0)` with `Grass, 0.3`; read it | `Grass, 0.30078125` |
| V4 | Write a single cell with `Grass, 0.001`; read it | `Grass, 0.00390625` |
| V5 | Write a single cell with `Grass, 0`; read it | `Air, 0` |
| V6 | Write a single cell with `Grass, -1`; read it | `Air, 0` |
| V7 | Write a single cell with `Grass, 2`; read it | `Grass, 1` |
| V8 | Write a single cell with `Water, 0.5`; `ReadVoxels` | `Water, 0.5` |
| V9 | Read the same cell with `ReadVoxelChannels(..., {"SolidMaterial","SolidOccupancy","LiquidOccupancy"})` after V8 | `SolidMaterial = Air`, `SolidOccupancy = 0`, `LiquidOccupancy = 0.5` |
| V10 | `WriteVoxelChannels` on one cell with `SolidMaterial = Grass`, `SolidOccupancy = 0.5`, `LiquidOccupancy = 1`; read all three channels | `Grass`, `0.5`, `0.5` (liquid clamped to `1 − 0.5`) |
| V11 | `WriteVoxels` region `(0,0,0)-(8,4,4)` with a `(2,1,1)` materials array missing the second X row | invalid-argument error; no write |
| V12 | `ReadVoxels` region `(-4,-4,-4)-(8,8,8)` after L2 (19 cells) | `Size = (3,3,3)`; the centre `[2][2][2]` is `Rock(1)`; the eight corners are `Air`; the remaining entries are `Rock(1)` |
| V13 | `ReadVoxels` region `(0,0,0)-(4,4,4)` after V1 | `Size = (1,1,1)`; `Grass, 1` at `[1][1][1]` |

V3's quantisation: `round(0.3 × 256) = round(76.8) = 77`; `q = 76`;
`(76 + 1)/256 = 0.30078125`.

V4's: `round(0.001 × 256) = round(0.256) = 0`; `q = -1` clamped to `0`;
`(0 + 1)/256 = 0.00390625`.

### 4.8 Water channels and `ReplaceMaterial`

| ID | Input | Expected |
|:---|:------|:---------|
| W4 | `WriteVoxels` a cell with `Water, 0.25`; `ReadVoxels` | `Water, 0.25` |
| W5 | Same cell via `ReadVoxelChannels` with `SolidMaterialIndex` | `0` (pure liquid, no solid slot) |
| W6 | `WriteVoxels` a cell with `Air, 0`; read all channels | all zero / `Air` |
| W7 | `FillRegion` 8 Grass cells; `ReplaceMaterial(region, 4, Grass, Sand)` | 8 `Sand(1)` cells |
| W8 | W7 then `ReplaceMaterial(region, 4, Sand, Air)` | 8 `Air` cells; `CountCells = 0` |
| W9 | 8 Grass cells then `ReplaceMaterial(region, 4, Grass, Water)` | 8 `Water(1)` cells |
| W10 | `ReplaceMaterial(region, 4, Air, Grass)` on an empty region | no change |

W9 is the documented "replace with water" case: the solid share moves into
the liquid channel and the cell's liquid becomes 1.

### 4.9 `CopyRegion` and `PasteRegion`

Build V1's two cells `(0,0,0) = Grass(1)` and `(1,0,0) = Sand(0.5)`.

| ID | Input | Expected |
|:---|:------|:---------|
| P1 | `local r = CopyRegion(Region3int16.new((0,0,0),(2,1,1)))` | `r ~= nil`; `r.ExtentsMin = (0,0,0)`; `r.ExtentsMax = (2,1,1)`; `r.SizeInCells = (2,1,1)`; `r.IsSmooth = true` |
| P2 | `Clear()`; `PasteRegion(r, (4,0,0), false)` | `(4,0,0) = Grass(1)`, `(5,0,0) = Sand(0.5)`; `CountCells = 2` |
| P3 | Set `(4,0,0) = Rock(1)`; `PasteRegion(r, (4,0,0), false)` | `(4,0,0) = Grass(1)` (non-empty source overwrites) |
| P4 | Set `(4,0,0) = Rock(1)`; `PasteRegion(r, (4,0,0), true)` | `(4,0,0) = Grass(1)`, `(5,0,0) = Sand(0.5)`; `pasteEmptyCells` does not affect non-empty source cells |
| P5 | Copy a 1×1×2 region whose first cell is `Grass(1)` and whose second cell is empty; paste it over a destination whose second cell is `Rock(1)`, once with `pasteEmptyCells = true` and once with `false` | with `true` the destination's second cell becomes empty; with `false` it stays `Rock(1)` |
| P6 | `PasteRegion(r, (31999,0,0), true)` with a 2-cell X size | invalid-argument error (destination outside `MaxExtents`) |

P1's `ExtentsMax` is exclusive, so the copied region covers cells 0 and 1 in
X and one cell in Y and Z.

### 4.10 `MaterialColors`

| ID | Input | Expected |
|:---|:------|:---------|
| M1 | Default `MaterialColors` length | 69 bytes |
| M2 | Default bytes 0–5 | `00 00 00 00 00 00` |
| M3 | Default bytes 6–8 (Grass) | `6A 7F 3F` |
| M4 | Default bytes 9–11 (Slate) | `3F 7F 6B` |
| M5 | Default bytes 66–68 (Pavement) | `94 94 8C` |
| M6 | `GetMaterialColor(Grass)` on defaults | `(106/255, 127/255, 63/255)` ≈ `(0.415686, 0.498039, 0.247059)` |
| M7 | `SetMaterialColor(Grass, Color3.fromRGB(1, 2, 3))`; read bytes 6–8 | `01 02 03` |
| M8 | `GetMaterialColor(Water)` | error |
| M9 | `GetMaterialColor(Air)` | error |
| M10 | `GetMaterialColor(Marble)` | error (not in the 21-entry palette) |
| M11 | `SetMaterialColor(Grass, Color3.new(0.5, 0.5, 0.5))`; read Grass bytes | `80 80 80` (round `127.5` to `128`, ties away from zero) |
| M12 | Default blob as Base64 | `AAAAAAAAan8/P39rf2Y/ilY+j35fi21PZmxvZbDqw8faiVpHOi4kHh4lZlw76JxKc3trhHtagcLgc4RKxr21zq2UlJSM` |

M11 tests the 8-bit colour quantisation; `0.5 × 255 = 127.5`, rounded away
from zero to 128.

### 4.11 Water properties

| ID | Input | Expected |
|:---|:------|:---------|
| A1 | Default `WaterColor` | `(0.05, 0.33, 0.36)` |
| A2 | Default `WaterTransparency`, `WaterReflectance`, `WaterWaveSize`, `WaterWaveSpeed` | `0.3`, `1`, `0.15`, `10` |
| A3 | Set `WaterWaveSize = 2` | reads `1` |
| A4 | Set `WaterWaveSize = -1` | reads `0` |
| A5 | Set `WaterWaveSpeed = 200` | reads `100` |
| A6 | Set `WaterWaveSpeed = -5` | reads `0` |
| A7 | Set `WaterReflectance = 2` | reads `1` |
| A8 | Set `WaterTransparency = -1` | reads `0` |
| A9 | Set `WaterTransparency = 1.5` | reads `1` |
| A10 | Set `Decoration = true`, `GrassLength = 0.5` | both round-trip; `GrassLength` stays `0.5` |
| A11 | Set `GrassLength = 5` | reads `1` (clamped to the documented maximum) |

### 4.12 Water queries and buoyancy

Build a single full water cell at `(0,0,0)` (`Water(1)`), which spans
`0 ≤ y < 4`.

| ID | Input | Expected |
|:---|:------|:---------|
| F1 | `WaterAt((2, 2, 2))` | `true` |
| F2 | `WaterAt((2, 3, 2))` | `true` |
| F3 | `WaterAt((2, 4.1, 2))` | `false` |
| F4 | `WaterAt((2, 5, 2))` | `false` |
| F5 | `WaterSurfaceY(2, 2)` | `4.0` |
| F6 | `WaterSurfaceY(2, 10)` outside any water column | `nil` |
| F7 | `WaterAt((1000000, 2, 2))` | `false` (outside `MaxExtents`) |
| F8 | Full-water cell `(0,0,0)`, a 4×4×4 block part at `(2,2,2)` fully submerged, `Gravity = 196.2` | submerged volume `64`; buoyant force `12556.8` upward |
| F9 | Density-0.5 part in F8 | weight `6278.4`; net force `6278.4` upward |
| F10 | Density-1.0 part in F8 | net force `0` |
| F11 | Part with `CanCollide = false` in F8 | buoyant force `0` |
| F12 | Part whose collision group is non-collidable with `Terrain.CollisionGroup` | buoyant force `0` |

For F2, the trilinear water field at `(2,3,2)` is `0.75` (three quarters of
the way from the solid centre's water sample to the empty sample), so it is
above the `0.5` threshold. At `y = 4` the field is exactly `0.5`; the threshold
is inclusive.

F5's surface is the top face of the full water cell: the sample at `y = 2` is
1 and the sample at `y = 6` is 0, so the crossing is at `y = 4`.

### 4.13 Raycasts against terrain

Build scene **T**:

1. `FillBlock(CFrame.new(8,8,8), Vector3.new(16,16,16), Grass)` — 4×4×4
   cells, world `0 ≤ x,y,z < 16`, `CountCells = 64`.
2. `FillBlock(CFrame.new(8,18,8), Vector3.new(16,4,16), Water)` — 4×4×1
   water cells at cell `y = 4`, world `16 ≤ y < 20`, `CountCells` becomes 80.

The solid top is the plane `y = 16`; the water top is the plane `y = 20`.

| ID | Call | Expected |
|:---|:-----|:---------|
| R1 | `Raycast((7,40,7), (0,-40,0))` with default params | hit `Terrain`; `Position = (7,20,7)`; `Normal = (0,1,0)`; `Distance = 20`; `Material = Water` |
| R2 | R1 with `IgnoreWater = true` | hit `Terrain`; `Position = (7,16,7)`; `Normal = (0,1,0)`; `Distance = 24`; `Material = Grass` |
| R3 | `Raycast((7,40,7), (0,-10,0))` | `nil` (ends at `y = 30`, above both surfaces) |
| R4 | `Raycast((40,8,7), (-40,0,0))` | hit `Terrain`; `Position = (16,8,7)`; `Normal = (1,0,0)`; `Distance = 24`; `Material = Grass` |
| R5 | `Raycast((7,8,7), (0,-40,0))` (origin inside the solid) | `nil`; the exit face at `y = 0` is back-facing and is skipped, and there is no farther solid |
| R6 | R1 with `Terrain.CanQuery = false` | `nil` |
| R7 | R1 with `Terrain.CanQuery = false` and `BruteForceAllSlow = true` | same as R1 |
| R8 | R1 with `RespectCanCollide = true` and `Terrain.CanCollide = false` | `nil` |
| R9 | R1 with `ExcludeInstances = {Workspace.Terrain}` | `nil` |
| R10 | R1 with `IncludeInstances = {Workspace.Terrain}` | same as R1 |
| R11 | R1 with `IncludeInstances = {}` | `nil` |
| R12 | R1 with `ExcludeInstances = {Workspace}` | `nil` (terrain is a descendant of Workspace) |
| R13 | R1 with a collision group non-collidable with `Terrain.CollisionGroup` | `nil` |
| R14 | `Blockcast(CFrame.new(7,40,7), Vector3.new(2,2,2), (0,-40,0))` | `Position = (7,20,7)` (water surface), `Normal = (0,1,0)`, `Distance = 19` (block bottom reaches the surface when the centre is at `y = 21`) |
| R15 | R14 with `IgnoreWater = true` | `Position = (7,16,7)`, `Distance = 23` |
| R16 | `Spherecast((7,40,7), 1, (0,-40,0))` | `Position = (7,20,7)`, `Distance = 19`, `Material = Water` |
| R17 | R16 with `IgnoreWater = true` | `Position = (7,16,7)`, `Distance = 23`, `Material = Grass` |

R14/R15 assume the block starts fully above the water and its bottom face is
the first contact. R16/R17 assume the sphere starts fully above the water.

R1's hit point `(7,20,7)` is in the interior of the water's flat top; it is not
on a mesh vertex or triangle edge. R4's `y = 8` and `z = 7` are inside the
solid's flat side. These are deliberate to keep the vector independent of the
triangulation.

### 4.14 Collision and touch

Scene T's solid top is `y = 16`; the water top is `y = 20`.

| ID | Input | Expected |
|:---|:------|:---------|
| X1 | A `CanCollide = true`, `CanTouch = true` part whose bottom face is at `y = 16` and which is moving downwards | it contacts the solid; it does not pass through |
| X2 | X1's part is moved to bottom `y = 16.00005` while still moving | still within the `1e-4` contact tolerance: touching |
| X3 | X1's part is moved to bottom `y = 16.0002` | not touching; `TouchEnded` fires after the previous touch |
| X4 | A `CanCollide = false`, `CanTouch = true` part moved into the solid | no collision response; `Touched` still fires with `Terrain` [S4] |
| X5 | X4 with `CanTouch = false` | no `Touched`/`TouchEnded` |
| X6 | A part touching only water (a water cell with no solid nearby) | no collision response; a `Touched` event may fire with `Terrain` if `CanTouch` is true; no buoyancy if `CanCollide = false` |
| X7 | `Terrain.Touched` connection with a part hitting terrain | does not fire; the part's `Touched` fires instead |
| X8 | `GetPartBoundsInBox` around a terrain-only region | the result array does not contain `Terrain` |
| X9 | `GetPartsInPart` with a part that overlaps terrain | the result array does not contain `Terrain` |

X2/X3 use the `1e-4`-stud contact tolerance of `physics.md` 7 (Tolerances). X6's
"may fire" is the open question 13 case; the buoyancy and collision parts are
fixed.

### 4.15 Serialisation round trips

| ID | Input | Expected |
|:---|:------|:---------|
| S1 | Empty place with a `Workspace` and no `Terrain` child; load | terrain exists, all reads return `Air(0)`, `CountCells = 0` |
| S2 | Build V1's two cells, save to `.rbxlx`, reload | `(0,0,0) = Grass(1)`, `(1,0,0) = Sand(0.5)`; `CountCells = 2` |
| S3 | Same as S2 in `.rbxl` (binary) | identical reads after load |
| S4 | A place whose `SmoothGrid` is an unknown version; load and save without editing | the bytes are preserved exactly |
| S5 | A place whose `SmoothGrid` is unknown; call `FillBlock` | the edit is refused with a diagnostic; the blob is unchanged |
| S6 | Default `MaterialColors` in XML | Base64 of M12; round-trips to the 69 default bytes |
| S7 | `MaterialColors` with a 68-byte blob; load and save | preserved byte-for-byte; `GetMaterialColor(Grass)` returns the default |
| S8 | `PhysicsGrid` missing or empty; load | terrain loads and `SmoothGrid` is authoritative; no error |
| S9 | A place with a non-empty `VoxelGridAssetContentMap`; load and save | the map's bundle id, keys, entry order and payload bytes are preserved; terrain reads as empty; editing is refused |
| S10 | `CopyRegion` of a 2×1×1 area, `Clear`, `PasteRegion` at `(4,0,0)` | P2's two cells are restored |

S2/S3/S10 depend on the SmoothGrid codec; if the reader implements the v1
layout, the round trip is exact. If it does not, S4/S5's opaque rule is the
only required behaviour. The test suite should assert S2/S3 only when the
codec is enabled.

## 5. Open questions

1. **Inherited `Terrain` transform properties.** The public class page does not
   state what `Terrain.Size`, `CFrame` or `Position` report or whether writing
   them has any effect. This spec chooses identity/zero and ignores them
   (3.1).
2. **`MaxExtents` inclusivity.** The public page gives the end-points but not
   whether the maximum cell is included. This spec uses `Min` inclusive and
   `Max` exclusive (3.2.2), which makes a 64,000-cell span.
3. **Non-aligned `Region3` snapping.** The original historically snapped
   unaligned regions with inconsistent rounding and now warns in Studio
   [O1]. This spec rejects them (3.6.1).
4. **Liquid capacity.** The public page states only that a full solid cell has
   no water. The general rule `solid + liquid ≤ 1` is a choice (3.3).
5. **Occupancy encode rounding.** The decode `(q + 1)/256` is public [C1];
   the encode rounding is not. This spec uses nearest with ties away from zero
   (3.3.1).
6. **Non-palette materials.** Whether the original accepts materials outside
   the 21-entry palette in `FillBlock`/`WriteVoxels`, and what colour it gives
   them, is not documented. This spec accepts them with their part base colour
   (3.4.1).
7. **`MaterialColors` blob tolerance.** The original always writes 69 bytes;
   whether it tolerates other lengths is not public. This spec preserves
   non-standard blobs and uses the defaults for colour reads (3.4.2).
8. **Fill boundary convention and the exact selection rule.** The public pages
   say "voxels within" but do not define the centre-versus-overlap rule or
   boundary inclusivity. This spec uses the cell centre with minimum-inclusive,
   maximum-exclusive axis intervals and strict radial tests (3.5.2). The
   original's behaviour for radius-2 balls at grid corners and rotated boxes is
   therefore not guaranteed to match.
9. **`FillCylinder` axis.** The public page names a CFrame, height and radius
   but not the axis. This spec uses local Y (3.5.5).
10. **`FillWedge` orientation.** This spec reuses the `physics.md` canonical
    wedge (tall at `+Z`, slope to `-Z`). The public page says only "same as an
    equivalent WedgePart" (3.5.6).
11. **`ReadVoxels` water.** The modern channel API keeps water in
    `LiquidOccupancy`; what `ReadVoxels` returns for a water-only cell after
    the 2024 Shorelines migration is not fully documented. This spec maps it
    to `Water` with the liquid occupancy, and hides water in a mixed
    solid+water cell (3.6.3).
12. **Overlap queries and terrain.** The public overlap functions return
    `BasePart`s; whether `Terrain` is ever a result is not explicit. This spec
    excludes it from `GetPartBoundsInBox`, `GetPartBoundsInRadius` and
    `GetPartsInPart` (3.7.1).
13. **`Terrain.Touched`.** The class inherits `BasePart`, but the docs describe
    a part's `Touched` firing against terrain voxels, not terrain as a source.
    This spec fires only the part's event (3.7.3). Whether water contacts fire
    `Touched` at all is also only community-observed (3.7.3, X6).
14. **Water property clamping.** The ranges are documented; the clamping
    moment and whether a rejected write throws or clamps are not. This spec
    clamps on assignment (3.8.1).
15. **Waves and physics.** Whether `WaterWaveSize`/`WaterWaveSpeed` affect the
    water surface used by swimming, raycasts or buoyancy in the original is
    not documented. This spec makes them visual-only (3.8.1).
16. **Water sensor threshold.** The `WaterAt` predicate was host-defined by
    `humanoid-character.md`. This spec sets it to `trilinear_liquid >= 0.5`
    (3.8.2). The original's exact sensor point and threshold are unverified.
17. **Water drag and buoyancy coefficients.** The public sources state the
    density of water but not the drag coefficient, the centre-of-buoyancy
    handling for compound parts, or the exact submerged-volume integration.
    This spec fixes only the buoyant force (3.8.3) and leaves drag to
    `rbx-physics`.
18. **Humanoid surface hysteresis.** The "within 1.0 stud of the surface"
    rule of 3.8.4 is a choice; the original's entry/exit hysteresis and its
    interaction with the swim animation are unverified.
19. **`Terrain` in model files.** A `Terrain` item inside a `.rbxm` is
    `NotCreatable`; whether the original inserts, merges or rejects it is not
    documented. This spec merges into an empty workspace singleton and
    otherwise keeps it unparented (3.10.2).
20. **Expanded Terrain.** The `VoxelGridAssetContentMap` codec, the
    `Materials` `SharedString`, the `SmoothGrid` header-only form and the
    custom-slot persistence are not publicly specified. This spec treats them
    as opaque and refuses edits (3.10.5).
21. **`SmoothGrid` and `PhysicsGrid` byte layouts.** The RobloxAPI format
    issue is open [C5]; the community v1 report [C6] is unverified. This spec
    fixes only the high-level layout and the opaque-preservation rule
    (3.10.3–3.10.4).
22. **Material-index table.** The 6-bit material index used by the SmoothGrid
    run records is not the same as the `Enum.Material` value; the mapping is
    not public (3.10.3).
23. **Render mesh.** The original mesher, its material blend and its LOD are
    not public. This spec's Surface Nets choice (3.11) is deterministic but
    visually different at isolated voxels and sharp edges.
24. **Terrain in non-`Workspace` worlds.** `WorldModel` local worlds,
    streaming and client prediction are out of scope; whether a `WorldModel`
    can contain its own terrain is not addressed.
25. **`TerrainRegion` limits.** The public page does not state whether
    `CopyRegion` of `MaxExtents` is allowed or how a sparse copy is
    represented. This spec allows it and stores only non-empty cells (3.9.2).

## 6. Implementation notes (this repository)

There is no terrain crate in the layering table of `AGENTS.md`. This document
does not add one: adding a crate is an integration change. The expected split,
when implementation starts, is:

- the sparse grid and the API semantics of 3.2–3.9 live in a dedicated
  terrain module owned by the engine wiring (`player`) or by `rbx-physics`,
  whichever the integration owner chooses;
- `rbx-formats` keeps `SmoothGrid`, `PhysicsGrid` and `MaterialColors` as
  opaque `BinaryString` values and the Expanded-Terrain map as
  `Variant::AssetContentMap` (3.10.1); the codec sits with the terrain module
  in a lower crate so it does not depend on the DOM;
- `rbx-physics` receives plain triangle arrays, 8³ physics chunks and the
  water queries of 3.8; it must not depend on `rbx-dom` for terrain;
- `rbx-render` receives the meshes of 3.11 and the palette; it must not depend
  on the DOM for voxel data;
- the script host maps Luau 3-D tables onto the flat x-major arrays of 3.6.2
  and performs all validation at the boundary;
- `humanoid-character.md` 3.6.7's `WaterAt` hook and `physics.md`'s material
  blend are the two cross-spec seams. This spec supplies the predicates and
  quantities; the other specs supply the state machine and the force
  integration.

No code is added by this document. The test vectors of section 4 are the
acceptance set for a future implementation; the serialisation vectors are
conditional on the codec being enabled (S2/S3/S10).

## 7. Implementation notes (rustblox)

This section records how the dom-independent core is implemented in
`crates/rbx-terrain`. The crate is now listed in the layering table of
`AGENTS.md`; section 6 above predates that integration change and the split it
guessed at is superseded by the following.

### 7.1 Modules and values

| Module | Owns |
|:-------|:-----|
| `grid` | `CELL_SIZE = 4`, `MIN_CELL`/`MAX_CELL`/`MAX_EXTENTS`, world/cell conversions and the sparse 32³-chunk map |
| `voxel` | `Voxel`, occupancy encode/decode and the solid/liquid capacity rule |
| `material` | The 45 `Enum.Material` names and enum values, the 21-entry palette order and the six-bit blob index |
| `fill` | `FillBlock`, `FillBall`, `FillCylinder`, `FillWedge`, `FillRegion` |
| `range` | Aligned-region validation, candidate ranges and the two cell limits |
| `region` | `ReadVoxels`/`WriteVoxels`, the four channels, `ReplaceMaterial`, copy/paste and `TerrainRegion` |
| `colors` | The 69-byte `MaterialColors` codec |
| `water` | Water properties, the trilinear liquid field, `WaterAt`/`WaterSurfaceY`, buoyancy |
| `mesh` | Surface Nets for the solid and liquid fields, per 16³ render chunk and globally |
| `query` | Raycasts, block/sphere casts, mesh/volume overlap and `QueryOptions` |
| `serial` | The `SmoothGrid` framing and the `TerrainSerialized` container |
| `terrain` | The `Terrain` value and the coordinate/preference methods |

A cell stores the solid material, one occupancy byte, an optional liquid byte
and an optional slot index. A solid material always carries an occupancy of at
least `1/256`; the zero state is `Air` with no stored byte. Empty cells are not
stored. `Material` is a self-contained enum because the crate may depend on
`rbx-math` only: later integration maps the reflection enum onto it by name or
number.

### 7.2 `SmoothGrid` framing (rustblox choice)

The public `SmoothGrid` byte layout is unspecified (open question 21). This
build reads and writes its own version-1 framing, identified by the four-byte
magic `RBTG`:

- one version byte (`1`), then a big-endian `u32` chunk count;
- chunks in ascending `(X, Y, Z)` order, each starting with the interleaved
  big-endian `i32` byte planes of its delta from the previous chunk coordinate;
- a big-endian `u32` record count, then run records over the 32³ cells in
  X-fastest, then Z, then Y order;
- each record is a material-index byte, a flags byte (bit 0 solid occupancy,
  bit 1 run length, bit 2 liquid, bit 3 slot), and the optional occupancy,
  liquid, slot and `length - 1` bytes in that order. Runs hold at most 256
  cells.

The frame is deliberately distinct from the proprietary blob. A `SmoothGrid`
that is not this framing, or whose version, records or material indices do not
validate, is opaque: it loads as empty terrain, is preserved byte-for-byte on
save and refuses voxel edits with `TerrainError::OpaqueStorage` and a
diagnostic. A zero-length blob is an empty terrain; an empty editable save
emits the header with zero chunks.

`PhysicsGrid` is never parsed. An editable save writes it empty; an opaque
terrain preserves the loaded bytes. `MaterialColors` preserves a non-69-byte
blob until a colour is assigned, and palette reads on such a blob use the
default palette (3.4.2).

The serialisation test vectors S2/S3 go through `TerrainSerialized` and this
codec (S10 is copy/paste and does not touch the blob); the actual
`.rbxl`/`.rbxm` property encoding stays in `rbx-formats`.

### 7.3 Water and buoyancy

`WaterAt` uses the trilinear field of `liquid_occupancy` sampled at cell
centres with the inclusive `>= 0.5` threshold of 3.8.2. Points outside
`MaxExtents` return `false`. `WaterSurfaceY` scans the column top-down over
four-stud sample segments and returns the highest threshold crossing, which is
the cell's top face for a full cell under air.

**Decision:** the buoyancy volume integral samples the shape on an axis grid
of at most 16³ points and weights each sample by the liquid occupancy of the
cell containing it. A shape wholly inside full water cells therefore reports a
submerged fraction of exactly `1.0`, which the F8 vector requires for a
4×4×4 block occupying one full water cell. The strict trilinear isosurface
would round the cell corners and under-count that block, so it is used for the
water sensor and surface height, not for the submerged volume. `Buoyancy`
still takes the two part predicates (`CanCollide` and the collision-group
pair) as booleans supplied by the integration layer.

### 7.4 Meshing and queries

Surface Nets follows 3.11. Every lattice edge whose samples straddle `0.5`
owns one quad; a stored cell emits an edge when the other endpoint is not
stored or is lexicographically later, so global and chunk meshes never emit a
quad twice. Render chunks are 16³ cells and a chunk mesh may duplicate vertices
on its boundary; positions are computed from the same samples, so there are no
cracks. Vertices carry the normalised material weights of the solid corners on
the solid side. Vertex normals are the negated normalised field gradient, so
they point out of the solid/water in the same direction as triangle winding;
degenerate gradients fall back to area-weighted triangle normals.

`solid_mesh`/`water_mesh` cover the whole terrain; `solid_chunk_mesh`/
`water_chunk_mesh` take a 16³ render chunk coordinate. The water mesh is
separate and its triangles carry `Water`. Raycasts use Möller–Trumbore and the
direction's length as the travel limit; only front-facing triangles are
candidates. Block casts sweep the oriented box with a separating-axis interval
test; sphere casts locate the closest approach of the moving centre to each
triangle (the squared distance is convex) and bisect the entry. `IgnoreWater`
removes the water mesh only. The overlap helpers test mesh triangles and also
report a region wholly inside the solid or water body.

Instance-level query filtering is not owned here. `QueryOptions` carries the
already-resolved `CanQuery`/`CanCollide`/`RespectCanCollide`/`BruteForceAllSlow`
booleans, the collision-group predicate and an `included` flag computed from
the include/exclude lists; `raycast_with_options` and siblings apply
`QueryOptions::permits_terrain` before testing geometry.

### 7.5 Tests

`crates/rbx-terrain/src/fill.rs` checks the L4/L5 candidate-volume boundary
without building 35 million cells. The integration vectors live in
`crates/rbx-terrain/tests/spec_vectors.rs` (coordinates, fills, region I/O,
channels, replacement, copy/paste, colours, water properties and buoyancy) and
`crates/rbx-terrain/tests/queries_serialization.rs` (meshing, casts, overlap,
serialisation and opaque preservation). The collision/touch vectors X1–X9 are
physics/dom integration and are not exercised by this crate.

## 8. Integration (rustblox)

Section 7 records the dom-independent core in `crates/rbx-terrain`. This
section records how the rest of the engine connects it, and the choices the
integration makes where the earlier sections left a seam. It adds no rules to
the value model above; it names the code that supplies them.

### 8.1 Module map

| Module | Owns |
|:-------|:-----|
| `player::engine::terrain` (`TerrainEngine`) | The live `rbx_terrain::Terrain` value for one tree, the DOM import/export of `SmoothGrid`/`PhysicsGrid`/`MaterialColors` and the water properties, the `rbx_script::TerrainProvider` implementation, the physics triangle list and the render chunk cache |
| `rbx_script::terrain`, `rbx_script::terrain_api` | `TerrainProvider`, the Luau method table, argument validation, the 3-D array layout and the `TerrainRegion` datatype snapshot |
| `rbx_script::datatypes::terrain_region` | The `TerrainRegion` userdata (`ExtentsMin`, `ExtentsMax`, `SizeInCells`, `IsSmooth`, `SmoothGrid`) |
| `rbx_physics::terrain` | `TerrainCollider`: a static triangle soup with per-triangle material and water flag, a deterministic 64-stud bucket index, ray/block/sphere/shape casts and the triangle contact test |
| `rbx_render::scene` and `rbx-render::gpu` | `TerrainVertex`/`TerrainMeshData`/`TerrainDraw`, the terrain entry in `Scene` and `RenderSnapshot`, `terrain.wgsl`, and the solid/water pipelines |
| `player::engine::{mod, scene, physics, humanoid}` | Construction and the four hooks: the script provider, the physics collider and buoyancy, the scene hand-off and the swimming sensor |

### 8.2 Loading and saving

`TerrainEngine::install` materialises the singleton when a place has no
`Terrain` item, using `Dom::create_for_load` so the `NotCreatable` class is
accepted. The `SmoothGrid`, `PhysicsGrid` and `MaterialColors` properties are
tagged `NotScriptable`, so the engine reads them with
`Instance::get_property_for_load` and writes them with
`Instance::load_property`. This is the DOM's host-mode accessor pair; a script
write still fails with `NotScriptableProperty`.

Every successful edit re-encodes the terrain with `Terrain::to_serialized`
and writes the three blobs back to the instance, then bumps a monotonic
revision. The revision invalidates the physics collider and the render chunk
cache. `MaterialColors` keeps the canonical 69 bytes after an edit; an
unrecognised `SmoothGrid` or Expanded-Terrain map loaded from a place stays
opaque, exposes an empty terrain and refuses edits, as section 3.10.3
requires.

Water properties are ordinary scriptable properties. The engine reads them
from the tree on demand (before a water query, a buoyancy evaluation or a
render rebuild), so a script assignment takes effect on the next frame without
duplicating the property state.

**Decision:** `TerrainRegion.SmoothGrid` is left empty by the script datatype.
The provider keeps the sparse snapshot in `rbx_terrain::TerrainRegion` behind
an opaque handle, because `rbx-terrain` does not expose the blob codec and the
script layer must not depend on it. Copy/paste semantics, extents, size and the
other-world rejection are exact; a script that inspects the raw blob sees an
empty string. This is a compatibility limitation, not an observable rule of
the original.

**Decision:** a `TerrainRegion` is tied to the provider that created it. The
snapshot carries the producing world's identity and an opaque handle;
`PasteRegion` rejects a different world before it resolves the handle. The
handle table lives in the producing `TerrainEngine`, so clearing or editing
the source terrain does not invalidate the snapshot.

### 8.3 Physics

`TerrainCollider` is rebuilt from `Terrain::solid_mesh` and
`Terrain::water_mesh` after an edit. Solid triangles take the physics material
of their dominant terrain material by name; water triangles carry
`Material::Water` and the `water` flag. The world installs the whole soup as
one static body with no parts, so the broadphase and the write-back loop never
see it, while the contact solver treats it as an anchored body.

Queries:

- rays, blocks, spheres and shape casts test solid and water triangles; a hit
  carries `RaycastResult::terrain = true` and `TERRAIN_PART_ID`, which the
  player provider maps to the `Terrain` instance. `IgnoreWater` removes water
  triangles only.
- eligibility uses `RaycastParams::terrain` (include/exclude resolution,
  `CanQuery`, `RespectCanCollide`, `BruteForceAllSlow` and the collision-group
  matrix), built by `PhysicsWorldProvider::terrain_query`.
- a cast that starts in contact with a triangle ignores that triangle, matching
  the part-cast rule. Ties within `1e-4` studs prefer the part, because the
  terrain sentinel sorts after every real id; section 3.7.2's lower-`Ref` rule
  cannot be applied inside `rbx-physics`, which has no `Ref`s.

Contacts:

- the contact test keeps a triangle only when the shape reaches the triangle's
  outward side (`support(normal)` is not behind the plane). Without that test
  the closed bottom face of a filled block would attract a part above it;
  it is a correctness fix for section 3.11.2's "front-facing" rule applied to
  contact generation.
- each touching triangle contributes one contact constraint with the triangle's
  material physical properties blended with the part's by the ordinary weight
  rule. Water never produces a contact.
- `Touched`/`TouchEnded` are tracked per part against the collider and emitted
  with `TERRAIN_PART_ID`; `CanTouch` on the part and on the terrain and the
  collision-group pair gate them, while `CanCollide` does not.

Buoyancy and drag:

- the provider evaluates `Terrain::buoyancy` for every non-anchored mirrored
  part with `CanCollide` and a collidable group pair, stores the force and the
  centre of buoyancy on the part, and clears the values each frame.
- **rustblox choice:** the water drag coefficient of 3.8.3 is
  `48 s⁻¹` at full submersion. `World::set_water_damping` stores the submerged
  fraction and the solver multiplies the assembly's linear and angular
  velocity by `exp(-48 · fraction · dt)` each worldstep. This is what keeps a
  floating part from oscillating without bound once the buoyant force carries
  it through the surface; the spec leaves the coefficient open.

### 8.4 Rendering

`TerrainEngine::render_draws` rebuilds a chunk cache after an edit. The
in-process session's join snapshot carries the `Terrain` instance's
`SmoothGrid`, `PhysicsGrid` and `MaterialColors` blobs directly (they are
`NotReplicated` and the session has no specialised terrain channel yet), so a
client sees the same voxels the server booted with; live terrain edits after a
join are not replicated yet. Terrain solid surfaces sample the same official
material maps as parts, selected by the terrain material index; the documented
Current Terrain side/bottom maps are not loaded yet. Water uses the
`normal_01.dds` wave normal. The
solid and water meshes from `rbx-terrain` are split into 64-stud render chunks
(16 cells, `RENDER_CHUNK_SIZE`); each triangle is placed by its centroid and
becomes a `TerrainDraw` with its own `Arc<TerrainMeshData>`. Repeated frames
reuse the same allocations, and the GPU mesh cache keys uploads by the `Arc`
identity, so an unchanged terrain uploads once and an edit uploads only the
rebuilt chunks.

- each vertex carries the dominant material and the material colour from
  `MaterialColors`; water vertices carry `WaterColor`. `SetMaterialColor`
  therefore changes the next rebuilt chunk, and the renderer selects the
  material's texture tile from the vertex material.
- materials outside the 21-entry palette use the documented part base colour;
  rustblox has no part-colour table, so it uses the `Plastic` grey
  `(0.639, 0.635, 0.647)` until one exists. This is the only visible gap in
  the palette rule of 3.4.1.
- `terrain.wgsl` is authored for this crate. It consumes the shared frame and
  draw uniform layouts, shades with the sun, moon, local lights, ambient and
  fog, and applies the water reflectance and transparency. Water opacity is
  `1 - WaterTransparency`.
- **Material textures:** the solid surface samples the shared material atlas
  with one planar world-space projection chosen by the dominant normal axis,
  using the same 128-pixel tile and 4-stud repeat as parts. The albedo is
  `(palette_colour * diffuse)^2`; a tangent-space normal map perturbs the
  surface normal, and a specular mask scales the specular response. Official
  maps come from `PlatformContent/pc/textures/<family>/` when the content
  packages provide them, then from the official asset-delivery texture packs
  the pinned client's `PartMaterialInfos2022` references; both are fetched at
  runtime and never committed, and the deterministic generated tile is the
  fallback. This is appearance only: queries, collision and buoyancy keep the
  flat voxel surface.
- **Water normals:** the `Water` tile is sampled twice with world-space UVs
  scrolling at different rates and scales. The two tangent-space samples are
  combined with the analytic wave normal, and the reflected sky (the real
  `Sky` cubemap when one is loaded) blends in with
  `WaterReflectance * clamp(0.78 - 2.5 * |n·v| + 0.3, 0, 1.3)`, matching the
  reference water Fresnel response.
- **Waves (rustblox choice):** a water vertex's world height is displaced by
  the exact section 3.8.1 formula,
  `WaterWaveSize * sin(2π * (WaterWaveSpeed / 60) * t + (x + z) / 32)`, and its
  normal is recomputed from the analytic slope of that wave. `t` is the
  renderer's accumulated `frameDelta` clock; it wraps every hour. Only the
  drawn position and normal move: the query, raycast, collision and buoyancy
  surfaces are the flat isosurface, so `WaterAt`, `WaterSurfaceY`, buoyancy and
  humanoid swimming agree with the mesh unchanged.
- the solid pass is opaque and depth-writing, the water pass is premultiplied
  and depth-tested.
- **Shadows:** solid terrain chunks cast into the sun depth map with the same
  12-tap filtered matrix as parts, and both solid and water fragments receive
  the shadow through `terrain.wgsl`. Water is not a caster. A partially
  transparent caster attenuates the sun through the shared transmittance map
  of `rendering.md` 3.8.5.

### 8.5 Humanoid

`CharacterSystem::set_terrain` installs the value used by the water sensor.
In `post_step_one` the controller samples the Head centre (root centre when
no Head exists) through `TerrainEngine::water_at`, stores the result on the
runtime, and `evaluate_state` enters `Swimming` while the sensor is wet and
leaves it to `Running` or `Freefall` when dry. The surface jump and the
3-D swim movement remain those of `humanoid-character.md`; this integration
supplies the predicate of 3.8.4.

### 8.6 Tests

`crates/player/tests/terrain.rs` is the end-to-end acceptance set:

- the Luau API: `FillBlock`, `ReadVoxels`, the four channels, `CopyRegion`,
  `Clear`, `PasteRegion`, `WriteVoxels`, `WriteVoxelChannels`, the cell
  conversions, `MaterialColors`, raycasts with `IgnoreWater`, `CanQuery` and
  the `TerrainRegion` datatype;
- a part dropped on filled terrain comes to rest on the top face;
- a density-0.5 part in a water block floats near the surface;
- a Humanoid whose Head centre is in water reports `HumanoidStateType.
  Swimming`;
- a binary `.rbxl` round trip preserves the cells, `MaterialColors` and the
  water properties.

`crates/rbx-physics/src/terrain.rs` unit tests cover the collider ray,
contact and touch path in isolation. The ignored
`rbx-render` GPU test `renders_filled_terrain` uploads a terrain chunk and
checks it is lit and differs from the sky, and `renders_a_terrain_shadow`
checks that the same chunk is darker with a caster than without one. The
default `rbx-render` tests pin the wave function at the section 3.8.1 sample
times.
