# GUI images, textures and icon text

Status: implemented. This document is the behavioural contract for how the
engine turns a GUI object's image reference into decoded pixels on screen, how
the 2D overlay samples and clips them, and how icon-font text becomes a single
substituted glyph. Geometry (source rectangles, `ScaleType`, nine-slice, tile
sizes) is `docs/spec/gui-layout.md` section 8; this document covers the path
from the reference to the drawn texels and the text clip that is part of the
same overlay pass.

## 1. Scope

In scope:

- resolving `ImageLabel`/`ImageButton` content references from the content
  directory and the official client package cache, including
  `rbxasset://textures/...` and LuaPackages sprite sheets;
- `rbxassetid://` images through the asset manifest and remote delivery that
  already exist in `docs/spec/assets.md`;
- the overlay texture record (one RGBA8 texture per content key), its size,
  sampling and batch key;
- `ImageRectOffset`/`ImageRectSize`, `ImageColor3`, `ImageTransparency`,
  `ScaleType`, `SliceCenter`, `SliceScale`, `TileSize`, `ResampleMode`,
  rotation and rounded corners as they reach the renderer;
- clipping images and text by the object, by `ClipsDescendants` and by
  `CanvasGroup`;
- icon text: family descriptors at a package URI, OpenType GSUB ligature
  shaping and glyph-id rasterisation.

Out of scope:

- the image file formats and decoders (`docs/spec/assets.md`);
- the 3D scene, lighting and post chain (`docs/spec/render.md`);
- Roblox's own texture atlas packing, mip generation and sampler state beyond
  what is observable from the captures;
- `CanvasGroup`'s render-to-texture resolution/softening and full group
  transparency (open questions 1 and 2).

## 2. Sources

| ID | Source | Use |
|:--|:--|:--|
| S1 | Roblox Creator Hub, `ImageLabel` and `TextLabel` pages: <https://create.roblox.com/docs/reference/engine/classes/ImageLabel>, <https://create.roblox.com/docs/reference/engine/classes/TextLabel> | Property meanings, `ResampleMode` values, text clipping to the object |
| S2 | Roblox API Reference (community-generated, public): <https://robloxapi.github.io/ref/class/ImageLabel.html> and `Enum.ResampleMode` | Enum values and defaults where the prose omits them |
| S3 | `rbx-reference/114-ingame-default.png` and the other captures described in `docs/spec/ui-reference.md` | What the real topbar's images and icon glyphs look like at a known viewport |
| S4 | Live observation of the pinned CoreScripts source tree in the git-ignored cache (`player play --headless --corescripts roblox`) | The exact `rbxasset://` references the core UI sets and the resulting decoded sizes |

The captures and the Roblox source tree are local only. Their measurements
are comparison data; no image, font or sprite sheet is committed.

## 3. Content reference resolution

`ImageLabel.Image` / `ImageContent` is a `Content` value. The engine resolves
it with the same content store every other asset uses
(`docs/spec/client-content.md` section 4):

1. a `--content-dir` `rbxasset/` overlay;
2. the `--content-dir` itself;
3. the unpacked official client packages: `content/`, `PlatformContent/pc/`
   and `ExtraContent/`, fetching the package that can contain the path when
   package fetching is enabled;
4. for `rbxassetid://`, the local asset manifest and the remote delivery path
   in `docs/spec/assets.md`.

Observed core-UI references (S4):

| Reference | Decoded size | Notes |
|:--|:--|:--|
| `rbxasset://textures/ui/TopBar/iconBase.png` | 32x32 | circular button plate |
| `rbxasset://textures/ui/TopBar/coloredlogo.png` | 24x24 | logo inside the plate |
| `rbxasset://textures/ui/TopBar/moreOff.png` | 24x24 | overflow glyph |
| `rbxasset://textures/ui/InspectMenu/x.png` | 23x23 | close glyph |
| `rbxasset://LuaPackages/Packages/_Index/FoundationImages/FoundationImages/SpriteSheets/img_set_1x_1.png` | 512x512 | sprite sheet; `ImageRectOffset`/`ImageRectSize` select a 17x17 icon |

The sprite sheet path resolves from `ExtraContent/LuaPackages/...` in the
package cache, so FoundationImages' `rbxasset://LuaPackages/...` references need
no special case. Each icon is one `Slice` image with a 17x17 source rectangle
and an `8,8,8,8` slice centre; the overlay sees nine placements per icon.

An unresolved or failed reference draws **nothing**: no placeholder, no
coloured box, and no network request from the renderer. The object's
background, border and layout geometry remain. This is observable by pointing
`Image` at a missing file and comparing frames.

`ContentImageSize` is written from the decoded image and read by the layout to
derive the default source rectangle. While the image is loading or failed it
is zero and the label's image draws nothing; `ImageRectSize` remains the
fallback documented in `gui-layout.md` section 8.1.

## 4. Overlay textures

The overlay owns a texture table keyed by the content key, not by the object:

- one decoded RGBA8 texture per distinct key, at the image's native pixel size;
- an overlay texture handle is allocated on first successful decode and
  reused for every command with that key, so repeated icons share one texture;
- the texture is uploaded once and not re-read from the store while the key
  stays cached;
- the texture's native size is passed with every image command and normalises
  the source rectangle to UV coordinates. `ImageRectOffset`/`ImageRectSize`
  are already in that pixel space.

The integration seam is the caller-owned texture handle plus the image asset
resolver: a run without a resolver supplies no pixels and the overlay drops
image commands. This is also what the headless path uses; it never invents a
placeholder.

Text uses a separate single-channel glyph atlas uploaded from the glyph
cache's coverage pixels.

## 5. Sampling

`ImageLabel.ResampleMode` (S1, S2):

| Value | Filter |
|:--|:--|
| `Default` (0) | linear magnification and minification |
| `Pixelated` (1) | nearest-neighbour magnification and minification |

Both clamp to the texture edge. `ResampleMode` does not change geometry,
colour, transparency or the source rectangle. Because the sampler is part of
the texture binding, two image commands with the same texture but different
`ResampleMode` are separate batches even when their scissor rectangles match.

The property defaults to `Default` when absent or unknown. `TextLabel` text is
always sampled with the glyph atlas's linear filter; the icon font is drawn
through the same text path as ordinary text.

## 6. Clipping

Three independent clips apply, in this order:

1. **The object's own shape.** An image is clipped to its element quad
   (`ImageDraw::clip`). `Crop` and partial `Tile` placements extend past the
   element and are cut by it. `UICorner` rounds the same clip.
2. **Ancestor `ClipsDescendants`.** The layout emits one clip region that is
   the intersection of every clipping ancestor's shape; the overlay applies it
   to image and text commands alike.
3. **`CanvasGroup`.** A `CanvasGroup` is a `GuiObject` that clips its
   descendants. The engine maps it to the frame drawing path and treats it as
   `ClipsDescendants = true`. Its `BackgroundColor3`/`BackgroundTransparency`
   draw like a frame's. `GroupTransparency` is composed down the subtree and
   multiplies every draw's alpha (open question 2); the clips still apply.

Text has its own content clip. A `TextDraw` carries the label's content
rectangle (after padding, scrolling and alignment) as a rotated rectangle with
the object's rounded corners. Every glyph, underline, strikethrough and
highlight is masked to it. Consequences, all observable:

- `TextTruncate = None` with text wider than the label clips at the content
  rectangle instead of bleeding over neighbouring objects;
- a wrapped line longer than the available width is clipped the same way;
- `MaxVisibleGraphemes` removes glyphs but does not shrink the clip;
- an ancestor clip still applies on top, so a label inside a clipping frame
  cannot draw into the frame's margin.

`TextBox` caret and selection highlights are rectangles in the same content
space and are clipped by the ancestor clip, not by the text content clip.

## 7. Icon text and OpenType ligatures

Builder Icons ships a family descriptor at
`rbxasset://LuaPackages/Packages/_Index/BuilderIcons/BuilderIcons/BuilderIcons.json`
with `loadStrategy = sameFamilyOnly` and Regular/Filled faces. The core
components set `TextLabel.Text` to the ligature name (`speech-bubble-align-center`,
`chevron-small-left`, `hammer-code`, …) and `FontFace` to that descriptor.

The engine:

1. resolves a family from **any** `rbxasset://...json` reference, not only
   `rbxasset://fonts/families/<Stem>.json`;
2. selects the face by weight/italic as `docs/spec/client-content.md` section
   6.3 describes;
3. when the selected face maps every character of the run to a glyph, shapes
   the whole run with the font's OpenType GSUB `liga` and `rlig` features;
4. measures `TextBounds`, line widths, alignment and the `TextScaled` fit test
   with the shaped run advance;
5. draws the substituted glyph ids, rasterised from the face that shaped the
   run.

Observed values (S4, Builder Icons Regular):

| Text | Shaped glyphs | Advance at 24 px |
|:--|:--|:--|
| `speech-bubble-align-center` | 1 | 24 |
| `chevron-small-left` | 1 | 24 |

Per-character placement would draw the literal name; the shaping path is what
makes the icon appear. A run the selected face cannot cover (for example an
emoji mixed into an icon name) is not shaped: the layout sums per-character
advances and the renderer places each character through the fallback chain.
The measured width and the drawn glyphs always use the same path, so
`TextBounds` remains the drawn extent.

Other text properties used by the core UI are already in `gui-layout.md`
section 7: `TextWrapped`, `TextTruncate` (`None`/`AtEnd`/`SplitWord`),
`TextScaled`, rich-text runs, `MaxVisibleGraphemes`, alignment and rotation.
Shaping participates in all of them through the run width.

## 8. Reference observations

At 1280x720 the real client's in-game topbar (S3) shows a round plate with the
logo, then chat and menu glyphs drawn as white icon-font glyphs on dark
circular plates. Before shaping, rustblox's headless capture drew the literal
ligature names across the whole bar; unresolved image references drew
background boxes. After the image resolver and shaping paths above:

- the logo plate and chat plate draw their `iconBase`/`coloredlogo` textures
  from the client package cache;
- the chat and overflow controls draw one icon glyph each at the label's
  requested size, centred in its plate;
- the literal names no longer appear;
- the FoundationImages sprite sheets draw with their `ImageRectOffset`/
  `ImageRectSize` and slice centre.

The capture comparison is local (`target/` and `rbx-reference/`); no pixels are
committed.

## 9. Open questions

1. **Bindless vs per-texture bindings.** The overlay binds one texture view at
   a time and groups consecutive commands into batches. The real client's
   texture-array/bindless layout is not observable from captures; batching
   order and sampling behaviour are, and they are what this document fixes.
2. **`CanvasGroup.GroupTransparency` and render-to-texture.** A CanvasGroup
   renders its subtree through a texture with `GroupTransparency` applied to
   the flattened result. The engine clips the subtree and composes
   `GroupTransparency` into each descendant draw's alpha; overlapping
   semi-transparent children therefore blend individually instead of through a
   flattened intermediate texture. The exact interaction with `UICorner` and
   nested groups needs a capture series.
3. **`ResampleMode` and mip levels.** `Pixelated` is nearest on both filters.
   Whether the real client also disables mip sampling (and at which
   `ImageRectSize` magnifications) is not distinguishable in the kept
   captures.
4. **Texture atlas packing.** The client may pack several GUI images into one
   texture array page. The observable contract is source-rect UV mapping and
   sampling; packing is an implementation choice.
5. **Sprite sheet resolution variants.** `getResolutionScale` selects
   `img_set_1x_*` on the pinned 1.0-scale capture. Higher-scale sets
   (`2x`/`3x`) are unverified on this host; the resolution order is the same.
6. **Wrapping and truncation run before shaping.** Line filling and
   `TextTruncate` cut measured grapheme clusters by their per-character
   advances; complete runs are shaped afterwards. A ligature name in a label
   narrow enough to wrap or truncate can therefore be split before
   substitution. Core UI icon labels are neither wrapped nor truncated, so the
   observed icons are unaffected; a shape-aware line breaker is future work.
7. **`OpenTypeFeatures`.** The reflected property exists, but custom feature
   tags do not reach the shaper; ligatures and kerning are always enabled.
   No pinned CoreScript sets it on an icon label.
