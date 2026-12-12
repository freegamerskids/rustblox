# World-space GUIs: `SurfaceGui` and `BillboardGui`

This document specifies how rustblox places, renders, occludes and hit-tests
the two world-space layer collectors. The 2D canvas contract lives in
`docs/spec/gui-layout.md`; the display transform and compositing order live in
`docs/spec/rendering.md` and `docs/spec/render.md`. This file owns everything
that differs because a canvas sits in the 3D scene.

**Confidence labels.** `[S]` is public Creator Hub documentation,
`[D]` is the pinned reflection database (`0.750.0.7502041`), `[R]` is measured
behaviour in `rbx-reference/` captures, and **Decision** marks a canonical
rustblox rule that the public sources do not pin exactly.

## 1. Sources

| ID | Source |
|:---|:-------|
| W1 | Roblox Creator Hub, `SurfaceGui`: <https://create.roblox.com/docs/reference/engine/classes/SurfaceGui> |
| W2 | Roblox Creator Hub, `SurfaceGuiBase`: <https://create.roblox.com/docs/reference/engine/classes/SurfaceGuiBase> |
| W3 | Roblox Creator Hub, `BillboardGui`: <https://create.roblox.com/docs/reference/engine/classes/BillboardGui> |
| W4 | Roblox Creator Hub, `LayerCollector`: <https://create.roblox.com/docs/reference/engine/classes/LayerCollector> |
| W5 | Roblox Creator Hub, *In-experience UI containers*: <https://create.roblox.com/docs/ui/in-experience-containers> |
| W6 | `docs/spec/gui-layout.md` §3.2 (canvas sizing and billboard perspective conversion) |
| W7 | `docs/spec/rendering.md` §3.7.1 (canonical face basis) and §3.3 (camera projection) |
| W8 | Pinned reflection database, commit `0.750.0.7502041`: declared property types and defaults |
| W9 | `rbx-corescripts-cache/0.750.0.7502041` ExpChat bubble code, read only to learn which members it calls |

No Roblox source, shader or asset is copied. The face basis is the same
canonical table used by decals; the rendering model is our own.

## 2. Where world layers come from

A world-space layer is rendered when all of the following hold:

1. it is a `SurfaceGui` or `BillboardGui` with `Enabled = true`;
2. it lives under a rendered container: a `PlayerGui` or `CoreGui` descendant,
   or anywhere under `Workspace` (a part, attachment or the character);
3. its `Adornee` resolves to a supported instance; when `Adornee` is not set,
   its parent does. `Adornee` overrides the parent, and an `Adornee` that is
   not a supported instance suppresses the layer instead of falling back;
4. `PlayerToHideFrom` is not the local player;
5. the camera exists and the canvas has positive width and height;
6. its distance is inside `MaxDistance`.

Supported adornes are a `BasePart` (any subclass, including mesh and union
parts), an `Attachment`, or a `Model` (using `WorldPivot` with zero extents).
The parent fallback is what makes a `SurfaceGui` under a part work without an
explicit `Adornee`. A `BillboardGui` is usually a child of a `ScreenGui` under
`PlayerGui` or `CoreGui` with an `Adornee` pointing at a character part; this
is the ExpChat bubble arrangement and is the canonical case for input.

**Decision.** A `SurfaceGui` adorning an `Attachment` or `Model` does not
render or hit-test. `SurfaceGui` needs a `BasePart` face; the public reference
describes the adornee as the part whose face is decorated.

Nested layer collectors are independent: a `BillboardGui` inside a
`ScreenGui`'s object tree is its own canvas, not a child of the `ScreenGui`
canvas. Layer collectors are not `GuiObject`s and never participate in a
parent's layout, paint order or hit list.

## 3. `SurfaceGui` placement

### 3.1 Face rectangle

`Face` selects one of the adorned part's six faces. The part-local face
rectangle is the same canonical basis as `docs/spec/rendering.md` §3.7.1:

| `Face` | Top-left corner | `+u` (canvas right) | `+v` (canvas down) | Extent |
|:-------|:----------------|:--------------------|:-------------------|:-------|
| `Front` (`-Z`) | `(+Sx/2, +Sy/2, -Sz/2)` | `-X` | `-Y` | `Sx x Sy` |
| `Back` (`+Z`) | `(-Sx/2, +Sy/2, +Sz/2)` | `+X` | `-Y` | `Sx x Sy` |
| `Right` (`+X`) | `(+Sx/2, +Sy/2, -Sz/2)` | `+Z` | `-Y` | `Sz x Sy` |
| `Left` (`-X`) | `(-Sx/2, +Sy/2, +Sz/2)` | `-Z` | `-Y` | `Sz x Sy` |
| `Top` (`+Y`) | `(-Sx/2, +Sy/2, -Sz/2)` | `+X` | `+Z` | `Sx x Sz` |
| `Bottom` (`-Y`) | `(-Sx/2, -Sy/2, +Sz/2)` | `+X` | `-Z` | `Sx x Sz` |

The basis is chosen so the canvas is not mirrored when seen from outside the
face. The canvas plane is the face rectangle translated outward along the face
normal by `ZOffset` studs; a positive `ZOffset` moves the canvas away from the
part. The part's `CFrame` transforms the rectangle to world space, so the
canvas rotates and translates with the part.

### 3.2 Canvas size

`SurfaceGuiSizingMode.FixedSize` is the default `[D]`. The logical canvas is
exactly `CanvasSize` pixels (default `800 x 600` `[D]`). The canvas is stretched
anisotropically onto the face, so one canvas pixel is
`faceU / CanvasSize.X` studs along `+u` and `faceV / CanvasSize.Y` studs along
`+v`.

`SurfaceGuiSizingMode.PixelsPerStud` chooses the canvas size
`(faceU * PixelsPerStud, faceV * PixelsPerStud)` logical pixels. The mapping is
isotropic: a 100-pixel child is `100 / PixelsPerStud` studs. `PixelsPerStud`
defaults to `50` `[D]` and is clamped to a positive finite value; a
non-positive authored value uses `50`.

Both modes produce the same logical canvas for children: children use canvas
pixels, and `AbsolutePosition`/`AbsoluteSize` are canvas pixels, never screen
pixels.

### 3.3 Mapping a world point to canvas pixels

Let `u` be the distance in studs from the face's top-left corner along `+u` and
`v` the distance along `+v`. The canvas pixel is

```text
canvas = (u / faceU * W, v / faceV * H)
```

where `(W, H)` is the logical canvas size. The inverse map used by a ray hit is
`u = canvas.X / W * faceU`, `v = canvas.Y / H * faceV`.

**Decision.** A ray hit is valid only on the outward side of the face plane
(the ray direction must oppose the face normal), inside the face rectangle
within `1e-4` studs. The exact original edge rule at the silhouette is not
public.

### 3.4 Visibility and clipping

`ClipsDescendants` defaults to `false` `[D]`. A descendant that lies wholly
outside the canvas is never rendered or hit in either mode; a partially
overlapping descendant is always clipped for hit testing, and is clipped for
rendering only when `ClipsDescendants = true`. A surface canvas never inherits
a `ScreenGui` clip.

`MaxDistance` defaults to `0` `[D]`; a non-positive value means no distance
limit. When positive, the canvas is hidden and cannot be hit beyond that
distance from the camera to the face centre.

**Decision.** `MaxDistance` is an occluder and visibility rule, not a layout
rule: children are laid out normally even when the layer is distance-culled.

## 4. `BillboardGui` placement

### 4.1 Canvas size

`Size` is a `UDim2` whose scale components are **studs** and whose offset
components are **logical screen pixels**. Let `d` be the Euclidean distance in
studs from the render camera to the billboard anchor, `V` the fullscreen
logical viewport height and `fovY` the camera's vertical field of view. The
canonical perspective conversion is

```text
pixelsPerStud(d) = V / (2 * d * tan(fovY / 2))
W = Size.X.Offset + Size.X.Scale * pixelsPerStud(d)
H = Size.Y.Offset + Size.Y.Scale * pixelsPerStud(d)
```

A scale-only billboard keeps its physical stud size and grows on screen as the
camera approaches. An offset-only billboard keeps its on-screen pixel size at
every distance. `Size` defaults to `(0, 0, 0, 0)` `[D]`; a zero-width or
zero-height canvas renders and hits nothing.

The perspective conversion uses the camera's vertical FOV, so a
`FieldOfViewMode` other than `Vertical` is converted to the effective vertical
tangent first. An orthographic camera uses a constant conversion from its
vertical extent:
`pixelsPerStud = V / (2 * OrthographicHalfHeight)`. **Decision:** the exact
orthographic billboard rule is not public; the constant conversion keeps a
billboard's authored offset in screen pixels.

`SizeOffset` is a size-relative anchor. Its canonical conversion to an
`AnchorPoint` is

```text
AnchorPoint = (0.5 - SizeOffset.X, 0.5 + SizeOffset.Y)
```

`(0, 0)` centres the canvas on the anchor, `(0.5, 0.5)` puts the canvas's
bottom-left at the anchor, and `(-0.5, -0.5)` puts its top-right there.

### 4.2 Anchor

The anchor is the adorned instance's world position plus four offsets:

```text
local = StudsOffset + ExtentsOffset * adorneeSize
world = adorneeCFrame * local + StudsOffsetWorldSpace + ExtentsOffsetWorldSpace
anchor = adornedPosition + world
```

- `StudsOffset` is in studs in the adornee's local frame; it rotates with the
  part.
- `StudsOffsetWorldSpace` is in world studs and does not rotate.
- `ExtentsOffset` is multiplied component-wise by the adornee's size before the
  local rotation. `(0, 0.5, 0)` on a `4 x 2 x 1` part therefore adds one stud
  upward, placing the canvas at the part's top.
- `ExtentsOffsetWorldSpace` is a world-space offset applied directly; it is not
  scaled by the part size.
- `ExtentsOffset` and `ExtentsOffsetWorldSpace` default to `(0, 0, 0)` `[D]`.

**Decision.** The public reference describes `ExtentsOffset` only as an offset
relative to the adornee's extents. The size-multiplied local-space rule above
is the canonical composition; it matches the "above the head" use in ExpChat
and keeps all four offsets independently addable.

For an `Attachment` adornee the anchor is
`Attachment.WorldCFrame.Position`, its extents are `(0, 0, 0)`, and
`StudsOffset`/`ExtentsOffset` are rotated by the attachment's world frame.
For a `Model`, `WorldPivot` supplies the frame and the extents are zero.

### 4.3 Facing and projected rectangle

The canvas always faces the camera. Its world-space quad uses the camera's
right and up vectors at the anchor distance. With `point = AnchorPoint` and the
physical size `(W, H) / pixelsPerStud(d)` in studs:

```text
topLeft     = anchor - right * (point.X * uSize) + up * (point.Y * vSize)
topRight    = topLeft + right * uSize
bottomRight = topRight - up * vSize
bottomLeft  = topLeft - up * vSize
```

where `(uSize, vSize)` is the physical canvas size. The quad is sized at the
anchor's distance, so its projection at the anchor matches the canvas pixels
exactly; the far and near edges show the small perspective distortion a
camera-facing world quad has.

The projected rectangle is

```text
screen = camera.project(anchor)
topLeft = screen - AnchorPoint * (W, H)
```

**Decision.** The canvas is `AlwaysOnTop = false` by default `[D]`; it is
depth-tested against the scene's opaque depth and never writes depth. Alpha
blending is premultiplied source-over, matching the 2D overlay.

### 4.4 Distances

`CurrentDistance` is read-only and mirrors the camera distance. `DistanceStep`
defaults to `0` `[D]`; when positive the reported distance is
`round(d / step) * step`. `DistanceLowerLimit` defaults to `0` and
`DistanceUpperLimit` to `-1` `[D]`; a positive lower limit raises the reported
value and a positive upper limit lowers it, in that order. The limits do not
change the canvas geometry.

`MaxDistance` defaults to `inf` `[D]`. A non-positive value means no limit.
Beyond it the layer is neither rendered nor hit-tested.

`PlayerToHideFrom` is a `Player` reference. When it names the local player the
whole layer is omitted from rendering and hit testing. **Decision:** with one
local client this is a simple equality test; a dedicated-server observer is
out of scope.

## 5. Presentation

| Property | Default | Effect |
|:---------|:--------|:-------|
| `AlwaysOnTop` | `false` `[D]` | Skip the scene-depth test and composite after depth-tested world layers. Does not move the canvas in front of `ScreenGui` layers. |
| `Brightness` | `1` `[D]` | Multiplies the canvas RGB. Negative and non-finite values are treated as `0` and `1` respectively. |
| `LightInfluence` | `0` `[D]` | Blends the canvas from unlit (`0`) to the world light factor (`1`), clamped to `0..=1`. |
| `ZOffset` (`SurfaceGui`) | `0` `[D]` | Moves the surface plane outward along the face normal in studs. |
| `ClipsDescendants` | `false` `[D]` | Clips partially visible descendants for rendering. |
| `Enabled` | `true` `[D]` | Removes the whole layer from rendering, layout and hit testing. |

The canvas texture is display-referred. It is rasterised with the same
premultiplied, sRGB-encoded rules as the 2D overlay, then sampled and blended
into the display target **after** the scene's post chain and tone curve, and
**before** the `ScreenGui` overlay. Consequently:

- `Brightness` and `LightInfluence` are applied in display space;
- bloom, sun rays, depth of field and tone mapping never touch GUI texels;
- `ScreenGui` layers, including the core UI, always paint in front of world
  canvases;
- `AlwaysOnTop` only orders a canvas relative to scene geometry and other world
  canvases.

**Decision.** The world light factor is
`clamp(2 * luminance(Ambient + OutdoorAmbient) * Lighting.Brightness, 0.05, 1)`
with Rec. 709 luminance. The reference client samples a spatial lightmap; a
single neutral factor is our canonical approximation because the snapshot has
no light grid. A canvas under `LightInfluence = 0` is unaffected.

World canvases paint back-to-front by camera distance; equal distances fall
back to layer insertion order. `AlwaysOnTop` canvases paint after all
depth-tested canvases, also back-to-front. A `SurfaceGui` canvas that is
exactly coplanar with its part uses the depth tolerance below; a positive
`ZOffset` moves it physically outward and is the documented way to avoid
z-fighting.

### 5.1 Rasterisation and caching

Each canvas is laid out in logical pixels and rasterised into its own
`Rgba8Unorm` texture at
`(ceil(W * dpiScale), ceil(H * dpiScale))`, clamped to `1..=8192`. The
texture is cached by layer identity. It is rebuilt only when:

- the newest `Instance::last_change_epoch()` in the layer's own subtree moved
  (content, style or an animation inside the canvas changed);
- the physical canvas size changed (a scale-sized billboard moved in depth, or
  the window DPI changed);
- the layer first appeared.

Using the layer subtree rather than the whole-DOM change epoch means a moving
adornee or an animating character does not re-rasterise a billboard; only its
quad moves.

An offset-sized billboard therefore keeps its texture while the camera moves;
camera motion only changes the quad's world corners. The steady-state world
GUI cost is the quad draw, not a full 2D layout or glyph rasterisation.
Canvases that disappear are dropped from the cache. This is the change-epoch
invariant of `docs/spec/performance.md` applied to world layers.

### 5.2 Depth and occlusion

The composite pass samples the scene depth texture at each fragment. A
depth-tested canvas fragment is discarded when its projected NDC depth is
greater than the stored scene depth plus `2e-4`. Transparent scene geometry
does not write depth, so it does not occlude a canvas; opaque parts and terrain
do. `AlwaysOnTop` skips the test entirely.

**Decision.** The tolerance is a fixed NDC epsilon rather than a stud-space
bias; the reference's exact depth bias for world GUI is not public. A
`SurfaceGui` coplanar with its part is expected to pass within the tolerance; a
small positive `ZOffset` is the robust authoring solution.

`MaxDistance` is evaluated before the draw and before hit testing. A canvas
behind the camera (`screen depth <= 1e-4`) is not drawn.

## 6. Input

A world layer participates in hit testing only when it is rendered, `Active`
and its `Adornee` is valid. `BillboardGui.Active` defaults to `false` `[D]`;
`SurfaceGui.Active` inherits `SurfaceGuiBase.Active`, default `true` `[D]`.
`Active` gates the whole layer: when false, none of its `GuiObject`s are in a
hit list.

### 6.1 Pointer to canvas

- **`SurfaceGui`**: cast the camera ray through the pointer (fullscreen logical
  pixel, top-left origin). Intersect the adorned face's outward plane. Reject a
  back-facing or outside-rectangle hit, then map the face coordinates to canvas
  pixels with §3.3. The hit depth is the ray parameter in studs.
- **`BillboardGui`**: project the anchor and build the rectangle with §4.3.
  Reject a pointer outside it or beyond `MaxDistance`, then the canvas pixel is
  `pointer - topLeft`. The hit depth is the anchor's camera distance.

World hits are merged after all `ScreenGui` hits because the screen overlay
composits in front. World hits are ordered nearest-first by depth (ray
parameter for surfaces, camera distance for billboards); ties use layer
insertion order. Inside each hit layer the order is the normal reverse paint
order of §5 in `gui-layout.md`.

A surface hit is a **face raycast**, not a full-scene raycast: another part in
front of the adorned face does not suppress the hit in this implementation.
**Decision.** The public reference does not define whether GUI input uses the
full physics raycast or the adorned face; the canonical rule is the adorned
face because the layer is a face-space canvas. Rendering still depth-tests, so
a visually occluded canvas may still receive input. This is an open gap, not a
claim of parity.

### 6.2 Ordering and sinks

The merged hit list goes through `docs/spec/input.md` §3.10.1 unchanged:
`InputBegan`/`InputChanged`/`InputEnded` are delivered front to back, and sink
decisions happen afterwards. A `GuiButton` inside a world canvas sinks input
exactly like a screen button when it is `Active` or has an `InputSink`. A
`SurfaceGui` with `AlwaysOnTop = false` follows the documented ordering after
`ContextActionService`; the renderer/input layer does not special-case it.

`TextBox` focus, scrolling, gamepad navigation and `Modal` operate on the
canvas-local coordinates. `AbsolutePosition`/`AbsoluteSize` of a world child
remain canvas pixels so a script can place and measure it normally.

## 7. Acceptance vectors

Coordinates are logical pixels. The tests below live in `rbx-gui`'s `world`
module and the player's `world_gui` integration test.

### 7.1 SurfaceGui sizing and face orientation

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| SG1 | Part size `10 x 4 x 2`; `SurfaceGui` on `Front`, `PixelsPerStud = 50`. | Canvas `500 x 200`. Face top-left world corner `(5, 2, -1)` for an identity part; bottom-right `(-5, -2, -1)`. A child at `u = 2.5`, `v = 1` is canvas `(125, 50)` for `Front` (`+u = -X`, `+v = -Y`). |
| SG2 | Same part/face, `FixedSize`, `CanvasSize = 800 x 600`. | Canvas `800 x 600`; a canvas pixel is `10/800 = 0.0125` studs along `u` and `4/600 = 0.00667` studs along `v`. |
| SG3 | Same part, `Top`, `PixelsPerStud = 50`. | Canvas `500 x 100` (`Sx x Sz`). `Right`: `100 x 200` (`Sz x Sy`). |
| SG4 | `Front`, `ZOffset = 0.25`. | Face plane moves from `z = -1` to `z = -1.25`; canvas coordinates are unchanged. |
| SG5 | Camera at `(0, 0, -10)` looking at `+Z`, pointer at the face centre. | Ray hits `z = -1` at `t = 9`; canvas point `(W/2, H/2)`. A ray from `+Z` (inside the part) misses. |

### 7.2 BillboardGui projection

Use a 1000-pixel square viewport and a 90-degree vertical and horizontal FOV
(`tan = 1`), so `pixelsPerStud(d) = 500 / d`.

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| BB1 | Camera `(0, 0, 10)` looking down `-Z`; anchor `(0, 0, 0)`; `Size = (0, 100, 0, 50)`; `SizeOffset = (0, 0)`. | `d = 10`, `pps = 50`; canvas `100 x 50`; projected top-left `(450, 475)`; screen centre `(500, 500)` maps to canvas `(50, 25)`. |
| BB2 | BB1 with `Size = (2, 10, 1, 5)` and `pps = 10`. | Canvas `30 x 15`; physical size `3 x 1.5` studs. |
| BB3 | BB2 with `SizeOffset = (0.5, 0.5)`. | `AnchorPoint = (0, 1)`; the canvas's bottom-left is the anchor. |
| BB4 | BB3 with `SizeOffset = (-0.5, -0.5)`. | `AnchorPoint = (1, 0)`; the canvas's top-right is the anchor. |
| BB5 | Anchor at `(0, 0, 0)`, camera at `(0, 0, 10)`, canvas `100 x 50` offset-only, `SizeOffset = (0, 0)`. | World corners `(-1, 0.5, 0)`, `(1, 0.5, 0)`, `(1, -0.5, 0)`, `(-1, -0.5, 0)`. |
| BB6 | Distance `10`, `DistanceStep = 8`. | `CurrentDistance = 8` (`round(1.25) * 8`). `DistanceLowerLimit = 20`, `DistanceUpperLimit = 15` clamps it to `15`. |
| BB7 | Distance `10`, `MaxDistance = 5`. | Not visible and not hit. `MaxDistance = 0` means no limit. |
| BB8 | Part `4 x 2 x 1` at the origin; `StudsOffset = (0, 1, 0)`, `ExtentsOffset = (0, 0.5, 0)`, `StudsOffsetWorldSpace = (0, 0, 2)`. | Anchor `(0, 2, 2)`. |

### 7.3 Input mapping

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| IN1 | Front-facing `SurfaceGui` board filling the screen; `TextButton` covering its centre; pointer at the face centre. | The button is in the hit list once; `AbsolutePosition`/`AbsoluteSize` are canvas pixels. |
| IN2 | `BillboardGui` active, canvas centred at the screen centre; full-canvas button; pointer at the centre. | The button is hit. An inactive billboard, an off-rect pointer or a pointer beyond `MaxDistance` produces no hit. |
| IN3 | A screen `ScreenGui` and a world canvas under the same pointer. | Every screen hit precedes every world hit, because the screen overlay composites in front. |
| IN4 | `PlayerToHideFrom = LocalPlayer`. | No world layer is mapped, rendered or hit. |

### 7.4 Rendering

| ID | Check |
|:---|:-------|
| GPU1 | A 100 x 100 canvas containing a full red rect, drawn as an always-on-top quad spanning world `x, y in [-5, 5]` at `z = 0` under the BB1 camera, covers exactly the middle 100 x 100 pixels of a 200 x 200 frame. `gpu::tests::world_gui_quad_renders_at_its_projected_rect` (ignored: needs an adapter). |
| GPU2 | The demo place in `player/tests/world_gui.rs` renders a `SurfaceGui` on a board's back face and a `BillboardGui` over a post, readable in the capture. `headless_world_gui_demo_capture` (ignored: needs an adapter). |
| GPU2b | A depth-tested world quad in front of a part draws; the same quad behind the part is occluded. `world_gui_depth_test_hides_quads_behind_parts` (ignored: needs an adapter). |
| GPU3 | Roblox ExpChat over the avatar: run `player play` with `--corescripts roblox`, `/`, text, `Return`, and capture; the `BubbleChat_1` `BillboardGui` renders its bubble above the character's head. Needs Roblox CoreScripts and an adapter, so it is a local burn-down check rather than a default test. |
| PERF1 | Release `--profile-frames`, 120 frames at 1280x720, rustblox chrome, same world-demo place: main `ef4886b` measured 4.81 ms mean and this branch 3.51 ms mean. With Roblox CoreScripts the same branch's steady rows are 6.3-7.6 ms, the range of `docs/spec/performance.md` §5. The world pass submits one quad per visible canvas and does no layout work while a layer's subtree and physical size are unchanged. |

Run the local captures from the repository root:

```sh
# World demo: a board with a SurfaceGui and a BillboardGui over a post.
cargo test -p player --test world_gui headless_world_gui_demo_capture -- --ignored
# -> target/headless/demo.png

# ExpChat bubble: `/`, text, Return through the input timeline.
cargo test -p player --test world_gui headless_exp_chat_bubble_capture -- --ignored
# -> target/headless/bubble.png
```

The reference tree contains `rbx-reference/114-ingame-default.png` and
`rbx-reference/118-ingame-chat-open.png` but no capture showing a chat bubble
with a delivered message. There is therefore no pixel reference for `GPU3`;
the capture was compared against the chat-window reference for placement
ordering (world canvas behind the screen chat window) and against ExpChat's
own authored bubble layout. The world demo's two labels and the bubble are
readable in `target/headless/demo.png` and `target/headless/bubble.png`;
those files are build outputs under the git-ignored `target/` directory and
are never committed.

## 8. Open questions

1. **Occlusion of `Active` billboards.** The reference client may suppress
   pointer hits when a billboard is visually behind geometry. This
   implementation depth-tests rendering but not hit testing; the face/rect
   projection still returns a hit. A full physics raycast integration is the
   likely fix.
2. **Exact `ExtentsOffset` composition.** Public prose says the offset is
   relative to the adornee's extents; the component-wise size multiply and the
   order relative to `StudsOffset` are canonical decisions.
3. **`DistanceLowerLimit`/`DistanceUpperLimit` semantics.** Only
   `CurrentDistance` is documented as rounded by `DistanceStep`; the canonical
   rule clamps only the reported value and leaves visibility to `MaxDistance`.
4. **Billboard lighting.** The reference samples a spatial lightmap; our
   `LightInfluence` uses one neutral ambient factor.
5. **Depth bias.** The exact studio-authored `ZOffset` interaction with the
   reference depth buffer is not public; our fixed NDC epsilon is canonical.
6. **Billboard `Shape`, `HorizontalCurvature` and `ToolPunchThroughDistance`.**
   Reflection lists `SurfaceGui.Shape` (`Flat`), `HorizontalCurvature` and
   `ToolPunchThroughDistance`; only `Flat` canvases are implemented. Curved and
   punch-through surfaces keep their geometry as if `Flat`/`0`.
7. **Overflow of world-canvas descendants.** `ClipsDescendants = false`
   should let a partially overlapping descendant paint beyond the canvas; the
   texture-backed world layer always clips at the canvas rectangle. A future
   implementation can expand the offscreen texture and world quad to the union
   of the canvas and its descendants.
8. **`TextBounds` of the legacy bubble sizing label.** The bubble's authored
   size depends on the sizing label's `TextBounds`; the current capture shows a
   small bubble because that measurement returns one stable line. This is a
   text-layout fidelity question tracked separately from world placement.

## 9. Implementation notes

- `rbx-gui::world` owns `WorldCamera`, `SurfacePlacement`, `BillboardPlacement`,
  the canonical face basis, ray hits and screen/canvas mapping. It has no DOM
  or renderer dependency.
- `GuiLayout::layers` carries a `LayerWorld` placement per layer and a
  per-layer draw range. `hit_test` only reports `ScreenGui` objects;
  `hit_test_with_world` appends the world layers. `screen_draw_list` excludes
  world commands, and `layer_draw_list` returns one canvas's commands.
- The player maps world layers from `PlayerGui`, `CoreGui` and `Workspace`,
  resolves adornes through the DOM, and writes `CurrentDistance`,
  `AbsolutePosition` and `AbsoluteSize` back through the loader path.
- `rbx-render`'s `WorldGuiPass` rasterises changed canvases with the existing
  overlay pass and composites the quads after the tone curve. Each changed
  canvas is submitted in its own command buffer because the overlay pass shares
  one instance buffer between encodes; two encodes in one submission would
  read the last upload's geometry.
- `GuiOverlay::prepare_world` caches a prepared `OverlayFrame` per layer and
  submits content only when the layer subtree's newest change epoch or the
  physical size changed.
