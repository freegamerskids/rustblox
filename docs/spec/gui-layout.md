# 2D GUI layout, text, images and ordering

Behavioural specification for the 2D user-interface system. It describes what a
player and a script can observe: the pixel rectangle of every `GuiObject`, the
order in which objects paint and receive pointer input, the text and image
rendering rules, and the modifiers that change appearance without changing
layout. It contains no engine code and no material derived from the proprietary
engine's implementation.

## 1. Scope

This spec covers:

- the three layer collectors that establish a GUI canvas: `ScreenGui`,
  `SurfaceGui` and `BillboardGui`, including `ScreenGui.IgnoreGuiInset`,
  `ResetOnSpawn`, `DisplayOrder` and `ZIndexBehavior`;
- `GuiObject` geometry: `Position`/`Size` (`UDim2`), `AnchorPoint`, `Rotation`,
  `AbsolutePosition`, `AbsoluteSize`, `AbsoluteRotation`, `ClipsDescendants`,
  `Visible` and `ZIndex`;
- sibling versus global paint ordering and the ordered hit list consumed by
  `docs/spec/input.md` section 3.10.1;
- the layout family: `UIListLayout` (including `Wraps` and flex),
  `UIGridLayout`, `UITableLayout`, `UIPageLayout` (basics), `UIFlexItem`,
  `UIPadding`, `UIScale`, `UIAspectRatioConstraint`, `UISizeConstraint`,
  `UITextSizeConstraint` and `AutomaticSize`;
- text: `TextLabel`, `TextButton` text styling, `TextBox` presentation and
  editing properties, `TextScaled`, `TextWrapped`, truncation, alignment,
  `TextBounds`, `TextFits`, and the rich-text tag set;
- `ImageLabel`: `ScaleType`, `SliceCenter`, `SliceScale`, `TileSize` and the
  source sub-rectangle;
- `UICorner`, `UIStroke` and `UIGradient`;
- `ScrollingFrame`: `CanvasSize`, `CanvasPosition`, `AutomaticCanvasSize`,
  scrollbar gutters and clipping;
- `GuiService:GetGuiInset()` and how the top-left/bottom-right insets become
  the `ScreenGui` root rectangle.

Out of scope:

- input dispatch, sink decisions, focus, selection and gestures; those are owned
  by `docs/spec/input.md` and are consumed here only as an ordered hit list;
- 3D rendering, lighting, transparency compositing, image decoding,
  texture filtering, font rasterisation and glyph rasterisation;
- gamepad/selection navigation algorithms (`GuiService.SelectedObject`,
  `NextSelection*`, `SelectionOrder`), except where a layout changes them;
- `ViewportFrame`, `Path2D`, `VideoFrame`, `CanvasGroup`, `UIShadow` and the
  new UI-capability rollout; UI styling is specified in
  `docs/spec/gui-styles.md` and enters this spec only as effective property
  values;
- `StarterGui` cloning semantics beyond `ResetOnSpawn`;
- Studio-only property-window behaviour and the 9-Slice editor;
- localization and `PreferredTextSize` scaling.

## 2. Sources

Public documentation was read at the 2026-12-10 snapshot used by the other specs
in this directory. No decompiled or disassembled output, no shader source and no
tracker assets were used.

### 2.1 Creator documentation

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, *Position and size UI objects*: <https://create.roblox.com/docs/ui/position-and-size> | `Position`, `Size`, `AnchorPoint`, `ZIndex`; scale relative to the parent's size |
| S2 | Roblox Creator Hub, *Size modifiers and constraints*: <https://create.roblox.com/docs/ui/size-modifiers> | `UIScale`, `AutomaticSize`, size/text-size/aspect-ratio constraints and their precedence over layouts |
| S3 | Roblox Creator Hub, *List and flex layouts*: <https://create.roblox.com/docs/ui/list-flex-layouts> | `UIListLayout` fill, alignment, wrapping, padding and flex concepts |
| S4 | Roblox Creator Hub, *Grid and table layouts*: <https://create.roblox.com/docs/ui/grid-table-layouts> | `UIGridLayout` and `UITableLayout` structure and sorting |
| S5 | Roblox Creator Hub, *Page layouts*: <https://create.roblox.com/docs/ui/page-layouts> | Pages and page navigation |
| S6 | Roblox Creator Hub, *UI appearance modifiers*: <https://create.roblox.com/docs/ui/appearance-modifiers> | `UICorner`, `UIStroke`, `UIGradient`, `UIPadding` behaviour |
| S7 | Roblox Creator Hub, *In-experience UI containers*: <https://create.roblox.com/docs/ui/in-experience-containers> | Surface and billboard canvases, their size and occlusion |
| S8 | Roblox Creator Hub, *Rich text markup*: <https://create.roblox.com/docs/ui/rich-text> | Supported tags, nesting, escapes and comments |
| S9 | Roblox Creator Hub, *UI 9-slice design*: <https://create.roblox.com/docs/ui/9-slice> | Nine-slice regions and scaling rules |
| S10 | Roblox Creator Hub, `GuiObject`: <https://create.roblox.com/docs/reference/engine/classes/GuiObject> | Geometry, visibility, clipping, `ZIndex`, `AutomaticSize` |
| S11 | Roblox Creator Hub, `GuiBase2d`: <https://create.roblox.com/docs/reference/engine/classes/GuiBase2d> | Read-only absolute properties and their coordinate space |
| S12 | Roblox Creator Hub, `ScreenGui`, `LayerCollector` and `GuiService`: <https://create.roblox.com/docs/reference/engine/classes/ScreenGui>, <https://create.roblox.com/docs/reference/engine/classes/LayerCollector>, <https://create.roblox.com/docs/reference/engine/classes/GuiService> | Insets, `DisplayOrder`, `ResetOnSpawn`, `ZIndexBehavior`, `GetGuiInset` |
| S13 | Roblox Creator Hub, `SurfaceGui` and `BillboardGui`: <https://create.roblox.com/docs/reference/engine/classes/SurfaceGui>, <https://create.roblox.com/docs/reference/engine/classes/BillboardGui> | Canvas sizing modes, `Size` scale semantics, occlusion |
| S14 | Roblox Creator Hub, `UIListLayout`, `UIGridLayout`, `UITableLayout`, `UIPageLayout`, `UIGridStyleLayout`, `UIFlexItem`: class references | Layout properties, alignment, sorting, flex modes and page methods |
| S15 | Roblox Creator Hub, `UIPadding`, `UIScale`, `UISizeConstraint`, `UIAspectRatioConstraint`, `UITextSizeConstraint`: class references | Modifier and constraint semantics |
| S16 | Roblox Creator Hub, `TextLabel`, `TextButton`, `TextBox`: class references | Text properties, `TextBounds`, `TextFits`, `TextScaled`, truncation and `TextBox` editing |
| S17 | Roblox Creator Hub, `ImageLabel`: <https://create.roblox.com/docs/reference/engine/classes/ImageLabel> | `ScaleType`, `SliceCenter`, `SliceScale`, `TileSize`, source rectangles |
| S18 | Roblox Creator Hub, `UICorner`, `UIStroke`, `UIGradient` and `ScrollingFrame`: class references | Radius rules, stroke geometry, gradient parameters, scroll canvas |
| S19 | Roblox Creator Hub enum pages for `AutomaticSize`, `ZIndexBehavior`, `SurfaceGuiSizingMode`, `ScaleType`, `TextTruncate`, `SortOrder`, `FillDirection`, `StartCorner`, `TableMajorAxis`, `UIFlexMode`, `UIFlexAlignment`, `ItemLineAlignment`, `AspectType`, `StrokeSizingMode`, `BorderStrokePosition` and `TextXAlignment`/`TextYAlignment` | Enum values and meanings |
| S20 | Roblox Creator Hub, `BasePlayerGui`: <https://create.roblox.com/docs/reference/engine/classes/BasePlayerGui> | `GetGuiObjectsAtPosition` screen point relative to the inset, and the front-to-back result order |

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041` | Class and member names, property types, tags and enum values for the GUI classes |
| T2 | `MaximumADHD/Roblox-Client-Tracker`, `ReflectionMetadata.xml`, same commit | Confirming that the GUI classes and their inheritance exist; no description text was copied |

Only the allowed tracker files were consulted.

### 2.3 Public reference and observations

| Key | Source | Used for |
|:---:|:-------|:---------|
| C1 | Roblox API Reference (community-generated, public): <https://robloxapi.github.io/ref/class/GuiObject.html> and the corresponding pages for the GUI classes and enums | Default values where the Creator Hub prose omits them, and default-history changes; treated as a secondary source |
| C2 | Developer Forum, *How would I find the top left corner of a rotated Gui frame?*, 2021-08-08: <https://devforum.roblox.com/t/how-would-i-find-the-top-left-corner-of-a-rotated-gui-frame/1399616> | Confirms that a non-zero `Rotation` does not change `AbsolutePosition`; rotation happens about the element's centre |
| C3 | Developer Forum, *Get absolute position of child in scrolling frame*, 2026-01-17: <https://devforum.roblox.com/t/get-absolute-position-of-child-in-scrolling-frame/4266254> | Confirms that `AbsolutePosition` of a `ScrollingFrame` descendant tracks `CanvasPosition` in real time |
| C4 | Measured GUI/input facts recorded in `docs/spec/input.md` section 3.5: `InputObject.Position` is GUI space; `GetMouseLocation()` is full-window space; the desktop top-bar inset is read at runtime and was measured at 36 px | Inset alignment; not hard-coded |
| C5 | Developer Forum, *UI AutomaticSize + UIPadding + statically sized descendants produces incorrect automatic size*, 2021-10-26: <https://devforum.roblox.com/t/ui-automaticsize-uipadding-statically-sized-descendants-produces-incorrect-automatic-size/1526038> | Reports the interaction between `AutomaticSize`, `UIPadding` and static children; used only to frame the open question |
| C6 | Developer Forum, *UIAspectRatioConstraint.AspectType* discussions, 2023: <https://devforum.roblox.com/t/ui-problem-uiaspectratioconstraint-scaling/2160234> | Confirms the two `AspectType` modes; the exact dominant-axis algorithm is left as an open question |

Where this document says **Decision**, the public sources do not define the
behaviour, define it only as unspecified, or contradict each other. The
decision is the canonical rustblox contract; the alternative is listed in
section 12.

## 3. Terms and coordinate spaces

### 3.1 Logical pixels and numeric rules

- GUI coordinates are **logical pixels**: the renderer's pixels after DPI
  scaling, with the origin at the top-left of the layer's content rectangle,
  X increasing right and Y increasing down.
- `UDim2` offset components are stored as `i32` and scale components as `f32`,
  as specified by `docs/spec/math-color-udim.md`. Layout arithmetic is `f32`;
  integer offsets are added exactly and the result is not rounded to integers.
- A `UDim` resolves against a base length `B` as `scale * B + offset`. Unless a
  section says otherwise, a child's `Position` and `Size` scales resolve
  against the parent's **content rectangle size** (section 6.1): the parent's
  `AbsoluteSize` reduced by `UIPadding` and, for a `ScrollingFrame`, by its
  window inset. A `ScreenGui` root is a content rectangle with no padding, so
  child scales resolve against the layer's inset content size.
- Negative resolved sizes are clamped to zero for layout and rendering. Negative
  `Position` offsets are allowed. `AnchorPoint` is used as given; values outside
  `0..1` are not clamped.
- Test vectors use exact values where the inputs are integers. Computed
  rotations use an absolute tolerance of `1e-3` pixels/degrees.

### 3.2 Layer roots

Each `LayerCollector` establishes one canvas. A canvas is a rectangle of
logical pixels with an origin and a size; its children are laid out entirely in
that space.

| Collector | Canvas origin | Canvas size |
|:----------|:--------------|:------------|
| `ScreenGui` | top-left of the inset area, in window coordinates | viewport size minus the screen insets (section 3.4) |
| `SurfaceGui` | top-left of the adorned part's chosen face, in canvas pixels | section 3.2.1 |
| `BillboardGui` | top-left of the billboard canvas; the renderer projects the canvas centre onto the adornee | section 3.2.2 |

A layer collector is rendered only when it is `Enabled`, has a valid adornee
(for `SurfaceGui`/`BillboardGui`) and is inside a rendered container. An object
with no `PlayerGui`/`CoreGui` ancestor is not a client-rendered layer, but that
is a `DataModel` integration rule, not part of this geometry contract.

#### 3.2.1 `SurfaceGui` sizing

A `SurfaceGui` covers the whole selected face of its `Adornee` or parent
`BasePart`. The face dimensions in studs are:

| Face | U extent | V extent |
|:-----|:---------|:---------|
| `Front`, `Back` | part size X | part size Y |
| `Top`, `Bottom` | part size X | part size Z |
| `Left`, `Right` | part size Z | part size Y |

`SurfaceGui.SizingMode` selects the logical canvas size:

- `SurfaceGuiSizingMode.FixedSize` (**default**): the canvas is exactly
  `CanvasSize` pixels (default `800 x 600`). The canvas is mapped onto the face
  rectangle, so one canvas pixel is `faceU / CanvasSize.X` studs horizontally
  and `faceV / CanvasSize.Y` studs vertically. If the face aspect ratio differs
  from `CanvasSize`, the mapping is anisotropic.
- `SurfaceGuiSizingMode.PixelsPerStud`: the canvas is
  `(faceU * PixelsPerStud, faceV * PixelsPerStud)` logical pixels (default
  `PixelsPerStud = 50`). The mapping is isotropic; `CanvasSize` is not used.
  A 100-pixel child is `100 / PixelsPerStud` studs wide.

`Adornee` overrides the parent part. `Face` selects the face. A `SurfaceGui`
whose adornee is not a `BasePart` does not render or hit-test. Surface canvases
render on the outside of the face; the canvas X axis follows the face's U axis
and Y the face's V axis. The exact face basis is the renderer's responsibility.

`SurfaceGui.ClipsDescendants` defaults to `false`. Even when it is `false`, a
descendant completely outside the canvas is not rendered; a descendant that
only partially overlaps the canvas is clipped to the canvas for hit testing
regardless of the property. When it is `true`, partial descendants are also
clipped for rendering. Surface canvases never inherit a `ScreenGui` clip.

#### 3.2.2 `BillboardGui` sizing

A `BillboardGui` faces the camera. Its `Size` uses `UDim2`, but the two
components have different meanings:

- the **scale** component is a size in studs;
- the **offset** component is a size in logical pixels on screen.

The canvas must be converted from studs to screen pixels at the billboard's
current camera distance. Let `d` be the distance in studs from the camera to the
billboard anchor, `V` the viewport height in logical pixels and `fovY` the
camera's vertical field of view. The canonical perspective conversion is

```text
pixelsPerStud(d) = V / (2 * d * tan(fovY / 2))
```

and the canvas size in logical pixels is

```text
W = Size.X.Offset + Size.X.Scale * pixelsPerStud(d)
Hc = Size.Y.Offset + Size.Y.Scale * pixelsPerStud(d)
```

Thus the physical size in studs is `(W, Hc) / pixelsPerStud(d)`, which is
`(Size.X.Offset / pps + Size.X.Scale, Size.Y.Offset / pps + Size.Y.Scale)`. A
scale-only billboard keeps its physical stud size but grows on screen as the
camera approaches; an offset-only billboard keeps its on-screen pixel size.
`CurrentDistance` reports `d` rounded to `DistanceStep` when that property is
positive; `DistanceStep = 0` reports the exact distance.

The billboard's anchor is its adornee's world position plus
`StudsOffset`/`StudsOffsetWorldSpace` and `ExtentsOffset`/`ExtentsOffsetWorldSpace`.
`SizeOffset` is a size-relative anchor. Its canonical conversion to an
`AnchorPoint` is

```text
AnchorPoint = (0.5 - SizeOffset.X, 0.5 + SizeOffset.Y)
```

so `(0, 0)` anchors the canvas centre, `(0.5, 0.5)` anchors the bottom-left and
`(-0.5, -0.5)` anchors the bottom-right. `AlwaysOnTop`, `LightInfluence`,
`Brightness` and `MaxDistance` affect presentation and occlusion only; they do
not change the canvas geometry. A canvas with zero width or height renders
nothing and cannot be hit.

The canvas is a normal 2D root for its children: children use canvas pixels and
the `AbsolutePosition`/`AbsoluteSize` values observed by scripts are canvas
pixels, not screen pixels. The renderer is responsible for projecting and
occluding the canvas.

The placement math, offset composition, depth/occlusion rules and pointer
mapping for both world collectors are specified in `docs/spec/world-gui.md`.

### 3.3 `ScreenGui` and layer collectors

#### 3.3.1 Root rectangle and `IgnoreGuiInset`

`GuiService:GetGuiInset()` returns two `Vector2` values: the top-left inset and
the bottom-right inset, in logical pixels. The default `ScreenGui` uses
`ScreenInsets.CoreUISafeInsets`; its content rectangle is

```text
origin = (topLeft.X, topLeft.Y)
size   = (viewport.X - topLeft.X - bottomRight.X,
          viewport.Y - topLeft.Y - bottomRight.Y)
```

A `ScreenGui` root has no `Position`, `Size` or `AnchorPoint` of its own. Child
`Position` scales resolve against this content size; child coordinates are
relative to the content origin (the region below the top bar on desktop).

`ScreenGui.IgnoreGuiInset = false` is the default. Setting it to `true` changes
`ScreenInsets` to `DeviceSafeInsets`; on a desktop display with no cutout the
safe insets are zero, so the content rectangle becomes the full viewport. On a
device with a notch, `DeviceSafeInsets` may still be non-zero; the exact
per-platform values are read from the platform, never hard-coded.

`ScreenInsets = None` removes all insets. Other `ScreenInsets` values
(`TopbarSafeInsets`) are outside this spec.

#### 3.3.2 `DisplayOrder` and layer order

Multiple `ScreenGui` layers paint in ascending `DisplayOrder` (higher in front).
Equal `DisplayOrder` values paint in `PlayerGui` child order, with the later
child in front. Core UI (top bar, menu, chat) is always in front of player
layers; it is not part of the `GuiObject` tree. `SurfaceGui` and `BillboardGui`
are 3D layers: their order is the renderer's 3D depth/occlusion order, with
`AlwaysOnTop` and `ZOffset` as layer-level hints.

#### 3.3.3 `Enabled`, `Visible` and `ResetOnSpawn`

- `LayerCollector.Enabled = false` removes the whole layer from rendering and
  hit testing and stops it updating.
- `GuiObject.Visible = false` removes the object and its whole subtree from
  rendering, hit testing and layout; invisible objects are skipped by layouts.
- `LayerCollector.ResetOnSpawn` applies only to a layer that is a direct child
  of `StarterGui`. `false` clones it into each player's `PlayerGui` once and
  does not delete it on respawn; `true` (default) clones it on each respawn and
  deletes the previous clone. Indirect descendants always behave as `true`.

#### 3.3.4 `ZIndexBehavior`

This is a property of the layer collector and applies to all of its descendants.

- `ZIndexBehavior.Sibling` (**default**): a parent paints before its children,
  so children are always in front of their parent. Among the visible
  `GuiObject` children of one parent, ascending `ZIndex` paints first (lower
  behind); equal `ZIndex` values use child insertion order, later in front.
  The whole subtree of a child is painted during that child's turn.
- `ZIndexBehavior.Global`: all visible `GuiObject` descendants of the layer are
  one paint sequence, sorted by ascending `ZIndex`; equal values use
  depth-first pre-order (parents before descendants, earlier siblings before
  later ones). A descendant with a lower `ZIndex` than its parent paints behind
  the parent. There is no per-subtree grouping.

`ZIndex` is an integer with a default of `1`. It is a paint-order key only; it
never changes geometry or `AbsolutePosition`.

### 3.4 `GuiService` inset

`GuiService:GetGuiInset()` is evaluated on every layout pass. A change to the
inset reflows all `ScreenGui` roots that use `CoreUISafeInsets`, without
changing any `Position` property. `InputObject.Position` is already in GUI space
(full-window position minus the top-left inset), so input hit testing compares
directly against `AbsolutePosition`; scripts that start from
`UserInputService:GetMouseLocation()` must subtract the inset themselves.

The inset rectangle is not the same as `GuiService.TopbarInset`: the latter
describes the free space between the top-bar controls and is used for core UI
placement, not for `ScreenGui` layout. `TopbarInset` is out of scope.

## 4. `GuiObject` geometry

### 4.1 Resolution pipeline

For a `GuiObject` with parent content rectangle `C` (section 6.1) and local
`UIScale` multiplier `k` (product of the object's `UIScale` children, default
`1`):

1. **Base size.** Resolve `Size` against `C.size` per axis. Clamp negative
   components to zero.
2. **Content size.** If `AutomaticSize` is enabled on an axis, replace that
   component with `max(base, content extent + padding)` (section 6.8).
3. **Layout override.** If a sibling layout controls this object, the layout
   supplies the slot rectangle and, for grid/table/page/flex, possibly the size.
4. **Constraints.** Apply `UISizeConstraint` (clamp), then
   `UIAspectRatioConstraint` (aspect fit). Constraints override layout-computed
   sizes.
5. **Scale.** Multiply both components by `k` to obtain `AbsoluteSize`.
6. **Position.** Resolve `Position` against `C.size`. If no layout controls
   the object, `AbsolutePosition = C.origin + Position - AnchorPoint * AbsoluteSize`.
   If a layout controls it, the layout supplies an absolute top-left in the
   parent's content rectangle; `Position` and `AnchorPoint` are ignored for
   that object.

The stored `Size` and `Position` properties are never modified by this pipeline.
Only the observed `AbsoluteSize`/`AbsolutePosition` change. A layout controlling
an object ignores the object's `Position`, `AnchorPoint` and `Rotation` when
computing the slot; it does not clear the stored properties and it does not
remove a non-zero `Rotation` from rendering. Rotated layout children rotate
about their own centres.

`AbsoluteSize` includes `UIScale`, layout overrides, `AutomaticSize` and
constraints. It excludes `UIStroke` thickness and any border; those are drawn
outside or inside the rectangle without growing layout.

### 4.2 `AbsolutePosition`, `AbsoluteSize` and `AbsoluteRotation`

- `AbsolutePosition` is the top-left corner of the object's **unrotated layout
  rectangle**, in the layer's canvas space. `Rotation` does not move it.
  A child inside a `ScrollingFrame` includes the `-CanvasPosition` translation.
- `AbsoluteSize` is the unrotated layout size after `UIScale`.
- `AbsoluteRotation` is the sum of the object's own `Rotation` and every
  `GuiObject` ancestor's `Rotation` up to the layer root. It is not normalised;
  values outside `0..360` are reported as computed. The default is `0`.

`Rotation` is applied at render time and in hit testing, about the centre of the
object's rendered rectangle, **not** about `AnchorPoint`. A parent's rotation is
composed with its subtree: a child is rotated by its own rotation about its own
centre and by each ancestor's rotation about that ancestor's centre. The exact
composited polygon is the renderer's output; `AbsolutePosition` and
`AbsoluteSize` stay in layout space.

For a single object at `P = (x, y)` with unrotated size `(w, h)`, centre
`c = P + (w/2, h/2)` and angle `theta`, the axis-aligned bounds of the rendered
quad are

```text
halfX = (w/2) * |cos(theta)| + (h/2) * |sin(theta)|
halfY = (w/2) * |sin(theta)| + (h/2) * |cos(theta)|
bounds = (c.X - halfX, c.Y - halfY, c.X + halfX, c.Y + halfY)
```

`Rotation` is in degrees, positive clockwise in screen space (Y down).

### 4.3 Visibility, clipping and hit-testability

- `Visible = false` hides the object and its descendants and removes them from
  sibling layouts, paint order and hit testing. It does **not** stop the engine
  from resolving the subtree's `AbsolutePosition`, `AbsoluteSize` and
  `AbsoluteRotation`: those read-only properties stay observable while the
  object is hidden, and core scripts read them for a page they are about to
  show. A hidden `GuiObject` that is a child of an automatic-sizing or
  `AutomaticCanvasSize` object does not contribute to the content extent.
- `ClipsDescendants = true` clips the rendering and hit area of every
  descendant to the object's rectangle. Clipping is cumulative through nested
  clipping ancestors.
- A clip rectangle follows the clipping object's rendered rectangle when that
  object is rotated. **Decision:** rustblox always supports rotated clipping.
  The legacy `StarterGui.ClipsDescendantsSupportsRotation` switch is not
  modelled. Rounded corners (`UICorner`) do not clip descendants, matching the
  documented limitation.
- `UICorner` clips the object's **own** background, border, stroke, image/text
  fill and its own pointer hit area to the rounded shape; it does **not** clip
  descendants. A `ScrollingFrame` ignores `UICorner` for its canvas; its
  rectangular window clipping wins.
- A `ScrollingFrame` clips its canvas to its window regardless of
  `ClipsDescendants` (section 10).
- A fully transparent background does not make an object unhittable. Hit
  testing is geometric: a `Frame` with `BackgroundTransparency = 1` still
  receives pointer input over its rectangle. `UIStroke` thickness does not
  extend the hit area.
- The legacy `GuiObject` border renders only when `BorderSizePixel > 0` and
  `BackgroundTransparency < 1`: a fully transparent background hides the fill
  and the border together. `BorderMode` places the band: `Outline` grows
  outward from the object's rectangle, `Middle` straddles the edge, and
  `Inset` grows inward. The border follows `UICorner` and rotation; it never
  changes `AbsoluteSize`, layout slots or the hit area.
- `Active`, `InputSink`, `Interactable` and `Selectable` do not remove an object
  from the hit list. They decide what happens after delivery, and are owned by
  `docs/spec/input.md`.

### 4.4 Defaults used by this spec

Defaults are given because they affect layout. Values marked *(C1)* come from
the community API reference's recorded defaults; values marked *(Decision)* are
not pinned by a public default and are the canonical rustblox defaults.

| Class | Property | Default |
|:------|:---------|:--------|
| `GuiObject` | `AnchorPoint` | `(0, 0)` |
| `GuiObject` | `Rotation` | `0` |
| `GuiObject` | `Visible` | `true` |
| `GuiObject` | `ClipsDescendants` | `false` |
| `GuiObject` | `BorderSizePixel` | `1` *(C1)* |
| `GuiObject` | `BorderMode` | `Outline` *(C1)* |
| `GuiObject` | `BackgroundTransparency` | `0` |
| `GuiObject` | `ZIndex` | `1` |
| `GuiObject` | `LayoutOrder` | `0` |
| `GuiObject` | `AutomaticSize` | `None` |
| `GuiObject` | `Size` | `UDim2.fromOffset(0, 0)` *(Fixture; see `reflection.md` 4.5)* |
| `ScreenGui` | `Enabled` | `true` |
| `ScreenGui` | `IgnoreGuiInset` | `false` |
| `ScreenGui` | `ResetOnSpawn` | `true` |
| `ScreenGui` | `DisplayOrder` | `0` |
| `ScreenGui` | `ZIndexBehavior` | `Sibling` |
| `ScreenGui` | `ClipToDeviceSafeArea` | `true` |
| `SurfaceGui` | `SizingMode` | `FixedSize` *(C1; see section 12)* |
| `SurfaceGui` | `CanvasSize` | `(800, 600)` *(C1)* |
| `SurfaceGui` | `PixelsPerStud` | `50` *(C1)* |
| `SurfaceGui` | `ClipsDescendants` | `false` *(C1; see section 12)* |
| `BillboardGui` | `Size` | `(0, 0, 0, 0)` *(C1)* |
| `BillboardGui` | `ClipsDescendants` | `false` *(C1)* |
| `BillboardGui` | `Active` | `false` |
| `BillboardGui` | `MaxDistance` | `inf` *(C1)* |
| `BillboardGui` | `SizeOffset` | `(0, 0)` |
| `UIListLayout` | `FillDirection` | `Vertical` |
| `UIListLayout` | `Padding` | `0` |
| `UIListLayout` | `HorizontalAlignment` / `VerticalAlignment` | `Left` / `Top` |
| `UIListLayout` | `SortOrder` | `LayoutOrder` |
| `UIListLayout` | `Wraps` | `false` |
| `UIListLayout` | `HorizontalFlex` / `VerticalFlex` | `None` / `None` |
| `UIListLayout` | `ItemLineAlignment` | `Automatic` |
| `UIGridLayout` | `CellSize` | `UDim2.fromOffset(100, 100)` *(C1)* |
| `UIGridLayout` | `CellPadding` | `UDim2.fromOffset(5, 5)` *(C1)* |
| `UIGridLayout` | `FillDirection` | `Horizontal` |
| `UIGridLayout` | `FillDirectionMaxCells` | `0` |
| `UIGridLayout` | `StartCorner` | `TopLeft` |
| `UIGridLayout` | `HorizontalAlignment` / `VerticalAlignment` | `Left` / `Top` |
| `UITableLayout` | `MajorAxis` | `RowMajor` *(C1)* |
| `UITableLayout` | `FillDirection` | `Vertical` |
| `UITableLayout` | `Padding` | `(0, 0, 0, 0)` *(C1)* |
| `UITableLayout` | `FillEmptySpaceColumns` / `FillEmptySpaceRows` | `false` / `false` |
| `UIPageLayout` | `FillDirection` | `Horizontal` |
| `UIPageLayout` | `Padding` | `0` |
| `UIPageLayout` | `Animated` | `true` |
| `UIPageLayout` | `TweenTime` | `1` |
| `UIPageLayout` | `EasingStyle` / `EasingDirection` | `Back` / `Out` |
| `UIPageLayout` | `Circular` | `false` |
| `UIPageLayout` | `GamepadInputEnabled` / `ScrollWheelInputEnabled` / `TouchInputEnabled` | `true` / `true` / `true` |
| `UIFlexItem` | `FlexMode` | `None` *(C1)* |
| `UIFlexItem` | `GrowRatio` / `ShrinkRatio` | `0` / `0` *(C1)* |
| `UIFlexItem` | `ItemLineAlignment` | `Automatic` |
| `UIPadding` | all four paddings | `UDim.new(0, 0)` *(C1)* |
| `UIScale` | `Scale` | `1` *(C1)* |
| `UISizeConstraint` | `MinSize` / `MaxSize` | `(0, 0)` / `(inf, inf)` *(C1)* |
| `UIAspectRatioConstraint` | `AspectRatio` | `1` *(C1)* |
| `UIAspectRatioConstraint` | `AspectType` | `FitWithinMaxSize` *(C1)* |
| `UIAspectRatioConstraint` | `DominantAxis` | `Width` *(C1)* |
| `UITextSizeConstraint` | `MinTextSize` / `MaxTextSize` | `1` / `100` *(C1; see section 12)* |
| `TextLabel` | `TextSize` | `8` *(C1)* |
| `TextLabel` | `LineHeight` | `1` *(C1)* |
| `TextLabel` | `TextScaled` / `TextWrapped` / `RichText` | `false` / `false` / `false` |
| `TextLabel` | `TextXAlignment` / `TextYAlignment` | `Center` / `Center` |
| `TextLabel` | `TextTruncate` | `None` |
| `TextLabel` | `MaxVisibleGraphemes` | `-1` *(C1)* |
| `TextLabel` | `TextTransparency` / `TextStrokeTransparency` | `0` / `1` |
| `TextBox` | `ClearTextOnFocus` | `true` |
| `TextBox` | `MultiLine` / `TextEditable` | `false` / `true` |
| `ImageLabel` | `ScaleType` | `Stretch` *(C1)* |
| `ImageLabel` | `SliceCenter` | `Rect.new(0, 0, 0, 0)` *(C1)* |
| `ImageLabel` | `SliceScale` | `1` *(C1)* |
| `ImageLabel` | `TileSize` | `UDim2.fromScale(1, 1)` *(C1)* |
| `UICorner` | `CornerRadius` | `UDim.new(0, 8)` *(C1)* |
| `UIStroke` | `Thickness` | `1` *(C1)* |
| `UIStroke` | `Color` | black *(C1)* |
| `UIStroke` | `Transparency` | `0` *(C1)* |
| `UIStroke` | `ApplyStrokeMode` | `Contextual` *(C1)* |
| `UIStroke` | `LineJoinMode` | `Round` *(C1)* |
| `UIStroke` | `Enabled` | `true` *(C1)* |
| `UIStroke` | `BorderStrokePosition` | `Outer` *(C1)* |
| `UIStroke` | `BorderOffset` | `UDim.new(0, 0)` *(C1)* |
| `UIStroke` | `StrokeSizingMode` | `FixedSize` *(C1)* |
| `UIGradient` | `Color` | white to white *(C1)* |
| `UIGradient` | `Transparency` | `0` to `0` *(C1)* |
| `UIGradient` | `Type` | `Linear` *(C1)* |
| `UIGradient` | `Rotation` / `Offset` / `Scale` | `0` / `(0, 0)` / `1` |
| `UIGradient` | `TileMode` | `Clamp` *(C1)* |
| `UIGradient` | `Enabled` | `true` *(C1)* |
| `ScrollingFrame` | `CanvasSize` | `UDim2.new(0, 0, 2, 0)` *(C1)* |
| `ScrollingFrame` | `CanvasPosition` | `(0, 0)` *(C1)* |
| `ScrollingFrame` | `AutomaticCanvasSize` | `None` *(C1)* |
| `ScrollingFrame` | `ScrollingDirection` | `XY` *(C1)* |
| `ScrollingFrame` | `ScrollBarThickness` | `12` *(C1)* |
| `ScrollingFrame` | `ScrollingEnabled` | `true` *(C1)* |
| `ScrollingFrame` | `VerticalScrollBarInset` / `HorizontalScrollBarInset` | `None` / `None` *(C1)* |

## 5. Paint order and hit testing

### 5.1 Paint order

Paint order is defined independently for each layer:

```text
paint_sibling(layer):
    for child in layer's visible GuiObject children, ascending (ZIndex, insertion):
        paint_node(child)

paint_node(node):
    draw node
    for child in node's visible GuiObject children, ascending (ZIndex, insertion):
        paint_node(child)
```

`Sibling` therefore groups a subtree: a child with `ZIndex = 100` cannot paint
in front of a sibling of its parent whose `ZIndex` is higher than the parent's.
This follows the documented rule that children always paint above their parent
and `ZIndex` orders children of one parent.

`Global` instead builds one list of every visible `GuiObject` in the layer,
stable-sorts it by ascending `(ZIndex, pre-order index)`, and paints in that
order. A descendant paints behind its parent when its `ZIndex` is lower; equal
`ZIndex` keeps the parent first because of pre-order.

Within a node, the node's own background, fill, border, `UICorner`, `UIGradient`
and `UIStroke` composite before its children. `UIStroke` siblings with the same
`ZIndex` have undefined relative order. `UIStroke.ZIndex` is independent of
`GuiObject.ZIndex`.

### 5.2 Hit list contract

The renderer produces the ordered hit list for a pointer or touch position. The
list is the reverse of paint order after filtering, front-most first:

1. Start with the layer's paint list, front-to-back.
2. Remove objects whose layer is disabled, whose `Visible` or an ancestor's
   `Visible` is false, or that have no rendered canvas.
3. Remove objects whose rendered quad (rotation included) does not contain the
   point.
4. Remove objects clipped by any ancestor with `ClipsDescendants = true`, by a
   `ScrollingFrame` window, or by the layer canvas. The clip is against the
   ancestor's rendered (possibly rotated) rectangle.
5. For the object's own hit area only, apply its `UICorner` rounded shape.
   Rounded corners do not clip descendants.
6. `SurfaceGui` and `BillboardGui` entries are included only when the renderer
   says the projected canvas is visible and not occluded; `BillboardGui.Active`
   and `SurfaceGui` input conditions are applied by `docs/spec/input.md`.

Every retained object is in the list once. The list is ordered exactly by
reverse paint order. `docs/spec/input.md` section 3.10.1 consumes this list:
`InputBegan`/`InputChanged`/`InputEnded` are delivered to every entry, front to
back; sink decisions are made afterwards. When `input.md` says "higher
`ZIndex` is in front", this section refines it: under `Sibling` the comparison
is between siblings, and a whole subtree participates in its parent's slot.

The layer's canvas itself is not a hit object. An `IgnoreGuiInset = true`
`ScreenGui` can extend into negative GUI coordinates; points there are hit
normally. Points inside the top-left inset are not over a default `ScreenGui`
unless an `IgnoreGuiInset` layer or core UI covers them.

### 5.3 Hit order examples

| ID | Configuration | Hit order (front first) |
|:---|:--------------|:------------------------|
| H1 | `Sibling`; parent `P` z=1 with children `A` z=5, `B` z=2; sibling `Q` z=3; all overlap | `Q`, `A`, `B`, `P` |
| H2 | `Global`; same tree | `A` (5), `Q` (3), `B` (2), `P` (1) |
| H3 | `Global`; parent z=5, child z=5, child added after parent | child, parent |
| H4 | Two `ScreenGui`s: `Low.DisplayOrder = 0` with a z=100 frame; `High.DisplayOrder = 1` with a z=0 frame; both overlap | `High`'s frame (whole layer above), then `Low`'s frame |

In H3 the hit list is `child`, `parent` because the child paints after the
parent (pre-order tie) and the list is reversed.

### 5.4 Script hit queries

`GetGuiObjectsAtPosition(x, y)` exposes the same hit list to scripts [S20]. It
never consults `Active`, run-service state or the input sink: the geometry is
the whole contract. `LayerCollector` declares the same member without a
documented description [S12][T1]; its canvas-relative point is this spec's
decision.

- `BasePlayerGui:GetGuiObjectsAtPosition(x, y)` (on `PlayerGui`, `StarterGui`
  and `CoreGui`) takes the point in GUI space, relative to the top-left corner
  after the `GuiService` inset, and adds the inset before testing. The result
  is limited to descendants of the receiving container and covers the screen
  layers plus any world canvas projected under the point, in front of it.
  `StarterGui` returns objects only for the layers the client actually maps:
  its own `ScreenGui` children when the tree has no `PlayerGui`, otherwise the
  `PlayerGui` copies are a different subtree and are not returned.
- `LayerCollector:GetGuiObjectsAtPosition(x, y)` takes the point relative to
  the collector's own canvas origin — the inset content rectangle for a
  `ScreenGui`, the canvas rectangle for a `SurfaceGui`/`BillboardGui` — and
  returns that layer's hit list.
- The list is front-most first and contains every retained object, containers
  included, exactly as section 5.2 orders it. Invisible subtrees, clipped
  points and zero-area objects are absent.
- A collector the client does not map as a layer (the `PluginGui` variants,
  `AdGui`, `SurfaceGuiBase`, `GuiMain`) returns an empty list.

## 6. Layout pipeline

### 6.1 `UIPadding`

`UIPadding` belongs to a `GuiObject` and defines a content rectangle:

```text
left   = PaddingLeft.Scale   * parent.AbsoluteSize.X + PaddingLeft.Offset
right  = PaddingRight.Scale  * parent.AbsoluteSize.X + PaddingRight.Offset
top    = PaddingTop.Scale    * parent.AbsoluteSize.Y + PaddingTop.Offset
bottom = PaddingBottom.Scale * parent.AbsoluteSize.Y + PaddingBottom.Offset

content.origin = parent.AbsolutePosition + (left, top)
content.size   = max(0, parent.AbsoluteSize.X - left - right)
                 by max(0, parent.AbsoluteSize.Y - top - bottom)
```

Negative padding expands the content rectangle. `UIPadding` affects:

- the slot area of `UIListLayout`, `UIGridLayout`, `UITableLayout` and
  `UIPageLayout`;
- `AutomaticSize` content extents;
- `ScrollingFrame` automatic canvas extents;
- text layout: the text box for alignment and wrapping is the object's content
  rectangle, so padding moves text;
- page sizes.

`UIPadding` defines the coordinate space for every child: `Size` and `Position`
scale components resolve against `content.size`, and a manually positioned
child's top-left is `content.origin + Position(content.size) - AnchorPoint *
AbsoluteSize`. A child at `Position = 0` therefore starts at the padding origin;
a child with `Size = (1, 0, 1, 0)` is exactly the content rectangle; and a child
at `Position = (1, 1)` with `AnchorPoint = (1, 1)` ends at the content
rectangle's bottom-right. Padding therefore insets all four sides instead of
letting an anchored child overflow the parent's right and bottom edges by the
left and top padding. Offset components are unaffected: they are measured from
the content origin, not multiplied or shifted by the padding.

An `ImageLabel`'s image still fills its own rectangle. A `ScrollingFrame` canvas
translation composes with the padding (`contentOrigin = F.origin -
CanvasPosition + padding`), and child scales resolve against the window content
size (the window excludes a scrollbar gutter when `ScrollBarInset` reserves
one). An object with more than one `UIPadding` child uses the first in child
order *(Decision)*; the engine does not document a merge rule.

### 6.2 Common rules for sibling layouts

A `UIGridStyleLayout` (or `UIListLayout`) applies to its **direct `GuiObject`
siblings**, not to its own children. A layout component itself (`UIListLayout`,
`UIGridLayout`, `UITableLayout`, `UIPageLayout`, `UIPadding`, `UIScale`,
`UICorner`, `UIStroke`, `UIGradient`, any `UIConstraint`, `UIFlexItem`) is
never an item.

- Only visible `GuiObject` siblings participate.
- Items are sorted by `SortOrder`:
  - `LayoutOrder`: ascending integer `LayoutOrder`; ties by child insertion
    order (earlier first).
  - `Name`: alphanumeric ascending on `Name`; ties by insertion order.
  - `Custom`: deprecated; uses the function installed by
    `SetCustomSortFunction`, otherwise falls back to `Name`.
    **Decision:** Name comparison is case-insensitive and splits digit runs so
    that `Item2` sorts before `Item10`; the original's exact collation is not
    public.
- A layout sets the item's slot top-left in the parent's content rectangle.
  The item's `Position` and `AnchorPoint` are ignored for the slot; its `Size`
  is used as resolved against the parent's `AbsoluteSize`, except where the
  layout assigns a size.
- A layout does not zero the item's `Rotation`; a rotated item rotates about
  its own centre within its slot.
- Layout arithmetic uses the parent's content rectangle for origins and
  alignment, but `UDim` scale components in padding/cell properties resolve
  against the parent's `AbsoluteSize` as usual.
- `AbsoluteContentSize` reports the bounding size of the laid-out items plus
  the internal gaps, excluding the parent's `UIPadding`. It is current when
  read.

### 6.3 `UIListLayout`

`FillDirection.Vertical` stacks items from top to bottom; `Horizontal` from
left to right. Let `C` be the parent's content rectangle, `n` the number of
items, and `p` the resolved `Padding`:

```text
p = Padding.Scale * (vertical ? C.height : C.width) + Padding.Offset
```

The main-axis positions start at

```text
start = 0                                    for Top/Left
        (C.main - totalMain) / 2             for Center
        C.main - totalMain                   for Bottom/Right
```

where `totalMain = sum(itemMain) + p * (n - 1)`. Item `i`'s main coordinate is
`start + sum_{j<i}(itemMain[j] + p)`. The cross-axis coordinate is `0`,
`(C.cross - itemCross)/2`, or `C.cross - itemCross` for Left/Top, Center or
Right/Bottom. For a vertical list, `HorizontalAlignment` controls the cross
coordinate and `VerticalAlignment` controls the block start. For a horizontal
list this is swapped.

The item's size is its resolved `Size` (after constraints and its own
`UIScale`), and the slot top-left is `C.origin + (x, y)`. There is no implicit
clipping: items may overflow the parent; `ClipsDescendants` controls visibility.

`AbsoluteContentSize` is `(maxCross, totalMain)` for a vertical list and
`(totalMain, maxCross)` for a horizontal list, where `maxCross` is the largest
item cross size (zero when `n = 0`).

`Wraps = true` inserts line breaks: an item whose main size plus the padding
would exceed `C.main` starts a new line (unless it is the first item on the
line). Lines advance along the cross axis with `p` between them; a line's cross
extent is the largest item cross extent in that line. The block of lines is
aligned by the main/cross alignment; `ItemLineAlignment` aligns items within
each line. Flex layouts use the same line model (section 6.4). The exact
original wrap/gap algorithm for cross-axis lines is an open question.

### 6.4 Flex and `UIFlexItem`

A `UIListLayout` is flex-enabled when any of `HorizontalFlex`/`VerticalFlex` is
not `None`, `Wraps` is `true`, `ItemLineAlignment` is not `Automatic`, or any
item has a `UIFlexItem` child. The flex axis is the layout's fill direction; the
cross axis is the other axis.

For each flex line:

1. Each item has a **basis** size on the main axis: its resolved `Size.axis`,
   or, if `AutomaticSize` is enabled on that axis, the item's content extent
   (section 6.8). Cross size is resolved normally.
2. Let `available = lineMain - p * (n - 1)` and
   `free = available - sum(basis)`.
3. Item grow/shrink factors (item-level `UIFlexItem` overrides the
   layout-level default):
   - no `UIFlexItem`: `0:0` unless the layout-level flex alignment is `Fill`
     (handled in step 5);
   - `UIFlexItem.FlexMode.Grow` = `1:0`; `Shrink` = `0:1`; `Fill` = `1:1`;
     `Custom` = `(GrowRatio, ShrinkRatio)`; `None` = `0:0`.
4. Distribute the free space using those factors. If `free > 0`, items with a
   positive grow factor grow in proportion to it:
   `itemMain = basis + free * grow_i / sum(grow)`.
   If `free < 0`, items with a positive shrink factor shrink in proportion to
   `shrink_i * basis_i`, never below zero:
   `itemMain = max(0, basis - overflow * shrink_i * basis_i / sum(shrink_j * basis_j))`.
5. The layout-level `UIFlexAlignment` value controls the whole line; the
   `Space*` modes ignore item grow/shrink factors and keep the basis sizes:
   - `Fill`: every item's main size becomes `available / n`, overriding the
     defined sizes and any item factors.
   - `SpaceAround`: sizes are kept; the free space is `free / n`, half before
     the first item, half after the last, and `free / n` between adjacent
     items.
   - `SpaceBetween`: sizes are kept; `free / (n - 1)` between adjacent items,
     nothing at the ends (`n = 1` gives no extra space).
   - `SpaceEvenly`: sizes are kept; `free / (n + 1)` before, between and after
     items.
   - `None`: sizes are kept; the item factors from step 4 apply.
6. Cross-axis alignment is `Start`, `Center`, `End` or `Stretch` within the
   line's cross extent. `Automatic` uses the layout's cross alignment, except
   that a flex alignment of `Fill` in the cross direction behaves as `Stretch`.
   `UIFlexItem.ItemLineAlignment` overrides the layout's
   `ItemLineAlignment` for that item. When a cross `Fill` applies, the line's
   cross extent is the content cross extent and every item fills it; otherwise
   the line extent is the largest item cross extent.
7. Lines are stacked with `p` between them and the whole block is aligned in
   the content rectangle by the layout's main/cross alignment.

**Decision:** this is a CSS-flex-like model. The original's flex basis,
rounding and shrink weights are not public; tests use factors of `1`, exact
divisors and no fractional pixels.

Flex and `AutomaticSize` compose by intrinsic sizing: while a parent measures
an automatic axis, each flex line uses its items' basis sizes and their
internal gaps. Free-space growth/shrink and the `UIFlexAlignment` modes apply
only in the real layout pass against the resolved content rectangle. Without
this split, a `UIFlexItem.FlexMode.Fill` item measured against the tentative
zero size would shrink to zero and collapse its parent's automatic width (the
Cloud Play snackbar's icon + title row is the observed case).

### 6.5 `UIGridLayout`

Let `C` be the content rectangle. Resolve `CellSize` and `CellPadding` against
the parent's `AbsoluteSize`:

```text
cellW, cellH = resolve(CellSize)
padX, padY   = resolve(CellPadding)
```

The maximum number of cells along the fill axis is

```text
horizontal: maxCols = floor((C.width  + padX) / (cellW + padX))
vertical:   maxRows = floor((C.height + padY) / (cellH + padY))
```

with a minimum of `1` when the denominator is positive; a zero or negative
denominator gives `1`. If `FillDirectionMaxCells > 0`, it caps the count. The
other axis's count follows from the item count:

```text
horizontal: cols = min(n, maxCols); rows = ceil(n / cols)
vertical:   rows = min(n, maxRows); cols = ceil(n / rows)
```

The grid block is `blockW = cols * cellW + (cols - 1) * padX` by
`blockH = rows * cellH + (rows - 1) * padY`, aligned in `C` with
`HorizontalAlignment`/`VerticalAlignment` (Left/Top = 0, Center = half the
slack, Right/Bottom = all the slack).

Cell index `i` (zero-based, in sorted item order) maps to a column and row:

- Horizontal fill: `col = i % cols`, `row = i / cols` (integer division).
- Vertical fill: `row = i % rows`, `col = i / rows`.

`StartCorner` mirrors the block's coordinates: `TopRight` mirrors X,
`BottomLeft` mirrors Y, `BottomRight` mirrors both. For example, with
`TopLeft`, cell `(col, row)` has top-left
`blockOrigin + (col*(cellW+padX), row*(cellH+padY))`; with `TopRight`, the X
term becomes `blockW - (col+1)*cellW - col*padX`.

The layout assigns each item a `cellW x cellH` rect. `UISizeConstraint` and
`UIAspectRatioConstraint` on an item override that size (section 6.10); the
constrained item is anchored at the cell's top-left. The documented
multi-cell span when `MinSize` exceeds `CellSize` is **not** modelled as a
reflow: the item simply grows beyond its cell. This is an open question.

`AbsoluteCellSize` is `(cellW, cellH)` and is not affected by per-item `UIScale`
or constraints. `AbsoluteCellCount` is `(cols, rows)` for horizontal fill and
the same pair of counts for vertical fill. `AbsoluteContentSize` is
`(blockW, blockH)`.

### 6.6 `UITableLayout`

`MajorAxis.RowMajor` (default) treats each direct sibling as a **row**; each
row's direct `GuiObject` children are its cells. `MajorAxis.ColumnMajor`
treats each sibling as a **column** and its children as cells stacked
vertically. `FillDirection` must agree with the major axis for table layout:
`Vertical` with `RowMajor` (cells flow horizontally) and `Horizontal` with
`ColumnMajor` (cells flow vertically). If they disagree, `MajorAxis` wins
*(Decision)*.

For a row-major table:

1. Collect the visible cells of each row in sorted order (`SortOrder` applies
   to rows and, independently, to cells within a row). The column count is the
   largest cell count of any row. Missing cells are empty.
2. Each cell's desired width and height are its `Size` resolved against the
   table's `AbsoluteSize`, with negative values clamped to zero, then clamped
   by its `UISizeConstraint`.
3. Column width `j` is the maximum desired width among cells in column `j`;
   row height `i` is the maximum desired height among cells in row `i`.
4. If `FillEmptySpaceColumns` is true, every column width becomes
   `max(0, (C.width - padX*(cols-1)) / cols)`. If `FillEmptySpaceRows` is true,
   every row height becomes `max(0, (C.height - padY*(rows-1)) / rows)`.
5. Block size is `sum(colWidths) + padX*(cols-1)` by
   `sum(rowHeights) + padY*(rows-1)`, aligned in `C` with the layout's
   horizontal/vertical alignment.
6. Row `i`'s top-left is the block origin plus the accumulated row heights and
   gaps; cell `(i,j)`'s top-left is the row top-left plus the accumulated column
   widths and gaps. Every cell in a column gets that column's width; every cell
   in a row gets that row's height. A cell whose `UISizeConstraint.MaxSize`
   makes it smaller than its cell is anchored at the cell's top-left (per the
   reference documentation).
7. `AbsoluteContentSize` is the block size.

Column-major swaps rows and columns throughout. A sibling with no cells is a
row (or column) of height (or width) zero. A `UIPadding` on the table parent
insets `C`; the table padding and cell sizes still resolve against the parent's
`AbsoluteSize`.

**Decision:** steps 3-5 are the canonical algorithm. The reference prose
describes "sibling sizes determine cells" without pinning how unequal rows
share a column; tests use the algorithm above.

### 6.7 `UIPageLayout` basics

`UIPageLayout` treats its visible sorted siblings as pages and positions them
as full-size pages in one line along `FillDirection`. Let `C` be the parent's
content rectangle, `n` the number of pages, `i` the page index, `current` the
index of `CurrentPage`, and `p` the resolved `Padding`.

- Every page's size is `C.size` (the page layout overrides the page's `Size`).
- For `FillDirection.Horizontal`, page `i`'s top-left is
  `(C.x + (i - current) * (C.width + p), C.y)`.
- For `FillDirection.Vertical`, it is
  `(C.x, C.y + (i - current) * (C.height + p))`.
- Only the current page occupies the content rectangle. Adjacent pages sit
  immediately outside it, one page plus padding away. The layout itself does
  not clip; the parent's `ClipsDescendants` (or the layer canvas) must do so
  for a paged appearance. **Decision:** this matches the visible behaviour of
  placing a `UIPageLayout` in a clipping container and is the canonical
  contract.
- `CurrentPage` defaults to the first visible sibling in layout order. If no
  page has been navigated to, changing the sibling set keeps or resets to the
  first page, as the reference describes.
- `Next`, `Previous`, `JumpTo(page)` and `JumpToIndex(index)` change the
  current page. Out-of-range indices wrap modulo `n`; `Circular = false` stops
  at the ends for `Next`/`Previous`, while `Circular = true` wraps and uses the
  shortest path around the boundary.
- The methods write `CurrentPage` itself; a script cannot assign the
  read-only property. `JumpTo(page)` raises an argument error when `page` is
  not a page of that layout. `JumpToIndex` wraps any integer modulo `n`.
  `SetCustomSortFunction(function)` installs the comparator that
  `SortOrder.Custom` uses to order pages for navigation; `nil` removes it.
  `ApplyLayout()` runs a layout pass immediately and writes the computed
  `AbsolutePosition`/`AbsoluteSize`/`AbsoluteRotation` values back to the tree,
  so a script can read them in the same call.
- `Animated = true` is specified to interpolate the page offset over
  `TweenTime` seconds (clamped to at least `0.01`) using
  `EasingStyle`/`EasingDirection`; `Animated = false` jumps instantly. The
  current engine has no page-transition animation state, so both values apply
  the static end positions immediately (open question 31). `EasingStyle.Bezier`
  and `Spring` are rejected by the property write path.
- `GamepadInputEnabled`, `ScrollWheelInputEnabled` and `TouchInputEnabled`
  control the input hooks that call `Next`/`Previous`; event delivery and sink
  decisions belong to `docs/spec/input.md`.
- `PageLeave(page)` and `PageEnter(page)` fire, in that order, when a
  navigation changes the current page, followed by `Stopped(currentPage)`.
  Arguments are the page instances. A request that leaves the current page
  unchanged (for example `Next` at the last page with `Circular = false`)
  starts no transition and fires no event. The input-facing page selection
  algorithm is out of scope.

### 6.8 `AutomaticSize`

`GuiObject.AutomaticSize` is `None`, `X`, `Y` or `XY`. Enabled axes treat the
resolved `Size` as a **minimum**; the object grows to the content extent but
never shrinks below `Size`:

```text
axisSize = max(resolvedSize, contentExtent)
```

The content extent is computed in the object's own coordinate space:

- Every visible child's rendered rectangle contributes its right/bottom extent
  relative to the object's top-left; negative offsets contribute zero (the
  extent starts at the object's top-left). Invisible children contribute
  nothing. The rectangle is measured in the content rectangle's coordinates
  (section 6.1): child scales resolve against the content size, so the extent
  starts at the content origin and the padding is added once below.
- A `UIListLayout`/`UIGridLayout`/`UITableLayout` child contributes its
  `AbsoluteContentSize` instead of its individual items.
- A text object contributes its `TextBounds` (section 7.2), using the content
  width after `UIPadding`.
- An `ImageLabel` contributes its source image/sub-rect size when its
  `AutomaticSize` is enabled *(Decision)*.
- `UIPadding` is added around the content extent: `content + left + right` and
  `content + top + bottom`.
- `ScrollingFrame` uses `AutomaticCanvasSize` instead, which grows
  `AbsoluteCanvasSize`, not `Size` (section 10).

Constraints are applied after `AutomaticSize`: `UISizeConstraint` can cap the
result and `UIAspectRatioConstraint` can adjust it. `Size` is never modified by
`AutomaticSize`.

**Decision:** rustblox resolves layouts in a top-down pass and applies the
parent's automatic size after its children have been measured; a cyclic
dependency (child size depends on a parent that depends on the child) is
undefined. Tests avoid cycles.

### 6.9 `UIScale`

`UIScale.Scale` multiplies its parent's `AbsoluteSize` and all of the parent's
rendered content, including `UICorner` radii, `UIStroke` thickness, text glyph
size, image size and descendant positions that use the parent's absolute size.
A `UIScale` does not change its parent's `Position` value; it changes the
anchor offset because `AnchorPoint` is relative to `AbsoluteSize`.

```text
scale = product of every UIScale child's Scale (default 1)
AbsoluteSize = resolvedLayoutSize * scale
```

A value of `0` makes the object invisible. Multiple `UIScale` children
multiply *(Decision)*; the reference documents a single scale per parent. A
`UIScale` on a child composes with ancestor scales: the child's size resolves
against the already-scaled parent, then the child's own scale multiplies again.

### 6.10 Constraints

#### 6.10.1 `UISizeConstraint`

`MinSize` and `MaxSize` are pixel sizes. After layout and automatic sizing:

```text
size.X = clamp(size.X, MinSize.X, MaxSize.X)
size.Y = clamp(size.Y, MinSize.Y, MaxSize.Y)
```

`MaxSize` defaults to `(inf, inf)`. If a component of `MinSize` is greater than
`MaxSize`, the minimum wins (the maximum is raised) *(Decision)*. A constraint
on an item under a layout overrides the size the layout would assign. A
`UISizeConstraint` does not move the slot; the constrained item stays anchored
at its slot's top-left.

#### 6.10.2 `UIAspectRatioConstraint`

`AspectRatio = r > 0` is width divided by height. The constraint replaces the
object's size with the largest `r : 1` rectangle that fits in an allowed box:

- `FitWithinMaxSize`: the box is the object's own post-layout/automatic size
  (before the aspect constraint), after `UISizeConstraint`.
- `ScaleWithParentSize`: the box is the parent's content rectangle (after
  `UIPadding`). The object may grow or shrink to the fit.

```text
if box.width / box.height > r:
    result = (box.height * r, box.height)
else:
    result = (box.width, box.width / r)
```

`DominantAxis` selects which axis is kept when the derived other axis would
exceed the allowed box. In a fully bounded box both choices converge to the fit
above, so the result is independent of `DominantAxis`; the property matters
only when one bound is unbounded (`inf`). **Decision:** this is the canonical
interpretation of "maximum size possible within its own `AbsoluteSize`" and
"maximum size will be the size of the parent". The exact original dominant-axis
tie-breaking is not public.

A constraint overrides a layout-assigned size. If both an aspect constraint and
a size constraint are present, the size constraint clamps first and the aspect
constraint fits inside the clamped box *(Decision; the original's conflicting
constraint order is not documented)*. If several aspect constraints exist, the
first in child order is used.

#### 6.10.3 `UITextSizeConstraint`

`MinTextSize` and `MaxTextSize` are integer font sizes. The effective text size
is clamped into this range. With `TextScaled`, the search range is the
constraint range (section 7.3). Defaults are `1` and `100` *(C1)*. If the
minimum is greater than the maximum, the maximum is used for both *(Decision)*.
The constraint applies only to text-bearing classes (`TextLabel`,
`TextButton`, `TextBox`).

### 6.11 Layout node tree query

`LayerCollector:GetLayoutNodeTree()` returns the resolved layout of the layer
as a dictionary tree. Roblox does not document this deprecated member's keys;
the canonical shape is recorded here and in open question 30.

```text
{
  Instance = <the layer collector, or the GuiObject>,
  AbsolutePosition = Vector2,   -- relative to the layer canvas origin
  AbsoluteSize = Vector2,
  AbsoluteRotation = number,    -- degrees
  Visible = boolean,
  AbsoluteContentSize = Vector2, -- the attached layout's block, or 0
  Children = { <node>, ... },   -- instance insertion order
}
```

The root is the layer collector at its canvas rectangle. Its children are the
layer's `GuiObject` roots in instance order; each child follows its own
instance children, resolved with the same geometry the renderer uses, hidden
subtrees included. A collector the client does not map as a layer returns an
empty table.

## 7. Text

`TextLabel` renders text without interaction; `TextButton` adds button
semantics but uses the same text layout; `TextBox` uses the same text layout
plus a caret and editing state. The text pipeline below applies to all three
unless a subsection says otherwise.

### 7.1 Properties

| Property | Type | Meaning |
|:---------|:-----|:--------|
| `Text` | string | Source string. `\n` is an explicit line break. |
| `RichText` | boolean | Parse rich-text tags (section 7.6). |
| `FontFace` | `Font` | Font family, weight and style. |
| `Font` | enum | Deprecated view of `FontFace`. Setting it writes the matching family, weight and italic style; reading it reports the `Enum.Font` item for the current face, or `Unknown`. |
| `TextSize` | float | Line height in offsets; ignored when `TextScaled` is true. Default `8`. |
| `FontSize` | enum | Deprecated view of `TextSize`. Setting `Size18` writes `TextSize = 18`; reading reports the largest declared item not greater than `TextSize` (`Size8` below the range, `Size96` above it). |
| `LineHeight` | float | Line spacing multiplier, clamped to `1.0..3.0`; default `1`. |
| `TextScaled` | boolean | Fit text to the content box by choosing the largest font size (section 7.3). Forces wrapping. |
| `TextWrapped` | boolean | Wrap at the content width (section 7.4). |
| `TextTruncate` | enum | `None`, `AtEnd` or `SplitWord` (section 7.4). |
| `TextXAlignment` | enum | `Left`, `Center` or `Right` within the content box. Default `Center`. |
| `TextYAlignment` | enum | `Top`, `Center` or `Bottom` within the content box. Default `Center`. |
| `TextColor3` | `Color3` | Base glyph colour. |
| `TextTransparency` | float | `0` opaque, `1` invisible; applies to fill only. |
| `TextStrokeColor3` | `Color3` | Outline colour. |
| `TextStrokeTransparency` | float | Outline transparency; `1` (default) hides the outline. |
| `TextDirection` | enum | Base direction `Auto`/`LeftToRight`/`RightToLeft`; affects alignment and line direction. Full bidi shaping is out of scope. |
| `MaxVisibleGraphemes` | int | Render at most this many grapheme clusters; `-1` renders all. Layout is computed as if all are visible. |
| `TextBounds` | `Vector2` | Read-only measured text extent (section 7.2). |
| `TextFits` | boolean | Read-only fit flag (section 7.2). |
| `ContentText` | string | Read-only text with rich-text tags and comments removed and escapes decoded when `RichText` is true; otherwise it equals `Text`. |
| `OpenTypeFeatures` | string | Comma-separated feature tags; unsupported or malformed entries are reported through `OpenTypeFeaturesError` and otherwise ignored. |

`TextButton` and `TextBox` expose the same text properties plus their class
specific properties. `AutoButtonColor`, button states and activation are input
concerns.

### 7.2 Text layout structure

Text is shaped into **lines** of **grapheme clusters**. The font provides the
advance width of each cluster and the em size; the exact advances, kerning,
ligatures and fallback glyphs are font-metric dependent and are not pinned by
this spec. A provider may shape a whole run, in which case OpenType GSUB
ligature substitution can replace several clusters with one glyph; the run
advance then comes from the shaped glyph sequence instead of the cluster sum
(`docs/spec/client-content.md` section 6.6).

For a text object with content rectangle `C` (its `AbsoluteSize` inset by
`UIPadding`) and effective font size `S`:

- The line height is `L = S * clamp(LineHeight, 1, 3)`. `S` is a line
  height, not an em-square size: the font is scaled so its ascent-to-descent
  height equals `S`. Glyph advances and rasterisation therefore use the same
  `S / (ascent - descent)` font-unit scale (BuilderSans' line height is 1.26
  em, so its em square at `TextSize = 64` is about 50.8 px).
- Explicit newlines split lines. `RichText` `<br/>` is equivalent to a
  newline; rich-text comments produce no glyphs.
- Without wrapping, each explicit line is kept; its width is the extent of its
  shaped runs: the sum of the run advances, where a run is a maximal span of
  clusters with one style. Without run shaping the run advance is the sum of
  its cluster advances.
- `TextBounds = (max line width, lineCount * L)` for unwrapped text. The width
  is the shaped extent, so a ligature measured and drawn as one glyph reports
  the glyph's advance rather than the component letters' nominal sum.
- With wrapping, lines are filled greedily to `C.width` (section 7.4); the
  number of rendered lines is limited by `C.height`; lines that would exceed
  it are not rendered.
- `TextBounds` is the glyph layout extent; it is not moved by `TextXAlignment`
  or `TextYAlignment` and does not include `UIPadding`.
- `TextBounds` is computed **when read** from the label's current text and
  width constraint, not from the previous frame's stored value. A widget may
  create a label, assign `Text`/`TextWrapped`/`RichText` and read `TextBounds`
  in the same execution. The measurement uses the whole text block: a wrapped
  label wraps at its resolved content width (including a wrapped zero-width
  label's `UISizeConstraint.MaxSize.X`), and the current box height never drops
  lines from the measured extent. Without wrapping, the full shaped line
  extent is reported even when the label is narrower. Disabled layers do not
  suppress `TextBounds`.
- `TextFits` is `true` only when the text is rendered without clipping,
  ellipsis truncation, or down-scaling below the requested `TextSize`. A
  `TextScaled` label whose chosen size is smaller than `TextSize` reports
  `false`; a label whose text exactly fits reports `true`.

### 7.3 `TextScaled`

When `TextScaled = true`:

1. `TextWrapped` is treated as `true`.
2. `TextSize` is ignored. The effective font size is the largest **integer**
   `S` in `[MinTextSize, MaxTextSize]` such that the wrapped text fits both
   `C.width` and `C.height`. Without a `UITextSizeConstraint`, the range is
   `[1, 100]`; the documented maximum font size for `TextScaled` is `100`.
3. If no size in the range fits, the minimum is used and the remaining
   overflow is clipped/truncated.
4. `TextBounds` and `TextFits` reflect the chosen size and the rendered text.

The search is integer-valued because the observed font sizes behave as integer
pixel heights and the canonical contract needs deterministic results. The
original may use fractional sizes; tests leave a margin around the chosen size
or assert the structural invariants (fits, within range) instead of a
particular integer.

`TextScaled` and `AutomaticSize` are allowed together but are discouraged; the
available space used by scaling is the automatic-size result. Tests avoid the
combination.

### 7.4 `TextWrapped` and truncation

`TextWrapped = true` fills lines up to `C.width`:

- Prefer breaking at a whitespace boundary; the whitespace is trimmed at the
  line break.
- A single word longer than `C.width` is broken at grapheme boundaries.
- A line whose `L` would take the running height past `C.height` is not
  rendered at all (including its trailing newline); text before it is kept.
- `TextBounds.X <= C.width` and `TextBounds.Y <= C.height` for retained
  wrapped lines *(Decision: the retained-lines bound; the original describes
  the same "never exceed" rule but its exact handling of a dropped final line
  is not public)*.

A label never clips text to its own rectangle. An unwrapped label whose text is
wider or taller than its `AbsoluteSize` renders the overflow outside the
rectangle; only an ancestor with `ClipsDescendants = true`, a `ScrollingFrame`
window or the layer canvas clips it. Core UI name labels rely on this: they are
created at `0 x 0` and sized to a width with zero height while their text still
renders. `TextFits` reflects the overflow even though the glyphs are drawn
*(Decision; the reference documentation only says text "fits" in
`AbsoluteSize` and community reports show glyphs outside the rectangle)*.

`TextTruncate` applies after line filling:

- `None`: text that overflows the content rectangle is left untruncated and
  drawn outside it where the ancestor clips allow; `TextFits` is `false`.
- `AtEnd`: each line that overflows is cut at the last fitting word boundary
  where possible and `"..."` is appended; if the ellipsis itself does not fit,
  the line is empty.
- `SplitWord`: the cut may fall inside a word; `"..."` is appended.
- Truncation changes `TextBounds` to the displayed extent and always sets
  `TextFits = false` for the truncated line.
- With wrapping, truncation applies to the last rendered line.

`MaxVisibleGraphemes` limits rendering only; it does not change line breaks,
`TextBounds`, `TextFits` or alignment.

### 7.5 Alignment

Given `TextBounds = (W, H)` and content rectangle `C`:

```text
Left:   x = 0
Center: x = (C.width - W) / 2
Right:  x = C.width - W

Top:    y = 0
Center: y = (C.height - H) / 2
Bottom: y = C.height - H
```

For multi-line text, X alignment applies to each line individually; the block
of lines is aligned vertically as a whole. These offsets are relative to the
content origin (after `UIPadding`). `TextXAlignment`/`TextYAlignment` do not
change `TextBounds` or `TextFits`.

`TextDirection` sets the base direction for alignment and line order; `Auto`
uses the first strong character. Full bidirectional reordering is a renderer
concern and is not specified beyond this paragraph.

### 7.6 Rich text

When `RichText = true`, recognized markup tags are parsed from `Text`.
Recognized tag names and attribute names are ASCII case-insensitive. Tags must
nest and close in reverse order. The supported set is:

| Tag | Attributes | Effect |
|:----|:-----------|:-------|
| `<b>...</b>` | none | Bold face. |
| `<i>...</i>` | none | Italic face. |
| `<u>...</u>` | none | Underline. |
| `<s>...</s>` | none | Strikethrough. |
| `<uppercase>...</uppercase>`, `<uc>...</uc>` | none | Render clusters in uppercase. |
| `<smallcaps>...</smallcaps>`, `<sc>...</sc>` | none | Render lowercase letters as small capitals. |
| `<font ...>...</font>` | `color`, `size`, `face`, `family`, `weight`, `transparency` | Per-run colour, font size, face/family, weight (`Thin`..`Heavy` or `100`..`900` in steps of 100) and transparency. |
| `<stroke ...>...</stroke>` | `color`, `thickness`/`th`, `transparency`/`tr`, `joins`, `sizing` | Per-run text outline; `joins` is `round`/`bevel`/`miter`; `sizing` is `fixed`/`scaled`. |
| `<mark ...>...</mark>` | `color`, `transparency` | Background highlight behind the run. |
| `<br/>` (also `<br>`) | none | Line break. |
| `<!-- ... -->` | — | Comment; produces no glyphs. |

Attribute values may be quoted with single or double quotes. Colours accept
`#RRGGBB` and `rgb(r,g,b)` forms; numeric sizes are pixels; `font size` values
are clamped to the effective text-size range. A nested run inherits the
attributes of its enclosing run and overrides only the attributes it names.

Parsing rules:

- `&lt;`, `&gt;`, `&amp;`, `&quot;` and `&apos;` decode to `<`, `>`, `&`, `"`
  and `'`. Decoding happens after tag parsing and applies even inside styled
  runs.
- Unknown tags, unclosed open tags with no matching close, and mismatched close
  tags are rendered literally as text. **Decision:** this keeps malformed input
  visible and deterministic; the original's exact recovery is not documented.
- A recognized open tag with no close at the end of the string styles the
  remaining text to the end.
- Tag boundaries never split a grapheme cluster; a run that starts inside a
  cluster takes effect at the cluster boundary.
- `ContentText` is the concatenation of rendered cluster text with tags and
  comments removed and escapes decoded. It does not include markup and does not
  reflect `MaxVisibleGraphemes`.

`TextBounds` for rich text is the union of the styled runs' advances; a run's
font face/size/weight changes its advance and line height as if the whole text
used that run's style. The font-metric dependency is the same as plain text.
A ligature cannot span a style boundary: a run break splits its component
clusters and each side shapes independently.

### 7.7 `TextBox`

`TextBox` uses the text pipeline above and adds editing state:

- `Text` is the editable string. `PlaceholderText` is rendered instead when
  `Text` is empty; **Decision:** it is hidden while the box has focus.
- `ClearTextOnFocus = true` (default) clears `Text` when the box gains focus.
- `MultiLine = false` (default): Enter submits and releases focus
  (`FocusLost(enterPressed = true, inputObject)`); line breaks are not
  inserted. `MultiLine = true`: Enter inserts `\n`; Escape or focus loss
  releases without submitting.
- `TextEditable = true` (default) allows keyboard input. `false` keeps the
  rendered text but rejects edits.
- `CursorPosition` and `SelectionStart` are **byte** offsets into the UTF-8
  `Text`. `1` is before the first byte; `-1` means the box is not being edited.
  A selection spans from `min` to `max` of the two byte offsets, clamped to the
  string's byte length; selection and caret rendering are editor presentation.
- `InputSink`, focus and keyboard consumption are owned by
  `docs/spec/input.md`. While focused, the box consumes text input; `TextBounds`
  is unaffected by the caret.
- `ShowNativeInput`/on-screen keyboard presentation is out of scope.

## 8. Images

### 8.1 `ImageLabel` source and properties

`ImageLabel` draws an image inside its rectangle, behind its children.

| Property | Meaning |
|:---------|:--------|
| `Image` / `ImageContent` | Asset reference. If it fails to load, nothing is drawn; geometry still exists. |
| `ImageColor3` | Multiplies the sampled RGBA colour; white leaves the image unchanged. Default white. |
| `ImageTransparency` | `0` opaque, `1` invisible. |
| `ImageRectOffset` | Pixel offset into the source image. |
| `ImageRectSize` | Pixel size of the displayed source sub-rectangle. If either component is zero, the whole image is used. |
| `ScaleType` | `Stretch`, `Slice`, `Tile`, `Fit` or `Crop` (default `Stretch`). |
| `SliceCenter` | `Rect` relative to the source sub-rectangle; the nine-slice centre region. |
| `SliceScale` | Multiplier on the slice edge sizes; default `1`. |
| `TileSize` | `UDim2` tile size, active only for `ScaleType.Tile`; default `UDim2.fromScale(1, 1)`. |
| `ResampleMode` | `Default` (smooth) or `Pixelated` (nearest-neighbour); default `Default`. |

The source rectangle is

```text
source = (ImageRectOffset, ImageRectSize)   if both ImageRectSize components > 0
         (0, 0, imageWidth, imageHeight)    otherwise
```

`ImageRectOffset`/`ImageRectSize` are in source-image pixels and are applied
before `ScaleType`.

### 8.2 `ScaleType`

Let the element rectangle be `E = (0, 0, W, H)` and the source sub-rectangle be
`s = (sw, sh)`.

- `Stretch`: map the source rectangle onto `E`, scaling X and Y independently.
- `Fit`: uniform scale `f = min(W/sw, H/sh)`; the rendered image is
  `(sw*f, sh*f)` centred in `E`. Empty margins show the background.
- `Crop`: uniform scale `f = max(W/sw, H/sh)`; the rendered image is
  `(sw*f, sh*f)` centred in `E` and clipped to `E`.
- `Tile`: each tile is `TileSize` resolved against the element's
  `AbsoluteSize` (scale components relative to `W`/`H`, offsets in pixels).
  Tiles start at the element's top-left and repeat right and down; the image is
  scaled to the tile size. Tiles that cross the right/bottom edge are clipped
  (a partial tile is visible). A zero tile width or height draws nothing.
- `Slice`: nine-slice (section 8.3).

The rendered image is multiplied by `ImageColor3` and blended at
`ImageTransparency`. The background rectangle and border are separate
`GuiObject` fills.

`ResampleMode` selects the texture filter. `Default` uses linear
magnification and minification; `Pixelated` uses nearest-neighbour on both so
pixel art stays sharp. It does not change the source rectangle, placement
geometry or colour. Two images that are otherwise identical but differ in
`ResampleMode` cannot share one texture-sampling batch.

### 8.3 Nine-slice (`ScaleType.Slice`)

`SliceCenter = Rect(Min, Max)` is relative to the source sub-rectangle. A
`SliceCenter` of `Rect(8, 8, 9, 9)` on a 17x17 `ImageRectSize` therefore selects
the 1 px centre from texture pixel
`(ImageRectOffset.X + 8, ImageRectOffset.Y + 8)` to
`(ImageRectOffset.X + 9, ImageRectOffset.Y + 9)`.
Clamp its corners to the source rectangle after translating them into texture
space. The source is divided into three columns and three rows:

```text
left   = Min.X
centreX = Max.X - Min.X
right  = sw - Max.X
top    = Min.Y
centreY = Max.Y - Min.Y
bottom = sh - Max.Y
```

With `SliceScale = s`, the destination band sizes are `left*s`, `centreX*s`,
`right*s` horizontally and `top*s`, `centreY*s`, `bottom*s` vertically. Corners
use their own band sizes (no stretch); top/bottom edges stretch horizontally;
left/right edges stretch vertically; the centre stretches both ways. If
`left*s + right*s > W`, the two edge bands are scaled down proportionally to
fit `W` and the centre width is zero; the same rule applies vertically. If the
bands are smaller than the element, the centre expands to fill the remainder.
Corners, edges and centre sample the corresponding source sub-rectangles.

`SliceCenter` is ignored unless `ScaleType = Slice`. `SliceScale` also scales
the corner sizes; it does not change the source rectangle.

## 9. Appearance modifiers

### 9.1 `UICorner`

`UICorner` rounds its parent's corners. Each corner radius is a `UDim`:

```text
r = clamp(scale * min(parent.W, parent.H) + offset, 0, min(parent.W, parent.H) / 2)
```

The X and Y radii of a corner are equal (circular corners); scale is relative to
the shorter side; a radius at or above half the shorter side produces a pill
shape. Individual corner `TopLeftRadius`/`TopRightRadius`/
`BottomRightRadius`/`BottomLeftRadius` override each corner; writing
`CornerRadius` sets all four and reading it returns the top-left radius.
`UICorner` clips the parent's own background, border, stroke, image/text fill
and pointer hit area to the rounded shape, but not its descendants. It is
ignored by `ScrollingFrame`. Radii scale with `UIScale` like the rest of the
parent's appearance.

### 9.2 `UIStroke`

`UIStroke` draws an outline without changing layout. `Enabled = false` draws
nothing; the rest of the properties select the outline:

- `Thickness` is in pixels when `StrokeSizingMode = FixedSize` (default). With
  `ScaledSize` it is relative to the parent's shorter side for a border, and to
  the font size for text.
- `Color`, `Transparency`, `LineJoinMode` (`Round`/`Bevel`/`Miter`) and an
  optional child `UIGradient` control the stroke paint.
- `ApplyStrokeMode = Contextual` (default) applies the stroke to text glyphs
  on a text object and to the border on other objects. `Border` always applies
  it to the object's border. Two strokes can be used, one per mode.
- `BorderStrokePosition` selects where the stroke sits relative to the parent's
  border:
  - `Outer`: the band is outside the border, from the edge outward by
    `Thickness`; the silhouette grows by `Thickness` on each side.
  - `Inner`: the band is inside the border, from the edge inward; the
    silhouette does not grow.
  - `Center`: half in, half out; the silhouette grows by `Thickness / 2`.
  - `BorderOffset` shifts the path by a `UDim` relative to the parent's shorter
    side (scale) or pixels (offset).
- `UIStroke.ZIndex` orders sibling strokes; equal values are undefined. The
  stroke does not extend the object's `AbsoluteSize`, layout slot, or hit area.
- A stroke follows the parent's `UICorner` and rotation. A text stroke follows
  the glyph outlines of the rendered text, including rich-text runs.

### 9.3 `UIGradient`

`UIGradient` applies a colour/transparency gradient to its parent's **own**
fill (background, text, image or stroke when parented to a stroke). It does
not affect child or descendant `GuiObject`s. It is supported on `Frame`,
`TextLabel`, `TextButton`, `ImageLabel`, `ImageButton`, `Path2D` and
`ViewportFrame`; it is ignored on `ScrollingFrame` and `TextBox`.

The gradient parameter `u` is computed in the parent's local rectangle `W x H`:

- `Rotation` is clockwise degrees from left-to-right; `Offset` is a scalar
  translation from the centre, multiplied by `(W, H)`; `Scale` multiplies the
  gradient extent and is clamped to at least `0.001`.
- `Linear`: with `d = (cos(theta), sin(theta))` and
  `P = |W cos(theta)| + |H sin(theta)|`,

  ```text
  u = 0.5 + dot(p - (W/2, H/2) - (Offset.X*W, Offset.Y*H), d) / (Scale * P)
  ```

  where `p` is the pixel position. `u` is then resolved by `TileMode`.
- `Radial`: distance from the centre divided by
  `Scale * (W + H) / 4`; `Rotation` has no effect.
- `Elliptical`: normalise the offset from the centre by `(W/2, H/2)`, rotate
  the axes by `Rotation`, and divide by `Scale`.
- `Conical`: angle around the centre, swept clockwise from `Rotation`, with
  `Scale` controlling the sweep (clamped to one revolution).

`TileMode` applies to `u`: `Clamp` clamps to `0..1`; `Repeat` takes
`u mod 1`; `Mirror` reflects at each integer boundary. The sampled
`ColorSequence` colour multiplies the parent's base colour, and the sampled
`NumberSequence` transparency combines with the base transparency as
`1 - (1 - base) * (1 - gradient)`. `Enabled = false` disables the effect.

**Decision:** colour multiplication and alpha multiplication are the canonical
blend; the reference calls the colour a "blend" without giving a formula.

## 10. `ScrollingFrame`

### 10.1 Canvas and window

`ScrollingFrame` is a `GuiObject` with a scrollable canvas. The canvas is
`AbsoluteCanvasSize` logical pixels; the visible window is
`AbsoluteWindowSize`. Let `F` be the frame's absolute rectangle.

```text
canvasSize = resolve(CanvasSize, F.size)       // scale against F's AbsoluteSize
window     = F.size - reserved scrollbar gutters
contentOrigin = F.origin - CanvasPosition
```

A child's `AbsolutePosition` is computed in canvas coordinates and then shifted
by `-CanvasPosition`; its `AbsoluteSize` is unchanged. This means scrolling
changes the observed `AbsolutePosition` of children in real time. Children do
not move relative to the canvas, only relative to the window.

`AbsoluteWindowSize` is `F.size` minus the reserved gutter for each visible
scrollbar, according to `VerticalScrollBarInset`/`HorizontalScrollBarInset`:
`None` reserves nothing, `ScrollBar` reserves only while that bar is visible,
`Always` always reserves. The scrollbars are engine-drawn; their drag/click
handling belongs to the scrolling input path.

`CanvasPosition` is clamped per axis to

```text
0 .. max(0, AbsoluteCanvasSize - AbsoluteWindowSize)
```

on every layout pass. A value written outside the range is stored but observed
as the clamped value *or* clamped immediately; **Decision:** rustblox clamps
immediately and reports the clamped value, so scripts cannot observe an
out-of-range `CanvasPosition`. Elastic overscroll on touch is a transient
visual effect and does not change the stored value.

### 10.2 `AutomaticCanvasSize`

When `AutomaticCanvasSize` is not `None`, the canvas grows to the content
extent on the enabled axes. Content extents are computed like
`AutomaticSize` (section 6.8) in canvas coordinates:

- use `UIListLayout`/`UIGridLayout`/`UITableLayout.AbsoluteContentSize` when a
  layout controls the direct children;
- otherwise use the union of visible children's rendered rectangles
  (`Position - AnchorPoint * AbsoluteSize`, extended by `AbsoluteSize`), with
  the canvas origin as zero;
- add `UIPadding` around the content.

Then, for each enabled axis,

```text
AbsoluteCanvasSize.axis = max(resolved CanvasSize.axis, contentExtent.axis)
```

For disabled axes, `AbsoluteCanvasSize` is the resolved `CanvasSize`. If no
layout exists, the content extent is the maximum right/bottom edge of the
visible children; negative positions do not move the origin. `CanvasSize` is
not modified by automatic sizing.

### 10.3 Scrolling and clipping

- The canvas is always clipped to the window rectangle, independently of
  `ClipsDescendants`.
- A scrollbar is visible when `ScrollingEnabled` is true, the corresponding
  `ScrollingDirection` bit is set, and `AbsoluteCanvasSize > AbsoluteWindowSize`
  on that axis. `ScrollBarThickness = 0` disables drawing the bar but does not
  disable scrolling. `ScrollingEnabled = false` disables user scrolling and
  hides both bars, but `CanvasPosition` still offsets the canvas.
- The wheel over a scrollable frame is consumed by the frame's built-in sink
  even when `Active = false`; that is an input rule (`docs/spec/input.md`), not
  a layout rule.
- Hit testing uses the canvas-shifted children and clips to the window; a child
  outside the window is not hit, and a point in the gutter over a scrollbar is
  handled by the scrolling input path rather than by a child `GuiObject`.
- A `ClipsDescendants` frame that is a direct child of a `ScrollingFrame`
  expresses its clip rectangle in canvas coordinates: the scroll window
  already clips the viewport, so the frame's rectangle is not shifted again by
  `CanvasPosition`. A viewport-sized content frame with
  `ClipsDescendants = true` therefore does not hide every row below the
  viewport height; the settings hub relies on this rule.

## 11. Test vectors

All vectors assume a `ScreenGui` with `IgnoreGuiInset = true`, `ZIndexBehavior =
Sibling`, a root content rectangle of `1920 x 1080` at `(0, 0)`, and no
`UIPadding` unless stated. Positions are `(X, Y)`, sizes `(W, H)`, both in
logical pixels. `UDim2` values are written as `(xScale, xOffset, yScale,
yOffset)`. "Abs" means `AbsolutePosition`; "Size" means `AbsoluteSize`.

### 11.1 Object geometry

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| G1 | `A`: Position `(0,100,0,50)`, Size `(0,800,0,400)`. `B` child of `A`: Position `(0.5,0,0.5,0)`, Size `(0.5,0,0.5,0)`. `C` child of `A`: Position `(1,0,1,0)`, Size `(0,100,0,50)`, AnchorPoint `(1,1)`. | A abs `(100,50)`, size `800x400`; B abs `(500,250)`, size `400x200`; C abs `(800,400)`, size `100x50`. |
| G2 | `B` as in G1 at `(500,250)` size `400x200`. `D` child: Position `(0.5,0,0.5,0)`, Size `(0.5,0,0.5,0)`, AnchorPoint `(0.5,0.5)`. | D abs `(600,300)`, size `200x100`. |
| G3 | `D` from G2 with `Rotation = 45`. | `AbsoluteRotation = 45`; abs remains `(600,300)`; rendered AABB `(593.934, 243.934)` to `(806.066, 456.066)` within `1e-3`. |
| G4 | `A`: Position `(0,100,0,50)`, Size `(0,400,0,200)`, `UIScale.Scale = 2`. `B` child: Position `(0.5,0,0.5,0)`, Size `(0.5,0,0.5,0)`, AnchorPoint `(0.5,0.5)`. | A abs `(100,50)`, size `800x400`; B abs `(300,150)`, size `400x200`. |
| G5 | Same as G4 but `A.AnchorPoint = (0.5,0.5)`, `A.Position = (0.5,0,0.5,0)`. | A abs `(560,340)`, size `800x400`; B abs `(760,440)`, size `400x200`. |
| G6 | Viewport `1920x1080`; `GuiService:GetGuiInset() = ((0,36),(0,0))`; `IgnoreGuiInset = false`; root frame Size `(0,100,0,100)` at `(0,0)`. | Frame abs `(0,36)`, size `100x100`. A child at Position `(0.5,0,0.5,0)`, Size `(0.25,0,0.25,0)`, AnchorPoint `(0.5,0.5)` has abs `(720,427.5)` and size `(480,261)`. |
| G7 | `A` at `(100,100)` size `200x100`, `ClipsDescendants = true`. `B` child at `(150,50)` size `100x100`. | B abs `(250,150)`, size `100x100`; visible/hit area `(250,150)` to `(300,200)`. The point `(320,180)` is not hit; `(280,180)` is hit. |
| G8 | `A` size `100x200` with `UICorner.CornerRadius = UDim.new(0.25, 0)`. | Radius `25`; own hit area is rounded at the corners. Same with `UDim.new(0, 60)` gives radius `50` (clamped to half the shorter side). |
| G9 | Parent `200x100` at `(10,20)` with `UIPadding` left `10`, right `6`, top `5`, bottom `4`; child `A` at `(0,0)` `50x40`; child `B` `Position (0.5,0.5)`, `AnchorPoint (0.5,0.5)`, `50x40`; child `C` `Position (1,1)`, `AnchorPoint (1,1)`, `30x20`; child `D` `Size (1,0,1,0)`. | Content origin `(20,25)`, content size `184x91`. `A` `(20,25)` size `50x40`; `B` `(87,50.5)` size `50x40`; `C` `(174,96)` size `30x20` (right edge `204`, bottom edge `116`, both inside the parent); `D` `(20,25)` size `184x91`. |

### 11.2 `UIListLayout`

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| L1 | Parent `(0,0)` size `200x300`; vertical layout, Padding `10`; three children `100x50` with `LayoutOrder` 2, 0, 1. | Sorted order is LayoutOrder 0, 1, 2. Abs positions `(0,0)`, `(0,60)`, `(0,120)`; `AbsoluteContentSize = (100,170)`. |
| L2 | L1 with `HorizontalAlignment = Center`, `VerticalAlignment = Bottom`. | Abs positions `(50,130)`, `(50,190)`, `(50,250)`; content size unchanged `(100,170)`. |
| L3 | Parent `300x100`; horizontal layout, Padding `UDim.new(0.1, 0)` (30 px); three children `50x20`; `VerticalAlignment = Center`; `HorizontalAlignment = Right`. | Abs positions `(90,40)`, `(170,40)`, `(250,40)`; `AbsoluteContentSize = (210,20)`. |
| L4 | Parent `200x300` with `UIPadding` left `10`, right `20`, top `5`, bottom `15`; vertical layout Padding `10`; three children `100x50`; horizontal alignment Right, vertical alignment Center. | Content `(10,5)` size `170x280`. Abs positions `(80,60)`, `(80,120)`, `(80,180)`; `AbsoluteContentSize = (100,170)`. |
| L5 | L1 with the middle child `Visible = false`. | Two positions `(0,0)`, `(0,60)`; `AbsoluteContentSize = (100,110)`. The hidden child is still resolved: its `AbsolutePosition`/`AbsoluteSize` are reported, but it is not painted or hit. |
| L6 | Parent `300x100`; horizontal layout, `HorizontalFlex = Fill`, three children `50x20`. | Each child size becomes `100x20`; abs X positions `0`, `100`, `200`; Y `0`. |
| L7 | Parent `300x100`; horizontal layout, no flex; three children `50x20`; children 1 and 2 have `UIFlexItem.FlexMode = Grow`. | Sizes `125x20`, `125x20`, `50x20`; abs X `0`, `125`, `250`; Y `0`. |
| L8 | Parent `300x100`; horizontal layout, `HorizontalFlex = SpaceBetween`, three children `50x20`. | Sizes unchanged `50x20`; abs X `0`, `125`, `250`; Y `0`. |

### 11.3 `UIGridLayout`

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| GR1 | Parent `200x200`; `CellSize = (0,50,0,50)`, `CellPadding = (0,10,0,10)`, horizontal fill, `TopLeft`, Left/Top, 5 children. | `cols = 3`, `rows = 2`; block `170x110`; positions `(0,0)`, `(60,0)`, `(120,0)`, `(0,60)`, `(60,60)`; `AbsoluteCellCount = (3,2)`, `AbsoluteCellSize = (50,50)`, content `(170,110)`. |
| GR2 | GR1 with `HorizontalAlignment = Center`, `VerticalAlignment = Center`. | Block offset `(15,45)`; positions `(15,45)`, `(75,45)`, `(135,45)`, `(15,105)`, `(75,105)`. |
| GR3 | GR1 with `CellSize = (0.25,0,0.25,0)`, `CellPadding = (0.05,0,0.05,0)`. | Same as GR1: cell `50x50`, padding `10x10`. |
| GR4 | GR1 with `FillDirectionMaxCells = 2`. | `cols = 2`, `rows = 3`; block `110x170`; positions `(0,0)`, `(60,0)`, `(0,60)`, `(60,60)`, `(0,120)`; content `(110,170)`. |
| GR5 | GR1 with `FillDirection = Vertical` and 5 children. | `rows = 3`, `cols = 2`; positions `(0,0)`, `(0,60)`, `(0,120)`, `(60,0)`, `(60,60)`; content `(110,170)`. |
| GR6 | GR1 with `UIPadding` left/right/top/bottom `10`. | Content `(10,10)` size `180x180`; `cols = 3`, block `170x110`; the block offset is `(5,35)`, so centered positions are `(15,45)`, `(75,45)`, `(135,45)`, `(15,105)`, `(75,105)`. |

### 11.4 `UITableLayout`

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| T1 | Parent `300x200`; row-major; `Padding = (0,10,0,10)`; 2 rows, each with 3 cells of `Size 60x40`, Left/Top. | Column widths `60,60,60`; row heights `40,40`; block `200x90`; row tops `0,50`; cell X `0,70,140`; content `(200,90)`. |
| T2 | Parent `300x200`; row-major; padding `10`; row 1 cells `60x40`, `80x40`, `60x40`; row 2 cells `60x60`, `40x40`, `100x40`. | Column widths `60,80,100`; row heights `40,60`; block `260x110`; row 2 top `50`; cells: row 1 `(0,0,60,40)`, `(70,0,80,40)`, `(160,0,100,40)`; row 2 `(0,50,60,60)`, `(70,50,80,60)`, `(160,50,100,60)`; content `(260,110)`. |
| T3 | Parent `320x200`; row-major; 2 rows, 3 cells per row, `FillEmptySpaceColumns = true`, `FillEmptySpaceRows = true`, padding `10`. | Column widths `(320-20)/3 = 100`; row heights `(200-10)/2 = 95`; block `320x200`; row 2 top `105`; each cell `100x95`. |

### 11.5 `UIPageLayout`

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| P1 | Parent `300x200`; horizontal page layout, Padding `10`; three pages; `CurrentPage` is the second page. | Every page size `300x200`; page 0 X `-310`, page 1 X `0`, page 2 X `310`; Y `0` for all. |
| P2 | P1 with `CurrentPage` first and `FillDirection.Vertical`. | Page 0 Y `0`, page 1 Y `310`, page 2 Y `620`; X `0`. |
| P3 | P1 with `Circular = true`, current last page, `Next()` called. | `CurrentPage` becomes page 0; animated intermediate positions take the shortest path; the final positions are P1 with current index 0: page 0 X `0`, page 1 X `310`, page 2 X `620`. |

### 11.6 Scale and constraints

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| SC1 | Frame `Size 500x300`, `UISizeConstraint` min `(100,100)`, max `(200,150)`. | `AbsoluteSize = (200,150)`. |
| SC2 | Frame `Size 200x100`, `UIAspectRatioConstraint` ratio `4`, `FitWithinMaxSize`, `DominantAxis = Width`. | `AbsoluteSize = (200,50)`. |
| SC3 | Frame `Size 200x100`, ratio `1`, `FitWithinMaxSize`. | `AbsoluteSize = (100,100)`. |
| SC4 | Child of a `400x300` parent; base size `50x50`; ratio `2`, `ScaleWithParentSize`. | `AbsoluteSize = (400,200)`. |
| SC5 | SC4 with ratio `0.5`. | `AbsoluteSize = (150,300)`. |
| SC6 | Frame `Size 100x100`, `UIScale.Scale = 2`, `UISizeConstraint` max `(150,150)`. | Constraint result `100x100` (already below max); `AbsoluteSize = (200,200)`. |
| SC7 | Text label with `TextScaled = true`, content box `200x50`, `UITextSizeConstraint` min `20`, max `40`. | Effective font size is an integer in `[20,40]`, the largest that fits both axes; `TextBounds` fits the box if any size in the range does. |

### 11.7 Text

Text widths require a font metric table and are therefore symbolic. Heights
are exact because they follow from line count and line height.

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| TX1 | Content box `200x50`; `Text = "abc"`, `TextSize = 20`, `LineHeight = 1`, no wrap, X Left, Y Top. | One line. `TextBounds = (w_abc, 20)` where `w_abc` is the shaped advance. `TextFits` is `w_abc <= 200`. |
| TX2 | Same box; `Text = "a\nbc"`, TextSize `20`, LineHeight `1`. | Two lines; `TextBounds = (max(w_a, w_bc), 40)`. Y Top places the block at Y `0`; Center at Y `5`; Bottom at Y `10`. X alignment offsets: Left `0`, Center `(200-W)/2`, Right `200-W`. |
| TX3 | Box `100x50`; `TextSize = 20`, `LineHeight = 1`, `TextWrapped = true`, text with enough words for three lines at width 100. | Two lines are rendered (`2*20 = 40 <= 50`); the third is dropped. `TextBounds.X <= 100`, `TextBounds.Y = 40`; `TextFits = false` if any line was dropped. |
| TX4 | Box `200x50`; `Text = "abcdef"`, `TextSize = 20`, `TextTruncate = AtEnd`, natural width 260. | The visible line is cut at the last fitting word boundary with `...`; displayed width `<= 200`; `TextFits = false`. |
| TX5 | Box `100x50`; `TextSize = 20`, `TextWrapped = true`, `MaxVisibleGraphemes = 2`, text "abcdef". | `TextBounds` and line breaks are computed as if all six graphemes were visible; only two graphemes are drawn; alignment is unchanged. |
| TX6 | `RichText = true`; `Text = "<b>Hi</b> <font color=\"#FF0000\">there</font>"`. | `ContentText = "Hi there"`; the first run is bold, the second red; `TextBounds` is the sum of the styled runs' advances. |
| TX7 | `RichText = true`; `Text = "10 &lt; 100"`. | `ContentText = "10 < 100"`; one line. |
| TX8 | `TextScaled = true`, box `200x50`, `TextSize = 8`, no size constraint, text at natural size 20. | Effective size is the largest integer `S <= 100` that fits the wrapped text in `200x50`; `TextBounds` fits the box; `TextFits = true` if `S >= 8`, otherwise `false`. |
| TX9 | TextLabel `Size (0,200,0,0)`, `AutomaticSize = Y`, `TextWrapped = true`, `TextSize = 20`, `LineHeight = 1`, `UIPadding` all sides `10`. | Content width `180`; if the text uses `n` retained lines, final height is `20*n + 20`; width is the minimum `200`. `TextBounds` is the glyph extent inside the content box. |
| TX10 | Box `0x0`; `Text = "@Player1"`, `TextSize = 8`, no wrap and no truncate. | One line is laid out and drawn; `TextBounds.X > 0`, `TextFits = false`; the glyph element clip does not shrink to the zero rectangle. |
| TX11 | Box `100x10`; `Text = "a\nb"`, `TextSize = 20`, no wrap. | Both explicit lines are drawn (`2*20 = 40 > 10`); `TextBounds.Y = 40`, `TextFits = false`. Wrapped text still drops lines past the box height (TX3). |

### 11.8 Images

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| IM1 | Source `100x50`, element `200x200`, `ScaleType = Stretch`. | Image fills `200x200`; X and Y scaling factors 2 and 4. |
| IM2 | Source `100x50`, element `200x200`, `Fit`. | Scale `min(2,4) = 2`; rendered `200x100`, centred at Y `50`. |
| IM3 | Source `100x50`, element `200x200`, `Crop`. | Scale `max(2,4) = 4`; rendered `400x200` at X `-100`, Y `0`; visible source region is the middle 50x50 of the source. |
| IM4 | Element `200x150`, `Tile`, `TileSize = (0,64,0,48)`. | Tiles start at `(0,0)` with origins X `0,64,128,192` and Y `0,48,96,144`; the last column is 8 px wide and the last row 6 px high, clipped. |
| IM5 | Source `100x100`, `SliceCenter = Rect(20,20,80,80)`, element `200x100`, `SliceScale = 1`. | Dest bands: left/right 20, centre X 160; top/bottom 20, centre Y 60. Corners 20x20; top/bottom edges 160x20; left/right edges 20x60; centre 160x60. |
| IM6 | Same as IM5 with `SliceScale = 2`. | Bands: left/right 40, centre X 120; top/bottom 40, centre Y 20. Corners 40x40; edges 120x40 and 40x20; centre 120x20. |

### 11.9 Appearance modifiers

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| AM1 | Frame `100x50`, `UIStroke.Thickness = 4`, `BorderStrokePosition = Outer`. | Visual silhouette `108x58` (4 px outside each edge); `AbsoluteSize` stays `100x50`; hit area unchanged. |
| AM2 | Same with `Inner` / `Center`. | `Inner`: silhouette `100x50`, band inside; `Center`: silhouette `104x54`, band half in/half out. |
| AM3 | Frame `200x100`, linear `UIGradient`, Rotation `0`, Scale `1`, Offset `(0,0)`, colour black at `0` and white at `1`. | `u` at X `0` is `0` (black); at X `100` is `0.5`; at X `200` is `1` (white). |
| AM4 | AM3 with `Rotation = 90`. | `u` at Y `0` is `0`; at Y `50` is `0.5`; at Y `100` is `1`. |
| AM5 | AM3 with `Offset = (0.25, 0)`. | `u` at X `0` clamps to `0`; at X `150` is `0.5`; at X `200` is `0.75`. |
| AM6 | Frame with `UICorner` radius `50` on a `200x100` rectangle. | Pill ends: the radius is clamped to `50` (half the shorter side); the corner arcs meet at the horizontal centre line. |

### 11.10 `ScrollingFrame`

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| SF1 | Frame `200x100` at `(0,0)`; `CanvasSize = (0,400,0,500)`, `CanvasPosition = (0,0)`; child at `(50,60)`. | Child abs `(50,60)`. With `CanvasPosition = (20,30)`, child abs `(30,30)`. With `CanvasPosition = (250,450)`, it clamps to `(200,400)` and child abs is `(-150,-340)`, outside the window. |
| SF2 | `CanvasSize = (0,400,0,500)`, window `200x100`, both bars visible, default insets `None`. | `AbsoluteCanvasSize = (400,500)`; `AbsoluteWindowSize = (200,100)` (no reserved gutter); scrollbar range X `0..200`, Y `0..400`. |
| SF3 | Vertical `UIListLayout` with 10 children `100x50`, padding `10`; `CanvasSize = (0,0,0,100)`, `AutomaticCanvasSize = Y`. | Layout content height `10*50 + 9*10 = 590`; `AbsoluteCanvasSize.Y = max(100,590) = 590`; X is the resolved `CanvasSize.X = 0`. |
| SF4 | SF3 with `AutomaticCanvasSize = XY`. | Content X extent `100`; `AbsoluteCanvasSize = (100,590)`. |
| SF5 | Manual child `100x20` at `Position (0,0)` with `AnchorPoint (0.5,0)` in a `200x100` frame; `AutomaticCanvasSize = X`. | Rendered child rectangle `(-50,0)-(50,20)`; content X extent `50`; `AbsoluteCanvasSize.X = 50`. |

### 11.11 `SurfaceGui` and `BillboardGui`

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| SG1 | Part size `10x4x2`; `SurfaceGui` on `Front`, `PixelsPerStud = 50`. | Face canvas `500x200`. A child `Size (0.5,0,0.5,0)` is `250x100`; with `Position (0.5,0,0.5,0)`, AnchorPoint `(0.5,0.5)`, its top-left is `(125,50)`. |
| SG2 | Same part/face, `SizingMode = FixedSize`, `CanvasSize = 800x600`. | Logical canvas `800x600`; a child `Size (0,400,0,300)` covers half the face in each axis. |
| SG3 | Same part, `Top` face, `PixelsPerStud = 50`. | Canvas `(10*50) x (2*50) = 500x100`. `Right` face: `(2*50) x (4*50) = 100x200`. |
| BB1 | Camera setup with `pixelsPerStud(d) = 10`; `BillboardGui.Size = (2,10,1,5)`. | Canvas `30x15` pixels; physical size `3x1.5` studs. |
| BB2 | BB1 with `SizeOffset = (0.5,0.5)`. | AnchorPoint `(0,1)`; the canvas's bottom-left sits at the adornee anchor point. |
| BB3 | BB1 with `SizeOffset = (-0.5,-0.5)`. | AnchorPoint `(1,0)`; the canvas's top-right sits at the adornee anchor point. |

### 11.12 Insets and ordering

| ID | Configuration | Expected |
|:---|:--------------|:---------|
| IN1 | Viewport `1920x1080`; inset `((0,36),(0,0))`; default `ScreenGui`; frame at `(0,0)` size `100x100`. | Root content `(0,36)` size `1920x1044`; frame abs `(0,36)`; a full-scale child covers `1920x1044`. |
| IN2 | Same viewport; `IgnoreGuiInset = true` and no device cutout. | Root content `(0,0)` size `1920x1080`; frame abs `(0,0)`. |
| Z1 | `Sibling`; parent `P` z=1 with `A` z=5 and `B` z=2; sibling `Q` z=3; all overlap. | Paint order `P`, `B`, `A`, `Q`; hit order `Q`, `A`, `B`, `P`. |
| Z2 | `Global`; same tree. | Paint order `P` (1), `B` (2), `Q` (3), `A` (5); hit order `A`, `Q`, `B`, `P`. |
| Z3 | Two layers: `Low.DisplayOrder = 0`, frame z=100; `High.DisplayOrder = 1`, frame z=0. | `High`'s frame is in front of `Low`'s frame; hit order `High` frame, `Low` frame. |

## 12. Open questions

Each item records the canonical decision and the source gap. The decision is
what rustblox implements; the original may differ.

1. **`AbsolutePosition` under a rotated ancestor.** Public sources confirm that
   an object's own `Rotation` does not change its `AbsolutePosition`, and that
   rotation is about the centre. They do not state whether ancestor rotations
   are included in the reported top-left. Canonical: `AbsolutePosition` and
   `AbsoluteSize` are layout-space values and exclude all rotation; the
   renderer composes rotations for drawing and hit testing. The original may
   report a rotation-composed top-left. Tests avoid rotated ancestors.

2. **`ClipsDescendants` with rotation.** The reference says that without
   `StarterGui.ClipsDescendantsSupportsRotation`, clipping is ignored when the
   clip ancestor or object has non-zero rotation, and that clipping by rotated
   shapes and rounded corners is not supported. Canonical: always clip against
   the clip ancestor's rendered (rotated) quad; never clip to rounded corners.
   The legacy switch and its default are not modelled.

3. **`UICorner` hit testing.** The reference says input, but not descendants, is
   clipped to the round corner area. Canonical: the object's own hit area is
   rounded; descendants remain hit through the parent's rectangular clip. The
   exact polygon used for a rounded hit test is renderer-defined; tests use
   points well inside or outside the corner radius.

4. **`UIPadding` scope.** The reference demonstrates padding moving text and
   describes padding as applying to the parent's contents. Canonical: padding
   defines the layout/automatic-size content rectangle, is the coordinate space
   for child `Size` and `Position` scales, and is the text content rectangle; it
   does not change an `ImageLabel`'s own image rectangle. Evidence: the pinned
   CoreScripts' chat input row and escape-menu footer set `UIPadding` and give
   their child a scale-1 `Size`; resolving those scales against the unpadded
   parent drew the chat bar 8 px past the window and every escape-menu row 40 px
   wider than its drawer (clipped at the right edge). The same scripts use
   `Position = (1, 0)` with `AnchorPoint = (1, 0)` inside padded rows, which
   only fits when the anchor resolves against the content rectangle. The core
   SettingsHub relies on the origin inset: its page view has a five-pixel top
   padding around the manually positioned page frame.

5. **`AutomaticSize` cycles.** Canonical: one top-down measurement pass; a
   parent's automatic size is applied after its children are measured. A cycle
   (a child's size depends on a parent that depends on that child) is
   undefined. The original's fixed-point or multi-pass behaviour is not public.

6. **`UIAspectRatioConstraint` algorithm.** Canonical: fit the ratio in an
   allowed box (own size for `FitWithinMaxSize`, parent content size for
   `ScaleWithParentSize`) and use `DominantAxis` only when a bound is infinite.
   The reference defines the modes qualitatively; the exact dominant-axis tie
   break and the interaction with `UISizeConstraint` are not documented.

7. **Constraint conflict order.** Canonical: layout, then `UISizeConstraint`,
   then `UIAspectRatioConstraint`, then `UIScale`. The original's order when
   both constraints on one object demand incompatible sizes is not public.
   Tests avoid conflicting constraints.

8. **Grid cells and `MinSize` spanning.** The reference says an item can span
   cells when `UISizeConstraint.MinSize` exceeds `CellSize`. Canonical: the
   item's constrained size is placed at its cell's top-left without reflowing
   later cells. The original's spanning algorithm is not public; tests stay
   below `CellSize`.

9. **Grid cell-count rounding and scale base.** Canonical: the maximum count is
   `floor((content + padding) / (cell + padding))` with a minimum of one, and
   `CellSize`/`CellPadding` scale against the parent's `AbsoluteSize` while the
   content rectangle only shifts the origin. The original may use the
   post-padding content size for scale and may round differently at exact
   boundaries. Tests use exact divisions.

10. **`UITableLayout` column/row sizing.** The reference describes equal cell
    dimensions per row/column but not how unequal child sizes combine.
    Canonical: each column width and row height is the maximum desired cell
    size in that column/row; `FillEmptySpace*` distributes the content size
    exactly after padding. The original may size cells from the parent
    rectangle or the row sibling's own `Size` instead; the documented sample
    is ambiguous. Tests use the canonical algorithm.

11. **`UIPageLayout` clipping.** Canonical: the layout only positions pages and
    does not clip; the parent's `ClipsDescendants` (or layer canvas) hides the
    off-page pages. The reference calls it a paged viewing window but does not
    state whether the layout clips internally. Tests use a clipping parent.

12. **Flex metrics.** Canonical: CSS-like grow/shrink weights, line wrapping
    and cross-axis item alignment (section 6.4). The original's basis sizes,
    shrink weight formula, rounding and line-gap rules are not public. Tests
    use ratios of one, integer sizes and no fractional free space.

13. **`SortOrder.Name` collation.** Canonical: ASCII case-insensitive,
    digit-run-aware natural order, ties by insertion. The reference says only
    "alphanumeric"; the original's locale and case rules are not specified.

14. **Text metrics and `TextBounds`.** Canonical structure: line height is
    `TextSize * LineHeight`, `TextBounds` is the maximum line advance by the
    line count, and glyph advances come from the chosen font. `TextBounds` is
    computed on read with an unbounded height so the current box height does not
    truncate the measured text; the width is the wrapped content width when
    `TextWrapped` is true and unbounded when it is false. The bundled font set,
    shaping engine, fallback chain and exact metrics are implementation data.
    Tests assert the structural relation and use a font-metric provider that
    returns known advances for synthetic tests.

15. **`TextScaled` size selection.** Canonical: the largest integer size in the
    constraint range that fits both axes, with a default maximum of `100` and
    a fallback to the minimum when nothing fits. The original may use
    fractional sizes, a different search step, or a 1000-pixel default
    constraint (`UITextSizeConstraint.MaxTextSize`'s prose says `1000` while
    the API reference records `100`). Tests assert fit and range, not the
    exact integer, when fonts are not fixed.

16. **`TextFits` under `TextScaled`.** Canonical: `false` when scaling chose a
    size below the requested `TextSize` or when any text was truncated/clipped;
    `true` only when the natural requested size would have fit or the chosen
    size is at least the requested size. The reference's example implies this
    but its property page does not define the flag precisely.

17. **Rich-text recovery.** Canonical: unknown/mismatched/unclosed tags are
    rendered literally; a recognized unclosed open tag styles to the end;
    comments are removed; the five named escapes decode. The original's parser
    recovery for malformed markup is not documented. Tests use well-formed
    markup except for the explicit malformed cases.

18. **`TextBox` placeholder and caret.** Canonical: the placeholder is hidden
    while focused; `CursorPosition`/`SelectionStart` are UTF-8 byte offsets
    with `-1` for unfocused. The reference confirms byte units but not the
    exact placeholder/focus rendering. Tests use ASCII text except where the
    byte-offset rule is asserted.

19. **Nine-slice when the destination is smaller than the corner bands.**
    Canonical: scale the two edge bands down proportionally to the destination
    and set the centre to zero. The original's overlap/clamping rule for very
    small targets is not public. Tests keep the destination at least the sum of
    the scaled corner bands.

20. **`UIStroke` geometry.** Canonical: `Outer` extends outward by the full
    thickness, `Inner` extends inward, `Center` splits the thickness, and
    `BorderOffset` shifts the path. The reference provides illustrated examples
    but no exact formula; the original's stroke join and offset details are not
    public. Strokes never affect layout or hit testing.

21. **`UIGradient` blend and coordinate model.** Canonical: multiply the base
    colour by the sampled colour and combine transparency multiplicatively;
    the linear parameter is the projection onto the rotated axis with the
    documented `P = |W cos| + |H sin|` span. The reference calls the colour a
    "blend" without a formula, and the radial/elliptical/conical parameter
    normalisations are only qualitatively described. Tests use `Clamp`,
    `Linear`, opaque gradients and the vectors in section 11.

22. **`SurfaceGui` defaults and mapping.** The `SizingMode` prose says
    `PixelsPerStud` is the default, while the API reference records
    `FixedSize`; `ClipsDescendants` prose says `true` while the reference
    records `false`. Canonical: `FixedSize`, `CanvasSize = 800x600`, and
    `ClipsDescendants = false`; the canvas is mapped onto the entire face with
    anisotropic pixels in `FixedSize` mode. The original's post-2026 defaults
    may differ; the reference's recorded defaults are used.

23. **`BillboardGui` pixels-per-stud.** Canonical: a perspective projection
    using the camera's vertical FOV and the billboard distance; offsets are
    screen pixels. Orthographic cameras, camera roll, and the exact
    `ExtentsOffset`/`StudsOffset` composition are specified in
    `docs/spec/world-gui.md` §4. Tests inject a known `pixelsPerStud(d)`.

24. **`ScreenGui` insets on non-desktop devices.** Canonical: the root rectangle
    is the viewport minus `GetGuiInset()` for `CoreUISafeInsets`; `IgnoreGuiInset
    = true` uses platform `DeviceSafeInsets`, which may still contain cutout
    insets. The exact platform values, `TopbarSafeInsets`, and
    `SafeAreaCompatibility` fullscreen extensions are platform integration
    concerns and are not specified here.

25. **Default `GuiObject.Size`.** The class reference does not record a base
    default; `Frame` and labels are canonically created at `100x100` pixels.
    The original's per-class defaults may differ.

26. **`AbsoluteContentSize` update timing.** The reference says the value is
    current when read but its change event is deferred to the next render step.
    Canonical: read computes the current value; the change notification is
    emitted once per frame. The exact notification point is not specified.

27. **Multiple layout/modifier instances.** Canonical: one layout per parent
    (the first in child order wins); multiple `UIPadding` are not merged;
    multiple `UIScale` multiply; multiple aspect constraints use the first.
    The original's conflict rules for several instances of the same modifier
    are not public. Tests use one of each.

28. **`CanvasPosition` outside the scrollable range.** Canonical: the stored
    value is clamped immediately to `0..max(0, canvas - window)` and reads
    report the clamped value. The reference says the property "doesn't do
    anything if scroll bars aren't visible", which is ambiguous and would
    suggest scripts could observe an out-of-range value. Tests set values
    inside the range or assert the clamped value.

29. **`ImageLabel.AutomaticSize`.** Canonical: the source image/sub-rect size
    is content for an enabled automatic axis. The reference discusses text
    content but not images. The original may treat the image as having no
    intrinsic content size. Tests use text or explicit sizes.

30. **`GetLayoutNodeTree` dictionary shape.** The API reference declares the
    member deprecated and returns `Dictionary` without documenting a key. The
    canonical shape is the one in section 6.11 (`Instance`,
    `AbsolutePosition`, `AbsoluteSize`, `AbsoluteRotation`, `Visible`,
    `AbsoluteContentSize`, `Children`). The original key set was not observed,
    so scripts written against it may see different names; nothing in the
    pinned CoreScripts calls the member.

31. **`UIPageLayout` animated transitions.** The reference says `Animated`
    interpolates over `TweenTime`; the current engine resolves pages with a
    static index and has no transition clock, so a navigation applies the end
    positions immediately whether `Animated` is true or false. `PageEnter`,
    `PageLeave` and `Stopped` fire on the state change. The animate-in-between
    behaviour is a tracked gap, not a decision against the reference.

## 13. Implementation notes (`rbx-gui`)

These notes record how the first `rbx-gui` implementation resolves the points
the behaviour sections leave implicit. They are implementation notes, not new
observable rules; section 11 remains the acceptance contract.

1. **Node model.** A `Gui` owns layers; each layer owns a tree of `Node`
   values keyed by `NodeId`. `GuiObject` nodes carry `ObjectNode`; modifier
   classes are children of the object they affect, exactly as in the instance
   tree. A layer collector has no `Position`/`Size` of its own. A later
   integration maps `rbx-dom` instances onto these descriptions.

2. **Layer order.** 3D layers (`SurfaceGui`, `BillboardGui`) paint before
   `ScreenGui` layers, because the renderer composites projected canvases with
   world geometry. Screen layers paint in ascending `DisplayOrder`, ties by
   insertion. The hit list is the reverse of the global paint order. This is a
   layer-integration decision; `docs/spec/world-gui.md` owns the world-layer
   order, projection and input mapping.

3. **Layer hit clipping.** Every layer's hit test is clipped to its canvas
   rectangle. For `ScreenGui` this is the inset content rectangle, which is why
   a point in the top bar is not over a default layer even when a child extends
   into it. Zero-area canvases cannot be hit. Rendering clipping by the layer
   canvas is only added for `SurfaceGui`/`BillboardGui` when
   `ClipsDescendants` is true.

4. **Rotation composition.** `AbsolutePosition` and `AbsoluteSize` remain
   layout-space values and exclude rotation. Each resolved object also stores a
   `render_center`: a child's layout centre is rotated about its parent's
   rendered centre by the parent's absolute rotation, recursively. The rendered
   quad is centred on `render_center` and rotated by `AbsoluteRotation`.
   Hit testing and every draw command use that quad. This implements the
   renderer-side composition described in section 4.2.

5. **`UIPageLayout` advance.** Section 6.7's literal formula advances a
   vertical page by `C.height + Padding`, but vector P2 requires `310` for a
   `300x200` parent with `Padding = 10`, i.e. `max(C.width, C.height) +
   Padding`. The implementation uses the maximum extent on the main axis for
   both directions. A static layout uses the direct page index; the
   `shortest_page_delta` helper reports the signed shortest distance for a
   circular animated transition, and the final positions are always the static
   ones.

6. **Grid vector GR6.** The vector's expected block origin is the centred one
   (`(15, 45)` after `10` padding), so the test configures
   `HorizontalAlignment = Center` and `VerticalAlignment = Center`. The engine
   always honours the declared alignment; `Left`/`Top` would place the block
   at the content origin.

7. **Text measurement.** Glyph advances come from a `FontMetrics` provider
   (including its optional run-shaping hook);
   the crate ships no font tables. The acceptance tests use a deterministic
   monospace provider whose advance is `cluster_count * size * 0.5`. Heights,
   line counts, clipping and alignment are exact; widths in the text vectors are
   symbolic and are asserted through the same provider. `TextBounds` is the
   retained-line extent and excludes padding and alignment. An empty string
   reports zero bounds and `TextFits = true`.

8. **`UIScale` and text.** `UIScale` multiplies `AbsoluteSize` and also the
   glyph size, line height, `UITextSizeConstraint` bounds and fixed-size
   `UIStroke` thickness. Text layout is therefore run with a scale multiplier;
   the reported `TextBounds` and effective font size are in post-scale pixels.

9. **`UIStroke` and gradients.** An `UIStroke` may carry a gradient field
   equivalent to a `UIGradient` child of the stroke. A `Contextual` stroke on a
   text object is attached to the emitted text lines as a glyph outline instead
   of a border band; `Border` strokes and strokes on non-text objects emit a
   stroke band. A `UIGradient` on a `ScrollingFrame` or `TextBox` is ignored, as
   section 9.3 states.

10. **`ScrollingFrame` observability.** The layout pass stores the clamped
    `CanvasPosition` in `ResolvedObject::canvas_position`; the description's raw
    value is not mutated. `AbsoluteCanvasSize`, `AbsoluteWindowSize` and the
    canvas translation are exposed on the resolved object. Layout children are
    resolved in canvas coordinates and then translated by `-CanvasPosition`.

11. **Constraint and layout conflicts.** A layout assigns a slot size in
    unscaled units (the slot size divided by the item's `UIScale`), after which
    `UISizeConstraint` and `UIAspectRatioConstraint` run, then `UIScale`
    multiplies. This keeps SC6 (`100x100` constrained, then `UIScale = 2`)
    equal to `200x200` and makes constraints override grid, table, page and
    flex-assigned sizes.

12. **Draw list.** `DrawCommand` is a flat, paint-ordered list:
    - `Clip(ClipCommand)` sets the active `ClipRegion` (indexed into
      `GuiLayout::clips`) for following commands;
    - `Rect(RectDraw)` is a solid fill with rounded corners;
    - `Gradient(GradientDraw)` replaces the solid fill of the same node when a
      `UIGradient` is present;
    - `Image(ImageDraw)` carries the destination quad, the element clip quad,
      the source rectangle, colour, transparency, corner radii and
      `ResampleMode`; tile and nine-slice layouts emit one command per piece;
    - `Text(TextDraw)` carries positioned styled runs for one line, the
      node-relative rotation and pivot, a large sentinel element clip and an
      optional glyph gradient or contextual stroke. The label does not clip
      its own glyphs: an overflowing run draws outside the rectangle, and the
      draw list's preceding `Clip` command (ancestor `ClipsDescendants`, a
      `ScrollingFrame` window and the layer) supplies the only scissor;
    - `Stroke(StrokeDraw)` carries the outer and inner rotated edges of a band,
      its join, position and optional gradient.
    Renderers composite commands in order. Text run positions are layer-space
    coordinates in the unrotated frame; the renderer rotates each line about
    `pivot` (the object's rendered centre) by `rotation`.

13. **Hit list shape.** `GuiLayout::hit_test(point)` returns resolved objects
    front-most first; `hit_ids(point)` returns their `NodeId`s. The `player`
    integration maps those ids to `rbx_input::GuiTarget` values and implements
    `GuiHitTest`. Sink decisions stay in `rbx-input`.

14. **Renderer command mirror.** `rbx-render` is a peer of `rbx-gui` and may
    not depend on it. `crates/rbx-render/src/gpu/overlay` therefore repeats the
    draw list as `OverlayDrawList` with the same paint order, clip-region
    indices and per-command fields (rect, gradient paint, source rectangle,
    resample mode, placed runs, text content clip, stroke band, rotation, pivot
    and `ZIndex`). Image commands add
    a caller `ImageHandle` and the full texture size, which the integration
    supplies from its asset table. Clip commands replace the active region; a
    region with no shapes clears it. Because `rbx-gui` already emits one region
    containing every ancestor shape, the renderer receives nested clips as a
    single intersection and needs no stack. The conversion from
    `rbx_gui::DrawList` to `OverlayDrawList` lives in `player`.

15. **Text metrics adapter and glyph atlas.** The `FontMetrics` trait is
    implemented in `player` as a thin adapter over
    `rbx_render::text::TextMetrics::advance(cluster, style)`. The renderer
    loads system fonts through `fontdb`, matches the requested family, weight
    and italic style through the documented fallback chain, and rasterises
    glyphs with `ab_glyph` into a deterministic shelf-packed coverage atlas.
    Sizes are quantised to sixteenths of a pixel for both metrics and
    rasterisation, so layout advances and glyph placement agree. This adapter
    supplies the metrics the layout engine consumes; the layout crate still
    ships no font tables and default `rbx-gui` tests keep using their
    monospace provider. Ligatures, kerning and complex shaping are not applied:
    a cluster advances by the sum of its characters. A missing or unparseable
    face advances by half the em without a drawable glyph. The renderer
    composites the resulting command list after the 3D post chain.

16. **GUI script-signal DOM mirror.** The player GUI event translator owns the
    observable state changes that a GUI action causes: `GuiState` and the
    `AutoButtonColor` press tint on buttons, `TextBox.Text`/`HasFocus`/
    `CursorPosition`/`SelectionStart` on focus and edits, and
    `ScrollingFrame.CanvasPosition` plus the synced `AbsoluteCanvasSize` and
    `AbsoluteWindowSize` on wheel or drag scrolling. The writes use the loader
    path for read-only properties so the tree records them without the script
    access refusal. A scroll clamp is recomputed from a fresh layout when the
    absolute values are missing, and is clamped to the resolved canvas on the
    frame's enabled axes. Wheel scrolling uses 48 logical pixels per notch.

17. **Gamepad selection outline.** The selection itself belongs to the input
    layer; `GuiService.SelectedObject` is not a layout property. For the
    default gamepad selection image the player appends one simple
    `DrawCommand::Stroke` band (2 logical pixels, white) just outside the
    selected object's rendered quad, following its rotation, after that
    object's normal paint commands and clipped to its layer.
    `GuiScene::draw_list_with_selection(viewport, font, selected)` builds the
    list and `GuiScene::append_selection_outline(layout, selected)` appends to
    an existing layout. The overlay converts the stroke like any other
    `Stroke` command. The outline has no layout or hit-test effect.
    `GuiObject.SelectionImageObject` and custom selection images are not
    modelled.

## 14. Core UI parity findings (2026-12-12)

These findings come from headless captures of `player play --headless
--corescripts roblox` with the SettingsHub open, compared against
`rbx-reference/` and the resolved core-GUI tree. The captures and dumps are
local artefacts and are not committed.

| Surface / symptom | Root cause | Fix | Regression test |
|:---|:---|:---|:---|
| SettingsHub People page empty: `PageViewClipper` measured `0 x 508`, its `ScrollingFrame` and every player row `0` wide | Hidden `GuiObject` subtrees were skipped entirely by the layout, so `HubBar.AbsoluteSize.X` read `0` while the menu was closed; `SettingsHub` sizes the page from that read | Resolve every object child, including invisible ones, for `AbsolutePosition`/`AbsoluteSize`/`AbsoluteRotation`; hidden nodes are not layout items, paint, or hit targets | `hidden_objects_keep_observable_absolute_geometry` |
| People row names absent; avatar squares outlined but empty | Unwrapped text lines taller than the label were dropped, text on a zero-size (`0 x 0`) label was skipped, and glyphs were clipped to the label's content rectangle. Core UI name labels are zero-height by design and rely on overflow | Keep all explicit lines for unwrapped text; draw text regardless of the object's area; no self clipping (ancestor scissor only) | `unwrapped_text_overflows_its_own_label_bounds` |
| `AutomaticCanvasSize` mismatch for anchored children | The manual-canvas content extent used `Position + Size` and ignored `AnchorPoint` | Measure the child's rendered rectangle | `sf1_through_sf4_scrolling_frames` (anchor case) |
| "Too-wide text tracking" at large `TextSize` (place title, topbar) | Shaped runs scaled `unitsPerEm` to pixels while the rasteriser and per-character metrics scaled the font's ascent-to-descent line height. Glyphs were the right size and advances 1.26x too wide for BuilderSans | Shaping now uses the same line-height scale as `ab_glyph`; `TextSize` remains a line height | `advance_scales_hmtx_by_the_line_height_exactly_once`, `builder_sans_advances_and_glyphs_share_the_line_height_scale` (ignored, local cache) |
| Cloud Play snackbar renders as a white vertical pill at bottom centre (`590,592`–`618,700`), with a zero-width title | Instance: `CoreGui.InExperienceCloudPlay.TransientUIOverlay.Snackbar`. The outer snackbar and its `Content`/`Title` form an `AutomaticSize` flex row whose `Fill` items shrank against the tentative zero width during measurement, so the row collapsed to icon width and the title got width 0 | Flex measurement now uses basis sizes (intrinsic sizing) and distributes free space only in the real layout | `flex_fill_items_keep_their_basis_during_automatic_measurement` |
| Steady GUI layout rose from about 2.4 to 7.0 ms per frame after hidden geometry became observable (140-frame release headless run) | Invisible subtrees were resolved completely, including paint-only text shaping, rich-text parsing, image placement and corner/stroke geometry, every frame. Hidden pages are most of the CoreScripts GUI tree | Resolve invisible subtrees for geometry only: `finish_object` skips paint data for resolved-invisible nodes, and layout item inputs are built only when the parent has a layout. Automatic-size text measurement is retained, so hidden `AbsoluteSize` is unchanged | `hidden_text_is_not_shaped_for_painting`, `hidden_automatic_text_still_measures_its_bounds`; A/B same binary pair: layout median 6.85 ms → 2.86 ms, frame captures pixel-identical |
| Thin 1 px boxes around invisible frames | The legacy border was created whenever `BorderSizePixel > 0`, even with a fully transparent background, and always drawn inset regardless of `BorderMode` | Suppress the border at `BackgroundTransparency = 1`; map `BorderMode` to Outline/Middle/Inset band placement | `legacy_borders_respect_background_transparency_and_mode` |
| Notification toast paints over the SettingsHub tabs | The toast `ScreenGui` declares `DisplayOrder = 9` and `OnTopOfCoreBlur`; the core `RobloxGui` layer is order `0`, and core layers keep their relative `DisplayOrder` above the reserved core band | Faithful stacking; no layout change. The toast body is the Luobu warning, which should be gated by the platform/region flags (flag-parity owner) | n/a |
| Leaderboard takes the touch presentation: a local-player row above the "People" header | The desktop host reported `UserInputService.TouchEnabled = true` at boot, so `PlayerList` selected its small-touch layout | The host now boots with desktop capabilities (`TouchEnabled`/`TouchScreenEnabled` false) and upgrades them only when a touch is observed or `--touch` is passed | `input_capabilities` tests, `InputTranslator` touch test |
| Tab leaderboard absent in early captures | `CoreGui.PlayerList` mounts late in the session; before it mounts the layer is an empty `ScreenGui` | No engine change; captures wait longer and the list is part of the compare set | n/a |
| Settings pages sit flush under the tab divider; the page view's `UIPadding` top `5` had no effect | Manual children ignored `UIPadding`; only layout slots and text used the content origin | A manually positioned child's origin is the padded content origin | `g9_ui_padding_insets_manual_children` |
| Chat input bar 8 px past the chat window's right edge, send button half outside the bar; escape-menu Leave/Respawn/Buy Robux rows 40 px wider than the drawer and sliced at its right edge | Child `Size`/`Position` scale components resolved against the parent's `AbsoluteSize`, so `UIPadding` shortened only the origin: a scale-1 child took the full parent width and a `Position = 1` anchor landed at `parent right + left padding` | Resolve child scales against the padded content rectangle; `UIListLayout` items and manual children now fill the content box and anchors land inside it | `g9_ui_padding_insets_manual_children`, `padded_content_is_the_child_coordinate_space`, `list_items_fill_the_padded_content_width`, `automatic_size_adds_padding_around_offset_children`, `ui_scale_composes_with_padded_content`, `padded_clipping_keeps_descendants_inside_the_content_box`, `script_reads_content_sized_geometry_under_uipadding` |
| Legacy pages render tiny text: Help section titles and People name labels at `8 px` | `FontSize`/`TextSize` and `Font`/`FontFace` were not linked, so CoreScripts that set only the deprecated `FontSize`/`Font` enums left `TextSize = 8` and the default face. The script property path also did not derive the legacy enum reads | Added the two linked views in the property path (set and derived get) and resolve legacy-only values on file import | `font_aliases_write_the_authoritative_properties`, `legacy_file_font_properties_fill_the_modern_ones` |
| Bottom action-bar hint icons and labels overlap neighbours | The labels are auto-sized around the raw localization keys (`CoreScripts.InGameMenu.*`); those strings are several times longer than the translated button labels, so the flex row is wider than each button. The layout itself centres and orders the row correctly | Localization/flag owners supply the localized strings; no layout change | n/a |
| Core UI inset is `40` while the legacy topbar is `36` high | `DEFAULT_TOPBAR_HEIGHT` boots at `40`; the pinned legacy bar reports no `SetTopbarInset` update | Topbar/inset parity owner | n/a |

Remaining text-measurement gap: `TextService:GetTextSize` in `rbx-script` still
estimates widths as `0.55 em` per glyph and a `1.2 * TextSize` line height
instead of asking the font registry. The GUI layout and `TextBounds` use the
real face metrics, so labels themselves are correct; a script that sizes a row
from `GetTextSize` can still disagree with the rendered label. Routing that
call through `Engine::gui_font` is the follow-up; the API is client-only and
already has the provider seam.
