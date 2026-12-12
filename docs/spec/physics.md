# Physics model: parts, assemblies, constraints and spatial queries

Behavioural specification for the physics world exposed by `rbx-physics` and the
`WorldRoot` script API. This document records observable behaviour only. It
contains no implementation, no decompiled material and no bulk-copied text from
the proprietary engine.

## 1. Scope

This spec covers:

- the physical properties of a `BasePart`: `Anchored`, `CanCollide`, `CanQuery`,
  `CanTouch`, `Massless`, `CustomPhysicalProperties`, `Material`,
  `CollisionGroup`, `RootPriority`, `Size`, `Shape` and the derived assembly
  properties;
- the material table that supplies default density, friction, elasticity and
  the two blend weights, and the pairwise blending rule;
- the local collision geometry, volume, centre of mass and mass of every
  primitive part shape;
- assemblies: the rigid joints that form them, the rooted tree, root-part
  selection, assembly mass, centre of mass and motion, and how `CFrame`,
  `Position` and property changes move an assembly;
- `Workspace` gravity, air, the fall plane and the dynamic diagnostic methods;
- collision filtering: `CanCollide`, collision groups, `NoCollisionConstraint`
  and the collision-group registry;
- `Touched` and `TouchEnded` contact semantics, including `CanTouch`,
  teleports, anchored parts, collision groups and sleeping;
- the constraint catalogue: mechanical constraints, rigid joints, mover
  constraints, `AnimationConstraint` and the deprecated body movers;
- the sleep system: states, thresholds, sleep-checking, wake conditions and
  the effect of actuated joints;
- the spatial-query API: `Raycast`, `Blockcast`, `Spherecast`, `Shapecast`,
  `GetPartBoundsInBox`, `GetPartBoundsInRadius`, `GetPartsInPart`,
  `RaycastParams`, `OverlapParams` and `RaycastResult`.

Out of scope:

- the numerical integration and collision-resolution algorithms inside the
  solver. This spec fixes the inputs, the invariants and the observable
  outputs, not the iteration order or the number of solver iterations;
- the timestep schedule. Fixed 240 Hz worldsteps, adaptive 60/120/240 Hz
  solver islands, the 16-step frame cap and the reported simulation delta are
  owned by `docs/spec/frame-pipeline.md`; this spec only names the worldstep
  as the unit of simulation;
- network ownership, replication, client prediction and rollback. The
  assembly root part is the replication and ownership unit, but the policy
  lives in `rbx-net`;
- terrain voxels, CSG import from serialized solid models, `SpecialMesh`
  collisions and surface joints (`Snap`, `Glue`, surface-type welds). Where a
  query would need one of these, the limitation is stated. `MeshPart` and
  `PartOperation` collision fidelity and the mesh geometry that feeds it are
  specified in 3.4.3;
- `Humanoid` movement, character controllers, buoyancy and fluid forces,
  aerodynamic drag and acoustic simulation;
- Studio editing tools: the collision-group editor, physical-mode dragging,
  assembly overlays and the constraint picker;
- rendering, audio, animation playback, `Animator` blend math and `Motor6D`
  replication.

## 2. Sources

### 2.1 Documentation

Snapshot for every Creator Hub source: commit
`8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10), the same snapshot used
by the other specs in this directory. Pages were read as the site's Markdown
rendition, `last_updated` 2026-12-10.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, `BasePart` class: <https://create.roblox.com/docs/reference/engine/classes/BasePart> | Physical properties, `Mass`, `CenterOfMass`, assembly properties, `RootPriority`, `Massless`, `CanQuery`, `CanTouch`, `Touched`, `TouchEnded`, `GetMass`, `ApplyImpulse*` |
| S2 | Roblox Creator Hub, `Part`, `WedgePart`, `CornerWedgePart` classes and `PartType` enum: <https://create.roblox.com/docs/reference/engine/classes/Part>, <https://create.roblox.com/docs/reference/engine/enums/PartType> | Primitive shapes, cylinder axis, default shape |
| S3 | Roblox Creator Hub, *Materials*: <https://create.roblox.com/docs/parts/materials> | Material physical-property table and the physical-property precedence chain |
| S4 | Roblox Creator Hub, `PhysicalProperties` datatype: <https://create.roblox.com/docs/reference/engine/datatypes/PhysicalProperties> | Density/friction/elasticity ranges, weight ranges and the pairwise weighted-average formula |
| S5 | Roblox Creator Hub, `Workspace` class: <https://create.roblox.com/docs/reference/engine/classes/Workspace> | `Gravity`, `AirDensity`, `FallenPartsDestroyHeight`, `FallHeightEnabled`, `PhysicsSteppingMethod`, `TouchesUseCollisionGroups`, `GetNumAwakeParts`, `GetPhysicsThrottling`, `GetRealPhysicsFPS` |
| S6 | Roblox Creator Hub, `WorldRoot` class: <https://create.roblox.com/docs/reference/engine/classes/WorldRoot> | `Raycast`, `Blockcast`, `Spherecast`, `Shapecast`, overlap queries, collision-group registry methods, `ArePartsTouchingOthers` |
| S7 | Roblox Creator Hub, `RaycastParams` datatype: <https://create.roblox.com/docs/reference/engine/datatypes/RaycastParams> | Filter properties, `IgnoreWater`, `CollisionGroup`, `RespectCanCollide`, `BruteForceAllSlow`, `Margin`, `SizeGradient` |
| S8 | Roblox Creator Hub, `OverlapParams` datatype: <https://create.roblox.com/docs/reference/engine/datatypes/OverlapParams> | Filters, `MaxParts`, `Tolerance`, `CollisionGroup`, `RespectCanCollide`, `BruteForceAllSlow` |
| S9 | Roblox Creator Hub, `RaycastResult` datatype: <https://create.roblox.com/docs/reference/engine/datatypes/RaycastResult> | Result fields and their meanings |
| S10 | Roblox Creator Hub, *Collisions*: <https://create.roblox.com/docs/workspace/collisions> | `Touched`/`TouchEnded` conditions, collision summaries, collision groups, part-to-part filtering, mesh fidelity |
| S11 | Roblox Creator Hub, *Assemblies*: <https://create.roblox.com/docs/physics/assemblies> | Assembly definition, assembly properties, root-part factors, anchoring and splitting |
| S12 | Roblox Creator Hub, `JointInstance` class: <https://create.roblox.com/docs/reference/engine/classes/JointInstance> | `C0`, `C1`, `Active`, joint activation conflicts and cycles, root-stays-put rule |
| S13 | Roblox Creator Hub, *Weld* constraint page: <https://create.roblox.com/docs/physics/constraints/weld> | `WeldConstraint` repositioning through `Position` versus `CFrame` |
| S14 | Roblox Creator Hub, `Motor6D` class: <https://create.roblox.com/docs/reference/engine/classes/Motor6D>, `Motor` class: <https://create.roblox.com/docs/reference/engine/classes/Motor> | `Transform`, its batch timing, motor angles and `MaxVelocity` units |
| S15 | Roblox Creator Hub, *Sleep system*: <https://create.roblox.com/docs/physics/sleep-system> | Sleep states, threshold table, sleep-checking, actuated-joint list, wake situations |
| S16 | Roblox Creator Hub, *Adaptive timestepping*: <https://create.roblox.com/docs/physics/adaptive-timestepping> | Worldstep/island vocabulary and solver-rate interaction |
| S17 | Roblox Creator Hub, *Roblox units*: <https://create.roblox.com/docs/physics/units> | Stud/RMU/Rowton conversions, gravity values, physical clamps |
| S18 | Roblox Creator Hub, *Mechanical constraints* and *Mover constraints* overview pages, plus the per-class pages `ball-socket`, `hinge`, `prismatic`, `cylindrical`, `spring`, `torsion-spring`, `universal`, `rope`, `rod`, `plane`, `rigid`, `no-collision`, `align-position`, `align-orientation`, `linear-velocity`, `angular-velocity`, `vector-force`, `torque`, `line-force`: <https://create.roblox.com/docs/physics/mechanical-constraints>, <https://create.roblox.com/docs/physics/mover-constraints> | Constraint purposes, DOF and parameter meanings |
| S19 | Roblox Creator Hub, *Raycasting*: <https://create.roblox.com/docs/workspace/raycasting> | Ray length limit, filtering summary, `CanQuery` exemption, streaming caveat |
| S20 | Roblox Creator Hub, *Deferred engine events*: <https://create.roblox.com/docs/scripting/events/deferred> | Deferred dispatch rule referenced for touch signals |
| S21 | Roblox Creator Hub, *Network ownership*: <https://create.roblox.com/docs/physics/network-ownership> | Declares ownership out of scope and names the assembly root as the unit |
| S22 | Roblox Creator Hub, `CollisionFidelity` enum: <https://create.roblox.com/docs/reference/engine/enums/CollisionFidelity> | Fidelity values and their collision-model descriptions |
| S23 | Roblox Creator Hub, `MeshPart`, `TriangleMeshPart` and `PartOperation` classes: <https://create.roblox.com/docs/reference/engine/classes/MeshPart>, <https://create.roblox.com/docs/reference/engine/classes/TriangleMeshPart>, <https://create.roblox.com/docs/reference/engine/classes/PartOperation> | The classes the fidelity applies to, `RenderFidelity`, `CollisionPrecision` and the runtime immutability of mesh geometry |
| S24 | Roblox Creator Hub, `RenderFidelity` enum: <https://create.roblox.com/docs/reference/engine/enums/RenderFidelity> | Detail-level values and the camera distance table |
| S25 | Roblox Creator Hub, *Collisions*, "Mesh and solid model collisions": <https://create.roblox.com/docs/workspace/collisions> | Fidelity ordering from lowest to highest precision and the shape each option produces |
| S26 | Roblox Creator Hub, `WorldRoot` legacy members: <https://create.roblox.com/docs/reference/engine/classes/WorldRoot#FindPartsInRegion3>, `#FindPartsInRegion3WithIgnoreList`, `#FindPartsInRegion3WithWhiteList`, `#IsRegion3Empty`, `#IsRegion3EmptyWithIgnoreList`, `#FindPartOnRay`, `#FindPartOnRayWithIgnoreList`, `#FindPartOnRayWithWhitelist`, `#BulkMoveTo` | Region3 query defaults, ignore/whitelist rules, the ray tuple and its miss values, `BulkMoveTo` signature and default event mode |
| S27 | Roblox Creator Hub, `BulkMoveMode` enum: <https://create.roblox.com/docs/reference/engine/enums/BulkMoveMode> | `FireAllEvents` and `FireCFrameChanged` meanings |
| S28 | Roblox Creator Hub, `WorldRoot` collision-group members: <https://create.roblox.com/docs/reference/engine/classes/WorldRoot#RegisterCollisionGroup>, `#UnregisterCollisionGroup`, `#RenameCollisionGroup`, `#GetRegisteredCollisionGroups`, `#IsCollisionGroupRegistered`, `#GetMaxCollisionGroups`, `#CollisionGroupsAreCollidable`, `#CollisionGroupSetCollidable`; *Collisions*: <https://create.roblox.com/docs/workspace/collisions> | Registry errors, the 32-group maximum, the unregistered-collides rule and the server-only restriction |
| S29 | Roblox Creator Hub, `Model` class legacy members: <https://create.roblox.com/docs/reference/engine/classes/Model>; `BasePart` surface-joint members: <https://create.roblox.com/docs/reference/engine/classes/BasePart> | `GetModelCFrame`, `GetModelSize`, `GetPrimaryPartCFrame`, `SetPrimaryPartCFrame`, the documented no-op orientation setters, `move`/`moveTo`, persistent players, surface-joint rules, the surface-joint rules |

CC BY 4.0 applies to the prose and tables of the Creator Documentation
(<https://creativecommons.org/licenses/by/4.0/>). The material table in
section 3.3 is a re-expression of functional numeric facts from [S3]; see
`NOTICE.md` for the project's attribution policy.

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2` (2026-12-08), client version `0.750.0.7502041`, dump schema `1`, SHA-256 `4ba1d54b7202feecee68ccdaefea31ee2bb3bc7a24b02f94b7e6e6b937a6f2d1`, 8,879,055 bytes | Exact member names, value types, tags, signatures and enum values for `BasePart`, `WorldRoot`, `Workspace`, the joint/constraint classes and `PartType` |

Only the allowed dump file was read. No other tracker directory, and no asset
or script, was used. The raw dump is not committed.

### 2.3 Public observations

These sources are used only where the reference documentation is silent,
ambiguous or incomplete. They are not treated as guarantees.

| Key | Observation |
|:---:|:------------|
| C1 | Roblox staff announcement, *Important Changes to Inertia and Volume Calculations*, 2022-06-01: all primitive parts are solid bodies; wedge volume is one half of its bounding box; corner-wedge volume is one third; the corner-wedge correction reduced its mass by a factor of three. <https://devforum.roblox.com/t/full-release-important-changes-to-inertia-and-volume-calculations/1818723> |
| C2 | Roblox staff announcement, *Improvements to Part Shape & Size*, 2023-06-28: spheres may have uneven sides and the real diameter is the minimum of all three sides. <https://devforum.roblox.com/t/improvements-to-part-shape-size/2443389> |
| C3 | Public bug report with a staff acknowledgement, 2023-07-18 to 2025-05-28: a cylinder renders with the minimum of `Size.Y` and `Size.Z` as its diameter, while its axis is `X`; bounding-box APIs still use the full `Size`, which the staff call a quirk they will not change. <https://devforum.roblox.com/t/modelgetboundingbox-returns-wrong-size-for-model-with-cylinderball-part-where-sizey-sizez/2474562> |
| C4 | Community reports and examples, 2018-2026: the default `Workspace.FallenPartsDestroyHeight` is `-500` studs. <https://devforum.roblox.com/t/what-kills-the-player-when-falling-off-the-baseplate/1903396>, <https://devforum.roblox.com/t/local-parts-not-destroyed-past-fallenpartsdestroyheight/399551> |
| C5 | Community derivation of the `Motor6D` joint equation, 2023-09-28: `Part0.CFrame * C0 * Transform = Part1.CFrame * C1`. <https://devforum.roblox.com/t/turning-c0-and-c1-into-1-cframe-value/2621273> |
| C6 | Roblox engineering article, *Building a Better Sleep System*, 2020-07-31: sleep-checking state, neighbour velocity threshold and the force/impulse-based rationale. <https://about.roblox.com/newsroom/2020/07/roblox-physics-building-better-sleep-system> |
| C7 | Community report of non-deterministic extra `Touched` events when parts settle, 2024-06-05: contact can be lost and regained without the parts separating. <https://devforum.roblox.com/t/unpredictable-seemingly-non-determinstic-behavior-of-touched/3006268> |

Where this document says **Decision**, the sources do not fix the behaviour,
or fix it only as unspecified/implementation-defined. The decision is the
canonical rustblox behaviour; the alternative, if any, is recorded in section 5.

## 3. Behaviour

### 3.1 Conventions

- **Worldstep**: one advance of an awake solver island by its timestep. The
  fixed base timestep is `1/240 s`; adaptive islands use `2/240` or `4/240`.
  The frame schedule is owned by `frame-pipeline.md`.
- **Units**: studs for length, seconds for time, RMU for mass. `Motor` angles
  and angular velocities use radians and radians per second; constraint
  angle properties use degrees (3.9.1). One stud is 0.28 m and one RMU is
  21.952 kg under the documented default convention; a density of `1`
  RMU/stud³ equals 1 g/cm³ [S17]. Force is RMU·stud/s² (Rowtons); torque is
  RMU·stud²/s² [S17].
- **World frame**: `+Y` is up, `+X` is right, `+Z` is back and `-Z` is front,
  matching the face directions used by `NormalId` and the `FrontSurface`
  documentation [S1][S6]. The world frame is right-handed.
- **Part frame**: a part's local frame is the frame of its `CFrame`. Local
  shape coordinates are measured from the part's origin. `CFrame` maps local
  points to world points and is orthonormal; `CFrame` assignment
  orthonormalizes the rotation as specified by `math-cframe.md`.
- **Physical size**: `Size` is a `Vector3` in studs. Each component is
  clamped to `[0.001, 2048]` when assigned. For simulation, each component is
  additionally raised to at least `0.05`; this raised vector is the part's
  **physical size** `E` and is the value used by collision, mass, inertia,
  queries and `ExtentsSize` [S1]. A part is never exactly flat or zero-volume
  for physics.
- **Determinism**: for a fixed scene and a fixed sequence of script
  operations, every query, mass, sleep transition and event order described
  here is deterministic on a given platform. Where the original engine leaves
  an order unspecified, this spec chooses the lowest `Ref` (creation order)
  first. Tests assert the chosen order only where this spec says so.

### 3.2 BasePart physical state

The following properties are the physics-visible state of a `BasePart`.
Unlisted visual properties (`Color`, `Transparency`, `Reflectance`,
`CastShadow`, surfaces, `Locked`) do not affect physics.

| Property | Type | Default | Effect |
|:---------|:-----|:--------|:-------|
| `Anchored` | `bool` | `false` | The part's assembly is immovable, has infinite mass, ignores gravity and is never simulated. An anchored part is always its assembly's root [S1][S11]. |
| `CanCollide` | `bool` | `true` | Allows this part to generate physical contacts. Both parts in a pair must have `CanCollide` true for a collision response. It does not gate queries or touch events [S1][S10]. |
| `CanQuery` | `bool` | `true` | Allows this part to be returned by spatial queries. `CanQuery = false` removes it from raycasts, shape casts and overlap queries unless a query requests `BruteForceAllSlow` or uses `RespectCanCollide` and the part has `CanCollide = true` [S1][S7][S8]. |
| `CanTouch` | `bool` | `true` | Allows this part to generate `Touched`/`TouchEnded`. Both parts in a pair must have `CanTouch` true. Connecting to `Touched`/`TouchEnded` while it is false raises an error; setting it false disconnects existing touch handlers and removes the part's touch transmitter [S1]. |
| `Massless` | `bool` | `false` | The part contributes no mass or inertia to its assembly unless it is the assembly root. `Mass` itself is unchanged [S1][S11]. |
| `CustomPhysicalProperties` | `PhysicalProperties?` | unset | Per-part density, friction, elasticity and both weights. Unset means the material default is used. Values are clamped on assignment [S4]. |
| `Material` | `Material` | `Plastic` | Selects the visual appearance and, when there are no custom properties, the default physical properties [S3]. |
| `CollisionGroup` | `string` | `"Default"` | The collision-group name. An unregistered name behaves like `"Default"` for collisions and queries (Decision; see 3.7). |
| `RootPriority` | `int` | `0` | Root-selection priority in `[-127, 127]`; higher wins after the anchored and massless rules [S1][S11]. |
| `Size` | `Vector3` | class default | Dimensions; see 3.1 for the physical clamping [S1]. |
| `Shape` | `PartType` | `Block` | Primitive geometry for `Part`; `WedgePart` and `CornerWedgePart` have a fixed shape. The enum is `Ball = 0`, `Block = 1`, `Cylinder = 2`, `Wedge = 3`, `CornerWedge = 4`, plus the hidden value `Capsule = 5` present in the dump [S2][T1]. |
| `CFrame` | `CFrame` | identity | Position and orientation; see 3.5 for assembly movement [S1]. |
| `AssemblyLinearVelocity` | `Vector3` | `(0,0,0)` | Linear velocity of the assembly's centre of mass; writing sets the velocity of the whole assembly [S1]. |
| `AssemblyAngularVelocity` | `Vector3` | `(0,0,0)` | Angular velocity of the assembly; writing sets it for the whole assembly [S1]. |
| `Mass` | `float` | derived | Read-only, density × volume for this part alone; equal to `GetMass()` [S1]. |
| `CenterOfMass` | `Vector3` | derived | Read-only local centre of mass [S1]. |
| `AssemblyMass` | `float` | derived | Read-only sum over the assembly; `+inf` when the assembly is anchored [S1]. |
| `AssemblyCenterOfMass` | `Vector3` | derived | Read-only world centre of mass [S1]. |
| `AssemblyRootPart` | `BasePart` | derived | Read-only root part [S1]. |
| `ExtentsSize` | `Vector3` | derived | Physical size `E`; **rustblox choice:** a `TriangleMeshPart` also reports `E` even when its collision body is smaller (3.4.3.1) [S1]. |
| `ExtentsCFrame` | `CFrame` | derived | Physical centre frame; for the primitive shapes of this spec it equals `CFrame` [S1]. |
| `EnableFluidForces` | `bool` | `false` | Participation in the experimental aerodynamic solver; out of scope. |

The deprecated properties `Elasticity`, `Friction` and `SpecificGravity` have
no physical effect; `CustomPhysicalProperties` replaces the first two and the
material density replaces the third. `Velocity` and `RotVelocity` are
deprecated hidden aliases of the two assembly velocities in the dump; new
code uses the assembly properties. `FrictionWeight` and `ElasticityWeight`
are fields of `PhysicalProperties`, not `BasePart` properties [S1][T1].

Changing any of the following wakes the assembly and rebuilds derived values:
`Anchored`, `CanCollide`, `CanTouch`, `Massless`, `CustomPhysicalProperties`,
`Material`, `Size`, `Shape`, `RootPriority`, and adding or removing a part or
a joint [S15].

#### 3.2.1 Physical-property resolution

The values actually used by the solver are resolved from the highest-priority
source that exists [S3]:

1. `CustomPhysicalProperties` on the part;
2. custom physical properties on the part's `MaterialVariant` (out of scope
   for this revision);
3. custom physical properties on the material override for the part's
   `Material` (out of scope);
4. the material's defaults from the table in 3.3.

The resolved density, friction, elasticity and weights are clamped to
`density ∈ [0.0001, 100]`, `friction ∈ [0, 2]`,
`elasticity ∈ [0, 1]`, `frictionWeight ∈ [0, 100]`,
`elasticityWeight ∈ [0, 100]` [S4][S17]. Clamping happens on assignment to
`CustomPhysicalProperties`; a `PhysicalProperties` value read back is the
clamped value. `CurrentPhysicalProperties` reads the resolved value and is
read-only [S1].

### 3.3 Material defaults and pairwise blending

Every material in `Enum.Material` has a default row. The table below is
re-expressed from the Creator Documentation's *Default physical properties*
table [S3]; the columns are ordered by use, not by the source layout. Density
is RMU/stud³ (numerically equal to g/cm³ under [S17]). Values are exact
decimals as published.

| Material | Density | Friction | FrictionWeight | Elasticity | ElasticityWeight |
|:---------|--------:|---------:|---------------:|-----------:|-----------------:|
| Asphalt | 2.36 | 0.8 | 0.3 | 0.2 | 1 |
| Basalt | 2.691 | 0.7 | 0.3 | 0.15 | 1 |
| Brick | 1.922 | 0.8 | 0.3 | 0.15 | 1 |
| Cardboard | 0.7 | 0.5 | 1 | 0.05 | 2 |
| Carpet | 1.1 | 0.4 | 1 | 0.25 | 2 |
| CeramicTiles | 2.4 | 0.51 | 1 | 0.2 | 1 |
| ClayRoofTiles | 2 | 0.51 | 1 | 0.2 | 1 |
| Cobblestone | 2.691 | 0.5 | 1 | 0.17 | 1 |
| Concrete | 2.403 | 0.7 | 0.3 | 0.2 | 1 |
| CorrodedMetal | 7.85 | 0.7 | 1 | 0.2 | 1 |
| CrackedLava | 2.691 | 0.65 | 1 | 0.15 | 1 |
| DiamondPlate | 7.85 | 0.35 | 1 | 0.25 | 1 |
| Fabric | 0.7 | 0.35 | 1 | 0.05 | 1 |
| Foil | 2.7 | 0.4 | 1 | 0.25 | 1 |
| ForceField | 2.403 | 0.25 | 1 | 0.2 | 1 |
| Glacier | 0.919 | 0.05 | 2 | 0.15 | 1 |
| Glass | 2.403 | 0.25 | 1 | 0.2 | 1 |
| Granite | 2.691 | 0.4 | 1 | 0.2 | 1 |
| Grass | 0.9 | 0.4 | 1 | 0.1 | 1.5 |
| Ground | 0.9 | 0.45 | 1 | 0.1 | 1 |
| Ice | 0.919 | 0.02 | 3 | 0.15 | 1 |
| LeafyGrass | 0.9 | 0.4 | 2 | 0.1 | 2 |
| Leather | 0.86 | 0.35 | 1 | 0.25 | 1 |
| Limestone | 2.691 | 0.5 | 1 | 0.15 | 1 |
| Marble | 2.563 | 0.2 | 1 | 0.17 | 1 |
| Metal | 7.85 | 0.4 | 1 | 0.25 | 1 |
| Mud | 0.9 | 0.3 | 3 | 0.07 | 4 |
| Neon | 0.7 | 0.3 | 1 | 0.2 | 1 |
| Pavement | 2.691 | 0.5 | 0.3 | 0.17 | 1 |
| Pebble | 2.403 | 0.4 | 1 | 0.17 | 1.5 |
| Plaster | 0.75 | 0.6 | 0.3 | 0.2 | 1 |
| Plastic | 0.7 | 0.3 | 1 | 0.5 | 1 |
| Rock | 2.691 | 0.5 | 1 | 0.17 | 1 |
| RoofShingles | 2.36 | 0.8 | 0.3 | 0.2 | 1 |
| Rubber | 1.3 | 1.5 | 3 | 0.95 | 2 |
| Salt | 2.165 | 0.5 | 1 | 0.05 | 1 |
| Sand | 1.602 | 0.5 | 5 | 0.05 | 2.5 |
| Sandstone | 2.691 | 0.5 | 5 | 0.15 | 1 |
| Slate | 2.691 | 0.4 | 1 | 0.2 | 1 |
| SmoothPlastic | 0.7 | 0.2 | 1 | 0.5 | 1 |
| Snow | 0.9 | 0.3 | 3 | 0.03 | 4 |
| Wood | 0.35 | 0.48 | 1 | 0.2 | 1 |
| WoodPlanks | 0.35 | 0.48 | 1 | 0.2 | 1 |
| Water† | 1.0 | 0.0 | 1 | 0.0 | 1 |
| Air† | 0.001225 | 0.0 | 1 | 0.0 | 1 |

† The Creator Documentation's solid-material table has no row for `Water`
or `Air`, and neither is a normal structural material. Decision: the rows
above are canonical for a `BasePart` given those materials, using water's
real density and standard sea-level air density. See open question 1.

`Material` also governs appearance, but no visual property feeds back into
physics. `MaterialVariant` and material overrides are not modelled in this
revision; if they exist, the precedence in 3.2.1 applies.

**Pair blending.** When two parts A and B touch, the effective friction and
elasticity are the weight-share averages below [S4]:

```
friction     = (fA·wA + fB·wB) / (wA + wB)
elasticity   = (eA·vA + eB·vB) / (vA + vB)
```

Here `w` is `FrictionWeight` and `v` is `ElasticityWeight`. If the two
weights sum to zero, the result is `0` (Decision; see open question 2). The blended
elasticity is the coefficient of restitution for the contact: `0` is
perfectly inelastic, `1` retains the normal component of relative velocity.
The blended friction is the Coulomb limit on tangential impulse. Both parts
must have `CanCollide` true for the pair to produce a collision response.

### 3.4 Shape geometry, volume and mass

Let `E = (X, Y, Z)` be the physical size from 3.1. All shapes are solid,
homogeneous bodies with the resolved density; the 2022 change replaced the
old hollow-body model, so mass and inertia use the solid primitives below
[C1]. `Ball` and `Cylinder` use the minimum cross-section as their diameter,
matching the rendered shapes [C2][C3].

| Shape | Local solid | Volume `V` | Local centre of mass |
|:------|:------------|:------------|:---------------------|
| `Block` | `abs(x) ≤ X/2`, `abs(y) ≤ Y/2`, `abs(z) ≤ Z/2` | `X·Y·Z` | `(0, 0, 0)` |
| `Ball` | sphere centred at the origin, diameter `d = min(X,Y,Z)`, radius `r = d/2` | `4/3·π·r³` | `(0, 0, 0)` |
| `Cylinder` | axis `X`, radius `r = min(Y,Z)/2`: `y² + z² ≤ r²`, `abs(x) ≤ X/2` | `π·r²·X` | `(0, 0, 0)` |
| `Wedge` | prism `abs(x) ≤ X/2`, `-Y/2 ≤ y ≤ Y·z/Z`, `abs(z) ≤ Z/2` (tall face at `+Z`, slope down to `-Z`) | `X·Y·Z / 2` | `(0, -Y/6, +Z/6)` |
| `CornerWedge` | pyramid with base `y = -Y/2`, `abs(x) ≤ X/2`, `abs(z) ≤ Z/2`, apex at `(+X/2, +Y/2, +Z/2)`: `-Y/2 ≤ y ≤ min(Y·x/X, Y·z/Z)` | `X·Y·Z / 3` | `(X/8, -Y/4, Z/8)` |
| `Capsule` (reserved) | axis `X`, nominal radius `r = min(Y,Z)/2`, effective radius `r_e = min(r, X/2)`, total length `X`; if `X < 2r` it degenerates to a ball of radius `X/2` | `π·r_e²·max(X-2r_e, 0) + 4/3·π·r_e³` | `(0, 0, 0)` |

Notes and decisions:

- The wedge orientation is not stated by the official Part page. Decision:
  the flat back face is at `+Z` and the slope descends toward `-Z`, matching
  the common Studio ramp orientation. The volume is orientation-independent
  [C1]; see open question 4.
- The corner-wedge local solid is not public. Decision: it is the rectangular
  pyramid above. It has the published volume of one third of the bounding box
  and two perpendicular sloped faces [C1]. A different apex corner would
  rotate the shape without changing its mass; see open question 4.
- `WedgePart` and `CornerWedgePart` behave as `Part` with the corresponding
  fixed shape even though they do not expose `Shape` [S2].
- `Capsule` is present in the `PartType` dump but not in the five-shape list
  on the public page. Decision: the formula above, with the stated
  degeneration. See open question 10.
- `MeshPart` and `PartOperation` are not primitive shapes. Their volume,
  centre of mass, inertia and collision body come from the mesh and the
  fidelity rules of 3.4.3. Terrain is not a part shape at all; see
  `docs/spec/terrain.md`.

#### 3.4.1 Mass

For part `p`:

```
mass(p) = resolved_density(p) · volume(p)
```

`Mass` and `GetMass()` return this value, in RMU, as a 32-bit float. It is
independent of `Massless`, `Anchored` and the assembly. `Mass` is read-only;
assigning it is an error [S1].

#### 3.4.2 Inertia

The solver uses the inertia tensor of the same solid body, uniform density,
with the centre of mass at the local point above and the principal axes of the
bounding box. Public formulas used by this spec:

| Shape | Principal moments |
|:------|:------------------|
| `Block` | `Ixx = m(Y²+Z²)/12`, `Iyy = m(X²+Z²)/12`, `Izz = m(X²+Y²)/12` |
| `Ball` | `Ixx = Iyy = Izz = 2/5·m·r²` |
| `Cylinder` | `Ixx = 1/2·m·r²`, `Iyy = Izz = 1/12·m·(3r² + X²)` |

The wedge and corner-wedge moments are obtained by integrating the solids in
the shape table. Their exact published values are not used as a compatibility
requirement; tests pin their mass and centre of mass, not inertia (open
question 23). Off-diagonal terms are zero in the local frame; an assembly
combines the rotated tensors with the parallel-axis theorem and inverts the
sum for `ApplyImpulseAtPosition` and `ApplyAngularImpulse`.

#### 3.4.3 MeshPart and PartOperation collision geometry

`MeshPart` and `PartOperation` are `TriangleMeshPart`s. Their physical body is
built from the visual mesh and the `CollisionFidelity` property rather than
from a primitive solid [S22][S23][S25]. `CollisionFidelity` has five values;
`Default` is `0` and is the serialized default [S22][T1].

| Value | Name | Collision body |
|:-----:|:-----|:---------------|
| 0 | `Default` | An approximate convex decomposition that supports concavity, with at most 8 pieces (3.4.3.2) |
| 1 | `Hull` | The single convex hull of the mesh vertices |
| 2 | `Box` | The oriented box of the physical `Size`, identical to a `Block` of that size |
| 3 | `PreciseConvexDecomposition` | A finer convex decomposition with at most 32 pieces; raycasts use the exact triangles |
| 4 | `Tunable` | **rustblox choice:** treated as `PreciseConvexDecomposition` with its default precision; `CollisionPrecision` is plugin-write only [S23] and is not modelled |

The fidelity order from the least to the most expensive body is `Box`,
`Hull`, `Default`, `PreciseConvexDecomposition` [S25].

**Mesh source and scale.** A `MeshPart` uses the mesh resolved from
`MeshContent`/`MeshId` with the alias precedence and normalisation of
`docs/spec/assets.md` §7.1–§7.2. Its unit positions in `[-0.5, 0.5]³` are
scaled component-wise by the part's physical size `E` from 3.1, so the
collision body is centred on the part origin and lies inside the `Size` box.
Triangle indices are used as decoded. A mesh that is empty, missing,
malformed, the wrong kind or could not be decoded falls back to `Box`. This
matches the renderer's block fallback in `docs/spec/rendering.md` §3.6.1.

`PartOperation` (and `UnionOperation`, `IntersectOperation` and
`SubtractOperation`) keep their solid-model body in the original. This project
does not import CSG geometry, so **rustblox choice:** a `PartOperation` is
treated as a mesh part when it carries a non-empty `MeshContent`/`MeshId`, and
otherwise as `Box`. The fidelity property is read the same way for both
classes.

**Size changes.** The unit mesh is rescaled and the collision body is rebuilt
at the new physical size. Rebuilding at scale `E` is equivalent to scaling the
unit-space body by `E`, so volumes scale by `Ex·Ey·Ez` and inertia follows
the mass. **rustblox choice:** because the property mirror reads serialized
values, assigning `CollisionFidelity` at runtime also rebuilds the body at the
next reconciliation, although the original forbids runtime mesh changes
[S23].

##### 3.4.3.1 Mass properties

Mass, centre of mass and inertia use the same resolved density, `Massless`
rule and assembly combination as the primitive shapes (3.3, 3.4.1, 3.4.2,
3.5). The part's volume is the volume of its collision body:

- `Box`: `V = Ex·Ey·Ez`; the centre of mass is the origin and the inertia is
  the `Block` tensor of 3.4.2.
- `Hull`: the volume, centroid and inertia tensor of the convex hull, with
  the origin as the tetrahedralisation apex. The hull is a solid body, so the
  mass is `density × V`.
- `Default`: the sum of the piece volumes. The centre of mass and inertia are
  the mass-weighted combination of the pieces with the parallel-axis theorem.
  **rustblox choice:** overlapping pieces are counted independently, so a
  body may slightly overestimate the volume of the visual mesh.
- `PreciseConvexDecomposition` / `Tunable`: the signed tetrahedron integral of
  the exact triangle mesh when that integral is finite and at least `1e-4` of
  the bounding-box volume; otherwise the piece sum above. The signed integral
  treats counter-clockwise outside winding as positive and a negative total
  as reversed geometry, whose absolute volume is used.

`CenterOfMass` is the collision body's centroid in the part frame.
`ExtentsSize` reports the physical `Size` in this revision even when the
collision body is smaller (**rustblox choice**), and `ExtentsCFrame` remains
the part `CFrame`.

##### 3.4.3.2 Convex hull and decomposition

`rustblox choice:` the hull is computed by the crate's own incremental
convex-hull builder over the scaled mesh vertices:

- Duplicate vertices (within `1e-6` of the mesh's longest extent) and
  non-finite vertices are ignored. When more than 2,048 distinct vertices
  remain, the builder keeps the six axis extremes plus an evenly spaced
  deterministic subset, so the result depends only on the mesh data.
- Fewer than four non-coplanar vertices produce no hull; the fidelity then
  falls back to `Box`.
- Faces are triangles wound counter-clockwise when seen from outside. Volume,
  centroid and inertia are the signed tetrahedron sums over those faces; the
  face normals are the outward normals used by rays and contacts.

`Default` and `PreciseConvexDecomposition` decompose the triangle mesh
recursively:

1. A triangle set whose every triangle plane supports all of the set's
   vertices within a tolerance is convex and becomes one hull.
2. Otherwise the set is split at the median of the triangle centroids along
   the longest centroid extent. The recursion stops at the piece or depth
   limit; the remaining set becomes one hull.
3. Degenerate pieces (no hull) are dropped. If no piece remains, the fidelity
   falls back to `Box`.

| Fidelity | Maximum pieces | Maximum split depth | Plane tolerance |
|:---------|:---------------|:--------------------|:----------------|
| `Default` | 8 | 2 | `0.05 × piece extent` |
| `PreciseConvexDecomposition`, `Tunable` | 32 | 4 | `0.01 × piece extent` |

The order of the pieces is deterministic but not observable. The decomposition
is an approximation, not the original's HACD variant; only the properties
above are compatibility requirements.

##### 3.4.3.3 Contacts, casts and queries

Every convex piece of a collision body is a collision solid in its own right.
A pair of `TriangleMeshPart`s is tested piece-by-piece:

- **Contacts.** A penetrating convex pair that includes a hull uses a
  GJK/EPA query: GJK finds the intersection simplex and EPA expands it for the
  least-penetration normal and depth. Pieces that are merely touching or
  separated use the separating-axis set. The manifold with the greatest
  penetration is reported; other piece manifolds whose normals are within
  `0.05` radians contribute their contact points, up to the four-point
  manifold limit. This keeps a flat bottom that was split into several pieces
  stable. A piece pair that is farther apart than the contact tolerance
  produces no contact.
- **Raycasts.** A ray hits the nearest piece surface. For
  `PreciseConvexDecomposition` and `Tunable`, triangle tests against the exact
  scaled mesh replace the hull faces, so holes and cavities are visible to
  rays. The outward face normal is reported; a triangle whose winding faces
  away from the ray reports the negated normal so the result always opposes
  the ray. A ray that starts inside any solid piece has no hit, following the
  initial-overlap rule of 3.11.2.
- **Shape casts and overlap queries.** `Blockcast`, `Spherecast`,
  `Shapecast`, `GetPartsInPart`, `GetPartBoundsInBox` and
  `GetPartBoundsInRadius` use the collision body in place of the primitive:
  casts against every piece and keep the nearest first contact, and exact
  overlaps are the minimum convex separation over the piece pairs. Bounds
  queries still use the oriented `Size` box of 3.11.4.
- **Touch.** `Touched`/`TouchEnded` follow 3.8 unchanged; a `TriangleMeshPart`
  touches when any piece pair produces a manifold.

The broadphase box of a `TriangleMeshPart` is the union of the world boxes of
its pieces, which is at most the `Size` box.

`CollisionFidelity` does not change `CanCollide`, `CanQuery`, `CanTouch`,
`Massless`, the collision group or the material's friction and elasticity.
It only changes the shape, mass and geometry-dependent query results.

##### 3.4.3.4 `RenderFidelity`

`RenderFidelity` selects the rendering detail level and has **no effect** on
collision geometry, mass or any query [S23][S24]. Its observable behaviour is
owned by `docs/spec/rendering.md` §3.6.1; for completeness:

| Value | Name | Rendering behaviour |
|:-----:|:-----|:--------------------|
| 0 | `Automatic` | Distance from the camera to the bounding-box centre: below 250 studs the highest available detail, 250–500 the medium detail, 500 or more the lowest |
| 1 | `Precise` | Always the highest available detail |
| 2 | `Performance` | Always the lowest available detail |

**rustblox choice:** the mesh pipeline of this project has one geometry detail
level, so all three values currently draw the same geometry.
`PartOperation.RenderFidelity` does not accept `Performance` [S23]; this
implementation accepts the value but draws the highest detail for it.

### 3.5 Assemblies, rigid joints and root parts

#### 3.5.1 Definition

An **assembly** is one connected component of parts under **active rigid
joints**. It is the rigid body of the solver: it has one mass, one centre of
mass, one linear velocity and one angular velocity [S11]. Parts in the same
assembly never collide with each other and never generate touch events for
each other.

The rigid joints are:

| Class | Links | Rigid constraint |
|:------|:------|:-----------------|
| `Weld` | `Part0`/`Part1`, `C0`/`C1` | `Part1.CFrame = Part0.CFrame · C0 · C1⁻¹` |
| `WeldConstraint` | `Part0`/`Part1` | preserves the relative CFrame recorded when both links are set |
| `Motor` | `Part0`/`Part1`, `C0`/`C1` | rigid link with `CurrentAngle` about the joint `X` axis |
| `Motor6D` | `Part0`/`Part1`, `C0`/`C1`, `Transform` | `Part1.CFrame = Part0.CFrame · C0 · Transform · C1⁻¹` [C5][S14] |
| `RigidConstraint` | `Attachment0`/`Attachment1` | zero relative offset: `Attachment1.WorldCFrame = Attachment0.WorldCFrame` |
| `Snap`, `Glue` | `Part0`/`Part1`, `C0`/`C1` | legacy surface joints; treated as a `Weld` for assembly purposes (compatibility only) |

A `Motor6D`'s `Transform` is applied as a batch after `PreSimulation` and
immediately before the physics steps; a script write is not applied
mid-worldstep [S14]. `Motor.CurrentAngle`, `DesiredAngle` and `MaxVelocity`
use radians and radians per 1/60 s respectively [S14]; the canonical worldstep
conversion is `Δangle = MaxVelocity · dt · 60`, limited so the motor does not
overshoot `DesiredAngle` (Decision; see open question 17).

Every `Attachment` used by a constraint belongs to a `BasePart` (or a `Bone`
of a part) and is transformed by that part's `CFrame`. `Attachment.Axis` and
`Attachment.SecondaryAxis` are unit vectors in the attachment frame;
`WorldAxis`, `WorldSecondaryAxis` and `WorldCFrame` are derived reads.
`Bone` is an `Attachment` whose animated transform is supplied by the
animation system; constraints accept it in the same way as an attachment
[S18].

#### 3.5.2 Joint activation

A rigid joint is **active** only when all of the following hold:

1. the joint is in the `Workspace` or `JointsService`, and both parts are in
   the same `WorldRoot` [S12];
2. the joint's `Enabled` property is true (where the class has one);
3. both link properties are set to distinct parts/attachments in the same
   world;
4. activating it would not create a cycle in the rigid graph. Joints are
   considered in ascending `Ref` order; a joint whose endpoints are already
   in the same assembly is inactive [S12];
5. activating it would not put two anchored parts in the same assembly. The
   same ascending-`Ref` pass deactivates any joint whose two components each
   contain an anchored part. This is the documented split that occurs when a
   second part in an assembly is anchored [S11].

`JointInstance.Active` and `WeldConstraint.Active` read whether the joint is
currently contributing to an assembly. They are read-only. A joint made
inactive by a conflict can become active later when the conflicting joint is
removed, disabled or reparented [S12].

A rigid joint between two parts in different `WorldRoot`s is inactive. A
constraint whose attachments are invalid, nil, on the same assembly, or on
different worlds is also inactive; it may become active when the links change.

#### 3.5.3 Root part

The assembly root is chosen by the following total order, highest priority
first [S1][S11]:

1. an anchored part (an assembly has at most one; see 3.5.2);
2. a part with `Massless = false` before a part with `Massless = true`;
3. a higher `RootPriority`;
4. a higher **root score** = largest face area of the physical bounding box
   (`max(X·Y, Y·Z, X·Z)`) multiplied by a class/name factor;
5. lower `Ref` (older instance).

Decision: the root-score factors are `2.0` for `Seat`/`VehicleSeat`, `1.5`
for a part named exactly `HumanoidRootPart`, `1.25` for a part named exactly
`Torso`, and `1.0` otherwise. The public page states that seats and those two
names receive multipliers but does not publish the values [S11]; see open
question 3. If every candidate is massless, the massless rule is skipped and
the root still contributes its mass normally.

Changing the root or the set of parts in an assembly updates
`AssemblyRootPart`, `AssemblyMass` and `AssemblyCenterOfMass` for every part
in it.

#### 3.5.4 Assembly mass and centre of mass

Let `A` be the assembly's parts, `r` its root, and `m(p)` the part mass from
3.4.1. Define the contribution of `p` as:

```
m'(p) = 0                    if p ≠ r and p.Massless
m'(p) = m(p)                 otherwise
```

Then:

```
AssemblyMass          = Σ m'(p)
AssemblyCenterOfMass  = Σ m'(p)·worldCOM(p) / AssemblyMass
```

If the assembly contains an anchored part, `AssemblyMass` is positive
infinity and `AssemblyCenterOfMass` is the world centre of mass of the
anchored part; the assembly is immovable and its velocities are zero [S1].
The root always contributes its own mass, and density and volume are both
strictly positive after clamping, so the denominator is always positive.

`BasePart.Mass` remains the part's own mass; only `AssemblyMass` applies the
massless rule. The assembly inertia is the sum of the parts' rotated inertia
tensors, with massless non-root parts omitted, about the assembly centre of
mass.

#### 3.5.5 Assembly motion

- Writing `CFrame` on a part moves the whole assembly rigidly by
  `delta = newCFrame · oldCFrame⁻¹`: every part's CFrame is replaced by
  `delta · CFrame`, so the addressed part lands exactly on the requested
  transform and every relative offset is preserved. Velocities are unchanged.
  The assembly wakes.
- Writing `Position` (the hidden property) sets the part's CFrame to the same
  rotation with the new position but moves **only that part**. Each active
  rigid joint incident to it records a new relative offset, so the rest of the
  assembly stays where it was. This is the documented `WeldConstraint`
  behaviour [S13]. The assembly wakes.
- Writing `AssemblyLinearVelocity` or `AssemblyAngularVelocity` sets the same
  vector on every part of the assembly and wakes it [S1].
- `ApplyImpulse(i)` adds `i / AssemblyMass` to the assembly's linear velocity
  with no angular change (it is applied at the centre of mass).
- `ApplyImpulseAtPosition(i, p)` adds `i / AssemblyMass` to linear velocity
  and `I⁻¹ · ((p - COM) × i)` to angular velocity.
- `ApplyAngularImpulse(i)` adds `I⁻¹ · i` to angular velocity.
- `GetVelocityAtPosition(p)` returns `v + ω × (p - COM)`.
- Impulses on an anchored assembly are no-ops. A zero impulse is a no-op and
  does not wake the assembly; a non-zero impulse wakes it [S15].
- Merging two assemblies with a new rigid joint preserves each part's world
  pose. Decision: the merged motion conserves linear and angular momentum;
  the canonical approximation is the mass-weighted mean linear velocity plus
  the inertia-weighted mean angular velocity about the new centre of mass.
  Splitting an assembly gives every part its current world pose and its
  assembly's velocity (see open question 14).

`GetConnectedParts(recursive)` returns the parts rigidly connected to this
part; with `recursive = false` only the directly jointed neighbours, with
`true` the whole connected component. `GetJoints()` returns the active
joints/constraints touching the part [S1][T1]. `CanCollideWith(other)` answers
whether the pair can produce a collision response under 3.7 and is not
affected by whether they currently touch.

### 3.6 Workspace, gravity and the fall plane

`Workspace` is a `WorldRoot`. A `WorldModel` is a separate `WorldRoot` with
its own collision-group registry and simulation. This revision specifies
`Workspace`; `WorldModel` gravity, stepping and ownership are out of scope,
except that the query and collision-group rules below apply per world.

| Property | Type | Default | Behaviour |
|:---------|:-----|:--------|:----------|
| `Gravity` | `float` | `196.2` | Acceleration in studs/s² along `-Y` for unanchored assemblies [S5][S17]. |
| `AirDensity` | `float` | `0.001225` | Ground-level air density in RMU/stud³; decays with altitude, fixed below `Y = 0`. Used only by the experimental fluid solver [S5]. Decision: exact sea-level value; the units page rounds it to 0.00129 [S17]. |
| `GlobalWind` | `Vector3` | `(0,0,0)` | World wind for the fluid solver; no effect on rigid-body contacts [S5]. |
| `FallenPartsDestroyHeight` | `float` | `-500` [C4] | Fall-plane height; clamped to `[-50000, 50000]`. Settable only by plugins, the command bar or Studio [S5]. |
| `FallHeightEnabled` | `bool` | `true` | Enables/disables the fall plane [S5]. |
| `PhysicsSteppingMethod` | `PhysicsSteppingMethod` | `Default` (resolves `Adaptive`) | Selects the solver schedule from `frame-pipeline.md`; not scriptable [S5][S16]. |
| `TouchesUseCollisionGroups` | `bool` | `false` | When true, touch events respect non-colliding collision groups [S5][S10]. |

`Workspace.Gravity` acts once per worldstep on every awake, unanchored
assembly: the applied force is `M · (0, -Gravity, 0)` at the centre of mass,
so the acceleration is gravity itself, independent of mass. The default
`196.2` is 54.936 m/s², deliberately about 5.6 times real gravity; the
"realistic" value is 35 studs/s² [S17]. `Gravity = 0` is allowed, and a
negative value accelerates toward `+Y` (Decision). Non-finite gravity is an
error.

For an assembly starting at rest with constant gravity, the velocity after
`n` worldsteps of `dt` is `(0, -Gravity · n · dt, 0)` to within float error;
the vertical displacement depends on the integrator and is not pinned by this
spec. Anchored assemblies ignore gravity. Air drag is not applied unless the
experimental fluid solver is enabled.

`GravityDirection`, `Wind`, `WindDirection`, `PhysicsStepTime`,
`SimulationRate` and `AutoSimulate` exist in the dump but are hidden,
unscriptable or `RobloxSecurity` [T1]; they are not part of this contract.

#### 3.6.1 Fall plane

After each worldstep, if `FallHeightEnabled` is true, a `BasePart` in the
world whose world position `Y` is strictly below
`FallenPartsDestroyHeight` is removed by setting its `Parent` to `nil` (not
by calling `Destroy`). If the removed part was the last `BasePart`
descendant of a `Model` ancestor, that `Model` is also removed; this is
applied to every such model ancestor [S5]. The removal does not run the
part's `Destroying` handlers; it produces the ordinary parenting change
signals of `dom-instance.md` (Decision; see open question 20). Anchored parts are removed
too, because the plane is a height check.

The property clamp applies on read and write. A script write from ordinary
game code raises a security error; tests set it through the plugin/Studio
path or through the world builder.

`Workspace:GetNumAwakeParts()` returns the number of `BasePart`s that belong
to awake assemblies, not the number of assemblies [S5]. Anchored parts are
never counted. `Workspace:GetRealPhysicsFPS()` reports the measured solver
rate (nominally 240 while not throttled) and `Workspace:GetPhysicsThrottling()`
reports the percentage of real time physics is being throttled to
[S5]. Both are diagnostics; they do not change the model.

### 3.7 Collision filtering and collision groups

#### 3.7.1 Pair predicate

Two distinct `BasePart`s A and B produce a physical contact only when all of
the following hold:

1. both are in the same `WorldRoot`;
2. both have `CanCollide = true`;
3. they are in different assemblies (parts joined by an active rigid joint
   never collide);
4. there is no enabled `NoCollisionConstraint` linking exactly that pair;
5. their collision groups are collidable with each other;
6. their collision shapes intersect or are within the contact tolerance
   (Decision: `1e-4` studs).

A pair that fails the collision predicate passes through and produces no
contact response and no collision summary. Touch events use the separate
eligibility in 3.8: `CanCollide` does not gate them, and only the
`NoCollisionConstraint` and collision-group parts of the predicate do. A pair
that fails the predicate can still be reported by queries; queries use their
own rules in 3.11.

Collision shapes are the exact solids of 3.4 for `Block`, `Ball`, `Cylinder`,
`Wedge` and `CornerWedge`. The original engine uses approximations for
cylinder collisions [S2]; this spec chooses exact analytic cylinders for both
collision and queries (Decision; see open question 5). `MeshPart` and
`PartOperation` use the mesh collision body of 3.4.3 instead of a primitive.

#### 3.7.2 Collision groups

Collision groups are stored per `WorldRoot`. The registry always contains the
reserved group `"Default"`; every part starts in it. The maximum number of
groups is `32` [S6]; Decision: the count includes `"Default"`, leaving 31
custom groups.

| Operation | Preconditions and effect | Errors |
|:----------|:-------------------------|:-------|
| `GetMaxCollisionGroups()` | Returns `32` [S6]. | none |
| `RegisterCollisionGroup(name)` | Adds a group; it starts collidable with every existing group and with future groups. Names are case-sensitive. | Error for `"Default"`, an empty/NUL-containing name, a duplicate, or a full registry [S6]. Name rules and duplicate handling are Decisions (open question 29). |
| `UnregisterCollisionGroup(name)` | Removes the group. Parts keep their `CollisionGroup` string. Canonical behaviour of a now-unregistered name is `"Default"` (Decision). | `"Default"` or a client caller errors; an unknown name is a no-op [S6]. |
| `RenameCollisionGroup(from, to)` | Moves the group and its collision matrix to the new name. Parts keep their old `CollisionGroup` string, so they become unregistered. | Empty/invalid names or a client caller error; a missing `from` is a no-op [S6]. |
| `CollisionGroupSetCollidable(a, b, flag)` | Sets the symmetric pair state, including `a == b` for intra-group collisions. Default is `true`. | Error if either group is unregistered [S6]. |
| `CollisionGroupsAreCollidable(a, b)` | Returns the stored state; returns `true` if either group is unregistered [S6]. | none |
| `IsCollisionGroupRegistered(name)` | True for `"Default"` and every registered name [S6]. | none |

The public pages document a client-side error only for
`RenameCollisionGroup` and `UnregisterCollisionGroup`; the other mutators are
server-side in practice but the caller policy is not stated. Canonical: all
registry mutators are server-only (open question 29).

Decision: assigning an unregistered string to `BasePart.CollisionGroup` is
allowed, and that part behaves as if it were in `"Default"` until the name is
registered. A query's `CollisionGroup` is resolved the same way: an
unregistered query group filters nothing (open question 12). The
`CollisionGroups` hidden property, `CollisionGroupData` and the
`CollisionGroupCollidableChanged` event are internal dump members and are not
part of the script contract [T1].

`NoCollisionConstraint`:

| Member | Type | Behaviour |
|:-------|:-----|:----------|
| `Part0`, `Part1` | `BasePart` | The pair to filter. The constraint is active only when `Enabled` is true, both links are set, distinct and in the same world [S18]. |
| `Enabled` | `bool` | Disables the exception when false. |

An active `NoCollisionConstraint` suppresses collision response, collision
summaries and touch events for that exact pair only; both parts still collide
with the rest of the world. Decision: it also suppresses touch events because
the pair produces no contact; see open question 16. It has no effect on
spatial queries (3.11).

`Workspace.TouchesUseCollisionGroups` is the one place where collision groups
feed back into touch events; see 3.8. With the default `false`, group
collidability only removes physical contacts, not touches.

### 3.8 Touch events

`Touched(otherPart)` and `TouchEnded(otherPart)` are per-part signals. The
engine keeps a pair state for every unordered pair of distinct parts in the
same world.

#### 3.8.1 Pair states

- A pair is **in contact** after a worldstep when their exact collision shapes
  intersect or are within `1e-4` studs, both have `CanTouch = true`, at least
  one part is not `Anchored`, and (if `TouchesUseCollisionGroups` is true) the
  groups are collidable. `CanCollide` is not consulted for touch detection:
  touch events fire for non-collidable parts as long as the geometry comes
  together during simulation [S1][S10].
- A pair's **bounds overlap** when their world axis-aligned bounding boxes
  (`CFrame · E`) overlap or touch.
- Pair state changes are computed from worldstep results. Teleports and other
  property-driven CFrame/Position changes update the cached contact and bounds
  state **silently**: they never raise `Touched` or `TouchEnded`. A pair whose
  first overlap is produced by a teleport is recorded as already touching, so
  it does not raise a spurious event while it remains overlapped [S1][S10].
- When a pair enters contact and was not in contact at the previous
  observation, each part's `Touched` fires with the other part. Because
  contacts may be lost and regained while the bounds still overlap, a pair may
  fire `Touched` more than once; this matches the documented "multiple times
  in quick succession" warning [S1][C7].
- When a pair's bounds stop overlapping, each part's `TouchEnded` fires once
  with the other part if at least one `Touched` for the pair is outstanding,
  then the pair state is cleared. Losing exact contact while the bounds still
  overlap does **not** fire `TouchEnded`; the official wording says
  `TouchEnded` fires when the entire collision bounds exit the other bounds
  [S1][S10].
- A pair whose `CanTouch` becomes false, whose part is reparented out of the
  world, or whose part is destroyed is cleared silently; no `TouchEnded` is
  synthesized (Decision; see open question 15).
- Disconnecting all handlers does not change contact state. Reconnecting while
  the pair is already in contact does not replay `Touched`.
- Parts in the same assembly never fire touch events for each other, because
  they have no relative physical motion and no contact is generated (Decision).

#### 3.8.2 Eligibility and ordering

Touch pairs require both parts to have `CanTouch = true`. If a part's
`CanTouch` is set to false after handlers were connected, the engine
disconnects them and removes the touch transmitter [S1]; a new `Connect` on
such a part raises an error. If only one part of a pair has `CanTouch = true`,
neither part fires.

`Touched`/`TouchEnded` fire on both parts of the pair. Decision: for each pair,
the signal on the part with the lower `Ref` is dispatched first, then the
other; pairs are ordered by the worldstep in which the transition happened,
then by the lower `Ref` of the pair, then by the higher `Ref`. Handlers run
immediately in the physics event dispatch unless the `SignalBehavior` is
`Deferred`, in which case they are queued for the next resumption point
[S20]. Contact transitions are collected across the frame's worldsteps and
dispatched after the physics phase, before `PostSimulation`; `frame-pipeline.md`
owns the surrounding phase order (open question 17).

At least one part must be unanchored at the time of contact [S1]. Two anchored
parts moved into each other with `CFrame` produce no events (the move is a
teleport); two anchored parts can never approach each other by simulation.

If `Workspace.TouchesUseCollisionGroups` is true, a pair in non-colliding
groups does not enter the touch state, even when both `CanTouch` are true and
the shapes overlap [S5][S10]. If it is false, collision groups are ignored by
touch detection.

Network ownership is out of scope: touch events are local to the peer that
simulates the pair and are not replicated by this layer. A touch on a
server-owned assembly is observed on the server; a client-owned assembly's
touches are observed on that client (open question 18).

`BasePart:GetTouchingParts()` returns the currently touching parts that have
`CanCollide = true` and are not filtered by an active `NoCollisionConstraint`
[S1]; it is a snapshot query and does not use `TouchesUseCollisionGroups` or
`CanTouch`. It is the legacy counterpart of contact state, not of
`Touched`.

### 3.9 Constraints

#### 3.9.1 Common model

`Constraint` is the base class for movable and mover constraints. Its common
members are:

| Member | Type | Meaning |
|:-------|:-----|:--------|
| `Attachment0`, `Attachment1` | `Attachment` (a `Bone` is accepted) | The two frames the constraint acts between. |
| `Enabled` | `bool` | When false, the constraint exerts no force and is not part of the mechanism. |
| `Active` | `bool`, read-only | Whether the solver currently applies the constraint. Missing/invalid links, cross-world links, disabled constraints and constraints whose two attachments are on the same assembly are inactive. |
| `Visible` | `bool` | Debug visualization only. |
| `Color` | `BrickColor` | Debug visualization only. |
| `GetDebugAppliedForce(bodyId)`, `GetDebugAppliedTorque(bodyId)` | `Vector3` | The force and torque the solver applied to one linked assembly during the latest worldstep, in world space. `bodyId` `0` (the default) selects the assembly that owns `Attachment0`, `1` selects the assembly that owns `Attachment1`; any other value names no linked assembly and reads the zero vector. |

Constraint angles use degrees unless a class explicitly uses radians.
Angular-velocity properties use radians per second (Decision; the public
pages do not state units; see open question 17). Forces are Rowtons and
torques are Rowton-studs [S17]. A constraint whose attachment belongs to a
`Bone` uses the bone's animated world transform.

The solver applies active constraints in ascending `Ref` order. One
constraint may have several parameters; the observable requirement is that
the DOF it removes stays within the stated tolerance at the end of a
worldstep, and that a constraint with no reachable solution does not panic or
produce NaN.

#### 3.9.2 Actuators

`HingeConstraint`, `PrismaticConstraint`, `CylindricalConstraint` and
`Motor`-family joints share `ActuatorType`:

| Value | Behaviour |
|:------|:----------|
| `None` (0) | No motor or servo force. |
| `Motor` (1) | Drives toward the class's velocity property using the maximum force/torque and acceleration properties. |
| `Servo` (2) | Drives toward the class's target property using the speed/force/torque properties; the target is reached without overshoot within the solver tolerance. |

#### 3.9.3 Mechanical constraints

| Class | Allowed motion | Parameters (selection) | Intended behaviour |
|:------|:---------------|:-----------------------|:-------------------|
| `BallSocketConstraint` | Coincident attachment origins; 3 rotational DOF | `LimitsEnabled`, `UpperAngle` (tilt cone), `TwistLimitsEnabled`, `TwistLowerAngle`, `TwistUpperAngle`, `Restitution`, `MaxFrictionTorque`, `Radius` | Holds the two origins together and lets the parts rotate freely. With limits, tilt stays within `UpperAngle` of the common axis and twist within the twist range; `Restitution` is the bounce at a limit. `MaxFrictionTorque` damps relative rotation [S18]. |
| `HingeConstraint` | Coincident origins; rotation about the common `Attachment.Axis` (`X` of the frame) | `LimitsEnabled`, `LowerAngle`, `UpperAngle`, `Restitution`, `ActuatorType`, `AngularVelocity`, `MotorMaxTorque`, `MotorMaxAcceleration`, `TargetAngle`, `AngularSpeed`, `ServoMaxTorque`, `AngularResponsiveness`, `CurrentAngle` | Hinge with one rotational DOF. `CurrentAngle` reports the current hinge angle. Motor drives at up to `AngularVelocity`; servo moves to `TargetAngle`; limits clamp the angle [S18]. |
| `PrismaticConstraint` | Translation along the common `Attachment.Axis`; no relative rotation | `LimitsEnabled`, `LowerLimit`, `UpperLimit`, `Restitution`, `ActuatorType`, `Velocity`, `MotorMaxForce`, `MotorMaxAcceleration`, `TargetPosition`, `Speed`, `ServoMaxForce`, `LinearResponsiveness`, `CurrentPosition` | Rigid slider with one translational DOF. Motor drives toward `Velocity`; servo toward `TargetPosition`; limits clamp the travel [S18]. Prismatic inherits the `SlidingBallConstraint` fields [T1]. |
| `CylindricalConstraint` | Translation along `Attachment0.Axis` and rotation about an axis in the attachment's `X`/`Y` plane at `InclinationAngle` | Linear: `LimitsEnabled`, `LowerLimit`, `UpperLimit`, `Restitution`, `ActuatorType`, `Velocity`, `MotorMaxForce`, `MotorMaxAcceleration`, `TargetPosition`, `Speed`, `ServoMaxForce`, `LinearResponsiveness`. Angular: `AngularLimitsEnabled`, `LowerAngle`, `UpperAngle`, `AngularRestitution`, `AngularActuatorType`, `AngularVelocity`, `MotorMaxTorque`, `MotorMaxAngularAcceleration`, `TargetAngle`, `AngularSpeed`, `ServoMaxTorque`, `AngularResponsiveness`, `InclinationAngle` | A slider plus a revolute joint on the same mechanism; both actuators and both limit sets are independent [S18]. `CurrentPosition` and `CurrentAngle` report the two coordinates. |
| `SpringConstraint` | Soft distance constraint along the line between attachments; free rotation | `FreeLength`, `Stiffness`, `Damping`, `MaxForce`, `LimitsEnabled`, `MinLength`, `MaxLength`, `CurrentLength`, `Coils`, `Radius`, `Thickness` | Applies a spring force along the attachment line: if the current length is greater than `FreeLength` it pulls, if shorter it pushes. `Stiffness` is the spring constant and `Damping` opposes the rate of length change. Limits stop extension/compression without restitution. `MaxForce` caps the force [S18]. |
| `TorsionSpringConstraint` | Soft relative rotation that brings the two `SecondaryAxis` directions together | `Stiffness`, `Damping`, `MaxTorque`, `LimitsEnabled`, `MaxAngle`, `Restitution`, `CurrentAngle`, `Coils`, `Radius` | Applies a torque about the common axis to align the secondary axes, with damping and an optional angular limit [S18]. |
| `UniversalConstraint` | Keeps the two assemblies' axes perpendicular; two rotational DOF | `LimitsEnabled`, `MaxAngle`, `Restitution`, `Radius` | Prevents the secondary axes from ceasing to be perpendicular (a universal joint). `MaxAngle` limits tilt within a cone and `Restitution` controls the limit bounce [S18]. |
| `RopeConstraint` | Distance at most `Length`; free rotation and free approach | `Length`, `Restitution`, `WinchEnabled`, `WinchTarget`, `WinchSpeed`, `WinchResponsiveness`, `WinchForce`, `CurrentDistance`, `Thickness` | Acts as an inextensible rope only when taut: separation cannot exceed `Length`, while the attachments can move closer and rotate freely. The winch servo drives the distance toward `WinchTarget`; `WinchSpeed` is non-negative, and a negative assignment becomes zero rather than reversing the winch [S18]. |
| `RodConstraint` | Fixed distance `Length`; independent tilt cones | `Length`, `LimitsEnabled`, `LimitAngle0`, `LimitAngle1`, `CurrentDistance`, `Thickness` | Keeps the attachments at a fixed separation. With limits, each attachment's tilt is independently restricted to its cone [S18]. |
| `PlaneConstraint` | Removes relative translation along the plane normal; the parts stay free to translate in the plane and rotate | (no exclusive public properties; common `Attachment0`/`Attachment1`/`Enabled`) | Moves the two attachments onto a plane whose normal is `Attachment0`'s primary axis. The orientation of `Attachment1` does not define the plane [S18]. |
| `RigidConstraint` | Zero relative offset between two attachments or bones | `Enabled`, `Attachment0`, `Attachment1` | Behaves as a weld between the attachment frames; used for accessories and rigid attachment-to-attachment links [S18]. It forms one assembly when active. |

`BallSocketConstraint.MaxFrictionTorque`, `HingeConstraint.AngularResponsiveness`
and the `Use*` debug radii are optional refinements; a constraint without them
still satisfies its primary DOF.

#### 3.9.4 Weld and rigid-joint parameters

`JointInstance` supplies `Part0`, `Part1`, `C0`, `C1`, `Enabled` and the
read-only `Active` [S12]. `Weld` adds no parameters. `WeldConstraint` supplies
`Part0`, `Part1`, `Enabled`, the read-only `Active`, and the hidden recorded
offsets `CFrame0`/`CFrame1` [T1]. `Motor6D` adds `Transform`, `ChildName` and
`ParentName` (the latter two are read-only names derived from the parts) [S14].
`Motor` adds `CurrentAngle`, `DesiredAngle`, `MaxVelocity` and
`SetDesiredAngle`.

#### 3.9.5 Mover constraints

| Class | Intended behaviour | Parameters |
|:------|:-------------------|:-----------|
| `AlignPosition` | Applies force to bring `Attachment0` to the position of `Attachment1` (two-attachment mode) or to `Position` (one-attachment mode). Only position is affected. | `Mode` (`OneAttachment`/`TwoAttachment`), `Position`, `MaxForce`, `MaxVelocity`, `Responsiveness`, `RigidityEnabled`, `ForceLimitMode` (`Magnitude`/`PerAxis`), `MaxAxesForce`, `ForceRelativeTo`, `ApplyAtCenterOfMass`, `ReactionForceEnabled` [S18] |
| `AlignOrientation` | Applies torque to align `Attachment0` with `Attachment1` or with `CFrame`/the primary and secondary axes. Only orientation is affected. | `Mode`, `AlignType` (`Parallel`, `Perpendicular`, `PrimaryAxisParallel`, `PrimaryAxisPerpendicular`, `PrimaryAxisLookAt`, `AllAxes`), `CFrame`, `PrimaryAxis`, `SecondaryAxis`, `LookAtPosition`, `PrimaryAxisOnly`, `MaxTorque`, `MaxAngularVelocity`, `Responsiveness`, `RigidityEnabled`, `ReactionTorqueEnabled` [S18] |
| `LinearVelocity` | Applies force to maintain a constant assembly velocity along a line, plane or vector. | `VelocityConstraintMode` (`Line`/`Plane`/`Vector`), `LineDirection` + `LineVelocity`, `PlaneVelocity` + `PrimaryTangentAxis` + `SecondaryTangentAxis`, `VectorVelocity`, `RelativeTo`, `ForceLimitsEnabled`, `ForceLimitMode`, `MaxForce`, `MaxAxesForce`, `MaxPlanarAxesForce`, `ReactionForceEnabled` [S18] |
| `AngularVelocity` | Applies torque to maintain a constant angular velocity. | `AngularVelocity`, `MaxTorque`, `RelativeTo`, `ReactionTorqueEnabled` [S18] |
| `VectorForce` | Applies a constant linear force at the attachment or at the centre of mass. | `Force`, `RelativeTo`, `ApplyAtCenterOfMass`, `ReactionForceEnabled` [S18] |
| `Torque` | Applies a constant torque at the centre of mass. | `Torque`, `RelativeTo` [S18] |
| `LineForce` | Applies a force along the line between the two attachments; the direction follows the current attachment positions. | `Magnitude`, `MaxForce`, `InverseSquareLaw`, `ApplyAtCenterOfMass`, `ReactionForceEnabled` [S18] |
| `AnimationConstraint` | Drives `Attachment1` toward `Attachment0 · Transform`; used by the avatar joint upgrade and other animated rigs. | `Transform`, `IsKinematic`, `MaxForce`, `MaxTorque`, `LinearStrength`, `AngularStrength`, `LinearDamping`, `AngularDamping` [S18] |

By default, `AlignPosition`, `AlignOrientation` and `VectorForce` apply force
only to `Attachment0`'s assembly. `ReactionForceEnabled`/`ReactionTorqueEnabled`
also apply the equal and opposite force/torque to `Attachment1`'s assembly.
`RigidityEnabled = true` asks the solver to satisfy the alignment as fast as
possible; when false, `MaxForce`/`MaxTorque`, `MaxVelocity`/
`MaxAngularVelocity` and `Responsiveness` bound the response. `ForceLimitMode =
Magnitude` treats `MaxForce` as a scalar magnitude; `PerAxis` uses
`MaxAxesForce` in the frame chosen by `ForceRelativeTo` [S18].

`AnimationConstraint.IsKinematic = true` applies `Transform` exactly, subject
only to collision constraints; when false, the attachment is driven by the
strength/damping spring and capped by `MaxForce`/`MaxTorque` (Decision; see
open question 17).

#### 3.9.6 Deprecated body movers

These classes are retained for compatibility; new code uses the mover
constraints above [S18]. They are not required by the first solver milestone
but are part of the catalogue.

| Class | Parameters | Intended behaviour |
|:------|:-----------|:-------------------|
| `BodyPosition` | `Position`, `MaxForce`, `P`, `D`, `GetLastForce()` | PD force toward a world position, capped per axis. |
| `BodyGyro` | `CFrame`, `MaxTorque`, `P`, `D` | PD torque toward an orientation. |
| `BodyVelocity` | `Velocity`, `MaxForce`, `P`, `GetLastForce()` | Force toward a linear velocity. |
| `BodyAngularVelocity` | `AngularVelocity`, `MaxTorque`, `P` | Torque toward an angular velocity. |
| `BodyForce` | `Force` | Constant force at the centre of mass in world space. |
| `BodyThrust` | `Force`, `Location` | Constant force at a world point relative to the assembly. |

`RocketPropulsion` and the surface-joint classes (`Snap`, `Glue`, `Rotate`,
`Motor` surface variants) are not part of the compatibility contract beyond
their rigid-joint effect in 3.5; see open question 19.

#### 3.9.7 Debug force and torque read-back

`GetDebugAppliedForce` and `GetDebugAppliedTorque` report what the solver
actually applied during the most recent worldstep, not what the constraint's
parameters ask for. The observable model is:

- the value is the sum of every linear (force) or angular (torque) impulse
  the constraint applied to the selected assembly during that worldstep,
  divided by the worldstep duration, expressed in world space. Torque is taken
  about the selected assembly's centre of mass;
- the velocity-level solve of the constraint and the constant-force movers
  (`VectorForce`, `Torque`, `LinearVelocity`, `AngularVelocity`, springs, the
  rope winch and the hinge/prismatic actuators) are included. The position
  projection that removes residual penetration is not an impulse and is not
  included;
- a disabled constraint, a constraint that is not active because its links are
  missing or on the same assembly, a body the constraint does not link, a
  constraint class the solver does not simulate (`RigidConstraint` becomes an
  assembly joint; `AnimationConstraint`, `LineForce`,
  `CylindricalConstraint`, `TorsionSpringConstraint` and
  `UniversalConstraint` are not yet solved) and a world that has not stepped
  all read the zero vector;
- the values are rebuilt every worldstep. A frame that runs several worldsteps
  reports the last one;
- the reaction of a mover that applies force only to `Attachment0`'s assembly
  is not part of `bodyId = 1`'s reading unless `ReactionForceEnabled` (or
  `ReactionTorqueEnabled`) applies it.

The impulse accessor is `World::constraint_impulse`, described in section 7.1.
[[S18]](#sources) does not define these deprecated methods; the semantics
above are the documented contract of this project.

### 3.10 Sleep system

Sleep is per assembly. Each assembly is `awake`, `sleeping` or
`sleep-checking` [S15].

#### 3.10.1 Thresholds

Let `R` be the radius of the smallest sphere, centred at the assembly's centre
of mass, that contains every part's bounding box. Define the point
velocities/accelerations of the assembly on that sphere:
`v_rot = |ω| · R` and `a_rot = |α| · R`.

| Quantity | Threshold |
|:---------|----------:|
| Linear velocity | `0.33` studs/s |
| Rotational velocity (point on bounding sphere) | `0.42` studs/s |
| Linear acceleration | `0.24` studs/s² |
| Rotational acceleration (point on bounding sphere) | `0.24` studs/s² |
| Neighbour linear velocity (sleep-checking wake) | `0.48` studs/s |
| Neighbour rotational velocity (sleep-checking wake) | `0.59` studs/s |
| Wake linear acceleration | `16.9` studs/s² |
| Wake rotational acceleration | `16.9` studs/s² |

The public table labels the last four rows' state change as
`awake → sleeping`, but the surrounding text and the sleep-checking definition
make clear that `16.9` is a wake threshold and `0.48`/`0.59` are neighbour
wake thresholds [S15]; this spec uses them that way.

#### 3.10.2 Transitions

- **Awake → sleeping.** After each worldstep, if the assembly's linear speed,
  rotational point speed, linear acceleration and rotational acceleration are
  all below their thresholds, increment a stationary counter; otherwise reset
  it. When the counter has stayed below all four thresholds for a dwell time
  of `0.5 s` (`120` base worldsteps), the assembly becomes sleeping. Decision:
  the dwell time is not published; see open question 13.
- **Sleeping → awake.** A sleeping assembly wakes when any wake condition in
  3.10.3 occurs.
- **Sleeping → sleep-checking.** When an assembly shares a constraint with at
  least one awake assembly, and the sleeping assembly itself is non-moving, it
  enters sleep-checking instead of staying asleep. It remains unsimulated.
- **Sleep-checking → awake.** On each worldstep, if the sleep-checking
  assembly's linear or rotational acceleration exceeds `16.9`, or a directly
  connected awake neighbour's linear velocity exceeds `0.48` or rotational
  point velocity exceeds `0.59`, the assembly wakes. The neighbour thresholds
  are deliberately larger than the sleep thresholds [S15][C6].
- **Sleep-checking → sleeping.** If the neighbour goes to sleep and the
  sleep-checking assembly remains below the sleep thresholds, it becomes
  sleeping.

Anchored assemblies are static and always sleeping; they are not counted by
`GetNumAwakeParts` and are not part of a mechanism's awake set. Sleeping
assemblies are not integrated and do not solve their constraints; however,
their contacts with an awake assembly are still tested so a moving part can
wake them.

#### 3.10.3 Wake conditions

An assembly wakes when [S15]:

- it is contacted by another assembly moving faster than `1` stud/s;
- any physics property of any of its parts changes: `Anchored`,
  `AssemblyLinearVelocity`/`AssemblyAngularVelocity`, `CanCollide`,
  `CanTouch`, `CustomPhysicalProperties`, `EnableFluidForces`, `Massless`,
  `RootPriority`, or `Size`/`Shape`/`Material` (the last three are added by
  this spec because they change mass properties);
- a non-zero `ApplyImpulse`, `ApplyImpulseAtPosition` or
  `ApplyAngularImpulse` is applied;
- `Workspace.Gravity`, `FluidForces`, `GlobalWind` or `AirDensity` changes in
  a way that affects it;
- a `Constraint` or `Attachment` on one of its parts is created or a
  constraint property changes;
- a `Motor.CurrentAngle` attached to one of its parts changes;
- it contains a `VehicleSeat` with a seated character, or it is inside an
  active `Explosion` blast radius.

This spec additionally wakes an assembly when a part is added to or removed
from it, when a rigid joint is enabled/disabled, or when `RootPriority` changes
(already listed). Sleep is an optimisation: a sleeping assembly and an
identical awake assembly must produce the same query results and the same
touch state.

#### 3.10.4 Actuated joints

Assemblies connected to an actuated joint use a stricter sleep threshold, so
slow powered motion is not cut off. The public page lists which
constraint/parameter combinations count as actuated [S15]. Decision: the
stricter thresholds are half the normal values — `0.165` studs/s linear and
`0.21` studs/s rotational point speed — until the relevant actuator property
is zeroed or the actuator type is `None`; see open question 13.

#### 3.10.5 Observability

`Workspace:GetNumAwakeParts()` counts all parts whose assembly is awake.
`BasePart.NetworkIsSleeping` is a hidden dump property; it is not scriptable
and is not part of the contract [T1]. The observable effects of sleep are
indirect: an assembly at rest stops changing its CFrame, no longer initiates
new contacts on its own (contacts with an awake assembly are still detected),
and no longer wakes neighbours; any wake condition restores normal simulation
without a visible jump.

### 3.11 Spatial queries

Spatial queries read the world state without mutating it, waking assemblies or
generating contacts. They use the current `CFrame`, `Size`, `Shape`,
`CanQuery`, `CanCollide` and `CollisionGroup` values; a property write that
has been applied is visible to the next query even if no worldstep has run.

#### 3.11.1 Candidate pipeline

For every query:

1. **World filter.** Only `BasePart`s descending from the queried
   `WorldRoot` are considered, excluding parts that belong to a different
   nested `WorldRoot` (Decision; see open question 11).
2. **Query eligibility.** By default a part is eligible when
   `CanQuery = true`. With `RespectCanCollide = true`, `CanCollide` replaces
   `CanQuery`: only `CanCollide = true` parts are eligible. With
   `BruteForceAllSlow = true`, both properties are ignored and every part is
   eligible [S7][S8].
3. **Include filter.** If `IncludeInstances` is `nil` and the legacy
   `FilterType` is not `Include`, every part passes. Otherwise a part passes
   only when it is a descendant-or-self of at least one include instance.
   Include instances from `IncludeInstances` and from a legacy
   `FilterDescendantsInstances` list with `FilterType = Include` are unioned;
   an empty include list (including `IncludeInstances = {}`) includes
   nothing. An unset list means no restriction [S7][S8].
4. **Exclude filter.** A part descending-or-self from any exclude instance is
   removed. `ExcludeInstances` and a legacy `FilterDescendantsInstances` list
   with `FilterType = Exclude` are unioned. An exclusion always wins over an
   inclusion [S7][S8].
5. **Collision-group filter.** Let `G` be the query's `CollisionGroup` string
   (default `"Default"`). A part whose `CollisionGroup` is not collidable with
   `G` is removed. An unregistered name behaves like `"Default"` (3.7.2)
   [S6][S7][S8].
6. **Geometry.** The remaining parts are tested by the function-specific rule
   in 3.11.4.
7. **Limit.** If `MaxParts` is greater than zero, the result is truncated to
   the first `MaxParts` entries in ascending `Ref` order. `MaxParts = 0` means
   no limit; negative values are clamped to zero [S8].

Decision: "descendant-or-self" is used for filtering. Filtering by the part
itself is therefore meaningful; the public pages say "descendants" but do not
state the self case [S7][S8]. See open questions 7 and 8.

#### 3.11.2 Raycast

`WorldRoot:Raycast(origin, direction, params?)` casts a ray from `origin`
along `direction`. The length of the ray is `|direction|`, capped at `15,000`
studs [S6][S19]. A zero-length direction returns `nil` (Decision). A ray that
starts strictly inside a part does not report that part; it is an initial
overlap and is ignored (Decision; see open question 6). The cast tests the exact collision
shape of each eligible part (3.7.1), returning the nearest entry point with a
positive distance.

`RaycastResult` fields [S9]:

| Field | Meaning |
|:------|:--------|
| `Instance` | The hit `BasePart` (or `Terrain` cell in the original; terrain is out of scope). |
| `Position` | World-space intersection point on the surface. |
| `Normal` | Unit outward normal of the hit face at `Position`. |
| `Distance` | Distance from `origin` to `Position`, in studs. |
| `Material` | The hit part's `Material` (or the terrain cell's material). |

If `params.Margin` is greater than zero, the cast is a sphere cast of that
radius as described in 3.11.3; if `SizeGradient` is also non-zero, the
effective sphere radius grows linearly from `Margin` to
`Margin · (1 + SizeGradient)` over the cast [S7]. If two eligible parts are
hit at the same distance within `1e-4`, the one with the lower `Ref` is
returned (Decision). Back faces are not hit because a ray from outside enters
a solid at an outward-facing surface; the returned normal always satisfies
`Normal · Direction < 0`.

#### 3.11.3 Shape casts

`Blockcast(cframe, size, direction, params?)` sweeps an oriented box of the
given size from `cframe` along `direction`.
`Spherecast(position, radius, direction, params?)` sweeps a sphere.
`Shapecast(part, direction, params?, cframeOverride?, sizeOverride?)` sweeps
the exact geometry of `part`; the part itself is always excluded, and a
`Terrain` part or an invalid/cross-world part is an error [S6].

All three use the same result shape as `Raycast` with these meanings:

- `Distance` is the distance the **cast shape** travels before first contact,
  not the distance from the cast origin to `Position`.
- `Position` is the world-space contact point on the hit part's surface.
- `Normal` is the hit part's outward surface normal at that point.
- A part that initially intersects the cast shape at the start of the cast is
  ignored for the entire cast; it does not produce a zero-distance hit
  [S6]. This distinguishes shape casts from `GetPartsInPart`, which does
  report initial overlaps.
- `Margin` expands the cast shape uniformly in every direction; the expanded
  shape is what the size/radius limit is checked against. `SizeGradient`
  scales the shape's own size (not the margin) linearly along the cast, with
  `-1` shrinking it to nothing and `0` keeping it constant. For
  `Spherecast`, radius and margin are the same sphere and scale together
  [S7].
- Casts stop after at most `1024` studs of travel (clamped); `Blockcast`
  requires each size component `≤ 512` and `Spherecast` requires
  `radius ≤ 256`; `Shapecast` requires each side of the effective shape
  `≤ 512` (Decision; see open question 6 for the clamp policy).

#### 3.11.4 Overlap queries

| Function | Query volume | Part volume tested | Notes |
|:---------|:-------------|:-------------------|:------|
| `GetPartBoundsInBox(cframe, size, params?)` | Oriented box | The part's oriented bounding box (`CFrame`, `E`) | Bounds query; a ball or cylinder is tested by its full box, not its tight shape [S6][C3]. |
| `GetPartBoundsInRadius(position, radius, params?)` | Sphere | The part's oriented bounding box | Bounds query; uses the closest point of the OBB to the sphere centre. |
| `GetPartsInPart(part, params?)` | The query part's exact shape | The candidate's exact shape | Full geometric test; touching counts. The query part itself is excluded. The query part must belong to the same `WorldRoot`, otherwise the call errors [S6] (open question 9). |

For `GetPartBoundsInBox` and `GetPartBoundsInRadius`, `OverlapParams.Tolerance`
expands the query volume by up to `0.05` studs in every direction; values
outside `[0, 0.05]` are clamped [S8]. Decision: for a box the effective size is
`size + 2·Tolerance` in each local axis; for a sphere the effective radius is
`radius + Tolerance`; for `GetPartsInPart` the query part's shape is expanded
uniformly by `Tolerance`. A part that merely touches the query volume is
included (closed-set intersection).

`GetPartsInPart` does not report the query part itself. A part whose exact
shape only touches the query shape is included; a gap greater than `1e-4`
excludes it. The query part's `CanQuery` is not consulted, but each
candidate's eligibility is. `NoCollisionConstraint` is not consulted by
overlap queries; `CanCollide` is consulted only when `RespectCanCollide` is
true, and the `CanQuery`/`BruteForceAllSlow` rules of 3.11.1 still apply.

#### 3.11.5 Parameters

`RaycastParams` fields [S7]:

| Field | Type | Default | Use |
|:------|:-----|:--------|:----|
| `ExcludeInstances` | `{Instance}?` | `nil` | Descendant-or-self roots to exclude. |
| `IncludeInstances` | `{Instance}?` | `nil` | Descendant-or-self roots to include; `{}` means none. |
| `FilterDescendantsInstances` | `{Instance}` | `{}` | Legacy list used with `FilterType`. |
| `FilterType` | `RaycastFilterType` | `Exclude` | `Exclude = 0`, `Include = 1`. |
| `IgnoreWater` | `bool` | `false` | Ignore terrain water; no effect without terrain. |
| `CollisionGroup` | `string` | `"Default"` | Query group for the collision-group filter. |
| `RespectCanCollide` | `bool` | `false` | Use `CanCollide` instead of `CanQuery`. |
| `BruteForceAllSlow` | `bool` | `false` | Ignore both query properties. |
| `Margin` | `number` | `0` | Expand the cast shape. |
| `SizeGradient` | `number` | `0` | Scale the cast shape over the cast; at least `-1`. |

`OverlapParams` fields [S8]:

| Field | Type | Default | Use |
|:------|:-----|:--------|:----|
| `ExcludeInstances` | `{Instance}?` | `nil` | Exclude roots. |
| `IncludeInstances` | `{Instance}?` | `nil` | Include roots; `{}` means none. |
| `FilterDescendantsInstances` | `{Instance}` | `{}` | Legacy list. |
| `FilterType` | `RaycastFilterType` | `Exclude` | Legacy list mode. |
| `MaxParts` | `number` | `0` | Result cap; `0` means unlimited. |
| `Tolerance` | `number` | `0` | Query-volume expansion, clamped to `[0, 0.05]`. |
| `CollisionGroup` | `string` | `"Default"` | Query group. |
| `RespectCanCollide` | `bool` | `false` | Use `CanCollide` instead of `CanQuery`. |
| `BruteForceAllSlow` | `bool` | `false` | Ignore both query properties. |

Both parameter types are mutable, reusable objects; the engine snapshots their
values at the call. `AddToFilter(instances)` appends the instances to
`FilterDescendantsInstances` without duplicates [S7][S8]. Non-finite numeric
fields are invalid. `Margin < 0` and `SizeGradient < -1` are invalid.

#### 3.11.6 Errors and limits

| Condition | Result |
|:----------|:-------|
| Non-finite `origin`, `direction`, `cframe`, `size`, `position`, `radius`, `Margin`, `SizeGradient`, `Tolerance` | Typed invalid-argument error. |
| Zero-length `direction` | `nil` (Decision). |
| `direction` magnitude above the function's maximum | Clamped to the maximum; the cast still runs (Decision; see open question 6). |
| `Blockcast` size component negative | Invalid-argument error. |
| `Blockcast` size component above `512`, `Spherecast` radius above `256` | Invalid-argument error after margin/gradient expansion. |
| `Shapecast` part is `Terrain`, nil, or not in the world | Invalid-argument error. |
| `GetPartsInPart` query part not in the world | Invalid-argument error (Decision). |
| Negative `Tolerance`, `MaxParts` | Clamped to the minimum (`0`). |
| Unregistered query `CollisionGroup` | Treated as `"Default"`; no error (Decision). |
| Non-finite or invalid filter contents | Script-layer type error before the query. |
| Query called with an instance from another world in its filter | Allowed; that instance simply filters whatever it names. |

#### 3.11.7 Legacy Region3 queries

`WorldRoot:FindPartsInRegion3(region, ignoreDescendantsInstance?, maxParts?)`,
`FindPartsInRegion3WithIgnoreList`, `FindPartsInRegion3WithWhiteList` and the
lowercase `findPartsInRegion3` are deprecated [S26]. Each is the bounds query
of 3.11.4 with an axis-aligned query volume:

- the query volume is the region itself: `Min`/`Max` corners, no rotation;
- `ignoreDescendantsInstance` and the ignore list exclude descendant-or-self
  roots; the whitelist includes descendant-or-self roots (3.11.1);
- `maxParts` defaults to `20` and is clamped to at least `0`; a cap of `0`
  returns no parts because the search stops immediately. The documentation
  states no upper bound, so none is imposed;
- candidate eligibility is the 3.11.1 pipeline with `CanQuery`, the default
  collision group and `RespectCanCollide = false`. The candidate rules are
  **Decision**: the legacy page is silent, and the replacement is documented
  as a bounds query;
- results are returned in ascending part-id order, the provider's stable
  order. The page gives no ordering guarantee; a stable order is a
  **Decision** for determinism;
- an empty result is an empty array, and `IsRegion3Empty` /
  `IsRegion3EmptyWithIgnoreList` answer `true` exactly when the same query
  returns no part. The page describes a voxel broadphase for the empty test
  [S26]; this revision uses the exact part bounds, a **Decision**.

`FindPartOnRay(ray, ignoreDescendantsInstance?, terrainCellsAreCubes?,
ignoreWater?)`, `FindPartOnRayWithIgnoreList(ray, ignoreDescendantsTable,
terrainCellsAreCubes?, ignoreWater?)`, `FindPartOnRayWithWhitelist(ray,
whitelistDescendantsTable, ignoreWater?)` and the lowercase `findPartOnRay`
are the deprecated raycast [S26]:

- the ray's direction length is the maximum travel (clamped to 15000 studs);
- the return tuple is `(hit, position, normal, material)`; a miss reads as
  `nil`, the ray's end point `origin + direction`, and two `nil` values (the
  page states only the first two, **Decision** for the latter two);
- collision groups follow 3.11.1: a part whose group does not collide with
  `Default` is not hit;
- `ignoreWater` keeps water voxels out of the hit set and
  `terrainCellsAreCubes` is accepted and has no effect on our terrain
  (**Decision**: smooth terrain has no cube mode).

#### 3.11.8 `BulkMoveTo`

`WorldRoot:BulkMoveTo(partList, cframeList, eventMode?)` writes each part's
`CFrame` from the parallel CFrame array [S26][S27]. Both arguments must be
sequences of the same length; a length mismatch is a script error. Every
entry of `partList` must be a `BasePart`.

`eventMode` is `Enum.BulkMoveMode` and defaults to `FireAllEvents`:

| Item | Behaviour here |
|:-----|:---------------|
| `FireAllEvents = 0` | The `CFrame` write fires, then the `Position`, `Orientation` and `Rotation` property-changed signals fire for each part, matching the documented list. |
| `FireCFrameChanged = 1` | Only the `CFrame` property-changed signal fires; the derived-property signals are suppressed. |

The writes happen in `partList` order and are not atomic with respect to
observers: a handler sees earlier parts already moved. The documentation is
silent on welded and anchored parts; each listed part's `CFrame` is written
directly, so an assembly is not moved as a unit (**Decision**).

#### 3.11.9 Collision-group script API

The per-world registry of 3.7 gains the `WorldRoot` member set [S28]:

- `RegisterCollisionGroup(name)`: `"Default"`, an empty name, a duplicate and
  a full registry (32 groups including `Default`) are errors.
- `UnregisterCollisionGroup(name)`: `"Default"` is an error; an unknown name
  is a no-op. Parts holding the removed name behave as `Default` (3.7).
- `RenameCollisionGroup(from, to)`: the names must not be empty; `"Default"`
  on either side and a duplicate destination are errors; an unknown source is
  a no-op. Parts keep the old name string.
- `GetRegisteredCollisionGroups()` returns the names in registration-slot
  order, starting with `"Default"`.
- `IsCollisionGroupRegistered(name)`, `GetMaxCollisionGroups()` (32) and
  `CollisionGroupsAreCollidable(name1, name2)` (an unregistered name collides
  with every group).
- `CollisionGroupSetCollidable(name1, name2, collidable)`: either name being
  unregistered is an error; the pair is symmetric and may name one group
  twice.

The four mutators are server-only [S28]: a client or plugin call raises an
error, while the readers work everywhere.

This revision keeps a single registry per physics world. A `WorldModel`'s
script-visible registry therefore shares the workspace's matrix (**Decision**;
see open question 34).

#### 3.11.10 Deprecated part, model and joint members

The dump declares a family of deprecated members that the public pages keep
for compatibility [S1][S26][S29]. Their behaviour here:

| Member | Behaviour |
|:-------|:----------|
| `Model:GetModelCFrame()` | The model pivot of 3.2. The page gives no current algorithm (**Decision**). |
| `Model:GetModelSize()` | The bounding-box size (`GetExtentsSize`). |
| `Model:GetPrimaryPartCFrame()` / `SetPrimaryPartCFrame(cframe)` | The primary part's `CFrame`; both error when the model has no `PrimaryPart`, and the setter keeps every other part's offset and orientation. |
| `Model:ResetOrientationToIdentity()` / `SetIdentityOrientation()` | Documented no-ops. |
| `Model:move(p)` / `moveTo(p)` | `Model:MoveTo(p)`. |
| `Model:AddPersistentPlayer(player?)` / `RemovePersistentPlayer(player?)` / `GetPersistentPlayers()` | A per-model set of `Player` references; nil adds/removes nothing. Streaming's `PersistentPerPlayer` behaviour is out of scope. |
| `MakeJoints` / `makeJoints`, `BreakJoints` / `breakJoints` | See below. |
| `Workspace:JoinToOutsiders(objects, mode)` / `UnjoinFromOutsiders(objects)` | Surface joints between listed and unlisted touching parts; `UnjoinFromOutsiders` breaks only joints that cross the list. |

`MakeJoints` creates a rigid joint for each touching part pair (the provider's
`GetTouchingParts` set) whose facing surfaces produce one [S29]:

| Facing surfaces | Joint |
|:----------------|:------|
| `Smooth` + `Smooth` | none |
| either is `Glue` | `Glue` |
| either is `Weld` | `Weld` |
| `Studs`/`Inlet`/`Universal` pair | `Snap` |
| either is `Hinge` | `Rotate` |
| either is `Motor`/`SteppingMotor` | `RotateV` |

The facing faces are the dominant relative direction in the first part's frame
(**Decision**: surface normals are not available from the contact data). A
created joint stores `C0 = P0⁻¹·P1` and `C1 = I`, so both parts keep their
world poses. An existing joint between a pair is not duplicated. `BreakJoints`
destroys the `JointInstance`/`WeldConstraint` instances connected to the
operation's parts.

The CSG members `UnionAsync`/`SubtractAsync`/`IntersectAsync` are a capability
gap in this revision: no CSG kernel exists. They answer with a dedicated typed
error after their documented preconditions are checked; they are recorded as
open question 35.

### 3.12 Inverse kinematics (`IKControl`)

`IKControl` generates a procedural pose by driving a kinematic chain toward a
target. The chain is the ancestor path from `ChainRoot` to `EndEffector`
through the rig's rigid joints: a part follows the `Motor6D` (or other rigid
joint) that names it as `Part1`, an attachment or bone follows its nearest
ancestral node, and a part without such a joint falls back to a part ancestor
in the tree. The chain root is included; the end effector's frame is the
pivot the solve drives.

| Member | Meaning |
|:-------|:--------|
| `ChainRoot`, `EndEffector` | The two ends of the chain. A control whose chain does not resolve has no effect. |
| `Target`, `Offset`, `EndEffectorOffset` | The goal frame is `Target.WorldCFrame * Offset`; `EndEffectorOffset` is applied to the end effector itself, moving the driven pivot and selecting the look axis of a `LookAt` solve. |
| `Type` | `Transform` matches position and orientation, `Position` only position, `Rotation` only orientation, `LookAt` reaches toward the target and points the end effector's look (forward, `-Z`) axis at it. |
| `Weight` | `[0, 1]`, clamped. The raw target is the end effector's current frame interpolated toward the goal by `Weight`, so `0` leaves the pose unchanged and `1` aims at the goal. |
| `SmoothTime` | Seconds. The smoothed target approaches the raw target with the response of a critically damped spring; the discrete law is an exponential approach with time constant `SmoothTime`, sampled on the host's simulation clock. `0` disables smoothing, in which case the smoothed and raw targets are equal. |
| `Pole` | An optional instance whose position chooses the bend side. The bend is rotated about the root-effector axis, so the pole cannot move the end effector. |
| `Priority` | Ordering when several controls affect one rig; higher values are resolved later. This repository resolves controls in ascending `Ref` order within one priority and does not blend overlapping chains. |
| `Enabled` | A disabled control is not resolved. |
| `GetChainCount()` | The number of segments, one less than the number of nodes; `0` when the chain does not resolve. |
| `GetChainLength()` | The sum of the world-space distances between consecutive nodes. |
| `GetNodeWorldCFrame(index)`, `GetNodeLocalCFrame(index)` | The most recently solved node pose. `index` is 1-based from the chain root up to `GetChainCount() + 1`. An out-of-range index reads the identity frame, and so does a control with no resolved chain. |
| `GetRawFinalTarget()`, `GetSmoothedFinalTarget()` | The goal frame before and after `SmoothTime` smoothing. |
| `Solve()` | Re-solves once. It has `RobloxScript` security in the pinned dump, so a place script cannot call it; the engine solves enabled controls once per frame. |

The solver is cyclic coordinate descent: for each node from the one nearest
the end effector back to the root, it rotates that node and everything below
it about the node's origin so the end effector's pivot lies on the ray from
the node to the goal. It runs at most `IK_MAX_ITERATIONS` (64) passes and
stops once the end-effector position error is at most `IK_TOLERANCE`
(`1e-3` studs). Rotations preserve every segment length, the chain root's
pivot never moves and the chain root itself may rotate. A target beyond the
chain's reach leaves the chain extended toward it and reports the remaining
distance instead of producing a non-finite pose. The solve is deterministic:
the same chain and goal always produce the same frames.

The orientation rules are applied after the position passes: `Transform` and
`Rotation` align the end effector's frame with the goal's rotation, and
`LookAt` aims the effector's look axis at the target position, using the
chain's extension direction when the pivot coincides with the target. `Weight`
blends the solved pose with the input pose, position and rotation alike.

## 4. Test vectors

Unless a vector says otherwise, `Part` means a `Part` with `Shape = Block`,
`CanCollide = true`, `CanQuery = true`, `CanTouch = true`, `Anchored = false`,
`Massless = false`, `CollisionGroup = "Default"` and default material unless
specified. Mass values use `Plastic` (density 0.7) unless specified. Use a
relative tolerance of `1e-5` for masses, `1e-4` studs for positions/normals and
`1e-4` for distances. `≈` means "within tolerance".

### 4.1 Volume, mass and physical properties

| ID | Setup | Expected |
|:---|:------|:---------|
| M1 | Block, size `(4,1,2)`, `Plastic` | volume `8`; `Mass = 5.6`; `GetMass() = 5.6` |
| M2 | Block, size `(4,1,2)`, `Wood` (density `0.35`) | `Mass = 2.8` |
| M3 | Block, size `(4,1,2)`, `Metal` (density `7.85`) | `Mass = 62.8` |
| M4 | Ball, size `(4,4,4)` | diameter `4`, volume `33.510321638`; `Mass = 23.457225147` |
| M5 | Ball, size `(4,2,6)` | diameter `min(4,2,6) = 2`, volume `4.188790205`; `Mass = 2.932153143` |
| M6 | Ball, size `(1,1,1)` | volume `0.523598776`; `Mass = 0.366519143` |
| M7 | Cylinder, size `(4,2,2)` | radius `1`, volume `12.566370614`; `Mass = 8.796459430` |
| M8 | Cylinder, size `(4,2,6)` | radius `min(2,6)/2 = 1`, volume `12.566370614`; `Mass = 8.796459430` |
| M9 | Wedge, size `(4,2,3)` | volume `12`; `Mass = 8.4` |
| M10 | CornerWedge, size `(4,2,3)` | volume `8`; `Mass = 5.6` |
| M11 | Block, size `(2,2,2)`, `CustomPhysicalProperties = (density 2.5, friction 0.3, elasticity 0.5, weights 1, 1)` | volume `8`; `Mass = 20`; `CurrentPhysicalProperties.Density = 2.5` |
| M12 | Block, size `(0.01,0.01,0.01)`, `Plastic` | physical size `(0.05,0.05,0.05)`; volume `0.000125`; `Mass = 0.0000875`; `ExtentsSize = (0.05,0.05,0.05)` |
| M13 | Ball, size `(1,0.01,1)`, `Plastic` | physical size `(1,0.05,1)`; diameter `0.05`, radius `0.025`; volume `0.000065450`; `Mass = 0.000045815` |
| M14 | Block `(1,1,1)`, custom density `0` | density clamps to `0.0001`; `Mass = 0.0001` |
| M15 | Block `(1,1,1)`, custom density `200` | density clamps to `100`; `Mass = 100` |
| M16 | Block `(1,1,1)`, custom friction `-1`, elasticity `2`, friction weight `-5` | resolved friction `0`, elasticity `1`, friction weight `0` |
| M17 | Wedge size `(4,2,3)` | local `CenterOfMass = (0, -1/3, 0.5)` |
| M18 | CornerWedge size `(4,2,3)` | local `CenterOfMass = (0.5, -0.5, 0.375)` |
| M19 | Part A `Plastic` (friction `0.3`, weight `1`; elasticity `0.5`, weight `1`), part B `Ice` (friction `0.02`, weight `3`; elasticity `0.15`, weight `1`) | blended friction `0.09`; blended elasticity `0.325` |
| M20 | Part A `Rubber` (friction `1.5`, weight `3`; elasticity `0.95`, weight `2`), part B `Plastic` | blended friction `1.2`; blended elasticity `0.8` |

For M17 and M18, `CenterOfMass` is local to the part frame per 3.4.

### 4.2 Assemblies and root parts

| ID | Setup | Expected |
|:---|:------|:---------|
| A1 | Two Plastic blocks size `(4,1,2)` (5.6 each) joined by an active `WeldConstraint` | `AssemblyMass = 11.2` for both parts; `AssemblyRootPart` is the lower-`Ref` part; their `AssemblyCenterOfMass` agree |
| A2 | A1 with the non-root part `Massless = true` | `AssemblyMass = 5.6`; the non-root part still has `Mass = 5.6` |
| A3 | A1 with both parts `Massless = true` | `AssemblyMass = 5.6`: the root contributes 5.6, the non-root 0 |
| A4 | A1 with the root `Massless = true`, the other part `Massless = false` | `AssemblyMass = 11.2` (root is always counted) |
| A5 | Block A (5.6) at `x = -2`, block B (2.8, size `(2,1,2)`) at `x = 1`, welded | `AssemblyCenterOfMass = (-1, 0, 0)`; `AssemblyMass = 8.4` |
| A6 | Any welded assembly with one part `Anchored = true` | `AssemblyMass = +inf`; `AssemblyCenterOfMass` equals that anchored part's world `CenterOfMass`; `AssemblyLinearVelocity = (0,0,0)` |
| A7 | Block A size `(4,2,2)` named `Part` and block B size `(4,2,2)` named `Part`, same `RootPriority`, B created after A | A is root (lower `Ref`) |
| A8 | A massless, B not massless, both same size/priority | B is root |
| A9 | A `RootPriority = 5`, B `RootPriority = 0`, A smaller | A is root |
| A10 | A named `HumanoidRootPart` with largest face area 8, B with largest face area 10, no priority difference | A's score is `8·1.5 = 12`, B's is `10`; A is root (Decision 3.5.3) |
| A11 | A `Seat` with largest face area 9, B `Part` with largest face area 10 | A's score is `9·2 = 18`; A is root |
| A12 | A anchored, B anchored, connected by a `WeldConstraint` | the weld's `Active = false`; two assemblies, each with its anchored part as root; `A:GetConnectedParts(true)` does not contain B |
| A13 | A and B welded, A anchored, then B anchored | the assembly splits; the weld becomes inactive; A and B are separate assemblies with themselves as roots |
| A14 | Two `WeldConstraint`s connecting the same pair, created in order W1 then W2 | W1 `Active = true`; W2 `Active = false` (cycle) |
| A15 | A `Weld` with anchored `Part0` at identity, `C0 = CFrame.new(0,2,0)`, `C1 = CFrame.new(0,1,0)`, `Part1` initially anywhere | after settling, `Part1.CFrame = CFrame.new(0,1,0)` |
| A16 | `Motor6D`: anchored `Part0` at identity, `C0 = CFrame.new(0,2,0)`, `C1 = identity`, `Transform = CFrame.new(0,0,3)` | after the batch, `Part1.CFrame = CFrame.new(0,2,3)` |
| A17 | `Motor6D`: anchored `Part0` at identity, `C0 = CFrame.new(0,2,0)`, `C1 = CFrame.new(0,1,0)`, `Transform = CFrame.new(0,0,3)` | `Part1.CFrame = CFrame.new(0,1,3)` |
| A18 | `WeldConstraint` with `Part0` at `(0,2,0)`, `Part1` at `(0,5,0)`; then `Part0.CFrame = CFrame.new(10,2,0)` | `Part1.CFrame = CFrame.new(10,5,0)` (the assembly moves rigidly) |
| A19 | Continue A18: `Part0.Position = Vector3.new(10,3,0)` | `Part0.CFrame = CFrame.new(10,3,0)`; `Part1.CFrame` stays `CFrame.new(10,5,0)`; the recorded offset becomes `(0,2,0)` |
| A20 | `Part0` identity, `Part1` at `(1,0,0)`; `ApplyImpulse((0,10,0))` on either part | both parts' `AssemblyLinearVelocity = (0,10/M,0)`; no angular velocity change |

### 4.3 Gravity and the fall plane

| ID | Setup | Expected |
|:---|:------|:---------|
| G1 | Default `Workspace` | `Gravity = 196.2` |
| G2 | A single unanchored part at rest, default gravity, one worldstep `dt = 1/240` | `AssemblyLinearVelocity.Y ≈ -0.8175` |
| G3 | Continue G2 for 240 worldsteps (1 s) | `AssemblyLinearVelocity.Y ≈ -196.2` |
| G4 | `Gravity = 0`, part at rest | velocity stays `(0,0,0)`; vertical position does not change |
| G5 | `Gravity = -50`, part at rest for one worldstep | `AssemblyLinearVelocity.Y ≈ +50/240` |
| G6 | Anchored part, default gravity, any number of worldsteps | CFrame unchanged; velocity `(0,0,0)` |
| G7 | `FallenPartsDestroyHeight = -500` (default), unanchored part at `Y = -500.001` after a worldstep | part `Parent = nil` |
| G8 | Same, part at `Y = -499.999` | part remains parented |
| G9 | Same, `FallHeightEnabled = false`, part at `Y = -600` | part remains parented |
| G10 | `FallenPartsDestroyHeight = -100000` | read back `-50000` |
| G11 | `FallenPartsDestroyHeight = 100000` | read back `50000` |
| G12 | Model containing one part; the part falls below the plane | part parent is nil; the model's parent is also nil if the part was its last `BasePart` descendant |
| G13 | Anchored part placed at `Y = -600`, `FallenPartsDestroyHeight = -500` | removed (the plane is a height check; see open question 20) |

### 4.4 Collision groups

| ID | Operation | Expected |
|:---|:----------|:---------|
| CG1 | `GetMaxCollisionGroups()` | `32` |
| CG2 | `IsCollisionGroupRegistered("Default")` | `true` |
| CG3 | `RegisterCollisionGroup("A")`, `RegisterCollisionGroup("B")` | both registered; `CollisionGroupsAreCollidable("A","B") = true` |
| CG4 | `RegisterCollisionGroup("Default")` | error |
| CG5 | `RegisterCollisionGroup("A")` twice | second call errors (Decision) |
| CG6 | `CollisionGroupSetCollidable("A","B",false)` | `CollisionGroupsAreCollidable("A","B") = false` and `("B","A") = false`; an A part and a B part pass through each other |
| CG7 | `CollisionGroupSetCollidable("A","B",true)` after CG6 | both directions true; they collide again |
| CG8 | `CollisionGroupsAreCollidable("A","Nope")` | `true` (unregistered behaves `Default`) |
| CG9 | `CollisionGroupSetCollidable("A","Nope",false)` | error |
| CG10 | `RenameCollisionGroup("A","C")`; a part has `CollisionGroup = "A"` | `C` is registered, `A` is not; the part's string remains `"A"` and behaves like `Default` |
| CG11 | `UnregisterCollisionGroup("B")`; a part has `CollisionGroup = "B"` | no error; the part remains `"B"` and behaves like `Default` |
| CG12 | `UnregisterCollisionGroup("Default")` | error |
| CG13 | `UnregisterCollisionGroup("Nope")` | no-op, no error |
| CG14 | Register 31 custom groups plus `Default` | the 32nd slot is full; a further registration errors |

### 4.5 Touch events

These scenarios use a deterministic harness that advances 240 Hz worldsteps
and records signal arguments. Placement tolerances are `1e-3`.

| ID | Scenario | Expected |
|:---|:----------|:---------|
| T1 | Anchored floor `(20,1,20)` at `(0,-0.5,0)`; block `(2,2,2)` dropped from `(0,4,0)` | each part's `Touched` fires exactly once with the other part; no `TouchEnded` while it rests |
| T2 | T1 after rest, set the block's `AssemblyLinearVelocity = (0,20,0)` | when the block's bounds fully leave the floor's bounds, each part's `TouchEnded` fires exactly once with the other part |
| T3 | Block teleported with `CFrame` from `(0,4,0)` to `(0,0,0)`, overlapping the floor | no `Touched` and no `TouchEnded` from the teleport; the pair is marked as already touching |
| T4 | Block `CanTouch = false`, dropped onto the floor | no events on either part; `block.Touched:Connect(...)` raises an error |
| T5 | Both parts `CanCollide = false`, block moves through an anchored trigger part under gravity/velocity | `Touched` fires when the shapes meet; `TouchEnded` fires when the bounds separate |
| T6 | Two anchored parts, one moved by `CFrame` into the other | no events |
| T7 | Two parts in non-colliding groups, `TouchesUseCollisionGroups = true`, block falls through the other | no `Touched` |
| T8 | T7 with `TouchesUseCollisionGroups = false` | `Touched` fires even though the groups do not collide |
| T9 | T7 with an enabled `NoCollisionConstraint` between the two parts | no `Touched` (Decision) |
| T10 | Two parts with `CanTouch = true`, one with `CanTouch` set false while touching | no `TouchEnded`; the handler is disconnected silently |
| T11 | Pair A–B created in that order; a contact transition occurs | `A.Touched` handler runs before `B.Touched` with each other as the argument (Decision 3.8.2) |
| T12 | A sleeping part is hit by an assembly moving at `2` studs/s | the sleeping part wakes and both parts' `Touched` fire |
| T13 | A sleeping part is hit by an assembly moving at `0.5` studs/s | the sleeping part remains asleep (`GetNumAwakeParts` unchanged); no assertion is made about touch-signal delivery |

### 4.6 Rigid joints and constraints

| ID | Scenario | Expected |
|:---|:----------|:---------|
| J1 | `Weld` with anchored `Part0` at identity, `C0 = (0,2,0)`, `C1 = (0,1,0)` | `Part1` settles at `(0,1,0)` |
| J2 | `Motor6D` with anchored `Part0` at identity, `C0 = (0,2,0)`, identity `C1`, `Transform = (0,0,3)` | `Part1` settles at `(0,2,3)` |
| J3 | J2 with `C1 = (0,1,0)` | `Part1` settles at `(0,1,3)` |
| J4 | `HingeConstraint` with `LimitsEnabled = true`, `LowerAngle = -30`, `UpperAngle = 60`, servo `TargetAngle = 100` | after settling, `CurrentAngle` is within `0.5°` of `60` |
| J5 | `PrismaticConstraint` with `LimitsEnabled = true`, `LowerLimit = -2`, `UpperLimit = 4`, servo `TargetPosition = 10` | after settling, `CurrentPosition` is within `0.001` studs of `4` |
| J6 | `SpringConstraint` with `FreeLength = 5`, `Stiffness = 100`, `Damping = 5`, attachments at distance `7` | the force pulls the attachments toward distance `5`; after settling, the distance is within `0.01` of `5` |
| J7 | `RopeConstraint` with `Length = 5`, attachments pulled to distance `8` | the distance does not remain above `5 + 0.01`; the parts can move closer freely |
| J8 | `RodConstraint` with `Length = 5` | the distance stays within `0.01` of `5` |
| J9 | `UniversalConstraint` with `MaxAngle = 20` and perpendicular secondary axes | the angle between the secondary axes stays in `[70°, 110°]` |
| J10 | `AlignPosition` in `TwoAttachment` mode with a reachable target | the attachment origins coincide within `0.01` studs after settling |
| J11 | `AlignOrientation` in `AllAxes` mode with a reachable target | the attachment orientations coincide within `0.5°` |
| J12 | `LinearVelocity` in `Vector` mode with `VectorVelocity = (5,0,0)` and enough force limit | the assembly's centre-of-mass velocity converges to `(5,0,0)` within `0.01` studs/s |

These are behavioural acceptances; the exact trajectory is solver-owned.

### 4.7 Sleep

| ID | Setup | Expected |
|:---|:------|:---------|
| S1 | An anchored part | never counted by `GetNumAwakeParts`; it is static |
| S2 | A block at rest on an anchored floor, all velocities zero, held for `0.4 s` | still awake (dwell `0.5 s` not reached) |
| S3 | Continue S2 to `0.6 s` | asleep; `GetNumAwakeParts()` has decreased by the block's part count |
| S4 | A part in free fall under default gravity | never sleeps, even at the apex of a vertical throw, because acceleration `196.2 > 0.24` |
| S5 | Zero gravity; a part moving at `0.2` studs/s with no acceleration | sleeps after the `0.5 s` dwell |
| S6 | Zero gravity; a part moving at `0.4` studs/s | stays awake (above `0.33`) |
| S7 | Zero gravity; a block `(4,2,2)` spinning at `0.2 rad/s` about `Y`, bounding-sphere radius `√6 ≈ 2.449`, point speed `≈ 0.490` | stays awake (above `0.42`) |
| S8 | S7 with `0.15 rad/s`, point speed `≈ 0.367` | can sleep after the dwell |
| S9 | Two assemblies joined by a `HingeConstraint`; A awake at `0.6` studs/s, B stationary | B enters sleep-checking and wakes because the neighbour threshold `0.48` is exceeded |
| S10 | S9 with A at `0.4` studs/s | B remains sleep-checking (below `0.48`) |
| S11 | A sleeping part; set `AssemblyLinearVelocity = (1,0,0)` | wakes and moves at `1` stud/s along `X` |
| S12 | A sleeping part contacted by an assembly moving at `2` studs/s | wakes |
| S13 | A sleeping part contacted by an assembly moving at `0.5` studs/s | does not wake from the contact rule (but touch state is still evaluated) |
| S14 | A `HingeConstraint` motor `AngularVelocity` nonzero, assembly creeping at `0.2` studs/s | remains awake under the stricter actuated threshold (Decision 3.10.4) |

### 4.8 Raycasts

Each raycast vector assumes only the named part exists in the world unless a
vector says otherwise. Directions are given as vectors whose magnitude is the
cast length. `CFrame.new(x,y,z)` is an unrotated frame at that position;
`CFrame.Angles(0, θ, 0)` rotates about `Y` by `θ` radians.

| ID | Part(s) and ray | Expected |
|:---|:----------------|:---------|
| R1 | Block `(4,2,2)` at origin; ray `(0,10,0)`, direction `(0,-20,0)` | `Instance = block`, `Position = (0,1,0)`, `Normal = (0,1,0)`, `Distance = 9` |
| R2 | R1's block; ray `(-10,0,0)`, direction `(20,0,0)` | `Position = (-2,0,0)`, `Normal = (-1,0,0)`, `Distance = 8` |
| R3 | R1's block; ray `(3,10,0)`, direction `(0,-20,0)` | `nil` |
| R4 | R1's block; ray `(0,10,0)`, direction `(0,-5,0)` | `nil` (the top face is at distance 9) |
| R5 | R1's block; ray `(0,0,0)`, direction `(10,0,0)` | `nil` (origin inside; initial overlap ignored) |
| R6 | Ball `(2,2,2)` at origin; ray `(-5,0,0)`, direction `(10,0,0)` | `Position = (-1,0,0)`, `Normal = (-1,0,0)`, `Distance = 4` |
| R7 | Ball `(4,2,6)` at origin; ray `(-5,0,0)`, direction `(10,0,0)` | same as R6: diameter `2`, hit at `(-1,0,0)`, not `(-2,0,0)` |
| R8 | Cylinder `(4,2,2)` at origin; ray `(0,10,0)`, direction `(0,-20,0)` | `Position = (0,1,0)`, `Normal = (0,1,0)`, `Distance = 9` |
| R9 | R8's cylinder; ray `(-10,0,0)`, direction `(20,0,0)` | `Position = (-2,0,0)`, `Normal = (-1,0,0)`, `Distance = 8` (cap test) |
| R10 | Cylinder `(4,2,6)` at origin; ray `(0,10,0)`, direction `(0,-20,0)` | `Position = (0,1,0)` — the diameter uses `min(Y,Z) = 2` |
| R11 | Cylinder `(4,2,2)` with `CFrame.Angles(0,0,π/2)` (local `X` becomes world `Y`); ray `(0,10,0)`, direction `(0,-20,0)` | `Position = (0,2,0)`, `Normal = (0,1,0)`, `Distance = 8` |
| R12 | Block `(4,2,2)` with `CFrame.Angles(0,π/2,0)`; ray `(10,0,0)`, direction `(-20,0,0)` | `Position = (1,0,0)`, `Normal = (1,0,0)`, `Distance = 9` |
| R13 | Wedge `(4,2,2)` at origin (canonical orientation); ray `(0,10,0)`, direction `(0,-20,0)` | `Position = (0,0,0)`, `Normal = (0, 0.70710678, -0.70710678)`, `Distance = 10` |
| R14 | CornerWedge `(4,2,2)` at origin (canonical pyramid); ray `(0.8,10,0.2)`, direction `(0,-20,0)` | `Position = (0.8,0.2,0.2)`, `Normal = (0, 0.70710678, -0.70710678)`, `Distance = 9.8` |
| R15 | R1's block; ray `(0,10,0)`, direction `(0,-20000,0)` | still hits the block at distance 9 (length clamped to 15,000) |
| R16 | R1's block; ray `(0,10,0)`, direction `(0,0,0)` | `nil` |

Filtering vectors: let `near` be a block `(4,2,2)` at `(0,4,0)` (top `y = 5`)
and `far` a block `(4,2,2)` at `(0,0,0)` (top `y = 1`), both queryable. Ray is
from `(0,10,0)` with direction `(0,-20,0)`.

| ID | Parameters | Expected |
|:---|:-----------|:---------|
| RF1 | none | `near`, `Distance = 5` |
| RF2 | `ExcludeInstances = {near}` | `far`, `Distance = 9` |
| RF3 | `IncludeInstances = {far}` | `far`, `Distance = 9` |
| RF4 | `IncludeInstances = {}` | `nil` |
| RF5 | `IncludeInstances = {far}`, `ExcludeInstances = {far}` | `nil` (exclusion wins) |
| RF6 | `near.CanQuery = false` | `far` |
| RF7 | `near.CanQuery = false`, `near.CanCollide = true`, `RespectCanCollide = true` | `near` |
| RF8 | `near.CanQuery = true`, `near.CanCollide = false`, `RespectCanCollide = true` | `far` |
| RF9 | `near.CanQuery = false`, `BruteForceAllSlow = true` | `near` |
| RF10 | `near.CollisionGroup = "Ghost"`, `"Ghost"` non-collidable with `Default`, params `CollisionGroup = "Default"` | `far` |
| RF11 | `near.CollisionGroup = "Ghost"`, `"Ghost"` collidable with `Default` | `near` |
| RF12 | `near.CollisionGroup = "Nope"` (unregistered) | `near` (behaves `Default`) |

### 4.9 Shape casts

Floor: an anchored block `(20,1,20)` at `(0,-0.5,0)`, top face at `y = 0`.
Unless stated, the cast shape starts at `(0,10,0)` and the direction is
`(0,-20,0)`.

| ID | Cast | Expected |
|:---|:-----|:---------|
| C1 | `Blockcast(CFrame.new(0,10,0), (2,2,2), (0,-20,0))` | floor hit, `Position = (0,0,0)`, `Normal = (0,1,0)`, `Distance = 9` |
| C2 | `Blockcast(CFrame.new(0,0.5,0), (2,2,2), (0,-20,0))` | `nil` (the box starts intersecting the floor, so the floor is ignored) |
| C3 | `Blockcast(CFrame.new(0,1.5,0), (2,2,2), (0,-20,0))` | `Position = (0,0,0)`, `Normal = (0,1,0)`, `Distance = 0.5` |
| C4 | `Blockcast(CFrame.new(0,10,0), (2,2,2), (0,-20,0), params with SizeGradient = 1)` | final centre `y ≈ 1.42857143`, `Distance ≈ 8.57142857`, final side length `≈ 2.85714286` |
| C5 | `Spherecast((0,10,0), 1, (0,-20,0))` | `Position = (0,0,0)`, `Normal = (0,1,0)`, `Distance = 9` |
| C6 | `Spherecast((0,10,0), 2, (0,-20,0))` | `Position = (0,0,0)`, `Normal = (0,1,0)`, `Distance = 8` |
| C7 | `Raycast((0,10,0), (0,-20,0), params with Margin = 1)` | behaves like C5: `Distance = 9`, `Position = (0,0,0)` |
| C8 | A ball part `(2,2,2)` at `(0,10,0)`; `Shapecast(ball, (0,-20,0))` | floor hit like C5; the ball itself is not in the result, `Distance = 9` |
| C9 | `Blockcast` with size `(600,2,2)` | invalid-argument error (size above 512) |
| C10 | `Spherecast` with radius `300` | invalid-argument error (radius above 256) |
| C11 | `Blockcast` with direction `(0,-2000,0)` | the direction is clamped to 1024; it still hits the floor at `Distance = 9` |

### 4.10 Overlap queries

World: a query block `Q` size `(2,2,2)` at the origin. Other parts are created
in this order:

- `p1`: block `(2,2,2)` at `(2,0,0)`;
- `p2`: block `(2,2,2)` at `(2.001,0,0)`;
- `p3`: ball `(4,2,6)` at `(2.5,0,0)`;
- `p4`: block `(2,2,2)` at `(1.5,0,0)`;
- `p5`: block `(2,2,2)` at `(0,2.5,0)`;
- `p6`: cylinder `(4,2,2)` at `(0,1.9,0)`;
- `p7`: cylinder `(4,2,2)` at `(0,2.5,0)`;
- `p8`: block `(2,2,2)` at `(4.5,0,0)`.

All have default query eligibility. Results are compared as sets unless order
is stated.

| ID | Query | Expected |
|:---|:------|:---------|
| O1 | `GetPartBoundsInBox(CFrame.new(0,0,0), (2,2,2))` | `{p1, p3, p4, p6}`; `p2` is excluded by the `0.001` gap, `p5` and `p7` are outside the query's `Y` range, `p8` is far |
| O2 | O1 with `Tolerance = 0.01` | adds `p2`; still excludes `p5`, `p7` and `p8` |
| O3 | `GetPartBoundsInRadius((0,0,0), 2)` | `{p1, p2, p3, p4, p5, p6, p7}` via OBB closest points; `p5`/`p7` are `y = 1.5` from the centre, `p8`'s closest point is `x = 3.5`, outside radius 2 |
| O4 | `GetPartsInPart(Q)` | `{p1, p4, p6}`; `p2` has a `0.001` gap, `p3`'s exact sphere and `p5`/`p7` are `0.5` away from `Q`, `p8` is far; `Q` itself is excluded |
| O5 | O4 with `MaxParts = 2` | `{p1, p4}` (first two matching refs; Decision 3.11.1) |
| O6 | O1 with `p4.CanQuery = false` | `{p1, p3, p6}` |
| O7 | O1 with `p4.CanQuery = false`, `p4.CanCollide = true`, `RespectCanCollide = true` | `{p1, p3, p4, p6}` |
| O8 | O1 with `p4.CanQuery = true`, `p4.CanCollide = false`, `RespectCanCollide = true` | `{p1, p3, p6}` |
| O9 | O1 with `p4.CanQuery = false`, `BruteForceAllSlow = true` | `{p1, p3, p4, p6}` |
| O10 | O1 with `ExcludeInstances = {p1}` | `{p3, p4, p6}` |
| O11 | O1 with `IncludeInstances = {p4}` | `{p4}` |
| O12 | O1 with `IncludeInstances = {}` | `{}` |
| O13 | O1 with `p1.CollisionGroup = "Ghost"`, `"Ghost"` non-collidable with `Default` | `{p3, p4, p6}` |
| O14 | O1 with a query `CollisionGroup = "Nope"` (unregistered) | unchanged `{p1, p3, p4, p6}`; treated as `Default` |
| O15 | `GetPartsInPart(Q)` with `Tolerance = 0.05` | adds `p2` (its `0.001` gap is inside the expansion); `p3`'s exact `0.5` gap, `p5`'s `0.5` gap and `p7`'s `0.5` gap remain excluded; set becomes `{p1, p2, p4, p6}` |
| O16 | `GetPartsInPart(part_not_in_world)` | invalid-argument error (Decision) |

### 4.11 Mesh collision geometry

Unless stated otherwise, the part is a `MeshPart` with `Plastic` material and
the fidelity named in the row. The mesh is given by its unit-box vertices.

The **tetrahedron** mesh has vertices `(0,0,0)`, `(1,0,0)`, `(0,1,0)` and
`(0,0,1)` in part-local studs when the part `Size` is `(1,1,1)`; its solid
volume is `1/6`.

The **octahedron** mesh has unit-box vertices on the six axes: `(±0.5,0,0)`,
`(0,±0.5,0)` and `(0,0,±0.5)`; at `Size = (2,2,2)` the part-local vertices are `±1` and the solid volume is `4/3`.

The **L prism** mesh is the L-shaped outline `(0,0)`, `(2,0)`, `(2,1)`,
`(1,1)`, `(1,2)`, `(0,2)` in `XY`, extruded over `Z ∈ [0,1]`. Its solid
volume is `3`. The convex hull of its vertices replaces the concave corner
with the diagonal between `(2,1)` and `(1,2)`, so its volume is `3.5`; the
missing corner `(2,2)` is not a mesh vertex and is not part of the hull.

| ID | Setup | Expected |
|:---|:------|:---------|
| MC1 | Tetrahedron, `Hull`, `Size = (1,1,1)` | volume `≈ 0.1666667`; `Mass ≈ 0.1166667`; local `CenterOfMass ≈ (0.25,0.25,0.25)` |
| MC2 | Octahedron, `Hull`, `Size = (2,2,2)` | volume `≈ 1.3333333`; `Mass ≈ 0.9333333`; `CenterOfMass ≈ (0,0,0)`; inertia is diagonal with `Ixx = Iyy = Izz ≈ 0.1866667` (`m/5` with the octahedron radius of gyration `1/√5`) |
| MC3 | Octahedron, `Hull`, `Size = (2,2,2)`; `Raycast((0.2,10,0.2), (0,-20,0))` | hit at `(0.2,0.6,0.2)`, `Distance = 9.4`, `Normal ≈ (1,1,1)/√3` |
| MC4 | Octahedron, `Hull`, `Size = (2,2,2)`; `Raycast((0.2,-10,0.2), (0,20,0))` | hit at `(0.2,-0.6,0.2)`, `Distance = 9.4`, `Normal ≈ (-1,-1,-1)/√3` (the face normal opposes the ray) |
| MC5 | Block of `Size = (4,2,3)`, and an octahedron mesh with `Box` fidelity and the same `Size` | volume `24`, `Mass = 16.8`, `CenterOfMass = (0,0,0)`, inertia equal to the `Block` tensor; a downward ray at `(1.9,0.9,0)` hits the top face `y = 1` at distance `9` |
| MC6 | Square pyramid, `Hull`, `Size = (2,1,2)` with base at local `y = -0.5`, anchored floor with top face `y = 0`; part `CFrame = (0,3,0)` | after settling the part frame `y ≈ 0.5` and the world `Y` of the hull's lowest point is `≈ 0` |
| MC7 | Tetrahedron, `Hull`, `Size = (1,1,1)`, `Massless = true`, welded to a non-massless block | the assembly mass excludes the tetrahedron's mass; `GetMass()` of the tetrahedron still returns `0.1166667` |
| MC8 | L prism, `Hull`, `Size = (2,2,1)` | volume `3.5` (the hull replaces the concave corner with the diagonal) |
| MC9 | L prism, `Default`, `Size = (2,2,1)` | between `2` and `8` pieces; total volume in `[3,3.5]`; every piece has positive volume |
| MC10 | L prism, `PreciseConvexDecomposition`, `Size = (2,2,1)` | between `2` and `32` pieces; total volume in `[3,3.6]` |
| MC11 | L prism, `Hull`, `Size = (2,2,1)`; `Raycast((0.1,0.1,10), (0,0,-20))` | hits the hull top face at `(0.1,0.1,0.5)`, `Distance = 9.5`, `Normal = (0,0,1)` |
| MC12 | L prism, `PreciseConvexDecomposition`, `Size = (2,2,1)`; the MC11 ray | `nil`: the ray passes through the missing quadrant of the exact mesh |
| MC13 | Any `TriangleMeshPart` with `RenderFidelity` `Automatic`, `Precise` or `Performance` | identical collision geometry, `Mass` and raycast results; `RenderFidelity` only changes drawn detail |
| MC14 | `MeshPart` whose mesh reference is empty or fails to load, `Size = (4,2,1)` | collision body is the `Box` of `Size`; `Mass = 5.6` |
| MC15 | MC1 with `Size = (2,2,2)` | volume is eight times MC1; `Mass ≈ 0.9333333`; the rebuilt hull has the same shape scaled by `2` |
| MC16 | Two `Hull` tetrahedra with `Size = (1,1,1)`, one at `(0,0,0)` and one at `(0.2,0.2,0.2)` | `GetPartsInPart` reports the pair; a `Blockcast` from the first along `+X` ignores it at travel zero (initial overlap) and hits a wall behind |

### 4.12 Constraint impulses and inverse kinematics

The impulse vectors use a gravity-free world unless stated otherwise; the
forces are quoted in RMU per stud per second squared and are the average of
one `1/240 s` worldstep.

| ID | Setup | Expected |
|:---|:------|:---------|
| DC1 | `VectorForce` with `Force = (0,12,-4)`, `ApplyAtCenterOfMass = true` on one free part | after one worldstep `GetDebugAppliedForce(0)` is `(0,12,-4)`; `GetDebugAppliedTorque(0)` is zero; `GetDebugAppliedForce(1)` is zero |
| DC2 | `Torque` with `Torque = (0,0,25)` on one free part | after one worldstep `GetDebugAppliedTorque(0)` is `(0,0,25)` and `GetDebugAppliedForce(0)` is zero |
| DC3 | `SpringConstraint` between an anchored base (attachment at world `(0,1,0)`) and a free body at `y = 7` (attachment at `(0,6,0)`), `FreeLength = 2`, `Stiffness = 100`, `Damping = 0` | after one worldstep the base reads `+300·ŷ` and the body reads `-300·ŷ`; the two agree in magnitude and oppose in sign |
| DC4 | `RopeConstraint` of length `3` between an anchored base and a body at `y = 4` moving away at `2` studs/s | after one worldstep the body reads a force along `-Y` and the base an equal force along `+Y` |
| DC5 | A lone free part, or a constraint whose two attachments are on one assembly, or a disabled constraint | `GetDebugAppliedForce` and `GetDebugAppliedTorque` read zero; the impulse record is absent |
| IK1 | Chain nodes `(0,0,0)`, `(0,2,0)`, `(0,4,0)`; `Position` target `(2,2.5,0)`; weight `1` | end-effector error `≤ 1e-3`; both segments stay `2` studs; the chain root's position is unchanged |
| IK2 | IK1 with `Pole` at `(1,-10,0)` and then `(1,10,0)` | the elbow's `y` is negative and positive respectively; both poses still reach the target |
| IK3 | IK1 with `LookAt` target `(3,2,1)` | the effector's look axis is within `≈ 0.045` radians of the direction to the target (`dot ≥ 0.999`) |
| IK4 | IK1 with `Transform` target at `(2,2.5,0)` rotated `0.7` rad about `Z` | the effector's right axis matches the target's |
| IK5 | `Rotation` target at `(10,10,10)` | the effector's position does not move; its rotation matches the target's |
| IK6 | IK1 with weight `0` | the solved pose equals the input pose exactly |
| IK7 | IK1 with an unreachable target at `(0,100,0)` | the reported error exceeds `90`; the chain extends along `+Y` to `(0,4,0)`; every coordinate stays finite |
| IK8 | `GetChainCount` and `GetChainLength` on the IK1 chain | `2` segments and a length of `4` studs; a control without its required properties reads `0` and `0` |
| IK9 | `GetNodeWorldCFrame(99)` or index `0` | the identity frame |

## 5. Open questions

1. **Water and Air material rows.** The official default-properties table has
   no row for `Water` or `Air`. Canonical: water density 1.0 and air density
   0.001225, both with friction 0 and elasticity 0. The live engine may use
   different rows or treat these materials as non-solid.
2. **Zero combined weight.** The published blending formula divides by the
   sum of the weights. Canonical: a zero sum produces 0 friction/elasticity.
   The engine may treat zero weights as 1 or use one part's value.
3. **Root-score multipliers.** The public page says seats, `HumanoidRootPart`
   and `Torso` receive size multipliers but does not publish them. Canonical:
   2.0, 1.5 and 1.25. The exact engine values and the tie-break after the
   score are unverified.
4. **Wedge and corner-wedge local geometry.** The public pages describe the
   shapes only visually and do not state which face is tall or which corner is
   the apex. Canonical: wedge tall at `+Z`, corner-wedge apex at
   `(+X/2,+Y/2,+Z/2)`. The volumes are published; the orientations are not.
   A wrong apex/orientation rotates the collision and inertia results but not
   the mass.
5. **Cylinder collisions.** The Part page says cylinder collisions are
   approximate, while this spec uses exact analytic cylinders. The observable
   difference is largest for grazing contacts and for queries against the
   curved side.
6. **Raycast limits and invalid inputs.** The pages give maxima
   (15,000 studs for rays, 1024 for shape casts, 512 for block sides, 256 for
   sphere radii) but do not say whether excess values error or clamp.
   Canonical: clamp finite lengths and error on non-finite or negative size
   inputs. A ray that starts inside a part returns no hit for that part; a
   zero-length direction returns `nil`. The original's choices are unverified.
7. **Legacy and new filters together.** `FilterDescendantsInstances` +
   `FilterType` are documented as superseded but still present. Canonical
   combination is in 3.11.1; the exact precedence of an empty
   `IncludeInstances = {}` over a non-empty legacy include list is not
   documented.
8. **Descendant-or-self filtering.** The pages say "descendants". Canonical:
   the filter root itself is included, so filtering by a part excludes that
   part. The engine may require a parent folder/model instead.
9. **`GetPartsInPart` self and world checks.** Canonical: the query part is
   excluded, and a part outside the world raises an error. The public page
   says the part "must exist in the same WorldRoot" but does not define the
   failure mode.
10. **`PartType.Capsule`.** The dump has a sixth shape value at `5`; the public
    `PartType` page lists only five. Canonical: the capsule formula in 3.4.
    Whether the engine exposes it as a creatable shape is unknown.
11. **Nested WorldRoot queries.** Canonical: a query on a `WorldRoot` does not
    see parts inside a descendant `WorldModel`, because the `WorldModel` owns
    its own physics world. The original's scoping is not documented.
12. **Unregistered collision groups.** The `CollisionGroupsAreCollidable`
    page says an unregistered group collides with all groups. Canonical:
    unregistered names behave as `Default` for parts and for query filters.
    The page also does not define whether `RegisterCollisionGroup` errors on a
    duplicate; this spec chooses an error.
13. **Sleep dwell time and actuated thresholds.** The threshold values are
    published, but the dwell time (`0.5 s`) and the "stricter" actuated
    thresholds (chosen as one half) are Decisions. The original values are
    not public. The state-change labels in the public threshold table are
    internally inconsistent; this spec treats `16.9` as a wake threshold.
14. **Assembly merge/split velocities.** The pages do not define the velocity
    of two assemblies after a weld is created or broken. Canonical:
    mass/inertia-weighted merge and per-part inheritance on split.
15. **Touch state on `CanTouch` changes and teleports.** The pages say
    teleports do not fire touches and that disabling `CanTouch` disconnects
    handlers. Canonical: touch state is updated silently and no `TouchEnded`
    is synthesized. The engine may leave stale state for one step.
16. **`NoCollisionConstraint` and touch events.** The official page describes
    only physical collision filtering. Canonical: an active exception also
    suppresses touch events for that pair. The original may still fire
    `Touched` because touch does not require `CanCollide`.
17. **Touch dispatch point, constraint angle units and motor law.** Touch
    events are described as physics events; the scheduler table in
    `frame-pipeline.md` lists no signal in the physics row. Canonical: contact
    transitions are collected after the worldsteps and dispatched before
    `PostSimulation`, with deferred handlers at the row-6 drain. Constraint
    angle properties are treated as degrees except `Motor`'s radians; the
    public pages do not state units. Servo/motor laws are described only
    qualitatively, so the exact force profile is solver-owned.
18. **Touch replication.** Touch signals are local to the physics owner.
    Whether a client observes touches for a server-owned part or vice versa
    is network-ownership policy, not defined here.
19. **Deprecated surface joints and `RocketPropulsion`.** `Snap`, `Glue`,
    surface-type welds, `Rotate`, `DynamicRotate` and `RocketPropulsion` are
    dumped but out of scope beyond their rigid assembly effect. Their exact
    legacy behaviour is not specified.
20. **Fall-plane removal details.** Canonical: parent to `nil`, remove
    last-part model ancestors, no `Destroying`; anchored parts are checked.
    The engine may use `Destroy`, skip anchored parts, or use the assembly
    centre instead of the part position.
21. **`FallenPartsDestroyHeight` NaN.** Community reports use `0/0` to
    disable the plane. Canonical: non-finite values are rejected on write;
    `FallHeightEnabled = false` is the supported disable. The dump and docs
    do not define NaN.
22. **Physical extent clamp and mass.** Canonical: mass uses the clamped
    physical size (`Size` raised to 0.05 per axis). The engine might compute
    `Mass` from the unclamped `Size` while using the clamped size for
    collision. The two differ only for parts thinner than 0.05 studs.
23. **Inertia of wedge and corner wedge.** The published material does not
    include the exact inertia tensors. This spec integrates the canonical
    solid; a compatibility test should pin the mass and centre of mass first.
24. **Constraint property defaults and hidden properties.** Defaults and
    serialisation are owned by the reflection database; this spec lists
    parameters, not every default. Some hidden fields (`MaxFrictionTorqueXml`,
    `SoftlockServoUponReachingTarget`) are deprecated or debug-only.
25. **`CanQuery` wording.** The `CanQuery` page says "CanCollide must be
    disabled for CanQuery to take effect", while also saying queries never
    include `CanQuery = false` parts. Canonical: `CanQuery` always gates
    unless `BruteForceAllSlow` or `RespectCanCollide` changes the rule; the
    first sentence is treated as a documentation error.
26. **MaxParts selection.** The original returns an unspecified subset when
    `MaxParts` truncates. Canonical: ascending `Ref`. Tests compare sets
    unless a vector explicitly asserts truncation.
27. **Overlap tolerance shape.** Canonical: box size grows by `2·Tolerance`,
    sphere radius by `Tolerance`, and `GetPartsInPart` expands the query
    shape uniformly. The engine's exact expansion may differ inside the
    `[0, 0.05]` range.
28. **Query snapshot timing.** Queries are defined against applied property
    values. A query issued from a touch handler during the physics dispatch
    sees the end-of-worldstep transforms; the original may expose mid-step
    state. Callers should not depend on this.
29. **Collision-group capacity and caller rules.** The page says the maximum
    is 32 but does not say whether `Default` is included. Canonical: 32
    includes `Default`, so 31 custom groups. Duplicate registration errors,
    names are non-empty NUL-free case-sensitive strings, and all mutators are
    server-only; only `Rename` and `Unregister` have a published client error.
30. **Bounds queries and rotated parts.** The pages say "bounding boxes" but
    do not say whether a rotated part is tested by its oriented box or by its
    world axis-aligned box. Canonical: the oriented box (`CFrame`, `E`) and
    SAT/distance tests against it. The engine may use a world AABB, which
    differs for rotated parts and for balls/cylinders with unequal axes.
31. **Air density default and profile.** The default is described only as
    "realistic sea-level air density"; the units page rounds it to 0.00129
    RMU/stud³. Canonical: `0.001225`, fixed below `Y = 0`, decaying to 5% at
    `Y = 100000`. The exact decay curve is not public and is out of scope
    until fluid forces are implemented.
32. **Convex decomposition and fidelity tuning.** The original's `Default`
    voxel decomposition and its HACD variant are not published, and
    `CollisionPrecision`/`Tunable` are not script-accessible. Canonical: the
    deterministic decomposition limits of 3.4.3.2 and `Tunable` treated as
    `PreciseConvexDecomposition`. Only piece counts within the stated limits,
    positive piece volumes, the qualitative concavity behaviour and the test
    vectors are compatibility requirements; the exact piece shapes are not.
    The hull vertex cap (2,048) is also a rustblox choice, like the original's
    own internal limits.
33. **`PartOperation` geometry source.** Serialized CSG bodies are not
    imported by this project. Canonical: a `PartOperation` with a mesh
    reference behaves as a `MeshPart`; otherwise it is a `Box` of `Size`.
    `ExtentsSize` and mass therefore use the box for imported unions.
34. **WorldModel collision-group registry.** 3.7.1 describes one registry per
    `WorldRoot`. Canonical for this revision: the physics provider owns a
    single matrix shared by the workspace and every `WorldModel`, because only
    the workspace has a simulated world. The original keeps a separate matrix
    per world; a `WorldModel` implementation must split it.
35. **CSG.** `UnionAsync`/`SubtractAsync`/`IntersectAsync` are declared but
    have no implementation: there is no CSG kernel. Their documented
    preconditions are checked and the call raises a dedicated typed error.
    Implementing them requires a new geometry subsystem, not a script-layer
    change.

## 6. Non-goals and compatibility notes

- **Original engine approximations.** The reference engine uses approximate
  cylinder collision, and its sleep/constraint solver parameters are not
  public. This spec fixes a clean-room model with exact primitive geometry.
  A test that requires bit-identical trajectories against the original is out
  of scope; tests assert the invariants and the vectors above.
- **Frame timing.** Do not duplicate the 240 Hz/16-step/adaptive rules here.
  `frame-pipeline.md` is authoritative; this spec's worldstep is the unit the
  solver receives.
- **Reflection.** Property types, names, tags and enum values come from
  `rbx-reflection`; this spec uses those names. `Full-API-Dump.json` is the
  pinned source [T1].
- **Replication.** Assembly root part, `RootPriority`, network ownership and
  touch locality are named here because they affect which peer simulates
  what, but the policy and wire format belong to `rbx-net`.
- **Script layer.** `RaycastParams`, `OverlapParams`, `RaycastResult`,
  `PhysicalProperties` and the constraint datatypes are script-facing values.
  Their Rust representation is not fixed by this spec; the script host must
  validate their fields by the rules in 3.11.5.
- **Terrain.** `Terrain` is a `BasePart` subclass and participates in
  collision groups and touch queries in the original. Until terrain geometry
  exists, `IgnoreWater` and terrain hits have no effect; a query never
  returns a `Terrain` instance.
- **Streaming.** A client may not have streamed a distant part, so a query
  may miss it. That is a replication/streaming property, not a query rule
  [S19].

## 7. Implementation notes (this repository)

`crates/rbx-physics` implements sections 3.2–3.11 without depending on
`rbx-dom`. Parts are plain records keyed by a creation-ordered `PartId`; the
instance-tree integration maps `BasePart` instances to those ids and resolves
query filter instances to part-id sets before calling the crate. The simulation
half has its own notes in 7.1.

- **Material rows and clamps.** The 45 rows of 3.3 are a `Material` enum with a
  `defaults()` row. `PhysicalProperties::clamped` applies the 3.2.1 ranges on
  assignment and on resolution. `blended_friction` and `blended_elasticity`
  return `0` for a zero combined weight (open question 2).
- **Size.** `Size` is clamped to `[0.001, 2048]` on creation or assignment;
  `physical_size` then raises each component to `0.05`. Volume, inertia,
  geometry, extents and query boxes all use the physical size.
- **Shapes.** Volumes and centres of mass are the formulas of 3.4. Block, ball,
  cylinder and capsule inertia tensors are diagonal. The wedge and
  corner-wedge tensors are integrated over the canonical solids of 3.4 and, about
  the centre of mass, carry the products of inertia those solids actually have;
  the "off-diagonal terms are zero in the local frame" sentence holds about the
  local origin for the wedge but not about its centre of mass. Following open
  question 23, the implementation pins mass and centre of mass for those two
  shapes, not inertia. The reserved capsule uses the section's volume with a
  closed-form cylinder-plus-hemispheres tensor.
- **Mesh collision bodies.** 3.4.3 is implemented as a `ConvexHull` value, a
  `TriangleMesh` value with a triangle BVH, a `CollisionFidelity` enum and a
  `PartCollision` body holding one to 32 hulls and, for the precise
  fidelities, the exact triangles. `PartDesc::collision` carries the body, so
  a part with a collision body reports its hull or mesh volume, centre of mass
  and inertia; parts without one keep the primitive path of 3.4. The builder
  scales unit positions by the physical size, validates finite vertices and
  indices, caps hull input at 2,048 points, and falls back to the box hull
  when no non-degenerate piece exists. Contacts, casts and exact overlaps
  iterate the convex pieces; rays use the exact triangles for the precise
  fidelities. The new hull contacts use the GJK/EPA segment described in 7.1.
- **Assemblies.** Joint activation follows 3.5.2 in ascending joint order; a
  joint made inactive by a cycle or by two anchored endpoints activates again
  once the conflict is removed. An anchored assembly's pose is projected from
  its anchored part through the active joints, which reproduces vectors A15–A17
  and updates part `CFrame`s without a solver. `Motor` is treated as a weld
  with its fixed frames; `CurrentAngle` is solver-owned. Writing `CFrame` moves
  the whole assembly rigidly; writing `Position` moves one part and records the
  new relative frame on active recorded-frame joints (A18, A19).
  `ApplyImpulse`, `ApplyImpulseAtPosition`, `ApplyAngularImpulse` and
  `GetVelocityAtPosition` are implemented from the assembly mass and inertia.
  Merging and splitting velocity blending (open question 14) is solver-owned.
- **Root selection and vector A4.** The 3.5.3 total order is used when an
  assembly is formed, but the selected root is kept while the assembly's part
  set is unchanged. Vector A4 requires this: after A1 is observed, setting the
  root's `Massless` to true must not make the other part the root, while vector
  A8 requires a non-massless part to win when the component is first formed
  with a massless part. A per-property total order cannot satisfy both, so the
  crate elects a root at formation or membership change and treats later
  `Massless`, `RootPriority`, size or name writes as derived-value updates.
  Callers that need a fresh election rebuild the component.
- **Collision groups.** The registry holds 32 slots including `Default`, reuses
  freed slots, and keeps the matrix with the slot through a rename. All mutators
  are server-side; the crate has no client concept and never checks a caller.
  Parts keep an unregistered name and resolve it to `Default` for both collision
  pairs and query filters. `CollisionGroupsAreCollidable` still returns `true`
  for an unregistered name, as 3.7.2 requires; the part-level resolver is a
  separate method.
- **Queries.** `QueryFilter::include`/`exclude` are resolved part-id sets:
  `None` means no restriction, `Some(empty)` includes nothing, and a part is a
  descendant-or-self root. The legacy `FilterDescendantsInstances`/`FilterType`
  union and `AddToFilter` live in the script host. Results are sorted by
  ascending id; `MaxParts` truncates after that order. Cast ties within `1e-4`
  pick the lower id. A ray that starts inside a part, and a cast shape that
  initially intersects a part, ignore that part. `Raycast` with `Margin > 0`
  becomes a sphere cast and is subject to the 256-stud radius cap; the
  15,000-stud ray cap still applies to its travel. Shape casts clamp travel to
  1,024 studs and are sized against 512 if they can grow. `SizeGradient` is
  applied over the (clamped) travel, which reproduces C4.
- **Bounds query world of 4.10.** The expected sets omit the query block `Q`,
  but 3.11.1 has no self-exclusion for bounds queries. The test world for O1–O3
  and O6–O14 therefore contains only `p1`–`p8`, and `Q` is added only for O4,
  O5, O15 and O16, where `GetPartsInPart` excludes it as the query part. An
  implementation returns `Q` from a bounds query when `Q` is an eligible part
  of the queried world; the vectors' expected sets should be read with that in
  mind.
- **Tolerances.** `1e-4` studs is the contact tolerance for collision pairs and
  for "touching counts" in overlap inclusion. The cast's initial-overlap test
  and conservative advancement use `1e-5`; a hit reports the first travel where
  the exact convex separation reaches that tolerance. Overlap tolerance is
  clamped to `[0, 0.05]` and applied as a uniform Minkowski expansion for
  `GetPartsInPart`, `size + 2·Tolerance` for a box, and `radius + Tolerance` for
  a sphere.
- **Support points.** For a direction with exact-zero components, a polyhedral
  shape returns the centroid of its support face or edge as the GJK support
  point. Every point of a support set is valid; the centroid choice keeps flat
  and edge contacts convergent.
- **Out of scope here.** Terrain is not modelled, so `IgnoreWater` has no
  effect and no query returns a terrain cell. Gravity, the fall plane, touch
  state, sleep, collision response and the constraint catalogue live in the
  crate and are described in 7.1.
- **Script-layer mapping (`player::engine`).** `PhysicsWorldProvider`
  implements the `WorldQueries` trait of `docs/spec/script-host.md` section
  14.6. It mirrors every `BasePart` that descends from the `Workspace` service,
  skipping `Terrain` and nested `WorldModel` subtrees, and mirrors the rigid
  joints that connect those parts: `Weld` and its subclasses, `Motor`,
  `Motor6D`, `Snap`, `Glue`, `WeldConstraint`, and `RigidConstraint` resolved
  through its two attachments' parent parts. A part's class chooses the shape
  for the wedge classes and `Part.Shape` for plain parts; other `BasePart`
  classes start as blocks.
- **Engine defaults.** Physical defaults (`CanCollide`, `CanQuery` and
  `CanTouch` true, `CollisionGroup` `"Default"`, `Material` Plastic, `Part`
  `Size` `(4, 1, 2)`, joint `Enabled` true) come from the curated default
  overrides in the reflection database; see `docs/spec/reflection.md`.
- **Lazy reconciliation.** The provider walks the tree before every query and
  every derived-property read and applies only the fields that differ from
  its previous DOM-derived snapshot. It therefore observes every mutation made
  through the tree without installing a second emission observer; the script
  host already owns the tree's observer. Physics-computed assembly poses are
  not overwritten while the DOM frames are unchanged.
- **CFrame writes.** A `CFrame` write moves a whole assembly in the engine.
  When a mirrored part's DOM `CFrame` changes, the provider drops its mirrored
  joints, applies each changed frame as a single-part move, and rebuilds the
  joints afterwards. This keeps a loaded scene on its serialized frames and
  lets a script move an assembly through one part.
- **Filter resolution.** `IncludeInstances`/`ExcludeInstances` roots are
  resolved descendant-or-self against the mirrored parts before the query. An
  empty include set returns no candidates; exclusion wins; an unregistered
  query collision group behaves as `Default`. The legacy
  `FilterDescendantsInstances` list is unioned at the script boundary as
  described in `script-host.md` section 14.6.
- **Material result.** A `RaycastResult.Material` starts from the physics
  material row and is mapped back to `Enum.Material` by name, so the result is
  the declared item rather than an arbitrary enum with the same numeric
  value.
- **Script-layer tests.** `crates/player/tests/physics_queries.rs` runs a Luau
  probe through `player::engine` and through `player run` on an `rbxlx`
  fixture. It covers a raycast's instance, position, normal, distance and
  material; include/exclude filtering; `GetPartsInPart`; and the assembly mass,
  center of mass, root part and `GetMass` of a welded pair.

### 7.1 Simulation implementation (this revision)

The simulation half is a hand-written sequential-impulse solver on the crate's
own support functions; it adds no dependency. Rapier was evaluated and
rejected: the weighted per-pair friction/elasticity blend of 3.3 cannot be
expressed through per-collider combine rules, the rigid bodies are assemblies
whose non-diagonal inertia and part offsets come from 3.5, and the sleep,
touch and wake rules of 3.8 and 3.10 are observable engine behaviour rather
than a generic rigid-body library's policy.

The convex query layer is split into GJK and EPA. GJK computes separation
distance and witness points for shape casts and exact overlaps; EPA takes an
intersection simplex and expands it to the least-penetration face for contact
normals. A degenerate GJK simplex (exact support ties on a box corner) falls
back to a polytope seeded from supports in 26 directions, and the
separating-axis path covers touching and shallow pairs (3.4.3.3).

- **Worldstep and schedule.** `BASE_TIMESTEP` is `1/240 s` and a frame runs at
  most `MAX_WORLDSTEPS_PER_FRAME` (16) worldsteps. `World::step(sim_delta)`
  accumulates the delta at 1/240 s resolution, floors it to whole worldsteps
  and discards the remainder when the cap is reached, exactly as
  `frame-pipeline.md` requires; `World::step_worldsteps(count)` runs an exact
  count (also capped) without touching the accumulator. `PhysicsSteppingMethod`
  resolves `Default` to `Adaptive`; an island advances at its `SolverRate`
  (240 Hz by default), a due 120 Hz island advances `2/240 s`, a due 60 Hz
  island `4/240 s`, and mechanisms joined by constraints or contacts use the
  highest rate involved. `World::set_island_rate` exposes the per-island
  choice; automatic rate selection remains a host policy.
- **Integration.** Semi-implicit Euler: the velocity gains `g·dt`, moves the
  centre of mass, and the orientation advances by `|ω|·dt` about `ω`. A free
  fall from rest after `n` steps has velocity `-g·n·dt` and displacement
  `-g·dt²·n(n+1)/2`; the spec pins only the velocity, so this integrator is the
  canonical one. Gravity is an acceleration, independent of mass; anchored
  assemblies ignore it. There is no drag or angular damping.
- **Contact generation.** Ball–ball, ball–capsule and ball–solid are analytic
  (the solid's closest surface point and outward normal). Every other pair
  uses a separating-axis test over the face normals and edge directions of both
  solids; a cylinder or capsule adds radially sampled directions around its
  axis and the best angle is refined by a local search, because a curved side
  has no finite face set. The axis with the largest projection gap is the
  contact normal. Contact points come from the support feature on the contact
  side, clipped by the other surface and its lateral extent, giving the
  four-point manifold of a box on a box, one or two points on a curved side,
  and four rim points on a cylinder cap. Inner shapes such as a cylinder side are therefore exact up to the
  angle refinement (well below `1e-4` studs for the vectors here); the exact
  cylinder support function is used throughout, not a polygonised cylinder.
- **Contact response.** Friction and elasticity are the 3.3 blends of the
  specific part pair. Normal impulses of a manifold are solved together as a
  small linear complementarity problem with an active set: a per-point
  Gauss–Seidel sweep is too slow to converge when four corners of a resting box
  couple through the body rotation, which showed up as jitter and a body that
  never slept. Friction is solved per point against `μ·λ_normal` along two
  tangents. Restitution applies only when the approach speed exceeds
  `1 stud/s`; slower contacts settle without a bounce. Penetration is removed
  by a position-only correction with `5e-4 studs` of slop, not by a velocity
  bias, so a resting assembly's post-solve velocity and acceleration stay below
  the sleep thresholds. Twelve velocity iterations and three projection
  iterations are used.
- **Assemblies as bodies.** One body per assembly: centre of mass, orientation
  from the root part, world inverse inertia from the assembly tensor, and one
  local frame per part. Poses are written back to the part records after the
  frame's worldsteps, so queries and touch state see end-of-frame transforms.
  Body and offset rotations are orthonormalised on every rebuild; without that,
  the float drift of a rotating assembly compounded through `inverse·frame`.
  When a rigid joint merges assemblies whose parts carried different
  velocities, the merged velocity is the mass-weighted mean linear velocity and
  the inertia-weighted mean angular velocity about the new centre of mass; a
  split leaves each assembly with its old velocity (Decision 3.5.5).
- **Sleep.** The thresholds of 3.10.1, a `0.5 s` dwell, and `GetNumAwakeParts`
  counting awake (not sleep-checking or sleeping) assemblies. "Acceleration" is
  the change in the post-solve velocity per simulated second, which is what
  lets a body resting on a floor qualify even though gravity acts every step.
  Actuated constraints connected to an assembly halve the two velocity
  thresholds (Decision 3.10.4). Sleeping bodies are static in the solve; their
  contacts are still generated, and a contacting awake assembly faster than
  `1 stud/s` wakes them. Sleep-checking follows active constraints and uses the
  0.48/0.59 neighbour thresholds; a constrained awake neighbour that is slower
  keeps the assembly checking, and a sleeping neighbour returns it to
  sleeping. Anchored assemblies are always `Sleeping` and never counted.
  Velocities are zeroed when an assembly falls asleep.
- **Touch.** Pair state is keyed by the ordered id pair and holds only "exact
  contact", "bounds overlap" and "Touched outstanding" flags. A disallowed pair
  (`CanTouch` false, a `NoCollisionConstraint`, a non-colliding group when
  `TouchesUseCollisionGroups` is true, or the same assembly) is cleared
  silently. `Touched` fires when exact contact starts; `TouchEnded` only when
  the bounds separate and a `Touched` is outstanding, so contact loss while the
  bounds still overlap does not end the touch and re-contact fires `Touched`
  again (C7). Transitions are collected over the frame's worldsteps,
  `Touched`/`TouchEnded` on the lower id first, pairs ordered by (lower id,
  higher id). Teleports (`set_cframe`, `set_position`, size or shape writes and
  part creation) update the cached state silently and clear the outstanding
  flag, so no event is raised; `GetTouchingParts` is a live snapshot requiring
  `CanCollide` on both parts and no `NoCollisionConstraint`. Gravity, the fall
  plane and touch use the part position, not the assembly centre.
- **Fall plane.** Removal happens once at the end of a `step` call, not between
  its worldsteps, and the report lists the removed ids in ascending order.
  Anchored parts are removed by the height check; the dom layer performs the
  `Parent = nil` write and the "last part in a model" cleanup of 3.6.1 (G12).
- **Constraint catalogue.** This revision implements `BallSocketConstraint`
  (coincident origins, optional tilt cone and twist range), `HingeConstraint`
  (origin plus two perpendicular angular locks, limits, motor and servo),
  `PrismaticConstraint` (two perpendicular linear locks, a full rotation lock,
  limits, motor and servo), `RopeConstraint` (maximum distance; the winch is a
  one-way pull), `RodConstraint` (fixed distance), `SpringConstraint` (stiffness,
  damping, force cap, optional length limits), `AlignPosition`,
  `AlignOrientation`, `LinearVelocity`, `AngularVelocity`, `VectorForce` and
  `Torque`. Attachments are plain frames on a part (`Bone` is the same type).
  Every constraint is inactive when a link is missing, when the two links are
  on one assembly, or when a two-attachment class lacks its second link.
  Limits and targets use degrees, motor angular velocities radians per second.
  Servo laws are solver-owned: the target is clamped to the limits, the desired
  rate is `responsiveness × error` clamped by the speed property, and the
  impulse is capped by the force/torque property; motor acceleration caps are
  converted to an impulse through the effective mass. Reaction flags apply the
  equal and opposite impulse or torque to the second assembly. Distance
  constraints clamp exactly in the projection pass, so a rope never stays
  measurably longer than its length. The `Constraint.active` flag is refreshed
  by every step; `World::constraint_active` answers the same question directly.
- **Angle and position signs.** `CurrentAngle` is the twist of
  `Attachment0⁻¹·Attachment1` about `Attachment0`'s X axis, in degrees;
  `CurrentPosition` is the anchor offset projected on that axis, in studs;
  positive motor velocity increases the angle or the position. These
  conventions are canonical because the public pages do not state them.
- **Defaults.** Constraint defaults are canonical and usable (for example a
  `10000` RMU·stud²/s² torque cap for the hinge and align servos) rather than
  the engine's unpublished values; serialisation defaults remain owned by the
  reflection database (open question 24).
- **Determinism.** Bodies, part pairs and constraints are visited in ascending
  id order; every ordered container is a `Vec` or a `BTreeMap`/`BTreeSet`, never
  a hash-map iteration. Manifold points follow the support-feature order.
  Repeated runs of the same scene are asserted bit-identical in the crate's
  tests.
- **Vector caveats.** T1's "`Touched` exactly once" holds only when the
  blended elasticity is zero. With the material table's Plastic row the blend
  is `0.5`, the block bounces, loses exact contact and fires `Touched` again,
  which 3.8.1 and C7 explicitly allow; the T1 harness should use zero
  elasticity (the crate's test does). J4, J5, J10–J12 assert steady states only;
  the intermediate motor and servo trajectories are solver-owned.
- **Not in this revision.** `CylindricalConstraint`,
  `TorsionSpringConstraint`, `UniversalConstraint`, `PlaneConstraint`,
  `AnimationConstraint` and the deprecated body movers (`BodyPosition`,
  `BodyGyro`, `BodyVelocity`, `BodyAngularVelocity`, `BodyForce`,
  `BodyThrust`, `RocketPropulsion`) are not simulated. `RigidConstraint` is
  the assembly-forming `JointKind::RigidConstraint`, `NoCollisionConstraint`
  is the pair filter of 3.7, and `Motor` remains a rigid joint whose
  `CurrentAngle` is solver-owned but not actuated.

- **Constraint impulses.** The solver threads one `ConstraintImpulse` record
  per prepared constraint through the worldstep. `apply_forces` and the
  velocity iterations accumulate the linear impulses a constraint applies to
  each linked assembly plus their moments about the assembly's centre of mass;
  position projection is excluded. `World::constraint_impulse` returns the
  record of the latest worldstep, rebuilt each step, and
  `ConstraintImpulse::force`/`torque` divide by the step's `delta`. The script
  layer maps `bodyId` 0/1 to the two records and reads the zero vector for
  every other id.
- **Inverse kinematics.** `rbx_physics::ik` is a pure CCD solver over world
  frames (`IK_MAX_ITERATIONS = 64`, `IK_TOLERANCE = 1e-3` studs). Its rotations
  use `atan2(|a×b|, a·b)` rather than `acos(a·b)`; the f32 cosine of a
  near-parallel pair rounds to one before the angle is negligible, which would
  stall the final passes above the tolerance. The chain is resolved by the
  provider from the rigid-joint graph, so an R15-style flat part hierarchy and
  a nested bone hierarchy both resolve. The script host solves every enabled
  control once per frame, after the animation pass and before the physics
  step, and keeps the solved frames for the node getters. The solved pose is
  reported by those getters; it is not written back to part `CFrame`s, because
  the engine's IK layers the pose under the physical assemblies rather than
  teleporting them.
- **Script tests for this slice.** `crates/player/tests/constraint_api.rs`
  exercises the attachment axes, the bone rest/transformed frames, the IK
  chain and target getters and the debug force read-back through a real place
  and frame loop; `crates/rbx-physics/tests/constraint_impulses.rs` and
  `inverse_kinematics.rs` pin the solver-level vectors of 4.12.

## 8. Frame-loop integration (this revision)

This section is implementation notes, like section 7. It fixes how
`crates/player/src/engine` drives section 7.1's simulation from the scheduler
frame described in `frame-pipeline.md`.

- **Entry point.** `PhysicsWorldProvider` is both the `WorldQueries`
  implementation and the frame's physics step. `Engine` installs it as the
  query provider for every context kind and as the step hook for server and
  plugin contexts. The hook runs at row 5, after `Stepped`/`PreSimulation` and
  their drain, and before `PostSimulation`.
- **Reconciliation before the step.** The hook walks the tree and mirrors what
  changed since the previous walk: parts (including `CFrame` and the two
  assembly velocity properties), rigid joints, `Attachment` frames, mechanical
  constraints and movers, `NoCollisionConstraint` pairs, and
  `Workspace.Gravity`, `FallenPartsDestroyHeight` and `FallHeightEnabled`.
  `TouchesUseCollisionGroups` and `PhysicsSteppingMethod` are not
  script-readable through the DOM, so the world keeps its documented defaults
  (touch filtering off, adaptive stepping).
- **Write-back.** After the world's worldsteps, every part whose pose or
  assembly velocity differs from the provider's DOM-derived snapshot produces
  a property write for `CFrame`, `AssemblyLinearVelocity` and
  `AssemblyAngularVelocity`. The snapshot is updated as each write is
  produced, so the next frame compares against the simulated value, never the
  pre-step one; a simulated move is therefore not mistaken for a teleport and
  does not reset touch state.
- **Script writes win.** Each write carries the value the step started from.
  The host skips a write whose property no longer holds that value, which is
  what happens when a `Changed` handler or a later script write changed the
  tree during the same row. The skipped property is then reconciled on the next
  walk as an ordinary script write (a `CFrame` write takes the teleport path).
- **Velocities.** `AssemblyLinearVelocity` and `AssemblyAngularVelocity` reads
  and writes are ordinary reflected properties. A write is mirrored onto the
  whole assembly before the next step; the step's results are written back to
  every part, so all parts of an assembly read the same value. Velocity
  properties are `NotReplicated`; a client replica does not receive them.
- **Touches.** The simulation's contact transitions collected over the frame's
  worldsteps are dispatched once, after write-back and before the row-5 drain.
  Each transition fires the named part's `Touched` or `TouchEnded` with the
  other part as its only argument, in the crate's deterministic order (lower
  id first, pairs by `(lower, higher)`). A transition naming a part removed by
  the fall plane is dropped.
- **Constraint mirroring.** The constraints the reflection database exposes are
  mirrored through their `Attachment0`/`Attachment1` instances:
  `BallSocketConstraint`, `HingeConstraint`, `PrismaticConstraint`,
  `RopeConstraint`, `RodConstraint`, `SpringConstraint`, `AlignPosition`,
  `AlignOrientation`, `LinearVelocity`, `AngularVelocity`, `VectorForce` and
  `Torque`. Each class's reflected property names feed the corresponding
  `rbx-physics` parameter struct; an absent property keeps that struct's
  canonical default, and an enum value outside the reflected range also keeps
  it. `Vector2` properties (`PlaneVelocity`, `MaxPlanarAxesForce`) map to
  `(x, y, 0)`. Motor and angular-velocity parameters stay in radians per
  second, limits and servo targets in degrees, matching section 3.9.1.
  Constraints are rebuilt when their parameters or attachments change, and
  removed when the instance or every attachment disappears. `Active`,
  `CurrentAngle`, `CurrentPosition` and `CurrentDistance` are not written back.
- **No-collision exceptions.** `NoCollisionConstraint` mirrors `Part0`, `Part1`
  and `Enabled` directly; a disabled or incomplete instance removes the
  exception.
- **Workspace defaults.** The reflection database materialises a type-zero
  default for every property without a curated override, including
  `Workspace.Gravity = 0`, `FallenPartsDestroyHeight = 0` and
  `FallHeightEnabled = false`. At engine construction, and only while the
  reflected default still is that placeholder, the provider replaces those
  values in the tree with section 3.6's documented defaults (`196.2`, `-500`,
  enabled) before any script boots. Once curated overrides exist, the patch is
  a no-op. `FallHeightEnabled` is patched only when
  `FallenPartsDestroyHeight` is also untouched, so a place that disabled the
  plane and carries a real height keeps its setting. Consequence: a serialised
  type-zero value is indistinguishable from an omitted one (Decision, recorded
  here); a script write after construction, including `Gravity = 0`, is always
  honoured because the patch never runs again.
- **Fall plane removal.** The crate reports the removed part ids in ascending
  order. The provider drops their mirrors and returns the part references
  followed by every `Model` ancestor that has no `BasePart` descendant outside
  the fallen set. The host applies each as a `Parent = nil` write, nearest part
  first, so no `Destroying` fires; ordinary ancestry signals do.
- **Impulses.** `ApplyImpulse`, `ApplyImpulseAtPosition` and
  `ApplyAngularImpulse` mirror section 3.2's operations onto the world and
  immediately write the resulting `AssemblyLinearVelocity` and
  `AssemblyAngularVelocity` back to the part, so a read in the same script call
  observes them. A part outside the mirrored workspace raises the typed
  invalid-argument error, like the other provider methods.
- **Authority.** Only server and plugin hosts run the hook. A client context
  installs the query provider and no step hook; in a `Session` the server
  simulates and clients observe replicated `CFrame` values. There is no client
  prediction or local ownership in this revision.
- **Determinism.** The walk is tree preorder, parts are written in ascending
  creation id, touch events keep the crate's order, and every provider-side
  set is visited in a deterministic order. The integration tests assert fixed
  numbers, not elapsed time.
- **Tests.** `crates/player/tests/physics_simulation.rs` runs through
  `player::engine`: a block dropped onto an anchored baseplate rests at
  `Y = 1.0` within `0.02` and stays there; one `Touched` and one `TouchEnded`
  dispatch on a lift-off; a hinge motor reaches about `5 rad/s`; a `Gravity`
  write takes effect mid-run; impulses and velocity writes are visible
  immediately; a part below the plane and the model it emptied are detached;
  and a `Session` server reports falling velocity while its client reports zero
  velocity and the same replicated pose. The same place runs through
  `player run` on an `rbxlx` fixture and prints the landed `Y`.
