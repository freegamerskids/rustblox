# Rendering: camera, parts, lighting and post effects

Status: draft for implementation. This file is the contract for `rbx-render`
and for the render hand-off described by `frame-pipeline.md`.

## 1. Scope

This spec covers the observable appearance of the 3D world:

- the camera: `CameraType`, `FieldOfView` and `FieldOfViewMode`, `CFrame`,
  `Focus`, `ViewportSize`, `ProjectionType`, `NearPlaneZ`, `ViewStretch`,
  `HeadLocked`/`HeadScale`, and the screen-space methods
  `WorldToScreenPoint`, `WorldToViewportPoint`, `ScreenPointToRay` and
  `ViewportPointToRay`;
- primitive `Part` shapes and their meshes: block, ball, cylinder, wedge,
  corner wedge, plus the compatibility `Capsule` value;
- part appearance: `Size`, `CFrame`, `Color`, `BrickColor`, `Transparency`,
  `LocalTransparencyModifier`, `Reflectance`, `CastShadow`, `Material` as a
  visual category, and the per-face surface styles;
- `MeshPart`, `SurfaceAppearance`, `SpecialMesh` and the legacy scaled mesh
  types, at the level of what is drawn and how it is scaled;
- `Decal` and `Texture` placement: face mapping, UV orientation, tiling,
  offsets, rotation, tint, transparency and `ZIndex`;
- global lighting: `Ambient`, `OutdoorAmbient`, `Brightness`, `ClockTime`,
  `GeographicLatitude`, `GlobalShadows`, `ShadowSoftness`,
  `ColorShift_Top`/`ColorShift_Bottom`, exposure and environment scales;
- the sun and moon direction model, sun/moon radiance and the sky;
- the lighting technology tiers and quality levels that gate visual features;
- fog (`FogStart`, `FogEnd`, `FogColor`) and `Atmosphere`;
- local lights: `PointLight`, `SpotLight`, `SurfaceLight`, their `Range`,
  `Brightness`, `Angle`, `Face`, `Shadows` and the falloff model;
- transparency sorting and the blending order of opaque, transparent,
  decal and highlight layers;
- post effects: `ColorCorrectionEffect`, `BloomEffect`, `BlurEffect`,
  `SunRaysEffect` and `DepthOfFieldEffect`, at parameter level;
- `Sky` and `Highlight`;
- the render-frame hand-off from `frame-pipeline.md`.

Out of scope:

- the exact shader code, shader constants and texture assets of the original
  engine; where only those define a result, this spec defines a canonical
  model and marks it **rustblox choice**;
- terrain, clouds, particles, beams, trails, smoke/fire, UI, `ViewportFrame`,
  `SurfaceGui`, `BillboardGui` and text rendering;
- solid modeling (`UnionOperation`, `IntersectOperation`,
  `SubtractOperation`, `PartOperation`), `EditableMesh` and runtime mesh
  generation;
- animation, skinning, bones and character appearance beyond the part
  transforms and meshes they move;
- audio-visual synchronisation, camera shake and the default player input
  bindings;
- GPU details, anti-aliasing choice, texture compression, asset download and
  streaming policy;
- the replication and property semantics of the properties above; those are
  owned by `dom-instance.md`, `reflection.md` and `net-replication.md`.

## 2. Sources

### 2.1 Public documentation

The Creator Documentation snapshot is commit
`8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10), the same snapshot
used by the other specs in this directory.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, `Camera` class reference: <https://create.roblox.com/docs/reference/engine/classes/Camera> | Camera properties, defaults, `FieldOfView` range, `Focus`, `ViewportSize`, GUI-inset rules, and the projection methods |
| S2 | Roblox Creator Hub, `FieldOfViewMode` enum: <https://create.roblox.com/docs/reference/engine/enums/FieldOfViewMode> | Which field-of-view angle is held constant on viewport resize |
| S3 | Roblox Creator Hub, `CameraType` enum: <https://create.roblox.com/docs/reference/engine/enums/CameraType> | The eight camera modes and their one-line behaviours |
| S4 | Roblox Creator Hub, `Lighting` class reference: <https://create.roblox.com/docs/reference/engine/classes/Lighting> | Property meanings, `ClockTime`/`TimeOfDay`, `GeographicLatitude`, sun/moon methods, `GlobalShadows`, `ShadowSoftness`, `Technology`, `LightingStyle`, `PrioritizeLightingQuality` and the `LightingChanged` caveats |
| S5 | Roblox Creator Hub, *Global lighting* guide: <https://create.roblox.com/docs/environment/lighting> | Ambient versus outdoor ambient, colour shifts, brightness, exposure, shadow softness and the appearance properties |
| S6 | Roblox Creator Hub, `LightingStyle` enum: <https://create.roblox.com/docs/reference/engine/enums/LightingStyle> | `Realistic` and `Soft` visual intent |
| S7 | Roblox Creator Hub, `Technology` enum: <https://create.roblox.com/docs/reference/engine/enums/Technology> | Lighting technology tiers and the deprecation note |
| S8 | Roblox Creator Hub, `BasePart` class reference: <https://create.roblox.com/docs/reference/engine/classes/BasePart> | `Color`, `Transparency`, `Reflectance`, `CastShadow`, `Material`, `LocalTransparencyModifier` formula |
| S9 | Roblox Creator Hub, `Part` class reference: <https://create.roblox.com/docs/reference/engine/classes/Part> | The five primitive shapes and the `PartType` values |
| S10 | Roblox Creator Hub, `PartType` enum: <https://create.roblox.com/docs/reference/engine/enums/PartType> | Shape names and values, including `Capsule` |
| S11 | Roblox Creator Hub, `DataModelMesh` class reference: <https://create.roblox.com/docs/reference/engine/classes/DataModelMesh> | `Offset`, `Scale`, `VertexColor` and the per-mesh-type scaling rules |
| S12 | Roblox Creator Hub, `SpecialMesh` class reference: <https://create.roblox.com/docs/reference/engine/classes/SpecialMesh> | `MeshType` behaviour and the differences from `MeshPart` |
| S13 | Roblox Creator Hub, `MeshPart` class reference: <https://create.roblox.com/docs/reference/engine/classes/MeshPart> | `MeshId`, `TextureID`, `RenderFidelity`, `DoubleSided`, `MeshContent`, `TextureContent` |
| S14 | Roblox Creator Hub, `SurfaceAppearance` class reference: <https://create.roblox.com/docs/reference/engine/classes/SurfaceAppearance> | PBR map roles, `Color`, `AlphaMode` and `ResampleMode` |
| S15 | Roblox Creator Hub, `Decal` class reference: <https://create.roblox.com/docs/reference/engine/classes/Decal> | Face placement, `Color3`, `Transparency`, `Rotation`, `UVScale`, `UVOffset`, `ZIndex`, PBR map properties |
| S16 | Roblox Creator Hub, `Texture` class reference: <https://create.roblox.com/docs/reference/engine/classes/Texture> | Repeating placement, `StudsPerTileU/V`, `OffsetStudsU/V` |
| S17 | Roblox Creator Hub, `FaceInstance` class reference: <https://create.roblox.com/docs/reference/engine/classes/FaceInstance> | `Face` selects the parent face |
| S18 | Roblox Creator Hub, `SurfaceType` enum: <https://create.roblox.com/docs/reference/engine/enums/SurfaceType> | The ten surface styles and their visible motifs |
| S19 | Roblox Creator Hub, `Light` class reference: <https://create.roblox.com/docs/reference/engine/classes/Light> | Shared light properties and defaults |
| S20 | Roblox Creator Hub, `PointLight` class reference: <https://create.roblox.com/docs/reference/engine/classes/PointLight> | Point-light parenting and `Range` |
| S21 | Roblox Creator Hub, `SpotLight` class reference: <https://create.roblox.com/docs/reference/engine/classes/SpotLight> | Cone with spherical base, `Angle`, `Face` and attachment-axis rule |
| S22 | Roblox Creator Hub, `SurfaceLight` class reference: <https://create.roblox.com/docs/reference/engine/classes/SurfaceLight> | Face-emitted light, `Angle`, `Range`, attachment equivalence |
| S23 | Roblox Creator Hub, *Light sources* guide: <https://create.roblox.com/docs/effects/light-sources> | Range and brightness meaning, spotlight maximum `Angle = 180`, surface-light angle behaviour |
| S24 | Roblox Creator Hub, *Post-processing effects* guide: <https://create.roblox.com/docs/environment/post-processing-effects> | Effect parenting, enabled rule, effect descriptions and the color-grading preset |
| S25 | Roblox Creator Hub, `ColorCorrectionEffect` class reference: <https://create.roblox.com/docs/reference/engine/classes/ColorCorrectionEffect> | `Brightness`, `Contrast`, `Saturation`, `TintColor`, `ColorLutIntensity` |
| S26 | Roblox Creator Hub, `BloomEffect` class reference: <https://create.roblox.com/docs/reference/engine/classes/BloomEffect> | `Intensity`, `Size`, `Threshold` |
| S27 | Roblox Creator Hub, `BlurEffect` class reference: <https://create.roblox.com/docs/reference/engine/classes/BlurEffect> | Gaussian blur, `Size`, single-effect rule |
| S28 | Roblox Creator Hub, `SunRaysEffect` class reference: <https://create.roblox.com/docs/reference/engine/classes/SunRaysEffect> | `Intensity` and `Spread`, occlusion by world objects |
| S29 | Roblox Creator Hub, `DepthOfFieldEffect` class reference: <https://create.roblox.com/docs/reference/engine/classes/DepthOfFieldEffect> | `FocusDistance`, `InFocusRadius`, `NearIntensity`, `FarIntensity` |
| S30 | Roblox Creator Hub, `Highlight` class reference: <https://create.roblox.com/docs/reference/engine/classes/Highlight> | `Adornee`, `DepthMode`, fill and outline colours/transparency, the 255-instance limit |
| S31 | Roblox Creator Hub, `Sky` class reference: <https://create.roblox.com/docs/reference/engine/classes/Sky> | Six-face skybox, celestial bodies, angular sizes, `StarCount`, `SkyboxOrientation` |
| S32 | Roblox Creator Hub, `Atmosphere` class reference: <https://create.roblox.com/docs/reference/engine/classes/Atmosphere> | `Color`, `Decay`, `Density`, `Offset`, `Glare`, `Haze`, `StartDistance`; fog properties are hidden when it is present |
| S33 | Roblox Creator Hub, *Textures and decals* guide: <https://create.roblox.com/docs/parts/textures-decals> | Decal stretching versus texture repeating, scale, offset, resampling |
| S34 | Roblox Creator Hub, `Material` enum: <https://create.roblox.com/docs/reference/engine/enums/Material> | Material names, values and which apply to parts |
| S35 | Roblox Creator Hub, `NormalId` enum: <https://create.roblox.com/docs/reference/engine/enums/NormalId> | Face names and axis meanings |
| S36 | Roblox Creator Hub, `AlphaMode` enum: <https://create.roblox.com/docs/reference/engine/enums/AlphaMode> | Surface-appearance alpha modes |
| S37 | Roblox Creator Hub, `RenderFidelity` enum: <https://create.roblox.com/docs/reference/engine/enums/RenderFidelity> | Automatic, Precise and Performance detail levels |

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041`, as recorded in the generated `rbx-reflection` database | Exact property names, enum names and values, tags, and defaults where the public docs are silent |

Only functional facts (names, types, enum values, flags and defaults) were taken
from the tracker. No description text, asset, shader or directory outside the
allowed list in `AGENTS.md` was used.

### 2.3 Public observations

These are used only where the reference documentation is silent or ambiguous.
They are not treated as guarantees.

| Key | Observation |
|:---:|:------------|
| C1 | *Real Sun Path* release thread, 2023-04-06: reports that the default sun path is a fixed-tilt circle, that `GeographicLatitude` behaves like an axial-tilt control rather than a true latitude, and that year-round day-length variation is not modelled by the base `Lighting` time controls: <https://devforum.roblox.com/t/real-sun-path-realistic-sun-movement-and-longershorter-days/2275337> |
| C2 | Developer Forum reports of transparent-object ordering: transparent objects are sorted by view-space depth but rendered as whole objects, so intersecting transparent geometry and self-overlapping meshes can blend incorrectly: <https://devforum.roblox.com/t/cant-render-leaves-in-correct-order-the-ones-in-the-back-render-ontop-of-those-close/493399> and <https://devforum.roblox.com/t/incorrect-rendering-for-intersecting-transparent-parts/1662217> |
| C3 | `docs/spec/frame-pipeline.md` in this repository: the render step starts after `PreRender` and its deferred drain; the asynchronous render may overlap the next scheduler frame |

Where this document says **rustblox choice**, the public sources do not define
the result, or define it only through shader code or assets that this project
may not use. The choice is the canonical rustblox behaviour.

## 3. Behaviour

### 3.1 Render-frame hand-off

The scheduler owns the render hand-off. `frame-pipeline.md` §3.5 places it at
row 13: after `BindToRenderStep` callbacks, `RenderStepped`, `PreRender` and
the `PreRender` resumption point have finished, the client issues an
asynchronous render. The renderer receives an immutable snapshot:

| Field | Content |
|:------|:--------|
| `frame_index` | Monotonic client render counter, starting at 0 for the first rendered frame |
| `frame_delta` | The same wall-clock inter-frame duration passed to `PreRender` and `RenderStepped`, in seconds |
| `camera` | The `Camera` currently assigned to `Workspace.CurrentCamera`, or no render when `nil` |
| `scene` | All drawable instances reachable from `Workspace` under the rules in §3.4 |
| `lighting` | The `Lighting` service state, its `Sky`/`Atmosphere` children, and the post-effect children of `Lighting` and the current `Camera` |
| `viewport` | Fullscreen pixel size, device-safe viewport size, GUI inset and device inset (§3.3.7) |
| `quality` | The active render quality level and the resolved lighting tier (§3.8.4) |

The snapshot is a copy of the property values that affect drawing. The
renderer does not read the live `DataModel` during drawing, does not run Luau
callbacks and does not mutate the `DataModel`. A property written after the
snapshot is visible to the next render, not to the one already issued.

**rustblox choice:** the renderer does not interpolate transforms. It draws the
latest simulation state that was in the snapshot. The original client can
interpolate some animated transforms; `frame-pipeline.md` deliberately leaves
that out of its contract. `frame_delta` is available for animation or motion
blur, but no effect in this spec requires it.

A render may still be in flight when the next scheduler frame starts. The
renderer keeps at most one in-flight render per viewport; a newer snapshot may
replace a pending one, and the replaced frame is still observed by
`PreRender` and its deferred queue. A render must not block the scheduler
beyond the asynchronous hand-off. On a server there is no render hand-off and
no drawing.

### 3.2 Coordinates, units and colour

The conventions are the ones fixed by `math-vectors.md` and `math-cframe.md`:

- Y is up. A `CFrame`'s `LookVector` is its local negative Z axis; its
  `RightVector` is local +X and its `UpVector` is local +Y.
- Positions and sizes are in studs. Distances in this spec are in studs unless
  stated otherwise.
- `CFrame` angles are in radians; `Part.Orientation` and
  `Sky.SkyboxOrientation` are in degrees; light `Angle`, camera
  `FieldOfView` and sky angular sizes are in degrees.
- A `Color3` component is a linear radiance value in `[0, 1]` after the
  host's conversion. The final displayed colour is sRGB-encoded. This is a
  **rustblox choice**; the public docs do not define the colour space of
  `Color3`.
- Floating-point comparisons in the test vectors use `1e-6` absolute error
  unless a larger tolerance is stated. Camera angle comparisons use `1e-4`
  degrees.

The camera looks along its `CFrame.LookVector`. A point is in front of the
camera when its view-space depth is positive. The near clipping distance is
`-Camera.NearPlaneZ`; the default is `0.5` studs.

### 3.3 Camera

#### 3.3.1 Camera properties

| Property | Type | Default | Rendering contract |
|:---------|:-----|:--------|:-------------------|
| `CFrame` | `CFrame` | `lookAt((0, 20, 20), (0, 0, 0))` | Position and orientation used for the render, except for the VR head offset in §3.3.4 |
| `CameraType` | `CameraType` | `Fixed` on a raw new `Camera`; the default player controller sets `Custom` | Selects the default camera-controller behaviour in §3.3.5 |
| `CameraSubject` | `Instance?` | `nil` | Subject followed by the default controller; setting `nil` reverts to the previous value |
| `Focus` | `CFrame` | `CFrame.new(0, 0, -5)` | Priority point for lighting, shadows and level of detail; only its position is used |
| `FieldOfView` | `float` | `70` | FOV magnitude in degrees for the active `FieldOfViewMode`; clamped to `[1, 120]` |
| `FieldOfViewMode` | `FieldOfViewMode` | `Vertical` (0) | Which FOV measure stays constant when the viewport changes |
| `DiagonalFieldOfView` | `float` | computed | Read-only-to-render diagonal FOV; settable as a convenience, see §3.3.2 |
| `MaxAxisFieldOfView` | `float` | computed | Read-only-to-render longer-axis FOV; settable as a convenience |
| `ProjectionType` | `ProjectionType` | `Perspective` (0) | Perspective or orthographic projection |
| `OrthographicSize` | `float` | `35` | Extent in studs along the axis selected by `OrthographicMode` |
| `OrthographicMode` | `OrthographicMode` | `Vertical` (0) | `Vertical`, `Horizontal`, `Diagonal` or `MaxAxis` |
| `NearPlaneZ` | `float` | `-0.5` | Negative near distance; the renderer clips at `depth < -NearPlaneZ` |
| `ViewStretch` | `float` | `1` | Horizontal stretch factor for perspective cameras, clamped to `[1, 2]` |
| `HeadLocked` | `bool` | `true` | Whether a VR head transform is applied to the render CFrame |
| `HeadScale` | `float` | `1` | Scale applied to the head translation |
| `ViewportSize` | `Vector2` | `(1, 1)` until the camera is current | Device-safe viewport size in UI offsets; updated only for `Workspace.CurrentCamera` during `PreRender` |
| `VRTiltAndRollEnabled` | `bool` | `false` | Whether the head rotation may tilt the horizon |

#### 3.3.2 Field of view and projection

Let:

- `W`, `H` be the fullscreen render size in pixels, not `ViewportSize`
  (the reference states that the FOV is based on the fullscreen area and may be
  occluded by cutouts [S1]);
- `aspect = W / H`;
- `tan_v = tan(vertical_fov / 2)` and
  `tan_h = tan(horizontal_fov / 2)`, with
  `tan_h = tan_v * aspect`.

`FieldOfViewMode` selects which angle `FieldOfView` names [S1][S2]:

| Mode | Meaning | `tan_v` | `tan_h` |
|:-----|:--------|:--------|:--------|
| `Vertical` (0) | `FieldOfView` is the vertical angle, held constant on resize | `tan(FieldOfView / 2)` | `tan_v * aspect` |
| `Diagonal` (1) | `FieldOfView` is the diagonal angle, held constant | `tan(FieldOfView / 2) / sqrt(1 + aspect^2)` | `tan_v * aspect` |
| `MaxAxis` (2) | `FieldOfView` is the angle on the longer viewport axis, held constant | if `W >= H`: `tan(FieldOfView / 2) / aspect`; else `tan(FieldOfView / 2)` | if `W >= H`: `tan(FieldOfView / 2)`; else `tan_v * aspect` |

The diagonal and max-axis readbacks are:

```text
diagonal_fov  = degrees(2 * atan(sqrt(tan_v^2 + tan_h^2)))
max_axis_fov  = degrees(2 * atan(max(tan_v, tan_h)))
```

`ViewStretch` multiplies `tan_h` before projection: `tan_h *= ViewStretch`,
clamped to `[1, 2]`. It does not affect the FOV readbacks; they describe the
unstretched field of view.

Writing `DiagonalFieldOfView = D` or `MaxAxisFieldOfView = M` is a convenience
that changes `FieldOfView` so that the requested readback holds while the
active `FieldOfViewMode` is preserved. **rustblox choice:** the conversion is:

| Active mode | Write `DiagonalFieldOfView = D` | Write `MaxAxisFieldOfView = M` |
|:------------|:--------------------------------|:-------------------------------|
| `Vertical` | `FieldOfView = 2 atan(tan(D/2) / sqrt(1 + aspect^2))` | landscape: `FieldOfView = 2 atan(tan(M/2) / aspect)`; portrait: `FieldOfView = M` |
| `Diagonal` | `FieldOfView = D` | landscape: `FieldOfView = 2 atan(tan(M/2) * sqrt(1 + 1/aspect^2))`; portrait: `FieldOfView = 2 atan(tan(M/2) * sqrt(1 + aspect^2))` |
| `MaxAxis` | landscape: `FieldOfView = 2 atan(tan(D/2) / sqrt(1 + 1/aspect^2))`; portrait: `FieldOfView = 2 atan(tan(D/2) / sqrt(1 + aspect^2))` | `FieldOfView = M` |

All results are clamped to `[1, 120]` when written to `FieldOfView`. The
`FieldOfView` property is clamped to `[1, 120]` [S1]; `DiagonalFieldOfView`
and `MaxAxisFieldOfView` are not independently stored.

For a camera position `P`, right axis `R`, up axis `U` and look direction
`F` (all unit vectors from the render `CFrame`), a world point `p` has view
coordinates

```text
x_v = dot(p - P, R)
y_v = dot(p - P, U)
z_v = dot(p - P, F)
depth = z_v
```

For a perspective camera, the normalised device coordinates are
`x_ndc = (x_v / z_v) / tan_h` and `y_ndc = (y_v / z_v) / tan_v`.
Pixels are measured from the top-left with X right and Y down:

```text
x_pixel = (x_ndc + 1) * W / 2
y_pixel = (1 - y_ndc) * H / 2
```

The depth returned by the camera methods is `z_v` in studs. A point with
`z_v <= 0` is behind the camera: **rustblox choice:** the X and Y components
are `NaN`, the depth is the negative or zero `z_v`, and the on-screen boolean
is `false`. A point closer than the near plane is still projected by the
script methods; only the renderer clips it.

#### 3.3.3 Orthographic projection

When `ProjectionType = Orthographic` [S1], `FieldOfView` is not used. The
public reference defines the size and mode properties but not the projection
matrix; the half-extent mapping below is a **rustblox choice**. Half extents
in studs are selected by `OrthographicMode`:

| Mode | `half_w` | `half_h` |
|:-----|:---------|:---------|
| `Vertical` | `half_h * aspect` | `OrthographicSize / 2` |
| `Horizontal` | `OrthographicSize / 2` | `half_w / aspect` |
| `Diagonal` | `(OrthographicSize / 2) * aspect / sqrt(1 + aspect^2)` | `(OrthographicSize / 2) / sqrt(1 + aspect^2)` |
| `MaxAxis` | if `W >= H`: `OrthographicSize / 2`, else `half_h * aspect` | if `W >= H`: `half_w / aspect`, else `OrthographicSize / 2` |

Then `x_ndc = x_v / half_w`, `y_ndc = y_v / half_h`, `depth = z_v`, and the
pixel mapping is the same as §3.3.2. A ray for an orthographic camera starts
at `P + R * (x_ndc * half_w) + U * (y_ndc * half_h) + F * depth` and has
direction `F`. `ViewStretch` multiplies `half_w`.

#### 3.3.4 Render CFrame, Focus and VR

The CFrame used for rendering is `Camera:GetRenderCFrame()` [S1]:

- with `HeadLocked = false`, or without a VR device, it is `Camera.CFrame`;
- with `HeadLocked = true`, it is
  `Camera.CFrame * (head_rotation + head_position * HeadScale)`, where the
  head transform comes from the host's VR device. `VRTiltAndRollEnabled`
  decides whether the head rotation may tilt the horizon; when false the
  head's yaw and pitch may be applied but the roll is removed. On a host
  without VR the head transform is identity.

`Focus` is a `CFrame`; only `Focus.Position` is consulted. The reference
describes it as the point whose surroundings the engine prioritises for
lighting updates and detail [S1]. **rustblox choice:** the renderer uses it
as follows:

- the sun/moon shadow map is centred on `Focus.Position`;
- local lights and shadow-casting local lights are updated at full rate when
  their position is within 100 studs of `Focus.Position`, at half rate up to
  250 studs, and are not updated while farther than 500 studs;
- decals and surface textures use their highest mip level within 100 studs of
  the focus point, and the normal distance-based mip selection beyond it.

The default camera controller sets `Focus` to the subject's position for every
`CameraType` except `Scriptable`; `Scriptable` leaves `Focus` unchanged. The
default `Focus` is `(0, 0, -5)`, so a scripted camera that never sets it has
its shadow and light priority near the origin.

#### 3.3.5 CameraType modes

`CameraType` is consumed by the default camera scripts, not by the projection
itself [S1][S3]. The renderer always uses `Camera.CFrame` (plus the VR offset)
and never changes it. A host that runs the default controller must implement
the following per-frame behaviours. `S` is the subject's pivot:

- for a `BasePart`, `S = part.CFrame`;
- for a `Model`, `S = model:GetPivot()`;
- for a `Humanoid`, `S = humanoid.RootPart.CFrame` when it has a root part,
  otherwise the humanoid's parent pivot;
- for any other `Instance`, `S` is its position if it has one, otherwise the
  controller does nothing.

When the mode or subject changes, the controller captures the offset at that
moment. `S0` and `C0` are the subject pivot and camera CFrame at capture time.
The per-mode formulas below are **rustblox choices** built from the one-line
public descriptions [S3]; the public documentation does not define the exact
offset capture, spring or collision behaviour.

| Mode | Behaviour |
|:-----|:----------|
| `Fixed` (0) | The camera does not move. `CameraSubject` is ignored. |
| `Attach` (1) | `CFrame = S * (S0^-1 * C0)`. The camera keeps a fixed offset in the subject's local frame, so it translates and rotates with the subject. Requires a subject. |
| `Watch` (2) | Position stays at `C0.Position`; orientation is `lookAt(C0.Position, S.Position, +Y)`. Requires a subject. |
| `Track` (3) | Position is `S.Position + (C0.Position - S0.Position)`; orientation stays `C0.Rotation`. Requires a subject. |
| `Follow` (4) | Position is `S.Position + (C0.Position - S0.Position)`; orientation is `lookAt(position, S.Position, +Y)`. Requires a subject. |
| `Custom` (5) | The default player camera. The camera orbits the subject using the host's mouse/touch yaw and pitch, with a zoom distance. Yaw is unbounded, pitch is clamped to `[-80, 80]` degrees, and distance is clamped to `[0.5, 128]` studs. `CFrame = focus - orbit_direction * distance`, `focus = S.Position + camera_offset`, orientation looks at `focus`, with `+Y` up. At a distance below 1 stud the controller switches to first-person: the camera is at the subject's head, and the local character's parts receive the default `LocalTransparencyModifier` needed to hide them (§3.11). |
| `Scriptable` (6) | The controller does nothing. Scripts set `CFrame` and `Focus`. |
| `Orbital` (7) | The camera keeps a fixed Y offset above the subject and orbits it horizontally: `position = S.Position + (offset_x * cos(yaw) + offset_z * sin(yaw), offset_y, -offset_x * sin(yaw) + offset_z * cos(yaw))`, where `(offset_x, offset_y, offset_z) = C0.Position - S0.Position` and `yaw` comes from the host's horizontal look input. Orientation looks at the subject. Pitch and zoom are not applied. |

If a mode that requires a subject has no valid subject, the controller leaves
the camera where it is. `CameraSubject` cannot be set to `nil`; an attempt
reverts to the previous value [S1]. The default player controller starts in
`Custom` with `CameraSubject` set to the local `Humanoid`.

#### 3.3.6 World-to-screen and screen-to-ray methods

`WorldToViewportPoint(p)` returns `(x, y, depth)` in viewport pixels and a
boolean. `WorldToScreenPoint(p)` returns the same values translated by the GUI
inset, that is, in the coordinate system used by `GuiObject.AbsolutePosition`
[S1].

Let the fullscreen pixel result of §3.3.2 be `(fx, fy)`, the device inset be
`(dl, dt)` and the core GUI inset be `(cl, ct)`:

```text
WorldToViewportPoint: x = fx - dl,  y = fy - dt
WorldToScreenPoint:   x = fx - dl - cl,  y = fy - dt - ct
```

Both return the same `depth` and the same on-screen boolean. The boolean is
`true` when `depth > 0` and `0 <= fx <= W` and `0 <= fy <= H`; whether a
part occludes the point does not matter [S1]. **rustblox choice:** the
bounds are inclusive, and the boolean is the same for both methods.

`ViewportPointToRay(x, y, depth?)` interprets `(x, y)` in device-safe viewport
coordinates, so it does not include the core GUI inset but does include the
device-safe inset [S1]. `ScreenPointToRay(x, y, depth?)` interprets `(x, y)`
in GUI coordinates and therefore subtracts the core inset first. Both use the
fullscreen projection:

```text
ViewportPointToRay: fx = x + dl,  fy = y + dt
ScreenPointToRay:   fx = x + cl + dl,  fy = y + ct + dt
x_ndc = 2 * fx / W - 1
y_ndc = 1 - 2 * fy / H
```

For a perspective camera the unit ray direction is

```text
d_cam = normalize(R * (x_ndc * tan_h) + U * (y_ndc * tan_v) + F)
origin = camera_position + d_cam * depth
```

and for an orthographic camera it is `d_cam = F` with
`origin = camera_position + R * (x_ndc * half_w) + U * (y_ndc * half_h) + F * depth`.
The `depth` argument defaults to `0`; a negative depth places the origin
behind the camera. The returned `Ray.Direction` is unit length and the ray is
one stud long unless the caller extends it [S1].

#### 3.3.7 Viewport, GUI insets and device-safe area

`ViewportSize` is the device-safe area in UI offset units. It includes the
Roblox top bar but excludes notches and cutouts [S1]. It is not the fullscreen
render size, and the FOV is based on the fullscreen area [S1]. A host maps its
window to these values:

| Value | Meaning |
|:------|:--------|
| `full_size = (W, H)` | The full pixel size used by the camera projection |
| `device_inset = (dl, dt)` | Size of the cutout/safe-area border on the left and top |
| `viewport_size = (W - dl - dr, H - dt - db)` | The value exposed as `ViewportSize` |
| `core_inset = (cl, ct)` | Top-bar and core-UI inset inside the viewport |
| `screen_size = (viewport_w - cl - cr, viewport_h - ct - cb)` | The coordinate area used by GUI objects |

For a host without notches or a top bar, all insets are zero and
`full_size = viewport_size = screen_size`. The headless `player` uses the
configured render-target size with zero insets. `ViewportSize` is updated only
for the current camera during `PreRender` [S1]; every other camera keeps its
last value (initially `(1, 1)`).

### 3.4 What is drawn

#### 3.4.1 Drawable instances

The renderer walks `Workspace` depth-first and draws:

| Instance | What is drawn |
|:---------|:--------------|
| `Part` and its shape-carrying subclasses (`WedgePart`, `CornerWedgePart`, `SpawnLocation`, `Seat`, `VehicleSeat`, `TrussPart` as a block for this spec) | The primitive selected by the class or by `Part.Shape`, with the part appearance in §3.5 |
| `MeshPart` | The mesh loaded from `MeshContent`/`MeshId`, scaled to `Size`, with `TextureContent`/`TextureID` or a child `SurfaceAppearance` |
| `BasePart` with a child `SpecialMesh` | The `SpecialMesh` mesh in place of the primitive shape, transformed as in §3.6 |
| `Decal`, `Texture` | An overlay on one face of its parent `BasePart` (§3.7) |
| `PointLight`, `SpotLight`, `SurfaceLight` | Illumination only; they have no geometry |
| `Sky` under `Lighting` | The sky background (§3.13) |
| `Atmosphere` under `Lighting` | Atmospheric scattering; no geometry (§3.8.6) |
| `Highlight` | The outline and fill overlay (§3.14) |
| `ColorCorrectionEffect`, `BloomEffect`, `BlurEffect`, `SunRaysEffect`, `DepthOfFieldEffect`, `ColorGradingEffect` under `Lighting` or the current `Camera` | Screen-space effects (§3.12) |

A `BasePart` is drawn only when it is a descendant of `Workspace` and its
effective transparency is below `1` (§3.11). A `BasePart` under an instance
that is not a descendant of `Workspace` is not drawn. A `Camera` itself is
never drawn.

Not drawn by this spec: `Terrain`, `Clouds`, `ParticleEmitter`, `Beam`,
`Trail`, `Smoke`, `Fire`, `Sparkles`, `SurfaceGui`, `BillboardGui`, `ScreenGui`,
`ViewportFrame`, `Handles`, `SelectionBox`, `SelectionSphere`, `ArcHandles`,
`BoxHandleAdornment`, `LineHandleAdornment`, `ImageHandleAdornment`,
`Explosion`, `TextLabel` and all other GUI or editor-only instances. CSG
operations and unions are out of scope even though they are `BasePart`s; a
host that loads them must either draw them as their source primitive or reject
the asset. `Terrain` water and decorations are out of scope.

#### 3.4.2 Bounds, culling and clipping

The renderer computes a world-space axis-aligned bounding box for each drawn
part from its primitive or mesh bounds and its `CFrame`. It culls a part when
the box is entirely behind the camera or entirely outside the view frustum.
The near plane is `depth < -NearPlaneZ`; the far plane is host-defined and must
be at least `100000` studs so that the default `FogEnd` is meaningful. Parts
with `Size` components at or below zero are clamped to `0.001` studs for
drawing, not for physics.

**rustblox choice:** frustum culling is conservative and per part. A part is
not split into per-triangle clusters, so a large part whose centre is off
screen is still drawn if any part of its bounds intersects the frustum.

### 3.5 Parts

#### 3.5.1 Size, CFrame, colour and appearance properties

| Property | Default | Contract |
|:---------|:--------|:---------|
| `Size` | `(4, 1, 2)` for a new `Part`; each component clamp to `0.001` for drawing | Local dimensions in studs; the primitive is centred on the part origin |
| `CFrame` | identity | Local-to-world transform; the local axes are the primitive axes |
| `Color` | `(0.639, 0.635, 0.647)` medium stone grey | Gamma-2 encoded albedo tint in `[0, 1]` (§3.10.1); `BrickColor` writes the closest palette colour to `Color` and vice versa. If both are written, the last write wins; the renderer reads `Color` |
| `Transparency` | `0` | `[0, 1]`; see §3.11 |
| `LocalTransparencyModifier` | `0` | Client-only hidden property; see §3.11 |
| `Reflectance` | `0` | `[0, 1]`; environment reflection strength, ignored when fully transparent |
| `CastShadow` | `true` | Whether the part is a caster in shadow maps; receivers are unaffected |
| `Material` | `Plastic` | Visual category and PBR baseline (§3.5.3) |
| `MaterialVariant` | `""` | Not resolved in this spec; treated as no override |
| `TopSurface` … `BackSurface` | `Smooth` on all six faces | Per-face surface style (§3.5.4) |

`Color` and `BrickColor` are aliases for the same visual colour. A child
`Decal`/`Texture` does not change the part's surface colour; it overlays it.
`CastShadow = false` removes the part from all shadow maps, including local
light shadow maps. Disabling it can make the shadow on that part look wrong,
which is accepted [S8].

#### 3.5.2 Primitive shapes

The local origin is the part centre. Vertices are listed in part-local
coordinates, so the world position is `part.CFrame * vertex`.

| Shape | Geometry |
|:------|:---------|
| `Block` (PartType 1) | Axis-aligned box `[-Sx/2, Sx/2] × [-Sy/2, Sy/2] × [-Sz/2, Sz/2]`, six flat faces. Face normals are the local axis directions |
| `Ball` (0) | Ellipsoid `(x/(Sx/2))^2 + (y/(Sy/2))^2 + (z/(Sz/2))^2 = 1`, with smooth outward normals. **rustblox choice:** non-uniform `Size` stretches the sphere into an ellipsoid; the original may use a sphere of the smallest dimension |
| `Cylinder` (2) | Axis along local X, elliptical cross-section with semi-axes `Sy/2` and `Sz/2`; flat caps at `x = ±Sx/2`; smooth normals on the curved surface and flat normals on the caps |
| `Wedge` (3) | Triangular prism. Cross-section in the YZ plane has vertices `(y, z) = (-Sy/2, -Sz/2)`, `(-Sy/2, +Sz/2)`, `(+Sy/2, +Sz/2)`; extruded along X. The sloped face is the front face, from the bottom-front edge to the top-back edge; its outward normal is `normalize((0, Sz, -Sy))` (for `Sy = Sz` this is `(0, 1, -1)/sqrt(2)`). The back face at `+Z` is vertical; the bottom is flat; the two side faces are triangles |
| `CornerWedge` (4) | Rectangular pyramid whose base is the rectangle `[-Sx/2, Sx/2] × [-Sz/2, Sz/2]` at `y = -Sy/2` and whose apex is above the local `(+X, +Z)` base corner at `(+Sx/2, +Sy/2, +Sz/2)`. Bottom is a rectangle; the back (`+Z`) and right (`+X`) faces are vertical triangles; the front (`-Z`) and left (`-X`) faces are sloped triangles. **rustblox choice:** the apex corner is `(+X, +Z)`; the original may use a different corner |
| `Capsule` (5) | The enum value exists [T1] although the reference describes only five shapes [S9]. **rustblox choice:** a capsule along local Y with radius `r = min(Sx, Sz)/2` and hemispherical caps, with a cylindrical segment of length `max(0, Sy - 2r)`; when `Sy <= 2r` it degenerates to a sphere of radius `r`. This is a compatibility extension, not a documented `Part` shape |

`WedgePart` always draws the `Wedge` geometry and `CornerWedgePart` always draws
the `CornerWedge` geometry, regardless of any `Part.Shape` value. `TrussPart`,
`SpawnLocation` and seat classes use their inherited primitive or mesh; truss
lattice geometry is out of scope and is drawn as a block.

The two triangular side faces of a wedge and the four triangular side faces of
a corner wedge are planar; lighting uses flat normals. The cylinder's curved
surface uses the analytic normal `normalize((0, y/(Sy/2)^2, z/(Sz/2)^2))` for
an elliptical cross-section, transformed by the part CFrame.

**rustblox choice:** the primitive tessellation is adaptive. The block is 12
triangles; the ball is a UV sphere with 32 longitude and 16 latitude segments
per unit scale; the cylinder has 32 radial segments; the wedge and corner
wedge use their exact planar triangles. Higher quality levels may increase
the curved-surface segment count; the silhouette must stay within 0.01 studs
of the analytic surface at the default quality level.

#### 3.5.3 Material as a visual category

`Material` selects a PBR baseline, a procedural albedo pattern and a
reflection response. The public reference only describes material families
and qualitative behaviour [S8][S34]; the numeric values are **rustblox
choice**. The renderer uses these baselines unless a `SurfaceAppearance`
overrides them on a `MeshPart`:

| Category | Materials (enum value) | Roughness | Metalness | Albedo multiplier (before the gamma-2 decode) | Reflection response |
|:---------|:-----------------------|----------:|----------:|:------------------|--------------------:|
| Smooth plastic | `Plastic` (256) | 0.60 | 0.00 | 1.00 | 0.50 |
| Smooth plastic | `SmoothPlastic` (272) | 0.45 | 0.00 | 1.00 | 0.50 |
| Wood | `Wood` (512), `WoodPlanks` (528) | 0.65–0.70 | 0.00 | 0.95 | 0.25 |
| Stone | `Marble` (784), `Basalt` (788), `Slate` (800), `Concrete` (816), `Limestone` (820), `Granite` (832), `Pavement` (836), `Brick` (848), `Pebble` (864), `Cobblestone` (880), `Rock` (896), `Sandstone` (912), `Salt` (1392) | 0.35–0.85 | 0.00 | 0.90–1.00 | 0.25 |
| Lava | `CrackedLava` (804) | 0.80 | 0.00 | 1.00 | 0.25 |
| Metal | `CorrodedMetal` (1040) | 0.55 | 0.90 | 0.90 | 1.00 |
| Metal | `DiamondPlate` (1056) | 0.40 | 1.00 | 1.00 | 1.00 |
| Metal | `Foil` (1072) | 0.15 | 1.00 | 1.00 | 1.00 |
| Metal | `Metal` (1088) | 0.25 | 1.00 | 1.00 | 1.00 |
| Organic | `Grass` (1280), `LeafyGrass` (1284) | 0.85 | 0.00 | 0.90 | 0.25 |
| Organic | `Sand` (1296) | 0.90 | 0.00 | 1.00 | 0.25 |
| Organic | `Fabric` (1312), `Carpet` (2305) | 0.95 | 0.00 | 0.95 | 0.25 |
| Organic | `Snow` (1328) | 0.70 | 0.00 | 1.00 | 0.25 |
| Organic | `Mud` (1344), `Ground` (1360), `Asphalt` (1376) | 0.90 | 0.00 | 0.90 | 0.25 |
| Organic | `Cardboard` (2304), `Leather` (2309), `Rubber` (2311) | 0.60–0.90 | 0.00 | 0.95 | 0.25 |
| Ceramic | `CeramicTiles` (2306), `ClayRoofTiles` (2307), `RoofShingles` (2308), `Plaster` (2310) | 0.20–0.80 | 0.00 | 0.95 | 0.25 |
| Ice | `Ice` (1536) | 0.10 | 0.00 | 1.00 | 1.00 |
| Ice | `Glacier` (1552) | 0.20 | 0.00 | 1.00 | 1.00 |
| Glass | `Glass` (1568) | 0.05 | 0.00 | 1.00 | 1.00 |
| Emissive | `Neon` (288) | 0.30 | 0.00 | 1.00 | 0.00 |
| Emissive | `ForceField` (1584) | 0.40 | 0.00 | 1.00 | 0.00 |
| Terrain-only | `Air` (1792), `Water` (2048) | fall back to `SmoothPlastic` when used on a part | — | — | — |

The table is deliberately a category table. The exact roughness within a
range is selected deterministically from the material enum value:
`roughness = low + ((value / 16) mod 8) / 7 * (high - low)`, so the same place
renders identically on every run. **rustblox choice:** the renderer may use a
sub-category value that is constant in time but it must not use a random
value per frame.

Material-specific rules:

- `Neon` is unlit. Its emitted radiance is `(Color * albedo multiplier)^2 *
  2.0`; it does not receive shadows and does not cast shadows. Its emission is added before the tonemap, so it can trigger bloom.
  The tonemap follows the reference curve (§3.10.4), so an overbright Neon
  desaturates towards white exactly as the original client does instead of
  clipping. The emission model is independent of the quality tier and the
  lighting technology.
- `ForceField` is an additive, semi-transparent overlay with a scrolling
  pattern whose phase advances at 0.5 studs per second and whose spatial
  period is 0.5 studs. It is drawn in the transparent pass with effective
  transparency `0.65`, ignores shadows and reflects nothing.
- `Glass` is drawn in the transparent pass with a minimum effective
  transparency of `0.5` even when `Transparency = 0`. It samples the scene
  behind it with a UV offset of `0.02 * normal.xy` in view space (a small
  refraction displacement), reflects the sky at its reflection response, and
  hides semi-transparent parts behind it: a transparent part whose centre is
  behind a Glass surface is not blended through it. This matches the
  documented qualitative behaviour [S8].
- `Ice` and `Glacier` use a higher specular response but are still opaque
  unless `Transparency` says otherwise.
- `CrackedLava` adds `Color * 0.15` emission.
- `Plastic` has a very light procedural texture; `SmoothPlastic` has none
  [S8]. Other textured categories use a deterministic 256×256 tileable
  procedural texture with a 0.5-stud repeat; `Wood` and `WoodPlanks` use a
  1-stud grain period. The texture modulates albedo by `0.9–1.0` and
  roughness by `±0.05`; it must be identical across runs.
- `MaterialVariant` is not resolved here; a non-empty value does not change
  the material category in this version.

#### 3.5.4 Surfaces

`BasePart` has six surface properties, one per `NormalId` [S8][S35]:

| Surface property | `NormalId` | Local direction |
|:-----------------|:-----------|:----------------|
| `RightSurface` | `Right` (0) | `+X` |
| `TopSurface` | `Top` (1) | `+Y` |
| `BackSurface` | `Back` (2) | `+Z` |
| `LeftSurface` | `Left` (3) | `-X` |
| `BottomSurface` | `Bottom` (4) | `-Y` |
| `FrontSurface` | `Front` (5) | `-Z` |

The surface style applies to the part face whose outward normal is that local
direction. On a wedge, `FrontSurface` applies to the sloped front face and
`TopSurface` has no area; on a corner wedge, `BackSurface` and `RightSurface`
apply to the vertical triangles and `FrontSurface` and `LeftSurface` to the
sloped triangles. On a cylinder, `RightSurface`/`LeftSurface` apply to the
flat caps and the other four properties apply to the curved quadrants whose
normal is nearest that direction.

The visual styles are [S18]. The pattern parameters are **rustblox choice**;
the motifs are the documented ones:

| `SurfaceType` | Visible motif and shading |
|:--------------|:--------------------------|
| `Smooth` (0) | No pattern; flat shading with the primitive's analytic normal |
| `Glue` (1) | An X-shaped pair of grooves on a 2-stud grid, 0.12 studs wide, 15° normal perturbation, albedo multiplied by 0.92 |
| `Weld` (2) | The same X pattern with a welded-metal tint: albedo multiplied by 1.05 and metalness increased by 0.20 |
| `Studs` (3) | Raised cylinders on a 1-stud square grid: radius 0.20 studs, height 0.06 studs, centred at the half-stud offsets; albedo multiplied by 1.05; normal perturbation on the sides and top |
| `Inlet` (4) | The inverse of `Studs`: holes of radius 0.20 and depth 0.06 on the same grid, albedo multiplied by 0.90, inverted normals |
| `Universal` (5) | A 2×2-stud checker pattern alternating `Studs` and `Inlet` cells, with a 0.1-stud dark border between cells |
| `Hinge` (6) | A yellow metallic hinge bar centred on the face: length 2 studs, width 0.5 studs, metalness 1.0, roughness 0.3, with a darker 0.08-stud seam |
| `Motor` (7) | The `Hinge` bar plus a grey ring of outer diameter 0.5 studs around its centre |
| `SteppingMotor` (8) | Identical to `Motor` |
| `SmoothNoOutlines` (10) | Identical to `Smooth`; the outline pass that once distinguished it no longer exists [S18] |

Surface patterns are applied only to planar faces. Curved parts of a cylinder
and the smooth body of a ball use the base material pattern and the analytic
normal; a non-`Smooth` surface style on a curved face still affects the
albedo multiplier and roughness but not the relief geometry.

### 3.6 MeshPart and SpecialMesh

#### 3.6.1 MeshPart

A `MeshPart` is a `BasePart` whose geometry comes from an asset rather than a
primitive [S13]:

- `MeshContent`/`MeshId` identifies the mesh. The renderer normalises the
  mesh's bind-pose bounding box, centres it on the part origin, and maps it
  linearly onto `Size`. Non-uniform `Size` therefore stretches the mesh. The
  mesh's local axes are the part's local axes.
- `TextureContent`/`TextureID` supplies an albedo texture. The mesh's own UV
  coordinates are used, with repeat wrapping. An empty texture applies no
  texture. `Color` multiplies the sampled albedo.
- A child `SurfaceAppearance` overrides the texture and material response with
  the PBR maps in §3.7.4. At most one is used; the first in depth-first order
  wins.
- `DoubleSided = true` draws both orientations of every triangle; back faces
  use the negated geometric normal for lighting and for `NormalMap` sampling.
- `RenderFidelity` selects mesh detail [S13][S37]:

  | Value | Behaviour |
  |:------|:----------|
  | `Automatic` (0) | Distance from the camera to the part's bounding-box centre: below 250 studs use the highest available LOD, 250–500 studs the medium LOD, 500 studs or more the lowest LOD |
  | `Precise` (1) | Always the highest available LOD |
  | `Performance` (2) | Always the lowest available LOD |

  The LOD set is supplied by the mesh asset. If the asset has only one LOD,
  all three choices draw it. **rustblox choice:** the distance thresholds are
  measured from the camera position to the centre, not to the nearest point.
- If the mesh asset is unavailable or fails to load, the part is drawn as a
  block of its `Size` with the part colour and material. **rustblox choice:**
  this fallback is deterministic and does not retry during the session.
- `MeshPart` default `Color` is white `(1, 1, 1)` so a texture is not tinted
  by the default part grey. **rustblox choice:** the base `BasePart` default
  is medium stone grey; a `MeshPart` created from an asset uses white.

#### 3.6.2 SpecialMesh and the legacy mesh types

A `SpecialMesh` is a child of a `BasePart` that replaces the part's visual
geometry without changing its collision or `Size` [S11][S12]. The mesh is
positioned by the parent's `CFrame`, then translated by `Offset` in part-local
studs, then scaled as follows:

| `MeshType` | Base dimensions before `Scale` | Scaling rule |
|:-----------|:-------------------------------|:-------------|
| `Brick` (6) | The part's `Size` | `Size * Scale`, component-wise |
| `Wedge` (2) | The part's `Size` | `Size * Scale`, component-wise; wedge geometry as §3.5.2 |
| `Sphere` (3) | The part's `Size` | `Size * Scale`, component-wise; ellipsoid |
| `Cylinder` (4) | The part's `Size` | Axis along local X. Length is `Size.X * Scale.X`. The circular cross-section diameter is `min(Size.Y * Scale.Y, Size.Z * Scale.Z)`, so the mesh stays circular [S11] |
| `FileMesh` (5) | The uploaded mesh's bounding box | `bounds * Scale`, component-wise; the parent's `Size` does not scale it [S11] |
| `Head` (0) | A canonical rounded block normalised to a 1×1×1 box. Its front silhouette is full width at 25%, 50% and 75% of the height, its top edge is flat over 50% of the width, and every edge is rounded by 0.25 of the box size. The front face is flat over the centre 50% of the width and height | `Scale` only, component-wise; the parent's `Size` does not scale a `SpecialMesh` [S11][S12]. The classic R6 and R15 rigs both use this mesh with `Scale = 1.25`, so the drawn head is 1.25 studs on every axis while the head part stays 2×1×1 for collision. The profile is measured from the pinned client's default head mesh (`content/avatar/heads/head.mesh`, runtime content, not vendored) |
| `Torso` (1) | A canonical bevelled block normalised to a 1×1×1 box: the front face spans the centre 0.935 of a 2×2×1 mesh, and the 0.065 bevel is 0.0325 of the normalised width and height and 0.065 of its depth | `Scale` only, component-wise [S11][S12]; deprecated. Measured from `content/avatar/meshes/torso.mesh` (runtime content, not vendored) |
| `Prism` (7), `Pyramid` (8), `ParallelRamp` (9), `RightAngleRamp` (10), `CornerWedge` (11) | Deprecated enum values [T1] | **rustblox choice:** generated unit-box meshes for `Prism` (a ridge prism), `Pyramid` (a square pyramid) and `ParallelRamp` (a sheared block), and the matching §3.5.2 primitive for `RightAngleRamp` (`Wedge`) and `CornerWedge`, each scaled by `Size * Scale`; if `MeshId` is non-empty and the mesh loads, use the file mesh instead |

The public reference states that the mesh of a `SpecialMesh` does not scale
with the parent's `Size`, unlike a `MeshPart` [S12], and gives the per-type
`Scale` rules above [S11]. `Head` and `Torso` are the two non-standard types
that `Scale` alone sizes. A character head therefore looks the same whatever
the head part's collision `Size` is; the classic 2×1×1 head part exists for
collision, the neck joint and the hat attachment, not for the drawn head.

**Measured head silhouette.** The pinned client's
`content/avatar/heads/head.mesh` (runtime content, not vendored) is a
1.19785 × 1.20242 × 1.19785 mesh. Its front projection is full width at 25%,
50% and 75% of the height: the widest ring at |y| = 0.30061 reaches the full
extent |x| = |z| = 0.59892. Above that the rings are |y| = 0.41564, 0.51317,
0.57833 and 0.60121 with radial extents 0.57613, 0.51121, 0.41406 and
0.29946. A quarter ellipse fitted to those four rings has a radial radius of
0.29946 = 0.25 of the box width and a vertical radius of 0.30061 = 0.25 of
the box height (residual below 0.5%), and the flat top is half the width.
The generated `Head` replacement therefore uses the radii
`(0.25, 0.25, 0.25)`; `rbx-render`'s
`mesh::tests::head_silhouette_matches_the_client_mesh` asserts that its
silhouette width at 25/50/75% height and its 85%/95% corner rings match the
client mesh within 2% and that its fitted corner radius is 0.25. A previous
replacement used 0.288 horizontally and 0.153 vertically, which reproduced
only the width samples and made the head read as more rounded than the
client; the direct silhouette fit replaces that approximation.

**Measured torso bevel.** The deprecated `Torso` mesh
(`content/avatar/meshes/torso.mesh`, runtime content, not vendored) is a
2 × 2 × 1 block whose front face spans x/y ±0.935 at z = ±0.5 and whose
bevel reaches the body edge x/y ±1.0 at z = ±0.435. Normalised to the unit
box, the 0.065 inset is 0.0325 of the width and height and 0.065 of the
depth, so `TORSO_ROUNDING` is `(0.0325, 0.0325, 0.065)`; the generated
`Torso` silhouette is full width at 25/50/75% height with the same bevel.

The head is drawn at 1.25 studs on every axis: `crates/player/tests/avatar_scene.rs`
asserts the R6 head's world-space AABB x width is 1.25 (not the 2-stud part
and not 1.5625) and that an orthographic head/torso render measures
62/100 px = 0.62, against 0.63 measured across the head and torso front faces
of the reference thumbnail.

`Offset` is in part-local studs and is applied after scaling. `VertexColor` is
a per-mesh tint in `[0, 1]` that multiplies the sampled texture RGB. The
`FileMesh` texture comes from `TextureId`; `Brick`, `Wedge`, `Sphere`,
`Cylinder`, `Head` and `Torso` use the parent material's surface appearance.
A `SpecialMesh` does not receive the parent's material texture in the same way
as a `MeshPart`; this matches the documented limitation that `BasePart.Material`
does not display correctly on a `SpecialMesh` [S12]. **rustblox choice:** the
part colour and material roughness still apply, but the material's procedural
texture is omitted for `FileMesh` and replaced by the mesh texture.

`Scale` defaults to `(1, 1, 1)`, `Offset` to `(0, 0, 0)` and `VertexColor` to
`(1, 1, 1)`; zero or negative `Scale` components are clamped to `0.001` for
drawing. If a `FileMesh` asset is missing, the parent's primitive shape is
drawn instead. `SpecialMesh` and the legacy `BlockMesh`/`CylinderMesh` share
this scaling table; only `SpecialMesh` is required by this spec.

### 3.7 Decals and Textures

#### 3.7.1 Face placement and UV orientation

`Face` selects one of the parent `BasePart`'s six faces [S17]. The decal covers
the whole face; a texture repeats across it [S15][S16][S33]. The face rectangle
and its UV basis are:

| `Face` | Face corner at UV `(0, 0)` (part-local) | `+u` direction | `+v` (image down) direction | Face size |
|:-------|:-----------------------------------------|:---------------|:----------------------------|:----------|
| `Front` (`-Z`) | `(+Sx/2, +Sy/2, -Sz/2)` | `-X` | `-Y` | `Sx × Sy` |
| `Back` (`+Z`) | `(-Sx/2, +Sy/2, +Sz/2)` | `+X` | `-Y` | `Sx × Sy` |
| `Right` (`+X`) | `(+Sx/2, +Sy/2, -Sz/2)` | `+Z` | `-Y` | `Sz × Sy` |
| `Left` (`-X`) | `(-Sx/2, +Sy/2, +Sz/2)` | `-Z` | `-Y` | `Sz × Sy` |
| `Top` (`+Y`) | `(-Sx/2, +Sy/2, -Sz/2)` | `+X` | `+Z` | `Sx × Sz` |
| `Bottom` (`-Y`) | `(-Sx/2, -Sy/2, +Sz/2)` | `+X` | `-Z` | `Sx × Sz` |

The basis is chosen so the image is not mirrored when viewed from outside the
face, with the image top toward `+Y` on the four side faces and toward `-Z`
on the top face. **rustblox choice:** the exact original UV basis for a
`Decal` is not documented; this table is the canonical one. The image's
`(0, 0)` texel is its top-left texel.

Let `(u_s, v_s)` be the distance in studs along `+u` and `+v` from the face
corner. For a `Texture`, with `StudsPerTileU > 0` and `StudsPerTileV > 0`:

```text
s = (u_rot - OffsetStudsU) / StudsPerTileU
t = (v_rot - OffsetStudsV) / StudsPerTileV
sample(s mod 1, t mod 1)      -- repeat wrapping
```

where `(u_rot, v_rot)` is the inverse rotation of the face coordinates about
the face centre, so that a positive `Rotation` turns the visible pattern
clockwise in the face plane. `OffsetStudsU/V` are in studs and positive values
shift the pattern toward `+u` and `+v`. A non-positive `StudsPerTile` is
treated as `0.001`. The horizontal/vertical axes are the parent part's face
axes, so the pattern rotates with the part [S16].

For a `Decal`, let `fu = u_s / face_u_size` and `fv = v_s / face_v_size`.
Apply rotation and UV transform in this order:

```text
du = fu - 0.5
dv = fv - 0.5
fu' = 0.5 + cos(rad(Rotation)) * du + sin(rad(Rotation)) * dv
fv' = 0.5 - sin(rad(Rotation)) * du + cos(rad(Rotation)) * dv
(u, v) = (fu' * UVScale.X + UVOffset.X, fv' * UVScale.Y + UVOffset.Y)
sample(u, v)      -- clamp-to-edge
```

This is the inverse sampling rotation, so a positive `Rotation` turns the
visible image clockwise in the face plane [S15]. `UVScale` compresses or
stretches the image; `UVOffset` translates it [S15]. **rustblox choice:**
`Decal` sampling clamps outside `[0, 1]`; `Texture` repeats. `SurfaceAppearance`
and `MeshPart` textures use the mesh UVs and repeat wrapping.

**Classic head faces.** A `Decal` or `Texture` on a part whose
`SpecialMesh` has `MeshType = Head` (0) is always drawn on the front face,
whatever its `Face` property says: the head mesh has one face region and the
client forces head overlays onto it. The overlay quad is centred on the face
and spans `HEAD_FACE_SCALE = (0.9195, 1.0832)` of the parent face's width and
height; the whole image is sampled across that quad (`UVScale` and
`UVOffset` still apply over it). The pinned client's user-156 thumbnail shows
the default face texture's opaque eye-and-mouth bounds (0.359375 × 0.578125
of the 128 × 128 image) at 38 × 72 px on a 115 px-wide head, i.e. 0.3304 ×
0.6261 of the head width; the drawn quad reproduces those fractions within
5% (`crates/rbx-render/src/decal.rs`, `HEAD_FACE_SCALE` and
`head_face_uv_rect_matches_the_reference_face_fraction`). A dynamic-head
`FileMesh` keeps the ordinary face placement; this rule is for the classic
generated `Head` mesh only.

For a `MeshPart`, a `Decal` or `Texture` is projected from the face plane onto
the mesh along the face normal, using the same `(u, v)` coordinates. Mesh UVs
are not used by the decal.

#### 3.7.2 Decal and Texture properties

| Property | Default | Contract |
|:---------|:--------|:---------|
| `TextureContent`/`Texture` | empty | Albedo image; empty draws nothing |
| `ColorMapContent`/`ColorMap` | empty | Alias used by newer code for the albedo map [S15] |
| `Color3` | white | Multiplicative albedo tint |
| `Transparency` | `0` | `[0, 1]`; `0` opaque, `1` invisible |
| `LocalTransparencyModifier` | `0` | Client-only multiplier; §3.11 |
| `ZIndex` | `1` | Ordering among decals on the same face; lower draws first [S15] |
| `Rotation` | `0` | Degrees, clockwise in the face plane |
| `UVScale` | `(1, 1)` | Multiplies UV coordinates before sampling |
| `UVOffset` | `(0, 0)` | Adds to UV coordinates before sampling |
| `ResampleMode` | `Default` | `Default` bilinear, `Pixelated` nearest-neighbour [S33] |
| `NormalMapContent`, `RoughnessMapContent`, `MetalnessMapContent`, `EmissiveMaskContent` | empty | Optional PBR maps; §3.7.4 |
| `EmissiveStrength` | `1` | Multiplies the emissive mask |
| `EmissiveTint` | white | Tints the emissive contribution |

The decal's `Transparency` is independent of the parent part's
`Transparency`: a decal remains visible on a fully transparent part, which is
the documented fade-decal use case [S15]. The parent's
`LocalTransparencyModifier` still hides the decal locally (§3.11).

`ZIndex` ordering applies only when several decals target the same face of
the same part. Lower `ZIndex` is drawn first; higher `ZIndex` is drawn on top.
Decals on different faces are independent. The renderer draws decals after
the part surface and offsets them slightly toward the camera to avoid
z-fighting; this offset is at most `0.01` studs and is not observable as
geometry. Decals do not write depth.

#### 3.7.3 Texture features

A `Texture` repeats across the face and is unaffected by the face size in
studs; resizing the part changes the number of repeats, not the tile size
[S16][S33]. A `Texture` with `StudsPerTileU = 2`, `StudsPerTileV = 2` on an
8×6 face draws four tiles horizontally and three vertically. `OffsetStudsU/V`
shift the pattern without changing the repeat count.

`ResampleMode = Pixelated` uses nearest-neighbour sampling for the base map
and all PBR maps, on every tile. `Default` uses bilinear filtering. At a
distance, mipmapping still applies.

#### 3.7.4 PBR decals and SurfaceAppearance

A `Decal` becomes a PBR surface when any of its normal, roughness, metalness
or emissive maps is non-empty [S14][S15]. A `SurfaceAppearance` is a PBR
override for its parent `MeshPart`; it uses the mesh UVs and the same map
roles [S14]. The map conventions are **rustblox choice**:

| Map | Channel use | Default when empty |
|:----|:------------|:-------------------|
| `ColorMap`/`ColorMapContent` | RGB gamma-2-encoded albedo, A opacity | Parent `Color`/material albedo, alpha `1` |
| `NormalMap`/`NormalMapContent` | Tangent-space normal, `(x, y, z) * 2 - 1` | Geometric normal |
| `RoughnessMap`/`RoughnessMapContent` | Green channel, remapped to `0.089 + 0.911 * g` as the reference SurfaceAppearance shader does | Material roughness |
| `MetalnessMap`/`MetalnessMapContent` | Blue channel is metalness | Material metalness |
| `EmissiveMaskContent` | Grey mask times `EmissiveTint * EmissiveStrength` | No emission |

`SurfaceAppearance.Color` tints the albedo map. `SurfaceAppearance.AlphaMode`
selects how the colour map's alpha is used [S36]:

| `AlphaMode` | Behaviour |
|:------------|:----------|
| `Overlay` (0) | Alpha is ignored; the surface is opaque and `Transparency` controls blending |
| `Transparency` (1) | Alpha is opacity. When the part `Transparency` is below `0.02`, alpha values below `0.5` are discarded (alpha test) and the rest are opaque; at `Transparency >= 0.02` the surface is blended and does not write depth |
| `TintMask` (2) | Alpha is ignored for opacity and instead scales the `Color` tint; the surface is opaque |
| `Opaque` (3) | Alpha is ignored; the surface is fully opaque |

`ResampleMode` applies to all maps. `EmissiveStrength` can push values above
the display range; the result is clamped at the tonemap stage.

### 3.8 Global lighting

#### 3.8.1 Lighting defaults

| Property | Default | Visible effect |
|:---------|:--------|:---------------|
| `Ambient` | `(0, 0, 0)` [S4] | Light colour in areas occluded from the sky; when `GlobalShadows = false`, the ambient colour everywhere |
| `OutdoorAmbient` | `(0.5, 0.5, 0.5)` [S4] | Light colour in areas open to the sky; clamped component-wise to at least `Ambient` for the outdoor contribution |
| `Brightness` | `1` | Scales the sun and moon radiance; also scales `ColorShift_Top/Bottom` |
| `ClockTime` | `14` | Time of day in hours, `[0, 24)`; drives the sun direction |
| `GeographicLatitude` | `41.7333` | Degrees; tilts the sun path |
| `GlobalShadows` | `true` [S5] | Enables sun/moon shadows and the indoor/outdoor ambient split |
| `ShadowSoftness` | `0.2` [S4] | Shadow blur, `[0, 1]`; only effective when shadow maps are enabled |
| `ColorShift_Top` | `(0, 0, 0)` | Tint added to upward-facing surfaces |
| `ColorShift_Bottom` | `(0, 0, 0)` | Tint added to downward-facing surfaces |
| `ExposureCompensation` | `0` | `[-5, 5]`, multiplies scene radiance by `2^value` before the tonemap |
| `EnvironmentDiffuseScale` | `0` | Scales sky-derived diffuse ambient; `Future`/`Unified` only |
| `EnvironmentSpecularScale` | `0` | Scales sky-derived specular reflections; `Future`/`Unified` only |
| `AmbientOcclusionIntensity` | `1` | `[0, 1]` scale on ambient occlusion |
| `Technology` | `Compatibility` (2) in a place that does not set it [T1] | Persisted lighting tier; read-only to scripts [S4] |
| `LightingStyle` | `Realistic` (0) | Current artistic-intent selector [S4][S6] |
| `PrioritizeLightingQuality` | `true` | Prefer lighting features over view distance when the quality level falls |
| `Outlines` | `true` | Deprecated; no effect |
| `ShadowColor` | `(0.7, 0.7, 0.72)` | Deprecated; no effect |
| `FogColor` | `(0.75, 0.75, 0.75)` | Distant-object fog colour |
| `FogStart` | `0` | Distance where fog begins |
| `FogEnd` | `100000` | Distance where fog reaches full strength |

Two defaults are in conflict between the public reference and the API
defaults: the reference says `Ambient` defaults to black and `ShadowSoftness`
to `0.2`, while the tracker's default field carries `0.5` for both. The
canonical values above follow the public reference; §5 records the conflict.
`GlobalShadows` defaults to `true`, which is the state the public guide
describes for normal places [S5]; the tracker's default field is not treated
as authoritative.

#### 3.8.2 Ambient, brightness and colour shifts

Let `occ` be the sky-occlusion factor of a fragment, from ambient occlusion
and voxel/shadow-map occlusion: `0` means fully open to the sky, `1` means
fully enclosed. The ambient irradiance is:

```text
outdoor_eff = max(OutdoorAmbient, Ambient)      -- component-wise
ambient_colour = Ambient                       -- if GlobalShadows is false
ambient_colour = lerp(outdoor_eff, Ambient, occ) -- if GlobalShadows is true
ambient_irradiance = ambient_colour * AmbientOcclusionIntensity * ao
ambient_irradiance += EnvironmentDiffuseScale * sky_irradiance(n)
ambient_irradiance = min(ambient_irradiance, 1) -- per channel, the ambient maximum
ambient_term = base_albedo * ambient_irradiance * (1 - metalness)
```

where `base_albedo` is the albedo after the material and texture modulation,
`ao` is the per-fragment ambient-occlusion factor in `[0, 1]`, and the metal
term is applied per channel. `ao` is the screen-space chain's openness on the
`Future` tier (`render.md` §2.17) and `1` elsewhere; it does not scale direct
light or the added sky irradiance. `GlobalShadows = false` removes the
indoor/outdoor split entirely, so `OutdoorAmbient` has no effect [S4].

The ceiling is the reference shading passes' ambient clamp (a runtime
maximum in the original); rustblox fixes it at `1` so authored `Ambient` and
`OutdoorAmbient` cannot add up to an over-bright surface. `EnvironmentDiffuseScale`
only contributes on `Future`/`Unified`, where the quality resolution already
zeroes it elsewhere. The occlusion chain's depth normalisation, kernel and
tolerances are listed in `render.md` §2.17 and §3.

`Brightness` scales the sun and moon, not the ambient terms. The colour
shifts add a directional tint based on the surface normal's vertical
component:

```text
shift = Brightness * (ColorShift_Top * max(n.y, 0) +
                      ColorShift_Bottom * max(-n.y, 0)) * 0.25
```

The shift is added to the ambient irradiance before the albedo multiply.
`ColorShift_Top` applies to surfaces facing the sun/moon and
`ColorShift_Bottom` to surfaces facing away [S4][S5]; using the normal's
vertical component is a **rustblox choice** that approximates the documented
orientation dependence.

`ExposureCompensation` is not part of the ambient sum; it is applied to the
whole rendered scene immediately before the tonemap:

```text
linear_radiance *= 2^ExposureCompensation
```

The range is `[-5, 5]`; a value of `1` doubles exposure, `-1` halves it [S4].

#### 3.8.3 Sun and moon direction

`ClockTime` and `GeographicLatitude` drive the sun direction. The public
reference describes the sun as moving on a tilted circular path and
`GeographicLatitude` as a tilt control [S4][C1]. The exact original formula is
not public. **rustblox choice:** the canonical model is a fixed solar
declination of `23.5°`, a 24-hour circle, and a tilt by
`GeographicLatitude - 23.5°`:

```text
t = ClockTime mod 24
theta = 2*pi*(t - 12)/24
phi = radians(clamp(GeographicLatitude, -90, 90) - 23.5)
sun_direction = normalize(-sin(theta),
                          cos(theta) * cos(phi),
                          cos(theta) * sin(phi))
moon_direction = -sun_direction
```

Properties:

- at `ClockTime = 6` the sun is on the horizon at local `+X`; at `18` it is
  on the horizon at `-X`; at `12` it is at its highest point; at `0` it is at
  its lowest point;
- the model has a 12-hour day at every latitude, matching the observation that
  the base engine does not vary day length [C1];
- `GeographicLatitude = 23.5` puts the noon sun at the zenith;
- the sun rises and sets at the same azimuth on every day; the path's plane is
  tilted by `GeographicLatitude - 23.5`;
- `GetSunDirection()` returns this vector even when the sun is below the
  horizon [S4]; `GetMoonDirection()` returns its negation. `GetMoonPhase()`
  is always `0.75` [S4].

The sun-light colour and visibility are **rustblox choice**:

```text
elevation = asin(clamp(sun_direction.y, -1, 1))
day_visibility = smoothstep(-0.1045, 0, sun_direction.y)   -- -6 degrees to 0
sun_colour = lerp((1.00, 0.60, 0.30), (1.00, 1.00, 1.00),
                  clamp(sun_direction.y / 0.25, 0, 1))
sun_radiance = sun_colour * max(Brightness, 0) * day_visibility
moon_visibility = smoothstep(-0.1045, 0, moon_direction.y)
moon_radiance = (0.55, 0.65, 1.00) * max(Brightness, 0) * 0.3 * moon_visibility
```

`smoothstep(a, b, x)` is `t*t*(3-2t)` with
`t = clamp((x-a)/(b-a), 0, 1)`. The moon always presents phase `0.75`
(three-quarter lit), and its sprite uses the moon angular size in §3.13.
The shadow direction for the sun is from the fragment toward
`sun_direction`; the moon's is toward `moon_direction`. When both are below
the horizon, the world is lit only by ambient, local lights and the night sky.

#### 3.8.4 Lighting technology tiers and quality levels

`Lighting.Technology` is a persisted, read-only-to-scripts tier [S4][S7]. The
public reference says it is superseded by `LightingStyle` and
`PrioritizeLightingQuality`, and describes the tiers as follows [S7]:

| Tier | Value | Shadows and shading contract |
|:-----|:-----:|:-----------------------------|
| `Legacy` | 0 | No dynamic shadows, no ambient occlusion, no specular or environment reflections. Ambient is `Ambient` everywhere. Sun/moon contribute a wrapped diffuse term with `max(0, (n·L + 0.2)/1.2)`. Local lights use the legacy falloff and have no shadows. |
| `Voxel` | 1 | Sun/moon shadows come from a 4×4×4-stud voxel map; indoor/outdoor ambient split and voxel ambient occlusion are active. Diffuse is per pixel; specular is limited to a sun highlight with the material's roughness; environment reflections are disabled. Local lights are unshadowed and use the legacy falloff. |
| `Compatibility` | 2 | The removed legacy look: `Legacy` shading with a retro colour grade (§3.12.7) and no shadow maps. It exists only for old places and is deprecated [S7]. |
| `ShadowMap` | 3 | Sun/moon shadow maps at the quality-dependent resolution; per-pixel diffuse; a sun/moon specular highlight; environment reflections and `EnvironmentSpecularScale` remain disabled. Local lights are unshadowed. |
| `Future` | 4 | The full model in §3.10: shadow maps for the sun/moon, shadow maps for local lights when `Light.Shadows` is true, PBR specular, environment diffuse/specular scales, and screen-space ambient occlusion. |
| `Unified` | 5 | Compatibility alias for the highest tier the quality level allows; **rustblox choice:** behaves as `Future` when the quality level is at least 14, otherwise as `ShadowMap`. |

`LightingStyle` selects intent, independently of the tier [S4][S6]:

- `Realistic` (0) uses the tier as written.
- `Soft` (1) is the flat, retro look: it disables PBR specular and
  environment reflections, adds `0.10` to the ambient colour, and uses the
  tier's shadows only if `PrioritizeLightingQuality` is true. It does not
  change the tier's shadow map resolution.

The render quality level is an integer `1..21` (`QualityLevel.Automatic = 0`
resolves to `10`). **rustblox choice:** the tier and post-effect capability
are capped as follows. The caps are maxima; a lower tier in the place wins.

| Quality level | Maximum tier | Local lights | Sun shadow map | Post effects |
|:-------------:|:-------------|-------------:|:---------------|:-------------|
| 1–3 | `Legacy` | 0 | none | ColorCorrection |
| 4–7 | `Voxel` | 4 | 512 × 512 | ColorCorrection, Blur, Bloom |
| 8–13 | `ShadowMap` | 16 | 1024 × 1024 | the above plus DepthOfField |
| 14–21 | `Future` | 32 | 2048 × 2048 | all effects in §3.12 |

`PrioritizeLightingQuality = true` gives lighting features priority when the
quality is reduced: it keeps shadow maps and PBR response at a closer
distance, and reduces the view distance first. `false` reduces lighting
quality first. The visible difference is a distance threshold, not a change
of tier.

#### 3.8.5 Shadows

`GlobalShadows` turns the sun/moon shadow pass and the indoor/outdoor ambient
split on or off [S4]. When it is true:

- each part with `CastShadow = true` and effective transparency below `1`
  writes to the sun/moon shadow map;
- the shadow map is centred on `Focus.Position` and covers a 512-stud cube;
  the texel resolution is set by the quality table;
- the shadow map stores light-space depth; a fragment's visibility is
  reconstructed from the variance of the occluder depth over the filter
  footprint. The reference pass stores exponential moments of the depth and
  applies the Chebyshev bound (`ShadowEvsm*`, `ShadowEvsmHBlurDFS_*`); our own
  implementation accumulates the same moments over a fixed tap pattern and
  applies the same bound, so an edge fades continuously instead of stepping
  between discrete comparisons. A small constant bias plus the normal offset
  avoids acne on flat surfaces at the default quality;
- `ShadowSoftness` widens the filter footprint. Let
  `s = clamp(ShadowSoftness, 0, 1)`; **rustblox choice:** the filter radius in
  shadow-map texels is `radius = 1 + 7*s`, using a 12-tap Poisson disk.
  `s = 0` is a hard edge; `s = 1` is the softest edge [S4][S5]. Because the
  moments are estimated over that footprint, the penumbra width follows it.
- `ShadowSoftness` only works when the tier is `ShadowMap`, `Future` or
  `Unified` and the device supports shadow maps [S4]; on `Legacy`, `Voxel`
  or `Compatibility` it is ignored. The lighting guide instead ties it to
  `LightingStyle = Realistic` [S5]; canonical: the tier rule wins and `Soft`
  still applies the same blur.
- `Light.Shadows` enables a shadow map for that local light only on `Future`
  and `Unified` for quality level at least 14. `PointLight` shadows use a
  six-face cubemap; `SpotLight` and `SurfaceLight` use a single 2D map.
- A transparent caster attenuates the shadow by its effective opacity
  `1 - transparency`; a fully transparent caster contributes no shadow.

When `GlobalShadows = false`, no shadow maps are drawn, `Ambient` is used
everywhere, and `OutdoorAmbient` is ignored [S4]. `ShadowColor` and `Outlines`
are deprecated and have no effect [S4].

#### 3.8.6 Fog and Atmosphere

Fog follows the reference lighting shaders' exponential curve. Let `r` be the
Euclidean distance from the camera position to the fragment (not the
view-space depth) and `span = FogEnd - FogStart`. For `FogEnd > FogStart`:

```text
visibility = clamp((exp2(-4 * (r - FogStart) / span) - 1/16) / (1 - 1/16), 0, 1)
fog = 1 - visibility
shaded = lerp(shaded, FogColor, fog)
```

The reference pass computes `clamp(exp2(scale * r + start) - tail, 0, 1)` and
mixes towards `FogColor` by its complement; `tail = 1/16` places the curve's
end exactly at `FogEnd`, and the normalisation keeps visibility at one up to
`FogStart`. The curve therefore rises faster than a straight line in the
middle of the span.

For `FogEnd <= FogStart`, the transition is a step:
`fog = 0` when `r < FogStart`, `1` when `r >= FogStart`. `FogStart < 0` is
treated as `0`; `FogEnd` is clamped to `[FogStart, 100000]`. Fog is applied to
all opaque and transparent surfaces and to decals, but not to the sky,
`Highlight` overlays or UI. Particle billboards are faded out by the same
visibility, as the reference particle shader does, rather than tinted towards
`FogColor`. The fog blend happens in linear radiance before the tonemap.

**rustblox choice:** `FogColor` is used directly as linear radiance. The
default fog (`0`, `100000`, `(0.75, 0.75, 0.75)`) makes a surface at 50,000
studs 80% of the way to the fog colour.

An `Atmosphere` child of `Lighting` replaces the fog properties; when
one is present, `FogColor`, `FogStart` and `FogEnd` are ignored [S4][S32]. If
several `Atmosphere` instances exist, the first in depth-first order is used.
The defaults are [T1]:

| Property | Default | Visible role |
|:---------|:--------|:-------------|
| `Color` | `(0.7843, 0.6667, 0.4235)` | Base haze and horizon colour |
| `Decay` | `(0.3608, 0.2353, 0.0549)` | Colour away from the sun |
| `Density` | `0.395` | Extinction per 1000 studs |
| `Glare` | `0` | Sun halo strength |
| `Haze` | `0` | Extra sky/horizon veil |
| `Offset` | `0` | Horizon silhouette control |
| `StartDistance` | `0` | Distance where the atmosphere begins |

The atmospheric model is **rustblox choice** because the public reference
describes only qualitative scattering:

```text
x = max(0, r - StartDistance)
tau = Density * x / 1000
scatter = clamp((1 - exp(-tau)) * (1 - Offset), 0, 1)
cos_sun = dot(normalize(p - camera), sun_direction)
away = 0.5 * (1 - max(0, cos_sun))          -- 0 toward the sun, 1 away
decay_mix = away * clamp(Haze + Glare, 0, 1)
atmosphere_colour = lerp(Color, Decay, decay_mix)
haze = 1 - exp(-Haze * x / 1000)
atmosphere_colour = lerp(atmosphere_colour, Color, haze)
glare = Glare * pow(max(0, cos_sun), 8) * scatter
shaded = lerp(shaded, atmosphere_colour, scatter)
shaded += sun_colour * glare * 0.25
```

`StartDistance` is clamped to `[0, 100000]`; values above 100000 behave as
100000 and negative values as 0 [S32]. `Density`, `Haze` and `Glare` are
clamped to `[0, 1]`; `Offset` is clamped to `[-1, 1]`. `Offset` controls the
horizon transition: a larger offset reduces atmospheric veiling at the
horizon, sharpening distant silhouettes; a negative offset increases it.
`Atmosphere.Decay` only has an effect when `Haze` or `Glare` is above 0,
matching the documented condition [S32]; at both defaults the atmosphere
colour is `Color`. The base extinction is independent of the sun direction.

### 3.9 Local light sources

#### 3.9.1 Common rules

`PointLight`, `SpotLight` and `SurfaceLight` share `Light` properties [S19]:

| Property | Default | Contract |
|:---------|:--------|:---------|
| `Enabled` | `true` | A disabled light contributes nothing |
| `Brightness` | `1` | Non-negative radiance multiplier |
| `Color` | white | Linear light colour |
| `Shadows` | `false` | Enables a local shadow map on the capable tiers |

A light must be a direct child of a `BasePart` or `Attachment` that is a
descendant of `Workspace` [S20][S21][S22]. It emanates from the parent's
`CFrame.Position` for a part or `Attachment.WorldPosition` for an attachment.
A light nested deeper than a direct child is ignored. `Range` is clamped to
`[0, 120]`; the maximum range is always 120 studs [S4]. `Angle` is clamped to
`[0, 180]` degrees. `Brightness` is clamped to `[0, 1000]` for drawing.
**rustblox choice:** insertion defaults are:

| Class | `Range` | `Angle` | `Face` |
|:------|--------:|--------:|:-------|
| `PointLight` | `8` | — | — |
| `SpotLight` | `8` | `90` | `Front` |
| `SurfaceLight` | `8` | `0` | `Front` |

`Light.Enabled = true`, `Brightness = 1`, `Color = white` and `Shadows = false`
for all three.

#### 3.9.2 Face and axis

For a light parented to a `BasePart`, `Face` maps to the part-local outward
direction [S35]: `Right = +X`, `Top = +Y`, `Back = +Z`, `Left = -X`,
`Bottom = -Y`, `Front = -Z`. For an `Attachment`, the same `Face` maps to the
attachment's local axes with the same directions [S21]; this matters for
`SpotLight` and `SurfaceLight`.

A `SpotLight` emits a cone with its apex at the light position, its axis
along the face normal, and a full apex angle `Angle` [S21][S23]. `Angle = 180`
is a full hemisphere; `Angle = 0` is a degenerate pencil beam, treated as a
`1°` cone for drawing. The light's cone has a spherical base, so the range is
a sphere centred on the light and clipped by the cone.

A `SurfaceLight` parented to a part emits from the whole selected face, not
from a point [S22][S23]. **rustblox choice:** it is approximated as an area
emitter whose samples are distributed over the face rectangle; for each
receiver, the closest point on the face is used as the emitter position. A
`SurfaceLight` parented to an `Attachment` behaves exactly like a `SpotLight`
[S22].

#### 3.9.3 Range falloff

Two falloff models are selected by `Lighting.LightAttenuationMode` [T1]:

| Mode | Value | Falloff `w(d)` for `0 <= d < Range` |
|:-----|:-----:|:------------------------------------|
| `Legacy` | 0 | `(1 - (d/Range)^2)^2` |
| `Realistic` | 1 | `(1 - (d/Range)^4)^2 / max(d^2, 1)`; `w(0) = 1` |

`Range = 0` contributes nothing. `d` is the Euclidean distance from the
emitter to the fragment. Both models reach zero at `d = Range` and are
clamped to `[0, 1]`. The default mode is `Legacy` (0) [T1]. `Realistic` is
sharply inverse-square near the light and is intended for high `Brightness`
values; `Legacy` is the gameplay-friendly smooth falloff. These formulas are
**rustblox choice**; the original's falloff is shader-defined.

The local light contribution at a fragment is:

```text
L = normalize(light_position - p)
n_dot_l = max(dot(n, L), 0)
E_local = Color * Brightness * w(d) * cone * shadow
```

`E_local` is the light's radiance at the fragment. The diffuse and specular
contributions come from the BRDF in §3.10, using `E_local` in place of
`E_specular` and adding `albedo * diffuse_brdf * E_local * n_dot_l` to
`E_diffuse`. The diffuse term carries no `1/pi`, matching the reference
lighting passes; shadows multiply the whole contribution when the light and
tier support them.

#### 3.9.4 SpotLight cone

For a receiver direction `L` from the light and axis `A`:

```text
cos_theta = dot(normalize(p - light_position), A)
alpha = radians(Angle / 2)
beta = max(0, alpha - radians(5))
cone = smoothstep((cos_theta - cos(alpha)) / (cos(beta) - cos(alpha)))
```

with `smoothstep(t) = t*t*(3 - 2t)` on `t` clamped to `[0, 1]`; when
`cos(beta) == cos(alpha)` (the degenerate `Angle = 0` case treated as `1°`),
`cone = 1` inside the cone and `0` outside. The 5-degree feather is a
**rustblox choice**; the public reference gives only the full cone angle
[S21][S23]. The final spot contribution is `diffuse * cone` and
`specular * cone`.

A `SpotLight` also supports a spherical base: a point just outside the cone
but within `Range` receives no light once `cone` reaches 0. The light is not
cut by the part's geometry; the part may occlude it only through shadow maps.

#### 3.9.5 SurfaceLight

The `SurfaceLight.Angle` is the full apex angle of the emission cone measured
from the face normal at each emitter point [S23]:

- `Angle = 0` emits directly outward from the face (a degenerate pencil,
  treated as `1°`);
- `Angle = 90` emits over a cone with a `45°` half-angle around the normal;
- `Angle = 180` emits over a full hemisphere: the edge rays are perpendicular
  to the normal. The part's own face still blocks light behind it through the
  shadow test.

The cone factor is the same `cone` formula as §3.9.4, with `A` equal to the
face normal at the closest point. The face area is sampled at 3×3 points at
quality level 8 and above, 1 point (the face centre) below it; each sample
uses the same falloff and cone. The contribution is divided by the number of
samples. **rustblox choice:** this gives a smooth area-light look without
requiring a full light tree.

#### 3.9.6 Local-light shadows

A `PointLight` or `SpotLight` casts a shadow map when `Shadows = true` and the
resolved tier is `Future` (quality level 14 or above) [S23]. `SurfaceLight`
has no shadow map. The map attenuates only that light's diffuse and specular
terms; the sun/moon shadow and every other light are independent.

**rustblox choice:** the frame gives a shadow map to the nearest
`MAX_LOCAL_SHADOW_LIGHTS = 2` eligible lights, ordered by distance from
`Focus.Position`, with the snapshot order as the tie-break. The rest keep
their unshadowed contribution. A shadow map is 256×256 texels below quality
level 18 and 512×512 at 18 and above. The slot count is the cost bound: the
measured pass cost (§4.2 of `render.md`) scales with it, and two slots cover a
shadow-casting point and spot light together.

A spot light renders one perspective map along its face axis. The half-angle
is `clamp(Angle / 2, 0.5°, 70°)`; receivers outside the cone already receive
no light. A point light renders six 90° perspective cube faces in the order
`+X, -X, +Y, -Y, +Z, -Z`, and the shader selects the face whose axis is
dominant in the direction from the light to the receiver. The faces occupy six
consecutive texture-array layers per slot; a spot light uses the first.

The map stores the positive EVSM moments of the light-space NDC depth:

```text
warped(d)  = 2d - 1
m(d)       = exp2(7 * warped(d))
moments    = (blur(m), blur(m²))
```

The separable Gaussian blur radius is
`clamp(round(1 + 7 * ShadowSoftness), 1, 4)` texels with
`sigma = max(radius / 2, 0.75)`. Visibility is the Chebyshev bound with the
same variance floor and remap as the reference surface shaders:

```text
variance = max(mean(m²) - mean(m)², (7 * 0.006 * m_receiver)²)
p        = variance / (variance + (m_receiver - mean(m))²)   -- receiver behind the mean
visibility = clamp((p - 0.2) * 1.25, 0, 1)
receiver at or in front of mean(m) -> visibility = 1
```

The receiver is offset `0.02` studs along its normal and its NDC depth is
biased by `0.0015` before the moment is evaluated. The normal offset is small
enough that a contact shadow stays attached (peter-panning stays below a
tenth of a stud), while the depth bias removes the acne a curved or
normal-mapped receiver would otherwise show. Casters write nearest depth only;
transparent casters cast an opaque shadow (rustblox has no per-light
transmittance map yet). With `Shadows = false`, an ineligible tier or no
eligible light, no map is allocated or rendered and the frame matches the
unshadowed path exactly.

The surface term uses the direction from the fragment towards the light for
`n·L` and the specular half-vector; the contribution direction recorded in
`LocalLight::contribution` points the other way (emitter to receiver).

### 3.10 Surface shading model

The model's structure follows the reference shader pack's unified material
passes. `render.md` maps every reference family to the corresponding rustblox
pass and records which formulas and constants were adopted; the numeric
material parameters remain rustblox choices.

#### 3.10.1 Inputs

For each visible fragment:

| Input | Source |
|:------|:-------|
| `albedo` | `(Color × material albedo multiplier × texture sample)²`; `Neon` adds its emission |
| `roughness` | Material table or `RoughnessMap` green channel; clamped to `[0.02, 1]` |
| `metalness` | Material table or `MetalnessMap` blue channel; clamped to `[0, 1]` |
| `emission` | `Neon`, `CrackedLava`, `ForceField` or the emissive maps |
| `n` | World-space normal, or the negated geometric normal for a back face |
| `v` | `normalize(camera_position - p)` |
| `p` | World-space fragment position |

Authored colours and colour maps are gamma-2 encoded. The reference material
shaders decode an instance colour with `(2 * colour)^2` and encode their output
with the inverse `sqrt` convention; the display pass then squares it. rustblox
applies the same curve as `albedo = encoded^2`, where `encoded` is the product
of `Color`, the material albedo multiplier and the texture sample. Light
colours, ambient colours and the procedural sky are linear.

The material's albedo multiplier is `1` unless its table says otherwise. For a
`MeshPart` with a `SurfaceAppearance`, the map values replace the material
table's roughness, metalness and emission; the material's albedo multiplier is
still applied to `Color`.

#### 3.10.2 BRDF

The model follows the structure of the reference unified material shaders
(`DefaultUnified*FS`, `DefaultUnifiedFlatPBROpaqueFS`): a Lambert diffuse term
with no `1/pi` and a GGX distribution with the mobile visibility
approximation. `F0 = lerp(0.04, albedo, metalness)`, the normal-incidence
reflectance the reference uses.

```text
alpha = roughness^2
h = normalize(v + L)
n_dot_l = max(dot(n, L), 0)
n_dot_v = max(dot(n, v), 1e-4)
n_dot_h = max(dot(n, h), 1e-4)
l_dot_h = clamp(dot(L, h), 0, 1)

F0 = lerp((0.04, 0.04, 0.04), albedo, metalness)
F = F0 + (1 - F0) * (1 - l_dot_h)^5

D = alpha^2 / (pi * (n_dot_h^2 * (alpha^2 - 1) + 1)^2)
specular_response = F * (alpha^2 + alpha^4)
                  / ((n_dot_h^2 * (alpha^2 - 1) + 1)^2
                     * (l_dot_h * 3 + 0.5) * (n_dot_v * 0.75 + 0.25))
```

The reference folds the `pi` of `D` and the visibility denominator into this
one expression; evaluating `specular_response` per light is equivalent.
`diffuse_brdf` is `(1 - metalness)` without the `1/pi`; the direct light
intensities are the values the reference's lighting globals carry.

The outgoing radiance is

```text
out = albedo * (1 - metalness) * (E_diffuse + ambient_irradiance)
    + specular_response * E_direct * n_dot_l * shadow
    + emission
    + environment_specular
```

where `E_diffuse` is the sum of `sun_radiance * n_dot_l * shadow` and the
local light diffuse contributions, and `E_direct` is the per-light radiance
(the sum of the sun, moon and local light specular terms). The ambient term
uses `ambient_irradiance` from §3.8.2 (which already includes ambient
occlusion); the reference applies its flat ambient term to every material but
the canonical rustblox model keeps the metal part out of it.

#### 3.10.3 Environment and Reflectance

`Reflectance` blends the shaded result toward the sky reflection [S8]:

```text
r = reflect(-v, n)
env = sample_sky(r)                       -- skybox or default sky
response = material_reflection_response    -- §3.5.3
reflectance = clamp(Reflectance * response, 0, 1)
shaded = lerp(shaded, env, reflectance)
```

`EnvironmentSpecularScale` additionally adds the probe response without the
opaque blend, using the reference's environment BRDF (the Karis analytic fit
of the split-sum approximation) rather than a bare Fresnel term:

```text
c = (-1, -0.0275, -0.572, 0.022) * roughness + (1, 0.0425, 1.04, -0.04)
response = min(c.x^2, 2^(-9.28 * n_dot_v)) * c.x + c.y
ab = (-1.04, 1.04) * response + (c.z, c.w)
env_brdf = (F0 * ab.x + ab.y) / (ab.x + ab.y)
environment_specular = EnvironmentSpecularScale * env * env_brdf
```

The reflection contribution is added before the tonemap and after direct
lighting. `Reflectance = 1` makes the surface fully reflective for a material
with response `1`; `Reflectance = 0` disables it. A fully transparent part is
not drawn, so it has no reflection [S8]. `Neon` and `ForceField` set the
response to `0`.

`EnvironmentDiffuseScale` and `EnvironmentSpecularScale` add sky-derived
ambient and specular only on `Future`/`Unified` [S4]:

```text
ambient_irradiance += EnvironmentDiffuseScale * sky_irradiance * (1 - ao)
environment_specular = EnvironmentSpecularScale * sky_radiance(r) * env_brdf(F0, roughness, n_dot_v)
```

On lower tiers both scales behave as `0`. On `Future` they default to `0`, so
a place must opt in.

#### 3.10.4 Tonemapping and colour output

Each lighting pass writes `radiance * 2^ExposureCompensation` (the reference
shaders apply the frame exposure at that point, so bloom and sun rays see the
exposed image). The display pass then applies the reference rational curve
(`ImageProcessFS`) independently on every channel:

```text
x = max(0, exposed_radiance)
out = clamp(x * (2.51*x + 0.03) / (x * (2.51*x + 0.59) + 0.14), 0, 1)
srgb = 12.92*out if out <= 0.0031308 else 1.055*out^(1/2.4) - 0.055
```

The reference shader exposes the curve's four coefficients as runtime
constants; rustblox fixes them to the values above, which stay within a few
percent of the classic ACES approximation across the display range. Because
each channel rolls off on its own, an overbright saturated colour desaturates
towards white as it does in the original client; that is the visible behaviour
of the reference pass, and rustblox matches it. The reference then applies a
3x3 colour matrix and per-channel offsets (`ColorCorrectionEffect`); rustblox
applies the same class of correction through the documented display-referred
formula in §3.12.6 instead.

Exposure multiplies the linear radiance before the curve. A neutral colour
(`r = g = b`) is unchanged by the operator apart from the curve's brightness;
the curve is monotonic and bounded on `[0, 1]`. The CPU `post::tonemap`
helper applies the exposure itself, because it takes unexposed scene radiance;
it is the whole-operator mirror of the GPU path.

`ColorGradingEffect.TonemapperPreset = Retro` replaces the curve with
`mapped = peak / (1 + peak)`, scales the channels the same way, and then mixes
15% of the luminance into the result, imitating the flatter pre-2019 look and
its slight desaturation [S24]. The preset is chosen by the first
`ColorGradingEffect` under `Lighting` or the camera, in depth-first order.

### 3.11 Transparency, LocalTransparencyModifier and sorting

#### 3.11.1 Effective transparency

`BasePart.Transparency` is a local visual property in `[0, 1]`:
`0` opaque, `1` invisible [S8]. On a client,
`LocalTransparencyModifier` is a hidden, non-replicated multiplier. The
effective transparency is exactly the documented formula, clamped to
`[0, 1]` [S8]:

```text
t_eff = clamp(1 - (1 - Transparency) * (1 - LocalTransparencyModifier), 0, 1)
```

The server ignores `LocalTransparencyModifier` and uses `Transparency`.
Values assigned outside `[0, 1]` are clamped for drawing. `NaN` is treated as
`0` on the server and as the stored property value on the client; hosts should
reject non-finite writes at the property layer.

A `Decal`/`Texture` has its own `Transparency` and `LocalTransparencyModifier`
(formula above). Its effective opacity also includes the parent part's local
modifier, so a first-person character hides its decals with its parts:

```text
d_eff = clamp(1 - (1 - Decal.Transparency) *
                  (1 - Decal.LocalTransparencyModifier) *
                  (1 - parent.LocalTransparencyModifier), 0, 1)
decal_alpha = 1 - d_eff
```

The parent's `Transparency` does not attenuate the decal; a decal is visible
on a fully transparent part [S15]. **rustblox choice:** the parent's
`LocalTransparencyModifier` is included in `d_eff`, so first-person hiding of
a character also hides its decals.

#### 3.11.2 Passes and sort keys

The renderer has four ordered layers:

1. **Sky**: drawn first as the background, no depth write, no fog (§3.13).
2. **Opaque**: every drawn part with `t_eff = 0`, every PBR surface whose
   alpha mode is `Opaque`/`Overlay`/`TintMask`, and every alpha-tested surface
   that survives the alpha test. Opaque fragments write depth.
3. **Transparent**: every drawn part or PBR surface with `t_eff > 0`,
   including `Glass` and `ForceField`; decals whose effective alpha is below
   `1`; and transparent decals on opaque parts. Transparent fragments test
   against opaque depth but do not write depth.
4. **Overlays**: `Highlight` outlines and fills, then the post effects.

Opaque geometry is sorted front-to-back by the camera-space depth of the
part's bounding-box centre, to maximise early depth rejection. The order
does not change the final colour because opaque surfaces write depth and are
opaque; it only affects performance.

Transparent geometry is sorted back-to-front by the squared distance from the
camera position to the part's bounding-box centre (or the mesh bounds centre
for a `MeshPart`), largest first. Ties are broken deterministically by the
part's full instance path, then by creation order; tests must not rely on the
tie order. **rustblox choice:** the sort key is the object centre, not the
nearest or farthest point. This reproduces the documented limitation that
transparent objects are sorted as whole objects and that intersecting
transparent geometry can blend incorrectly [C2].

A part with `t_eff >= 1` is not drawn, writes no depth and casts no shadow.
A transparent part's shadow strength is `1 - t_eff`; a fully transparent part
casts no shadow. A transparent part still receives lighting and fog normally.

Decals are drawn as part of their parent's pass:

- an opaque decal on an opaque part may be merged into the opaque pass after
  the parent surface;
- a decal with `d_eff > 0` is drawn in the transparent pass immediately after
  its parent part's own surface, sorted within the same face by ascending
  `ZIndex` (lower first, higher on top) [S15].

`Highlight` overlays are not sorted with parts; they are applied after the
transparent pass, the post chain and the tonemap, and before the 2D overlay
(§3.14). The sky is never sorted with geometry.

#### 3.11.3 LocalTransparencyModifier

`LocalTransparencyModifier` is client-only and is not replicated [S8]. It is
used to fade the local character in first person and to hide local parts
without changing what other clients see. The renderer reads it only on the
client. A server-rendered frame ignores it. A client's local modifier does not
change collision, queries or replication.

The documented examples are reproduced in V9. The property is clamped before
combination; the combination is clamped again.

### 3.12 Post effects

#### 3.12.1 Parenting, enabling and order

A post effect draws only when `Enabled = true` and its parent is `Lighting`
or `Workspace.CurrentCamera` [S24]. Effects under both parents are collected;
those under `Lighting` apply to the whole place and those under the camera
apply only to that camera. An effect nested deeper than a direct child is
ignored. `PostEffect.Enabled` defaults to `true` for the concrete effect
classes; **rustblox choice:** the tracker's abstract parent default is not
used.

The canonical pass order is **rustblox choice** because the public reference
does not state one. Effects are applied to the rendered HDR image in this
order:

1. `DepthOfFieldEffect`
2. `BlurEffect`
3. `BloomEffect`
4. `SunRaysEffect`
5. tonemap (§3.10.4), including `ColorGradingEffect`
6. `ColorCorrectionEffect`, folded into the display pass's post-curve matrix
   (see below)

Exposure is not a separate post step: `ExposureCompensation` multiplies the
scene radiance while the lighting passes write it, before bloom and sun rays
accumulate, as in the reference client. The display pass therefore reads
already-exposed radiance and only applies the curve.

`Highlight` fills and outlines are a display-referred overlay rather than a
post effect; they composite after this chain and before the 2D GUI overlay
(§3.14).

Multiple effects of the same class compose in depth-first order: `Lighting`
descendants first, then camera descendants. `ColorCorrectionEffect` composes
its parameters as a chain; multiple bloom, blur, sun-rays and depth-of-field
effects combine as described in their sections. Post effects do not affect
the sky separately; they filter the composed image, so they do affect the sky
pixels.

#### 3.12.2 ColorCorrectionEffect

Parameters and defaults [S25]:

| Parameter | Default | Meaning |
|:----------|:--------|:--------|
| `Brightness` | `0` | Additive brightness shift; `-1` black, `+1` white |
| `Contrast` | `0` | Separation of dark and light; negative reduces, positive increases |
| `Saturation` | `0` | Colour intensity; `-1` fully desaturated, positive increases |
| `TintColor` | white | Multiplies the RGB channels |
| `ColorLutContent` | empty | Optional 3-D colour lookup table |
| `ColorLutIntensity` | `1` | Blend factor for the LUT |

The canonical per-pixel formula is **rustblox choice**, ordered as documented
by the parameter meanings [S25]. It is affine before the final clamp, and the
display pass applies it in the reference's position: after the tone curve and
before the sRGB encode. `ColorCorrection::apply` is the display-referred byte
mirror; `DisplayMatrix` is the affine part the GPU applies.

```text
Y = 0.2126*R + 0.7152*G + 0.0722*B
c1 = Y + (c - Y) * (1 + Saturation)
c2 = (c1 - 0.5) * (1 + Contrast) + 0.5
c3 = c2 * TintColor
c4 = clamp(c3 + Brightness, 0, 1)
if ColorLutContent is present:
    c4 = lerp(c4, lut(c4), clamp(ColorLutIntensity, 0, 1))
```

`Brightness` and `Contrast` are clamped to `[-1, 1]`; `Saturation` is clamped
to at least `-1` and has no upper clamp. The LUT is a 32×32×32 RGB cube
sampled with trilinear filtering; the asset encoding is out of scope and an
unreadable LUT is ignored. The five phases fold into one 3×3 matrix plus
offsets; a chain of effects composes its matrices and clamps once after the
whole chain, matching `ImageProcessFS`'s single matrix and clamp. The matrix
is applied to the tone curve's display-linear output, before the sRGB encode,
so `Brightness` and `Contrast` are linear-display shifts rather than
sRGB-byte shifts. A default `ColorCorrectionEffect` is the identity.

#### 3.12.3 BloomEffect

Parameters and defaults [S26]:

| Parameter | Default | Meaning |
|:----------|:--------|:--------|
| `Threshold` | `0.95` | Maximum channel above which a pixel blooms; `0` blooms every non-black pixel, `1` needs more than full white |
| `Intensity` | `0.4` | Additive strength of the blurred bright pass |
| `Size` | `24` | Bloom radius in pixels; `0` removes the Gaussian blur but the fixed pyramid still bleeds |

The canonical bright-pass weight is the reference's
`DownSampleGjoelFS` knee (`docs/spec/render.md` §2.14):

```text
peak = max(R, G, B)
weight = max(peak - Threshold, 0) / (peak + 0.001)
bright = min(color * weight, 4)
```

The maximum channel, not a luminance, selects the pixel: a saturated emissive
whose luminance is below `Threshold` still blooms when one channel is above
it. The `0.001` tail keeps a black pixel at zero. The GPU spreads the bright
layer over a fixed four-level pyramid (half, quarter, eighth and sixteenth
resolution); `Size / 3` is the Gaussian sigma in full-resolution pixels
(`Size / 6` at the half-resolution bright level, capped at `Blur7FS`'s seven
tap pairs). `Size` therefore scales the blur but the pyramid still bleeds at
`Size = 0`. `Bloom::bright_pass` and `Bloom::contribution` are the CPU mirror
of the pre-pyramid layer. Multiple `BloomEffect` objects add their layers. The
bright pass is computed on HDR radiance before the tonemap, so `Neon` and the
sun can bloom.

#### 3.12.4 BlurEffect

`BlurEffect.Size` is the Gaussian blur radius in pixels [S27]. Only one blur
is applied: among enabled effects, the one with the greatest `Size` wins;
ties use the first in depth-first order. The canonical kernel is
**rustblox choice**:

```text
sigma = Size / 3
radius = ceil(Size)
weights[i] = exp(-(i*i) / (2*sigma*sigma)), normalised
```

A separable horizontal-then-vertical Gaussian with those weights is applied.
`Size = 0` disables the effect. The blur is applied after depth of field and
before bloom; it does not blur the UI or the post-effect overlays added after
it.

#### 3.12.5 SunRaysEffect

`SunRaysEffect` draws a radial halo around the screen-space sun position
[S28]. The sun position is the projection of `sun_direction` from the camera;
the effect is visible only when the sun is in front of the camera and above
the horizon. World geometry between the camera and the sun occludes the rays;
the occlusion uses the depth buffer, so opaque parts and meshes block it,
while the sky background and fully transparent parts do not.

Parameters [S28]:

| Parameter | Default | Meaning |
|:----------|:--------|:--------|
| `Intensity` | `0.25` | Opacity of the rays; `0` invisible, `1` strongest |
| `Spread` | `1` | Angular width of the radial sampling; clamped to `[0, 1]` |

**rustblox choice:** the effect samples 32 radial directions from the sun
screen position over a radius of `Spread * min(W, H) * 0.5` pixels, weights
samples by `exp(-r / radius)` and by the sun's visible depth, multiplies by
`Intensity`, and adds the sun-coloured result before the tonemap. Values of
`Spread` outside `[0, 1]` are treated as undefined by the reference [S28];
rustblox clamps them. Multiple `SunRaysEffect` objects add their contributions.

#### 3.12.6 DepthOfFieldEffect

Parameters and defaults [S29]:

| Parameter | Default | Meaning |
|:----------|:--------|:--------|
| `FocusDistance` | `0.05` | Distance from the camera, in studs, that is in focus |
| `InFocusRadius` | `10` | Half-width of the in-focus band, in studs |
| `NearIntensity` | `0.75` | Blur strength for objects closer than the in-focus band |
| `FarIntensity` | `0.75` | Blur strength for objects farther than the in-focus band |

For a fragment at distance `d` from the camera, the canonical strength
**rustblox choice** is:

```text
near_band = max(FocusDistance - InFocusRadius, 0.001)
far_start = FocusDistance + InFocusRadius
if d < FocusDistance - InFocusRadius:
    s = NearIntensity * clamp((FocusDistance - InFocusRadius - d) / near_band, 0, 1)
else if d > far_start:
    s = FarIntensity * (1 - exp(-(d - far_start) / max(FocusDistance, 1)))
else:
    s = 0
```

The blur is a Gaussian with `sigma = 24 * s` pixels, applied after any
`BlurEffect`; when both are present the sigmas combine in quadrature. Multiple
depth-of-field effects use the per-pixel maximum `s`. `s = 0` leaves the pixel
sharp.

#### 3.12.7 ColorGradingEffect

`ColorGradingEffect.TonemapperPreset` selects the tonemap used in
§3.10.4 [S24]:

- `Default` (0): the per-channel reference curve above;
- `Retro` (1): the Reinhard-like curve and slight desaturation above.

The effect has no other parameters in this version. It is applied at the
tonemap step, before `ColorCorrectionEffect`.

### 3.13 Sky

A `Sky` under `Lighting` replaces the procedural background [S31]. If several
exist, the first in depth-first order is used; the others are ignored. The
skybox is a cube at infinity with six faces. The canonical face mapping is:

| Sky property | Direction |
|:-------------|:----------|
| `SkyboxFrontContent`/`SkyboxFt` | `-Z` |
| `SkyboxBackContent`/`SkyboxBk` | `+Z` |
| `SkyboxRightContent`/`SkyboxRt` | `+X` |
| `SkyboxLeftContent`/`SkyboxLf` | `-X` |
| `SkyboxUpContent`/`SkyboxUp` | `+Y` |
| `SkyboxDownContent`/`SkyboxDn` | `-Y` |

`SkyboxOrientation` is a `Vector3` of degrees applied in `XYZ` Euler order;
the sampled direction is rotated by the inverse of that rotation. A missing
or unreadable face image is replaced by the corresponding procedural face
colour. Each face is multiplied by a top/bottom tint before the gamma-2
decode: `mix(bottom, top, clamp(y, 0, 1))` in skybox space, where the two
colours are sampled from the engine's upper/lower time-of-day sequences. The
pinned reference's sequences and keyframes are recorded in
`docs/spec/render.md` §2.11. The sky does not receive fog or shadows; it is
affected by exposure, tonemap, bloom, sun rays and colour correction.

Celestial bodies and stars:

- `CelestialBodiesShown = false` hides the sun, moon and stars regardless of
  the other properties [S31].
- The sun sprite is drawn at `sun_direction` with an angular diameter of
  `SunAngularSize` degrees (default `21`). The moon sprite is drawn at
  `moon_direction` with `MoonAngularSize` degrees (default `11`) and phase
  `0.75`. The sun is visible when `sun_direction.y > -0.1045` (-6°); the moon
  when `moon_direction.y > -0.1045`. Both are drawn as camera-facing
  billboards before the world geometry, and their up axis follows the camera
  rather than the skybox zenith.
- `StarCount` (default `3000`) stars are distributed deterministically over
  the celestial sphere using a fixed hash of an equal-area cell. The expected
  count is exactly `StarCount`. **rustblox choice:** each star is a
  two-pixel camera-facing sprite whose brightness varies with its hash and a
  slow twinkle, and its visible opacity is
  `clamp(-sun_direction.y / 0.1, 0, 1)` so stars fade in after sunset. The
  field rotates with `SkyboxOrientation`. Stars are not drawn when the sky's
  `CelestialBodiesShown` is false.
- `SunTextureContent`/`SunTextureId` and `MoonTextureContent`/`MoonTextureId`
  supply the sprite images. When no image is loaded, a procedural disc of the
  same angular size is drawn, so the sun and moon do not depend on a content
  package. The default images are the host's own neutral white disc and grey
  moon; no original asset is shipped.

If no `Sky` exists, the renderer draws a procedural sky:

```text
zenith  = (0.15, 0.32, 0.75)
horizon = (0.68, 0.78, 0.92)
ground  = (0.22, 0.22, 0.24)
```

blended by view direction, with the same sun, moon and star rules. The
procedural sky is also the environment map used by `Reflectance` and the
environment scales when no `Sky` is present.

### 3.14 Highlight

A `Highlight` draws a silhouette and an interior overlay over an object
[S30]. The target is `Adornee` when set, otherwise the `Highlight`'s parent.
A `Highlight` under `Workspace`, a `Model` or a `BasePart` is considered; it
applies to every `BasePart` descendant of the target (and to the target itself
when it is a `BasePart`). A highlight under another service is not drawn.

Parameters and defaults [S30]:

| Parameter | Default | Meaning |
|:----------|:--------|:--------|
| `Enabled` | `true` | Whether the highlight draws |
| `FillColor` | `(1, 0, 0)` | Interior colour |
| `FillTransparency` | `0.5` | Interior opacity `1 - FillTransparency` |
| `OutlineColor` | `(1, 1, 1)` | Outline colour |
| `OutlineTransparency` | `0` | Outline opacity `1 - OutlineTransparency` |
| `DepthMode` | `AlwaysOnTop` (0) | `AlwaysOnTop` ignores scene depth; `Occluded` is hidden by nearer geometry |
| `LineThickness` | `1` | Hidden property; outline width in pixels |
| `Adornee` | `nil` | Optional external target |

`FillTransparency` and `OutlineTransparency` are clamped to `[0, 1]`;
`LineThickness` is clamped to `[1, 16]` pixels. The fill is drawn over the
target's pixels with alpha `1 - FillTransparency`; the outline is the ring
between the target silhouette and a dilation of `LineThickness` pixels, with
alpha `1 - OutlineTransparency`.

`DepthMode = AlwaysOnTop` draws the highlight after all scene geometry with
depth testing disabled; `Occluded` uses the scene depth test so a nearer part
hides the highlight. The fill and outline are display-referred overlays: they
composite into the sRGB-encoded display image after the exposure, tonemap,
`ColorGradingEffect` and `ColorCorrectionEffect` chain, so the authored
`FillColor` and `OutlineColor` arrive as written, and a one-pixel
`LineThickness` keeps its full opacity. They are not fogged, bloomed or
otherwise post-processed; the 2D GUI overlay still draws on top. This ordering
is a **rustblox choice** justified by the observable overlay behaviour; the
parameters and defaults are from the class reference [S30].

A client draws at most 255 `Highlight` instances at once. Disabled highlights
still consume a slot, and any highlight beyond the limit is silently ignored
[S30]. **rustblox choice:** slots are assigned in depth-first order from
`Workspace`, so the first 255 in that order are drawn; tests must not depend
on the order beyond that rule.

## 4. Test vectors

The vectors below are deterministic. They assume:

- `SignalBehavior = Immediate` where an event is involved;
- `Color3` components are linear values in `[0, 1]`;
- `CFrame` and `Vector3` fields are `f32`; comparisons use `1e-6` absolute
  error unless stated.

### V1. Field-of-view mode conversion

Viewport `800 × 600`, `FieldOfView = 70`, `ProjectionType = Perspective`.
Compute the half-angle tangents and read back the three FOV properties.

```text
aspect = 800 / 600 = 4/3
tan(x) uses degrees
```

| Mode | `tan_v` | `tan_h` | vertical FOV | horizontal FOV | diagonal FOV | max-axis FOV |
|:-----|--------:|--------:|-------------:|---------------:|-------------:|-------------:|
| `Vertical` | `0.700207538` | `0.933610051` | `70` | `86.0671` | `98.8142` | `86.0671` |
| `Diagonal` | `0.420124523` | `0.560166031` | `45.5769` | `58.5121` | `70` | `58.5121` |
| `MaxAxis` | `0.525155654` | `0.700207538` | `55.4129` | `70` | `82.3887` | `70` |

Angles are degrees, tolerance `1e-4`; tangents tolerance `1e-9`.

Write vectors, same viewport:

| Starting mode | Write | Expected `FieldOfView` | Expected readback |
|:--------------|:------|:-----------------------|:------------------|
| `Vertical` | `DiagonalFieldOfView = 70` | `45.5769` | diagonal `70` |
| `Vertical` | `MaxAxisFieldOfView = 70` | `55.4129` | max axis `70` |
| `MaxAxis` | `MaxAxisFieldOfView = 70` | `70` | vertical `55.4129` |
| `MaxAxis` | `DiagonalFieldOfView = 70` | `58.5121` | diagonal `70` |
| `Diagonal` | `MaxAxisFieldOfView = 70` | `82.3887` | max axis `70` |
| `Vertical` | `MaxAxisFieldOfView = 86.0671` | `70` | max axis `86.0671` |

`FieldOfView = 0` reads `1`; `FieldOfView = 200` reads `120`.

### V2. Perspective projection

Camera at the origin with identity `CFrame` (looking along `-Z`), viewport
`800 × 600`, `FieldOfView = 90` in each mode. `WorldToViewportPoint` results
are `(x, y, depth, on_screen)`.

| Point | Mode | Expected |
|:------|:-----|:---------|
| `(0, 0, -10)` | `Vertical` | `(400, 300, 10, true)` |
| `(4, 3, -10)` | `Vertical` | `(520, 210, 10, true)` |
| `(-4, -3, -10)` | `Vertical` | `(280, 390, 10, true)` |
| `(4, 3, -10)` | `Diagonal` | `(600, 150, 10, true)` |
| `(-4, -3, -10)` | `Diagonal` | `(200, 450, 10, true)` |
| `(4, 3, -10)` | `MaxAxis` | `(560, 180, 10, true)` |
| `(-4, -3, -10)` | `MaxAxis` | `(240, 420, 10, true)` |
| `(0, 0, 10)` | any | `(NaN, NaN, -10, false)` |

For `Vertical` with `FieldOfView = 90`, `tan_v = 1`, `tan_h = 4/3`. For
`Diagonal`, `tan_v = 0.6`, `tan_h = 0.8`. For `MaxAxis`, `tan_v = 0.75`,
`tan_h = 1`.

GUI inset vector: fullscreen `800 × 600`, device inset `(10, 20)`, core inset
`(0, 36)`. For point `(4, 3, -10)` in `Vertical` mode:

```text
WorldToViewportPoint -> (510, 190, 10, true)
WorldToScreenPoint   -> (510, 154, 10, true)
ViewportSize         -> (790, 580)
```

### V3. Screen and viewport rays

Camera at the origin, identity `CFrame`, viewport `800 × 600`,
`FieldOfView = 90` in `Vertical` mode, no insets.

| Call | Expected origin | Expected direction |
|:-----|:----------------|:-------------------|
| `ViewportPointToRay(400, 300, 0)` | `(0, 0, 0)` | `(0, 0, -1)` |
| `ViewportPointToRay(400, 300, 5)` | `(0, 0, -5)` | `(0, 0, -1)` |
| `ViewportPointToRay(600, 300, 10)` | `(5.547002, 0, -8.320503)` | `(0.554700, 0, -0.832050)` |

Round trip: `WorldToViewportPoint(ViewportPointToRay(600, 300, 10).Origin)`
returns `(600, 300, 8.320503, true)`.

`ScreenPointToRay` with core inset `(0, 36)` and no device inset:
`ScreenPointToRay(400, 336, 5)` returns origin `(0, 0, -5)` and direction
`(0, 0, -1)`. `ViewportPointToRay(400, 300, 5)` returns the same ray.

`ViewportPointToRay` with device inset `(10, 20)` and no core inset:
`ViewportPointToRay(390, 280, 5)` returns the centre ray with origin
`(0, 0, -5)`.

### V4. Camera orientation

Camera `CFrame = CFrame.Angles(0, radians(90), 0)`, position `(0, 0, 0)`,
viewport `800 × 600`, `FieldOfView = 90` `Vertical`. The camera looks along
`-X`.

| World point | Expected viewport point |
|:------------|:------------------------|
| `(-10, 0, 0)` | `(400, 300, 10, true)` |
| `(0, 0, -10)` | `(NaN, NaN, 0, false)` because the depth is exactly `0` |
| `(-10, 0, 20)` | `(-200, 300, 10, false)` because the point is to the left of the rotated camera and beyond the viewport |

The second row illustrates the depth guard; the third row is a valid projection
outside the viewport.

### V5. Orthographic projection

Viewport `800 × 600`, `ProjectionType = Orthographic`,
`OrthographicSize = 10`, camera at the origin with identity `CFrame`.

| `OrthographicMode` | Point | Expected |
|:-------------------|:------|:---------|
| `Vertical` | `(2, 1.5, -10)` | `(520, 210, 10, true)` |
| `Diagonal` | `(2, 1.5, -10)` | `(600, 150, 10, true)` |
| `MaxAxis` | `(2, 1.5, -10)` | `(560, 180, 10, true)` |
| `Horizontal` | `(2, 1.5, -10)` | `(560, 180, 10, true)` |

The orthographic ray at `(400, 300, 5)` is origin `(0, 0, -5)` and direction
`(0, 0, -1)`.

### V6. Sun and moon direction

Use the model in §3.8.3. `ClockTime` is hours, `GeographicLatitude` is
degrees. Tolerance `1e-6`.

| `ClockTime` | Latitude | Expected `GetSunDirection()` |
|:-----------:|---------:|:-----------------------------|
| `0` | `0` | `(0, -0.917060, 0.398749)` |
| `6` | `0` | `(1, 0, 0)` |
| `12` | `0` | `(0, 0.917060, -0.398749)` |
| `18` | `0` | `(-1, 0, 0)` |
| `12` | `23.5` | `(0, 1, 0)` |
| `12` | `41.7333` | `(0, 0.949790, 0.312887)` |
| `14` | `41.7333` | `(-0.5, 0.822543, 0.270968)` |
| `9` | `41.7333` | `(0.707107, 0.671603, 0.221245)` |
| `23` | `41.7333` | `(-0.258819, -0.917427, -0.302226)` |
| `12` | `90` | `(0, 0.398749, 0.917060)` |
| `12` | `-90` | `(0, -0.398749, -0.917060)` |
| `14` | `-41.7333` | `(-0.5, 0.362799, -0.786369)` |

`GetMoonDirection()` is the negation of every row. The default place
(`ClockTime = 14`, `GeographicLatitude = 41.7333`) has the sun at about
`55.34°` elevation, and the moon below the horizon.

### V7. Fog factor

Use §3.8.6, Euclidean distance `r` from the camera.

| `FogStart` | `FogEnd` | `r` | Expected `fog` |
|-----------:|---------:|----:|---------------:|
| `100` | `500` | `0` | `0` |
| `100` | `500` | `100` | `0` |
| `100` | `500` | `200` | `0.533333` |
| `100` | `500` | `300` | `0.8` |
| `100` | `500` | `500` | `1` |
| `100` | `500` | `1000` | `1` |
| `0` | `100000` | `25000` | `0.533333` |
| `0` | `100000` | `50000` | `0.8` |
| `0` | `100000` | `100000` | `1` |
| `500` | `100` | `400` | `0` |
| `500` | `100` | `500` | `1` |
| `500` | `100` | `1000` | `1` |

Fog composite: `FogStart = 0`, `FogEnd = 100000`,
`FogColor = (0.75, 0.75, 0.75)`, surface colour `(0.2, 0.1, 0.05)` at
`r = 50000` gives `(0.64, 0.62, 0.61)`.

### V8. Local light falloff

`Legacy` mode, `Range = 16`, `Brightness = 1`. `w(d)` from §3.9.3:

| `d` | `w(d)` |
|----:|-------:|
| `0` | `1` |
| `1` | `0.992202759` |
| `2` | `0.968994141` |
| `4` | `0.878906250` |
| `6` | `0.738525391` |
| `8` | `0.562500000` |
| `12` | `0.191406250` |
| `16` | `0` |

`Realistic` mode, same range:

| `d` | `w(d)` |
|----:|-------:|
| `0` | `1` |
| `1` | `0.999969483` |
| `2` | `0.249877945` |
| `4` | `0.062012672` |
| `6` | `0.026690008` |
| `8` | `0.013732910` |
| `12` | `0.003245142` |
| `16` | `0` |

`Range = 200` is clamped to `120`; `Range = 0` gives `w = 0` everywhere.
`Brightness = 2` at `d = 8` in `Legacy` mode gives an unshadowed
irradiance factor of `2 * 0.5625 = 1.125` before `n·l`.

Spot cone, `Angle = 60°` (feather 5°), `theta` measured from the axis:

| `theta` | `cone` |
|--------:|-------:|
| `0` | `1` |
| `15` | `1` |
| `25` | `1` |
| `27.5` | `0.531419` |
| `30` | `0` |
| `45` | `0` |

`Angle = 180°` gives `cone = 1` for `theta < 85°` and `0` at `90°`.
`Angle = 30°` gives `cone = 1` up to `10°`, `0` at `15°`.

### V9. Effective transparency and sorting

`LocalTransparencyModifier` formula, `Transparency = 0.5`:

| `LocalTransparencyModifier` | Effective transparency |
|----------------------------:|-----------------------:|
| `0` | `0.5` |
| `0.25` | `0.625` |
| `0.5` | `0.75` |
| `0.75` | `0.875` |
| `1` | `1` |

`Transparency = 0`, `LocalTransparencyModifier = 1` gives `1` (invisible).
`Transparency = 1`, `LocalTransparencyModifier = 0` gives `1`.

Sorting: camera at the origin looking along `-Z`. Three transparent parts with
`Transparency = 0.5`, `Size = (1, 1, 1)`, at positions:

| Part | Position | Full name |
|:-----|:---------|:----------|
| A | `(0, 0, -10)` | `Workspace.A` |
| B | `(0, 0, -20)` | `Workspace.B` |
| C | `(0, 0, -5)` | `Workspace.C` |

Transparent draw order: `B, A, C` (farthest first). Opaque draw order:
`C, A, B` (nearest first). If A and B were both at `z = -10`, the tie is
resolved by ascending full name, so `A` before `B` in both passes; the
transparent pass still draws equal-distance objects in that ascending name
order. Tests must not treat that tie order as stable across engines.

Decal order on one face: `ZIndex = 1` draws first, then `ZIndex = 2`, then
`ZIndex = 3`; the last is on top. A decal on another face is independent.

### V10. Color correction

Input linear/display value `(0.5, 0.25, 0.75)`,
`Saturation = 0.5`, `Contrast = 0.2`, `Brightness = 0.1`,
`TintColor = (1, 0.8, 0.6)`, no LUT. Apply §3.12.2.

```text
Y  = 0.339250
c1 = (0.580375, 0.205375, 0.955375)
c2 = (0.596450, 0.146450, 1.046450)
c3 = (0.596450, 0.117160, 0.627870)
c4 = (0.696450, 0.217160, 0.727870)
```

Additional one-channel checks:

| Input `c` | `Saturation` | `Contrast` | `Brightness` | `Tint` | Expected |
|:----------|-------------:|-----------:|-------------:|:-------|:---------|
| `(0.8, 0.8, 0.8)` | `-1` | `0` | `0` | white | `(0.8, 0.8, 0.8)` |
| `(0.8, 0.2, 0.4)` | `0` | `0` | `-0.5` | white | `(0.3, 0, 0)` |
| `(1, 1, 1)` | `0` | `0` | `-1` | white | `(0, 0, 0)` |
| `(0, 0, 0)` | `0` | `0` | `1` | white | `(1, 1, 1)` |

### V11. Bloom threshold

`Threshold = 0.95`, `Intensity = 0.4`, one pixel. The weight is
`max(peak - 0.95, 0) / (peak + 0.001)` on the maximum channel:

| Pixel | Peak | Weight | Bright layer | Added radiance |
|:------|-----:|-------:|-------------:|---------------:|
| `(1, 1, 1)` | `1` | `0.04995005` | `(0.04995005, ...)` | `(0.01998002, ...)` |
| `(1, 0.9, 0.8)` | `1` | `0.04995005` | `(0.04995005, 0.04495505, 0.03996004)` | `0.4 ×` the layer |
| `(0.5, 0.5, 0.5)` | `0.5` | `0` | `(0, 0, 0)` | `(0, 0, 0)` |

With `Size = 24`, the bright layer is blurred with `sigma = 8` pixels at full
resolution and spread over the four-level pyramid; the pyramid adds the coarse
levels with weight `0.5` and the bright pass is normalised by `1.875`.

### V12. Depth of field

`FocusDistance = 100`, `InFocusRadius = 20`, `NearIntensity = 0.75`,
`FarIntensity = 0.5`. Apply §3.12.6.

| Distance `d` | Expected strength `s` |
|-------------:|----------------------:|
| `0` | `0.75` |
| `50` | `0.28125` |
| `80` | `0` |
| `100` | `0` |
| `120` | `0` |
| `150` | `0.129591` |
| `200` | `0.275336` |
| `500` | `0.488815` |

The blur sigma is `24 * s` pixels; at `s = 0` the pixel is sharp.

### V13. Decal and texture UVs

Front face of a part with `Size = (8, 6, 2)`. The face size is `8 × 6`; the
front face origin is `(+4, +3, -1)`, `+u = -X`, `+v = -Y`.

| Point on face (part local) | Face coordinates `(u_s, v_s)` | Decal UV `(u, v)` |
|:---------------------------|:------------------------------|:------------------|
| `(+4, +3, -1)` | `(0, 0)` | `(0, 0)` |
| `(+4, -3, -1)` | `(0, 6)` | `(0, 1)` |
| `(-4, +3, -1)` | `(8, 0)` | `(1, 0)` |
| `(-4, -3, -1)` | `(8, 6)` | `(1, 1)` |
| `(0, 0, -1)` | `(4, 3)` | `(0.5, 0.5)` |

Texture with `StudsPerTileU = 2`, `StudsPerTileV = 2`, zero offset:

| Face coordinates `(u_s, v_s)` | Sampled UV `(s, t)` |
|:------------------------------|:--------------------|
| `(0, 0)` | `(0, 0)` |
| `(1, 0.5)` | `(0.5, 0.25)` |
| `(2, 2)` | `(1, 1)` which repeats to `(0, 0)` |
| `(4, 3)` | `(2, 1.5)` which repeats to `(0, 0.5)` |

With `OffsetStudsU = 0.5` and `OffsetStudsV = 0`, the point `(u_s, v_s) =
(0.5, 0)` samples `(0, 0)` instead of `(0.25, 0)`. `StudsPerTile = 0` is
treated as `0.001`.

Decal with `UVScale = (2, 2)`, `UVOffset = (0, 0)` at face centre
`(4, 3)` samples `(1, 1)` and clamps to the bottom-right texel; a texture
would repeat instead. Decal `Rotation = 90` maps the face top-left
`(u, v) = (0, 0)` to sample `(0, 1)` and the face top-right `(1, 0)` to
sample `(0, 0)` by the formula in §3.7.1; the visible image is turned
clockwise by 90°.

### V14. Primitive geometry

Use part-local coordinates and `Size = (4, 2, 2)` unless stated.

| Shape | Check | Expected |
|:------|:------|:---------|
| `Block` | Vertex extremes | `(±2, ±1, ±1)`; face normals `±X`, `±Y`, `±Z` |
| `Ball` | Point on surface and normal | `(2, 0, 0)` with normal `(1, 0, 0)`; `(0, 1, 0)` with normal `(0, 1, 0)` |
| `Cylinder` | Axis and caps | Axis is X; `(0, 1, 0)` is on the curved surface with normal `(0, 1, 0)`; caps are at `x = ±2` |
| `Wedge` | Sloped-face plane and normal | Vertices include `(±2, -1, -1)` and `(±2, 1, 1)`; the sloped face satisfies `y - z = 0`; outward normal `(0, 0.707107, -0.707107)` |
| `CornerWedge` | Apex and base | Base rectangle at `y = -1`; apex `(2, 1, 1)`; bottom area `4 × 2 = 8`; back and right faces vertical; front and left sloped |
| `Capsule` | Degenerate case `Size = (2, 1, 2)` | `r = 1`, cylindrical length `max(0, 1 - 2) = 0`, so a sphere of radius `1` |

For `Size = (4, 1, 2)` the wedge slope normal is
`normalize((0, Sz, -Sy)) = normalize((0, 2, -1)) = (0, 0.894427, -0.447214)`.

### V15. Atmosphere extinction

`Atmosphere` under `Lighting`, `Density = 0.395`, `StartDistance = 0`,
`Offset = 0`, camera at the origin. `r` is the distance to the fragment.

| `r` | Expected `scatter` |
|----:|-------------------:|
| `0` | `0` |
| `100` | `0.038730` |
| `500` | `0.179220` |
| `1000` | `0.326320` |
| `2000` | `0.546155` |

The formula is `scatter = 1 - exp(-Density * r / 1000)`. At `r = 1000` the
transmittance is `0.673680`.

### V16. Highlight and light limits

- Inserting 256 enabled `Highlight` instances under `Workspace` draws exactly
  the first 255 in depth-first order; the 256th is ignored and does not raise
  an error.
- A disabled `Highlight` still consumes one of the 255 slots.
- A `PointLight` with `Range = 120` and a second with `Range = 121` have the
  same visible falloff (the second is clamped to 120).
- A `SpotLight` with `Angle = 181` is clamped to `180`; `Angle = -1` is
  clamped to `0`.

## 5. Open questions

1. **Sun-path formula.** The original engine's exact sun and moon path is not
   public. Canonical: the fixed-declination model in §3.8.3 (12-hour day,
   `GeographicLatitude - 23.5` tilt, no seasonal variation), labelled
   rustblox choice. The original may use a different azimuth origin, a
   different 23.5° offset, or a non-unit radius.
2. **`Ambient` and `ShadowSoftness` defaults.** The public reference says
   `Ambient` defaults to black and `ShadowSoftness` to `0.2`; the tracker
   default field reports `0.5` for both. Canonical: follow the reference
   (`0,0,0` and `0.2`). `GlobalShadows` likewise defaults to `true` in the
   canonical model although the tracker field says `false`.
3. **`Technology` default and mutability.** The property is read-only to
   scripts and deprecated [S4][S7]. Canonical: an unset place resolves to
   `Compatibility`; a place file may carry any tier. The current
   `LightingStyle`/`PrioritizeLightingQuality` relationship to the old tier is
   not specified publicly.
4. **`Unified` tier.** The enum value exists but has no public description.
   Canonical: `Future` at quality 14+, otherwise `ShadowMap`.
5. **`LightingStyle` versus `Technology`.** The reference says `Soft` with
   `PrioritizeLightingQuality` can use shadow maps, which blurs the tier
   model. Canonical: `Soft` keeps the tier's shadows but disables PBR
   specular and environment reflections.
6. **Default camera controller.** The default PlayerScripts are not part of
   this repository or its allowed sources. The `CameraType` formulas in
   §3.3.5 are authored to match the one-line enum descriptions [S3]; exact
   spring speeds, collision/push-in, touch gestures and first-person
   transition curves are unspecified.
7. **`CameraSubject` pivot.** The pivot of a `Humanoid`, `VehicleSeat` or
   nested model is not defined by the camera reference. Canonical: pivot of
   the subject's `PVInstance`; a humanoid uses its root part. A `Humanoid`
   `CameraOffset` is not applied in this version.
8. **`DiagonalFieldOfView` and `MaxAxisFieldOfView` writes.** The reference
   lists them as read/write but does not define what happens to
   `FieldOfView` or the mode on write. Canonical: the conversion table in
   §3.3.2, preserving the mode and clamping the stored `FieldOfView`.
9. **Viewport versus fullscreen.** The reference says the FOV is based on the
   fullscreen area while `ViewportSize` is the device-safe area [S1], but the
   projection methods use both. Canonical: projection uses fullscreen;
   `WorldToViewportPoint` subtracts the device inset and
   `WorldToScreenPoint` subtracts both insets.
10. **On-screen boolean boundaries.** The reference does not define whether a
    point exactly on the viewport edge is on screen. Canonical: inclusive
    bounds, same boolean for both projection methods.
11. **Points behind the camera.** The reference does not define the returned
    X/Y for a point at or behind the camera. Canonical: `NaN` X/Y and
    `false`; tests must not compare NaN with equality.
12. **Primitive geometry.** The exact ball/wedge/corner-wedge meshes are
    asset-defined. Canonical: the analytic geometry in §3.5.2. The original
    may render a ball as a sphere of the smallest dimension rather than an
    ellipsoid, and may mirror the corner-wedge apex.
13. **`PartType.Capsule`.** The value exists in the tracker enum but the
    public `Part` reference lists five shapes. Canonical: the Y-axis capsule
    in §3.5.2, labelled rustblox choice.
14. **Part defaults.** `Size = (4, 1, 2)`, medium stone grey and `Plastic`
    are the Studio insertion defaults; the tracker's abstract `BasePart`
    defaults are all zero/black. Canonical: the Studio defaults above.
15. **Surface patterns.** The public enum gives only motifs (X, studs,
    inlets, hinge, motor) [S18]. All spacing, relief and tint parameters in
    §3.5.4 are rustblox choices.
16. **Material PBR parameters.** The original material shaders are
    off-limits. The roughness, metalness and reflection response table in
    §3.5.3 is a rustblox choice; the visible categories and the qualitative
    rules (Neon glows, Glass refracts, Foil reflects) follow the public
    descriptions.
17. **Decal UV basis and rotation.** The public reference says `Rotation` is
    clockwise in degrees but does not give the per-face UV basis or the order
    of `UVScale`, `UVOffset` and `Rotation`. Canonical: the table and order in
    §3.7.1.
18. **Decal wrapping.** The reference says a decal stretches and a texture
    repeats. Canonical: decals clamp outside `[0, 1]`, textures repeat.
19. **Decals on MeshParts.** The reference describes decals on `BasePart`
    faces but not their projection onto a mesh. Canonical: planar projection
    from the face rectangle.
20. **`SurfaceAppearance` alpha modes.** The reference describes
    `Transparency` fully and the other modes only briefly. Canonical: the
    behaviour in §3.7.4; `TintMask` uses alpha as a tint scale.
21. **`MeshPart.RenderFidelity` distance bands.** The reference gives
    `< 250`, `250–500`, `>= 500` studs for `Automatic` [S13]. Canonical:
    measured from the camera to the bounding-box centre; the asset decides
    how many LODs exist.
22. **`SpecialMesh` scaling for `Head` and `Torso`.** The reference calls
    these non-standard and subject to change [S11]. Canonical: both are
    canonical unit meshes sized by `Scale` alone, as the public
    "does not scale with `Size`" rule implies [S12]; the head's rounded-block
    proportions in §3.6.2 are measured from the pinned client's default head
    mesh.
23. **Light falloff.** The original falloff is shader-defined. Canonical:
    the two `LightAttenuationMode` formulas in §3.9.3, with `Legacy` as the
    default. `LightAttenuationMode` is a newer enum in the tracker [T1]; its
    exact interaction with the quality tier is not public.
24. **`SurfaceLight` area integration and angle.** The reference describes
    an angle of `0` as directly outward and `180` as perpendicular to the
    surface [S23], which is not enough to fix an area-light integral.
    Canonical: the same cone factor as a spotlight, with 3×3 face sampling at
    high quality and one sample at low quality.
25. **Light `Range`/`Angle` defaults.** The public property pages do not
    print insertion defaults. Canonical: `Range = 8`, spotlight `Angle = 90`,
    surface-light `Angle = 0`, `Face = Front`, `Shadows = false`.
26. **Local shadow maps.** `Light.Shadows` exists, but the public reference
    does not say which tier renders it. Canonical: only `Future`/`Unified` at
    quality 14+.
27. **Transparency sorting.** The original sorts whole objects by view-space
    depth [C2]. Canonical: sort by squared distance from the camera to the
    bounding-box centre, with the tie-break in §3.11.2. The original's exact
    key (centre, nearest point or maximum depth) and its handling of equal
    distances are not public.
28. **Depth writing by transparent parts.** Canonical: transparent surfaces
    test against opaque depth but do not write depth. The original may write
    depth for some materials or alpha modes.
29. **`Glass` refraction.** Canonical: a small UV displacement and a minimum
    transparency of `0.5`; the original's refraction and the rule that
    transparent objects behind Glass disappear are engine-specific.
30. **Post-effect order.** The public guide says effects compose but does not
    define the pass order [S24]. Canonical: the order in §3.12.1.
31. **`ColorCorrectionEffect` formula and ranges.** The reference gives
    qualitative meanings and the extremes; the exact curve, the LUT layout
    and whether the operations are gamma- or linear-space are not public.
    Canonical: the formula and ranges in §3.12.2, display-referred.
32. **Bloom extraction.** Canonical: the luminance soft threshold in
    §3.12.3; the original's bright-pass curve and blur kernel are not public.
33. **Depth-of-field falloff.** Canonical: the strength formula and 24-pixel
    maximum in §3.12.6; the original's circle-of-confusion curve is not
    public.
34. **Fog versus Atmosphere.** The reference says fog properties are hidden
    when an Atmosphere is present [S4][S32]. Canonical: the Atmosphere
    replaces the fog entirely. The atmospheric scattering formula and
    the meaning of `Offset` are authored here.
35. **Sky face orientation and stars.** The six-face mapping is conventional
    but not stated in the property pages. Canonical: the table in §3.13;
    stars use a deterministic uniform distribution, not the original's star
    catalogue.
36. **`SunAngularSize` and `MoonAngularSize` defaults.** The tracker reports
    `21` and `11` degrees; the public pages do not print defaults. Canonical:
    use the tracker values. These are much larger than the real sun and moon,
    which is the stylised original look.
37. **Highlight outline width and slot order.** `LineThickness` is hidden
    with a default of `1`; the 255-slot rule is documented [S30] but the
    eviction order is not. Canonical: first 255 in depth-first order.
38. **Quality-level mapping.** The `QualityLevel` enum has values `1..21`
    and `Automatic` [T1], but the engine's mapping from those levels to
    shadow resolution, light counts and post effects is not public.
    Canonical: the table in §3.8.4.
39. **Colour space.** The public docs do not state whether `Color3` is sRGB
    or linear. Canonical: authored colours and colour maps are gamma-2
    encoded (`albedo = colour^2`), matching the reference material shaders'
    `(2 * colour)^2` decode; light and ambient colours are linear, and the
    display output is sRGB.
40. **What is out of scope.** Terrain, CSG, particles, beams, trails, UI and
    `ViewportFrame` are not drawn by this spec. A host that adds them must
    define their interaction with sorting, fog and shadows separately.
41. **Orthographic projection.** The public reference defines
    `ProjectionType`, `OrthographicMode` and `OrthographicSize` but not the
    projection matrix or ray origin. Canonical: the half-extent table and ray
    formula in §3.3.3, labelled rustblox choice.
42. **Bloom threshold curve.** The public reference defines the endpoints
    (`0` blooms everything, `1` only pure white) but not the curve. Canonical:
    the soft weight in §3.12.3 with the endpoint special case; the original's
    bright-pass kernel is unknown.
43. **`Atmosphere.Offset` range.** The public reference says the value can be
    increased or reduced and that it changes the horizon silhouette, but does
    not give a range. Canonical: clamp to `[-1, 1]` and apply the factor in
    §3.8.6; the original's exact horizon term and its interaction with the
    skybox are unknown.
44. **Concrete post-effect `Enabled` default.** The tracker's abstract
    `PostEffect.Enabled` default is `false`, while the public workflow inserts
    an effect that renders. Canonical: the concrete effect classes default to
    `true`; an effect explicitly set to `false` does nothing.
45. **`SkyboxOrientation` Euler order.** The public reference describes a
    rotation but not its order or sign. Canonical: `XYZ` Euler degrees,
    applied as the inverse of the sky sampling rotation; the original's exact
    orientation and cube-face seam handling are unknown.
46. **`Highlight.FillTransparency` default.** The public prose describes the
    range using `0` and `1` but the tracker default is `0.5`. Canonical:
    `0.5`, which gives the translucent fill shown by a newly inserted
    `Highlight`. The original may default to `0`.

## 6. Non-goals and compatibility notes

- This spec fixes appearance, not a particular GPU API, shader language or
  texture format. The renderer may be software or hardware as long as the
  observable results match the vectors and formulas.
- The canonical PBR model and all numeric material, surface, star and light
  parameters are authored here. They are not copied from the original
  shaders or assets. This is the intended clean-room boundary.
- The original engine's exact meshes, texture assets, skybox images and
  particle systems are not shipped and are not required. Missing assets use
  the deterministic fallbacks in §3.6.1, §3.6.2 and §3.13.
- Screen-space post effects are optional features in the sense that a host
  may report a lower quality level; the quality table then disables the
  effects it cannot run. A host that claims a quality level must implement
  every effect enabled at that level.
- The `player` binary is headless by default. It may run the scheduler with
  no renderer (frame-pipeline §3.5 omits rows 10–13); in that mode this spec
  does not apply, and no camera or render target is created.
- The render snapshot is per frame. The renderer never reads or writes the
  `DataModel`, never runs scripts and never fires signals. This keeps the
  clean-room boundary between `rbx-render` and `rbx-dom` explicit.

## 7. Implementation notes for `rbx-render`

These notes record how the CPU-side implementation resolves points the spec
leaves implicit. They do not change the contract above.

- **Dom independence.** `crates/rbx-render` depends only on `rbx-math`. The
  integration fills plain description values: `ScenePart` (with `RenderId`,
  full path, creation order, `CFrame`, `Geometry`, `Appearance`, an optional
  `SurfaceMaps` payload and decals), `LocalLight`, `Highlight`,
  `HighlightTargets`, the global `WaterAppearance` and `FrameInput`.
  `FrameInput::build` returns `None` when no camera is supplied, and otherwise
  copies the values into an immutable `RenderSnapshot`. The snapshot additions
  are additive: a part without a `SurfaceAppearance` carries `surface: None`,
  a scene without highlights carries an empty target list, and the water
  values default to the documented property values.
- **Camera precision.** Stored camera properties and exposed positions remain
  `f32`, but field-of-view tangents, FOV readbacks and projection arithmetic
  are evaluated in `f64`. V1's tangent tolerance is `1e-9`, which `f32` cannot
  represent, and the extra precision also keeps the V2/V5 pixel expectations
  exact. `Projection` therefore exposes `f64` tangent and half-extent fields.
- **Script projection surface.** `rbx-script` cannot depend on `rbx-render`,
  so `player` installs a `CameraProjection` adapter that rebuilds the camera
  description from the instance on every `Camera:WorldToViewportPoint`,
  `WorldToScreenPoint`, `ViewportPointToRay` and `ScreenPointToRay` call. The
  adapter passes the instance's `ViewportSize` as the fullscreen size (the
  client has no device cutout) and `GuiService:GetGuiInset()` as the core
  inset, so the V2/V3 sign rules above are reused unchanged. The client host
  writes `ViewportSize` through `Engine::set_client_size` before the frame
  that reads it. `WorldTo*Point` return `(Vector3, boolean)`, with the depth
  in the vector's Z component.
- **Screen-point rays.** The formula block in §3.3.6 writes `fx = x + cl + dl`
  for `ScreenPointToRay`, but the surrounding prose ("subtracts the core inset
  first") and vector V3 require the core inset to be removed. The
  implementation follows the prose and V3: `fx = x + dl - cl`,
  `fy = y + dt - ct`. `WorldToScreenPoint` continues to subtract both insets,
  as V2 requires. The two directions are therefore not exact inverses; hosts
  that need the GUI position of a world point should use
  `WorldToScreenPoint`, and mouse rays should pass GUI coordinates to
  `ScreenPointToRay`.
- **Culling.** `Camera::bounds_visible` tests the eight transformed AABB
  corners against the near plane and the four side planes. The box is culled
  only when every corner lies outside one plane, so a box that encloses the
  frustum is kept. The far plane is host-defined and not part of the test.
- **Snapshot pass classification.** A part with surface effective
  transparency `>= 1` is normally dropped. If it has a decal or texture whose
  effective transparency is below `1`, the item is retained with
  `surface_visible = false`, because §3.11.1 says a decal remains visible on a
  fully transparent part. Such an item goes to the transparent pass when any
  visible overlay has alpha below `1`, otherwise to the opaque pass.
- **Material transparency floors.** `Glass` and `ForceField` apply their floors
  as a lower bound on the combined effective transparency: `max(t_eff, 0.5)`
  and `max(t_eff, 0.65)`. A part at `Transparency = 1` therefore remains
  invisible rather than becoming a minimum-opacity surface.
- **`Soft` ambient.** `LightingStyle.Soft` adds `0.10` to both `Ambient` and
  `OutdoorAmbient` before the indoor/outdoor blend. It also disables PBR
  specular and environment reflections; it does not change the tier or its
  shadow map resolution.
- **Light cap and filtering.** The snapshot drops disabled lights and lights
  with zero brightness or range, then keeps at most
  `ResolvedQuality::max_local_lights` in integration order. Their `range`,
  `angle` and `brightness` fields are stored clamped.
- **Blur selection.** The snapshot keeps at most one `BlurEffect`: the
  greatest `Size`, with ties resolved by the first effect in input order.
  `GaussianKernel::weights[0]` is the centre tap and `weights[i]` is the
  weight for each tap at `±i`; the symmetric kernel sums to one. Depth of
  field and blur sigmas combine in quadrature through
  `combine_blur_sigmas`.
- **Post-effect capability filter.** Effects are filtered by the quality
  table's support set before ordering. `ColorGradingEffect` follows the
  `ColorCorrectionEffect` capability because both are colour-stage effects.
  The remaining effects are stable-sorted by `PostEffect::pass_rank`.
- **Primitive meshes.** The canonical tessellation constants are 32 longitude
  and 16 latitude segments for balls, 32 radial segments for cylinders, and
  32 longitude by 8 latitude segments per capsule hemisphere. The capsule is
  built as a Y-axis cylinder plus two hemispherical caps; when the size leaves
  no cylindrical segment it is a sphere of radius `min(Sx, Sz) / 2`, exactly
  as V14. All generated triangles wind counter-clockwise viewed from outside;
  the crate's tests check the winding against the vertex normals for every
  shape.
- **MeshPart input.** `Geometry::Mesh` expects mesh data already normalised to
  a unit box centred on the origin, as §3.6.1 directs; the integration scales
  it linearly onto `Geometry::size`. Mesh LOD selection is left to the asset
  provider and GPU backend; this CPU layer supplies the full mesh and bounds.
- **Decal corner UVs.** `DecalDraw::uvs` carries the raw sampling coordinates
  at the four face corners (`face_corners` order) after rotation, scale and
  offset. A decal backend must clamp; a texture backend must repeat. Decals
  are sorted by ascending `ZIndex`, then path, then creation order.
- **Transparent stability.** Sort keys use `f32::total_cmp`, so non-finite
  bounds remain deterministic instead of panicking. Path then creation order
  is the tie-break for both passes, as §3.11.2 requires.
- **Tests.** The numeric vectors V1–V16 are encoded in
  `crates/rbx-render/tests/spec_vectors.rs`; module tests cover the remaining
  edge cases (material value round-trips, mesh validation, quality caps).

### GPU backend (wgpu)

- **Feature gate.** `rbx-render` has a default-on `gpu` feature; disabling it
  builds only the CPU layer and removes the `wgpu`, `bytemuck` and `pollster`
  dependencies. wgpu compiles and the default tests run without a GPU adapter.
- **Device setup.** `gpu::request_device` and `gpu::open_default_device`
  create an instance, a high-performance adapter and a device with the default
  limits. `GpuRenderer::new` takes an owned device and queue.
  `render_to_rgba(snapshot, width, height)` allocates offscreen targets,
  renders and returns tightly packed RGBA8 rows. A windowed host configures
  its own surface through `gpu::configure_surface`, then calls
  `render_to_surface` to acquire and present; `render_to_view` is the raw
  texture-view hook. The target size must match the camera's fullscreen
  `Viewport.full_size`, because the snapshot's projection is used unchanged.
- **Targets and colour.** The scene and intermediate post images are
  `Rgba16Float`, depth is `Depth32Float`, and the display image is
  `Rgba8Unorm` holding sRGB-encoded values written by the display shader. The
  final blit decodes for an sRGB surface format and copies encoded values to a
  linear format, so `render_to_rgba` needs no format-dependent post-processing.
- **Shader authoring and layouts.** Every WGSL file under
  `crates/rbx-render/shaders/` is authored for this crate from the formulas in
  this spec. `common.wgsl` is a shared prelude assembled into each pass
  module. Bind-group layouts come from one Rust binding table, and a default
  test parses and validates every assembled module with naga, compares its
  resource interface with that table and pins the uniform struct sizes.
- **Mesh upload.** Primitive meshes are generated at their clamped size and
  cached by shape and size bits. Imported meshes are keyed by the address of
  their shared allocation and normalized onto the part size; the cache keeps
  the allocation alive so the key cannot be reused. The cache is bounded at
  512 entries and drops everything when full.
- **Passes.** Opaque items follow the snapshot's front-to-back order and write
  depth. Transparent items follow the snapshot's back-to-front order with
  premultiplied alpha, depth testing and no depth write. `ForceField` uses an
  additive pipeline. Back faces are culled unless `DoubleSided`; the shadow
  pass culls front faces.
- **Shading.** The scene shader implements §3.10 with the sun and moon, both
  local-light falloffs, the spot cone, the 3×3 `SurfaceLight` samples at
  quality 8 and above, the colour shifts, the Legacy wrapped diffuse and the
  snapshot's `specular`/environment flags. Authored colours and colour maps
  are decoded as `encoded^2` before lighting (gamma-2, like the reference
  `(2 * colour)^2`); light colours stay linear. The diffuse term carries no
  `1/pi`, the direct specular uses the reference's GGX-plus-mobile-visibility
  response, the environment probe uses the Karis environment BRDF, and the
  roughness map is remapped as `0.089 + 0.911 * g`; `render.md` maps each of
  these to its reference shader. On the `Future` tier a depth prepass feeds
  the screen-space ambient-occlusion chain of `render.md` §2.17, whose
  full-resolution openness multiplies the flat ambient term; the
  indoor/outdoor split's `occ` is still `0`, so the split always picks the
  outdoor ambient (or `Ambient` when `GlobalShadows` is false).
  `AmbientOcclusionIntensity` scales the occlusion and `0` skips the chain;
  the combined ambient is clamped to `AMBIENT_MAXIMUM`.
  Primitive and imported meshes carry a per-vertex tangent with bitangent
  handedness generated from the UV derivatives; a `SurfaceAppearance` normal
  map is decoded as `(rgb * 2 - 1)` in that tangent frame, and its roughness
  and metalness maps replace the material values per §3.7.4. An emissive mask
  multiplies `EmissiveTint * EmissiveStrength`. `SurfaceAppearance.AlphaMode`
  selects opaque, alpha-tested, blended or tint-masking colour handling; the
  `Transparency` blend threshold is `0.02`. `ResampleMode = Pixelated` is not
  applied: every map uses the bilinear sampler.
- **Shadows.** The sun shadow map is a single orthographic `Depth32Float`
  target centred on `Focus.Position`, covering the 512-stud cube at the
  quality table's resolution. Shading reconstructs visibility from the
  exponential moments of the occluder depth of a 12-tap Poisson disk scaled by
  the snapshot's filter radius, using the Chebyshev bound the reference EVSM
  passes use, so penumbrae fade continuously with the footprint width. Every
  caster with effective transparency below `1` writes depth, including solid
  terrain chunks. A companion `R8Unorm` transmittance target is cleared to `1`
  and receives each caster's `1 - opacity` with a multiply blend and no depth
  test, so overlapping transparent casters attenuate multiplicatively and a
  shaded shadow sample keeps the stored fraction of the sun. Local-light
  shadow maps are not implemented.
- **Highlights.** For each enabled `Highlight` the backend rasterises the
  target draw items into an `R8Unorm` silhouette mask, using `Always` depth
  for `AlwaysOnTop` and `LessEqual` against the scene depth for `Occluded`.
  A separable maximum filter dilates the mask to the clamped
  `LineThickness` radius, and a fullscreen composite writes the premultiplied
  fill inside the silhouette and the outline in the dilated ring, with
  opacities `1 - Transparency`. Masks use a nearest-clamped sampler so a
  one-pixel ring keeps its authored opacity. The composite runs after the
  tonemap and `ColorCorrectionEffect` chain, directly into the encoded
  `Rgba8Unorm` display target: `FillColor` and `OutlineColor` are
  display-referred and are written without exposure, fog, bloom or colour
  grading. The 2D GUI overlay composites afterwards with authored display
  colours.
- **Tonemapping.** The display shader evaluates the reference rational curve
  `x*(2.51x + 0.03)/(x*(2.51x + 0.59) + 0.14)` independently on every channel
  (or Reinhard for `Retro`). It then sRGB-encodes, clamps and applies up to 32
  `ColorCorrectionEffect` instances. `Retro` additionally mixes 15% luminance
  after the shared scale. The CPU `post::tonemap` mirror implements the same
  operator, and a default test checks every channel against the curve across
  exposure values.
- **Post effects.** The fixed order is depth of field plus blur (sigmas
  combined in quadrature into a separable Gaussian capped at 32 taps per
  side), bloom (bright pass, separable Gaussian, additive accumulation), sun
  rays (32 directions by 8 depth-occluded steps), tonemap and
  `ColorGrading`, then up to 32 `ColorCorrectionEffect` instances, then the
  display encode. `ExposureCompensation` is folded into the scene, terrain,
  sky and effects radiance as it is written, so the bloom threshold and the
  sun-ray seed see the exposed image like the reference passes do. `ColorLut` data is not part of the snapshot and is not
  applied.
- **Sky and assets.** The snapshot carries no `Sky`, texture or LUT payload,
  so the backend draws the procedural sky from §3.13 (gradient, deterministic
  star sheet at the default density, sun and moon discs) and samples the same
  sky for `Reflectance` and the environment terms. Decals, `Texture` overlays
  and the decoded `SurfaceAppearance` maps reach the backend as snapshot
  textures; a decal samples its albedo image and the `SurfaceAppearance`
  roles sample their own. Glass refraction and the animated `ForceField`
  pattern are not implemented; both render as blended surfaces.
- **GPU tests.** `gpu::tests::renders_a_lit_cube_offscreen` renders a lit cube
  offscreen and checks opaque alpha, centre luminance and that the cube differs
  from the sky. `gpu::tests::renders_post_effects_and_transparency` renders
  every post-effect class plus `Glass` and `ForceField` items, and a sky-only
  frame aimed at the sun for the sun-ray pass. `renders_a_normal_mapped_surface`
  compares the shading of a mapped and an unmapped face,
  `renders_a_terrain_shadow` compares terrain with and without a caster, and
  `renders_a_highlight` counts the fill pixels of an `AlwaysOnTop` highlight.
  All are `#[ignore]`d with a reason; the default tests need no GPU.
- **2D overlay pass.** `gpu::OverlayPass` composites an `OverlayFrame` into
  the display target with `LoadOp::Load` after the 3D post chain and before
  presentation or readback. `gpu::OverlayDrawList` mirrors the `rbx-gui` draw
  list field-for-field plus a caller `ImageHandle` and texture size on image
  commands; `rbx-render` does not depend on `rbx-gui`. One instanced rounded
  rect is emitted per fill, gradient, image placement, glyph or stroke band.
  Solid fills, gradient ramps, straight-alpha RGBA images and coverage-atlas
  glyphs share one pipeline selected by per-instance flags; strokes are an
  outer/inner rounded-rect ring in the same shader. Paints are premultiplied
  and blend with `One` / `OneMinusSrcAlpha`. GUI colours are display-referred
  sRGB fractions: the encoded `Rgba8Unorm` display target takes them unchanged,
  while a host sRGB target receives them decoded to linear so the hardware
  sRGB encode reproduces the authored colour. Per-item rotation is clockwise in
  layer space. Gradient parameters implement the `UIGradient` linear, radial,
  elliptical and conical formulas with clamp, repeat and mirror tiling; the
  colour and transparency keypoints are packed into a storage buffer and
  interpolated per fragment. Clip regions pack each shape as centre/half-size,
  rotation and four radii; batches set a scissor from the shape AABBs while
  the fragment stage multiplies the exact rounded masks, so rotated and
  rounded clips stay correct. The display target carries sRGB-encoded pixels,
  so a non-sRGB target receives encoded output while an sRGB target receives
  linear output and encodes in hardware. `GpuRenderer` owns an `OverlayPass`
  and exposes `render_to_rgba_with_overlay`, `render_to_view_with_overlay` and
  `render_to_surface_with_overlay`, which take an optional `OverlaySubmission`
  (prepared frame plus glyph cache); the existing methods delegate with no
  overlay and keep their signatures. The variants upload the submission's
  glyph atlas, encode the frame into the `Rgba8Unorm` display image directly
  after tonemap and colour correction, and only then blit to the host target
  or read back, so the overlay is part of every output path. Caller images are
  uploaded by `ImageHandle` through `GpuRenderer::upload_overlay_image`; the
  pass keeps the RGBA8 textures and their bind groups, rewriting a handle in
  place while its size is unchanged.
- **World-space GUI pass.** `gpu::WorldGuiPass` rasterises a `SurfaceGui` or
  `BillboardGui` draw list with the overlay pass into a per-layer
  `Rgba8Unorm` texture, then composites a camera-facing or face-aligned quad
  into the encoded display target after tone mapping and before the 2D
  overlay. Non-`AlwaysOnTop` quads compare their projected depth against the
  scene depth texture with a `2e-4` NDC tolerance; `AlwaysOnTop` quads skip the
  test. Canvases are display-referred, premultiplied and cached by layer
  identity, so a camera move over an offset-sized billboard does not
  re-rasterise it. The public entry points are
  `render_to_*_with_overlay_and_world`; the older `*_with_overlay` variants
  delegate with no world work. The placement and caching contract is
  `docs/spec/world-gui.md`.
- **Fonts and text.** `rbx_render::text` loads the platform font set through
  `fontdb` and bundles no font files. A request resolves the named family
  case-insensitively (comma-separated alternatives first), then the
  `DEFAULT_FAMILY_CHAIN` (`Roboto`, `Arial`, `Helvetica Neue`, `Helvetica`,
  `Liberation Sans`, `DejaVu Sans`, `Noto Sans`, `Segoe UI`, `Ubuntu`,
  `Cantarell`, `FreeSans`, `Nimbus Sans`, `sans-serif`), then any installed
  face. Within a family the style distance wins, then absolute weight
  distance, then the heavier face, then database order. Outlines are
  rasterised with `ab_glyph` on first use. Sizes are quantised to sixteenths
  of a pixel for both metrics and rasterisation. Ligatures, kerning and
  complex shaping are not applied: a cluster's advance is the sum of its
  characters' advances, which keeps layout and drawing consistent for the
  `rbx-gui` adapter. A missing or unparseable face advances by half the em and
  has no drawable glyph rather than failing layout. The glyph atlas is a
  fixed-size RGBA8 coverage texture packed by a deterministic shelf allocator
  in insertion order; a full atlas is a typed error and never evicts. Tests
  use a synthetic glyph provider, so default tests need no installed font.
- **Fidelity tests.** `gpu::tests::neon_outshines_diffuse_and_follows_the_reference_tonemap`
  renders the same saturated colour as `Neon` and as `Plastic`, decodes the
  display pixels back to linear radiance, checks every Neon channel against
  the reference curve at three exposures and two quality/tier caps, and
  requires its luminance to exceed the diffuse surface by 20%.
  `highlight_fill_and_outline_respect_transparency` checks the exact opaque
  fill, the `0.8*fill + 0.2*backdrop` blend at `FillTransparency = 0.2`, the
  unchanged interior at `1.0`, and that the outline ring's pixel bounds
  contain the fill bounds at `LineThickness` 1 and 3.
  `glass_and_force_field_still_render_sanely` checks Glass blending and the
  additive ForceField contribution. `gpu_screenshots_demo_neon_and_highlight`
  renders the demo place equivalent at 1280×720 and writes
  `rustblox-render-fidelity.png` to the temp directory. All four are
  `#[ignore]`d with a GPU requirement.
- **Overlay tests.** `gpu::overlay::pass::tests::renders_gradient_rect_and_text_offscreen`
  renders a rounded gradient rectangle and a two-glyph text run offscreen,
  then checks the gradient direction, the clipped rounded corner, the rounded
  interior and both glyph pixels.
  `gpu::renderer::tests::renders_3d_and_overlay_to_rgba` renders a lit cube
  plus a gradient rectangle, a glyph and an uploaded 2×2 RGBA image through
  `render_to_rgba_with_overlay`, then checks the cube, the gradient direction,
  the glyph and the image colour in the readback. Both are `#[ignore]`d with a
  reason. Default tests validate `overlay.wgsl` with naga, compare its binding
  interface with the Rust layout table, pin the uniform and instance sizes,
  exercise nested clip resolution and check that a synthetic font packs the
  same atlas twice with identical pixels.
