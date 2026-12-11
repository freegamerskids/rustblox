# Official client content packages and fonts

Status: implemented. This document is the behavioural contract for the
runtime source of `rbxasset://` content and of the fonts the GUI lays out and
draws. It describes what is observable: the deploy manifest, the package
cache layout, the resolution order, the font-family data format, face
selection and the metric contract. It never describes how Roblox's own code
implements any of it.

## 1. Scope

In scope:

- resolving the pinned Windows deploy hash and fetching the deploy package
  manifest;
- downloading the content packages a reference needs, verifying them against
  the manifest, and unpacking them into the git-ignored package cache;
- the mapping from package file names to `content/`, `PlatformContent/pc/`
  and `ExtraContent/` directories, including the archives' backslash entry
  names and leading root markers;
- the `rbxasset://` resolution order: explicit `--content-dir`, then the
  unpacked package cache, then an on-demand package fetch;
- exposing the `ExtraContent` root for the CoreScripts host, including
  `ExtraContent/LuaPackages`;
- font-family JSON, `Font`/`FontFace` family resolution, Builder Sans and
  Builder Icons, weight and italic selection and fallback chains;
- the shared metrics used by `TextBounds` and by glyph rasterisation,
  including run shaping with OpenType GSUB ligatures;
- the player flags and their defaults.

Out of scope:

- Roblox account authentication and any web API other than the two public
  setup endpoints named in section 3;
- asset delivery for `rbxassetid://` (that is `docs/spec/assets.md` section
  5.5);
- complex text shaping beyond ligatures: bidirectional reordering, grapheme
  cluster shaping across fallback faces and font-variant substitution are not
  implemented in this release (open question 4);
- the GPU glyph atlas and overlay equations (`docs/spec/rendering.md`);
- the CoreScripts/LuaApp boot protocol itself; this document only supplies
  the content roots and fonts it consumes.

No Roblox asset, font, texture, sound or Lua byte is stored in the
repository. The cache directory is git-ignored and `scripts/check.sh`
rejects tracked content trees.

## 2. Sources

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Setup CDN deploy manifest, `https://setup.rbxcdn.com/version-70bb79661b974de9-rbxPkgManifest.txt` | package names, MD5, packed and unpacked sizes |
| S2 | Client settings CDN, `https://clientsettingscdn.roblox.com/v2/client-version/WindowsPlayer` | the current Windows deploy hash |
| S3 | Roblox Creator Hub, `Enum.Font`, <https://create.roblox.com/docs/reference/engine/enums/Font> | the legacy font enum and its role |
| S4 | Roblox Developer Forum, "Introducing Builder Font + Deprecating Gotham and Arial", <https://devforum.roblox.com/t/introducing-builder-font-deprecating-gotham-and-arial/2868222> | Builder Sans as the current UI family |
| S5 | `docs/spec/assets.md` sections 4 and 11 | `rbxasset://` canonicalisation, content-directory precedence and the existing flags |
| O1 | Observed from the S1 archives and a local client installation | the package-to-directory map, archive entry separators, family JSON fields and face references |

The mapping in section 5 is a property of the published archives: the entry
names and their relative paths were inspected, and the resulting directories
match a normal Windows installation. No code was consulted.

## 3. Pinned version and manifest

### 3.1 Pin

This build targets one client version. The pin is recorded in
`rbx_assets::PINNED_CLIENT_VERSION` and
`rbx_assets::PINNED_CLIENT_VERSION_UPLOAD`:

| Field | Value |
|:------|:------|
| version | `0.750.0.7502041` |
| Windows deploy hash | `version-70bb79661b974de9` |
| manifest URL | `https://setup.rbxcdn.com/version-70bb79661b974de9-rbxPkgManifest.txt` |

The hash was resolved once from S2. The endpoint returns JSON with a
`clientVersionUpload` field; `0.750.0.7502041` maps to
`version-70bb79661b974de9` for `WindowsPlayer`.

`ClientVersion::resolve` queries S2, accepts a response whose
`clientVersionUpload` is a `version-` hash of 8 to 64 hexadecimal digits, and
uses the JSON `version` field when present. It never changes the pin on its
own: the player uses the recorded pin unless `--client-version-upload`
overrides it.

### 3.2 Cache key

The cache directory is `<cache-root>/<key>/`, where `<key>` is:

- `0.750.0.7502041` for the pin;
- the deploy hash itself, including `version-`, for any other override whose
  human-readable version is unknown.

`<cache-root>` is `./rbx-corescripts-cache` unless `--content-cache-dir`
changes it. `--client-version-upload` accepts the hash with or without its
`version-` prefix; a malformed hash is a usage error (status 2).

### 3.3 Manifest format

S1 is UTF-8 text with CRLF or LF line endings:

```text
v0
<package file name>
<32 lowercase hexadecimal MD5>
<packed size in bytes>
<unpacked size in bytes>
... one group per package ...
```

Rules:

- the first non-empty line must be exactly `v0`;
- every following group has exactly four lines; a group cut short is an
  error;
- a package name is a plain file name: no `/`, `\`, NUL, `.` or `..`;
- the MD5 is 32 hexadecimal digits, case-insensitive on input and lowercase
  in the parsed value;
- sizes are decimal `u64`; the packed size may not exceed 512 MiB;
- duplicate package names are an error;
- a trailing empty line is ignored.

`ClientPackages` caches the raw manifest at
`<cache>/<key>/dl/rbxPkgManifest.txt`. A cached manifest is parsed again on
every run; a malformed cached manifest is treated as absent and fetched
again when fetching is enabled. The manifest and every package are requested
through the injectable `PackageTransport`; no default test touches the
network.

## 4. Package set

The source knows these packages. Any other package name in the manifest is
parsed but not used by this crate.

| Package | Unpack directory below `<cache>/<key>/` |
|:--------|:----------------------------------------|
| `content-configs.zip` | `content/configs/` |
| `content-fonts.zip` | `content/fonts/` |
| `content-models.zip` | `content/models/` |
| `content-sky.zip` | `content/sky/` |
| `content-sounds.zip` | `content/sounds/` |
| `content-textures2.zip` | `content/textures/` |
| `content-textures3.zip` | `PlatformContent/pc/textures/` |
| `extracontent-luapackages.zip` | `ExtraContent/LuaPackages/` |
| `extracontent-models.zip` | `ExtraContent/models/` |
| `extracontent-places.zip` | `ExtraContent/places/` |
| `extracontent-translations.zip` | `ExtraContent/translations/` |
| `extracontent-textures.zip` | `ExtraContent/textures/` |

The archive's entries are relative to the table's directory, not to the
version root. For example `content-fonts.zip` contains
`families\BuilderSans.json` and `BuilderSans-Regular.otf`, which become
`content/fonts/families/BuilderSans.json` and
`content/fonts/BuilderSans-Regular.otf`.

`content-textures3.zip` is a platform archive and is the reason the cache has
a `PlatformContent/pc/` root in addition to `content/` and `ExtraContent/`.
Paths such as `rbxasset://textures/studs.dds` still resolve: the platform
root is joined with the complete reference path.

### 4.1 Archive entry names

Observed archives use backslashes as separators. The unpacker normalises
every `\` to `/`. Entries that normalise to an empty path (the archive root
marker, `\`) and directory entries are skipped. Every other entry is written
under the package directory with forward-slash components.

An entry is rejected, aborting the package, when any component is `..`, a
component contains `:` or NUL, the normalised path is absolute, a component is
longer than 255 bytes, or the ZIP entry is a symbolic link. A leading
backslash is removed only as an empty component; it never makes the entry
absolute.

### 4.2 Verification

Before unpacking:

1. the response status must be `200`;
2. the body length must equal the manifest packed size exactly;
3. the MD5 must equal the manifest digest.

While unpacking:

4. the sum of the uncompressed entry sizes must equal the manifest unpacked
   size exactly; exceeding it aborts immediately, and a smaller total aborts
   at the end;
5. each written file is created at a temporary path in the destination
   directory and renamed into place, so a crash cannot leave a half-written
   asset under its final name;
6. the completion marker is written last.

A cached archive at `<cache>/<key>/dl/<package>` is reused without a request
when its length and MD5 match the manifest. A mismatching cached archive is
deleted and fetched again. A missing archive and no transport is a typed
`FetchDisabled` failure.

The completion marker is
`<cache>/<key>/.packages/<package>.ok` and contains:

```text
md5=<lowercase hex>
unpacked=<decimal size>
```

The marker is valid only when both fields match the current manifest entry.
A package with a missing or stale marker is unpacked again from the cached or
fetched archive, overwriting files.

### 4.3 Request budget

One source makes at most 32 transport requests
(`MAX_PACKAGE_REQUESTS`). One manifest request plus one request per package
counts against it. Exhausting the budget is a typed `BudgetExhausted`
failure. Downloads are serial; there is no concurrency and no retry policy
beyond the transport's own timeout. The production transport has a 60 second
timeout, follows the CDN's redirects, sends
`rustblox/0.1 (+https://github.com/freegamerskids/rustblox)` and never sends
credentials.

## 5. `rbxasset://` resolution

A normalized `rbxasset://<path>` is resolved in this order. The first hit
wins.

1. **User overlay:** `<content-dir>/rbxasset/<path>`.
2. **Content directory root:** `<content-dir>/<path>`. This lets
   `--content-dir` name an extracted official client content root directly.
3. **Unpacked package cache:** for each root in the order
   `<cache>/<key>/content/`, `<cache>/<key>/PlatformContent/pc/`,
   `<cache>/<key>/ExtraContent/`, try `<root>/<path>`.
4. **On-demand package fetch:** choose the candidate packages for the path's
   first component, ensure each in order, and repeat step 3 after each one.
   If a package was already complete and the path is still absent, the next
   candidate is tried.

Step 1 and step 2 both use the existing content-directory rules: the file
must exist, be a regular file, and remain inside the canonical directory
after symlink resolution. Step 3 canonicalises the candidate and requires it
to remain inside its root.

`<content-dir>` is the existing `--content-dir` or its default
`<place-directory>/content`. The package cache is used only when no user copy
exists. A missing reference returns the normal "missing" load failure; no
magic placeholder is produced.

### 5.1 Candidate packages by first path component

The first component is matched case-insensitively.

| First component | Candidate packages, in order |
|:----------------|:-----------------------------|
| `fonts` | `content-fonts.zip` |
| `textures` | `content-textures2.zip`, `content-textures3.zip`, `extracontent-textures.zip` |
| `sounds` | `content-sounds.zip` |
| `sky` | `content-sky.zip` |
| `configs` | `content-configs.zip` |
| `models` | `content-models.zip`, `extracontent-models.zip` |
| `LuaPackages` | `extracontent-luapackages.zip` |
| `places` | `extracontent-places.zip` |
| `translations` | `extracontent-translations.zip` |
| anything else | none |

Paths with no candidate package are cache lookups only. For example the first
`textures` lookup may download `content-textures2.zip`, not find the file,
then download `content-textures3.zip` because the file is a platform
texture. The observed overlap between `content-textures2.zip` and
`extracontent-textures.zip` is byte-identical, so their relative order does
not change the bytes returned.

### 5.2 `ExtraContent` for the CoreScripts host

`ClientPackages::extra_content_root` returns
`<cache>/<key>/ExtraContent`. `ContentConfig::extra_content_root` and
`ContentHost::extra_content_root` expose the same path without requiring the
packages to be unpacked yet. The font source's family-stem listing and any
`rbxasset://LuaPackages/...` reference cause
`extracontent-luapackages.zip` or `content-fonts.zip` to be fetched on
demand, so a CoreScripts host can read:

- `ExtraContent/LuaPackages/Packages/...` images and fonts through
  `rbxasset://LuaPackages/Packages/...`;
- any other `ExtraContent` file through `rbxasset://<path>` because the
  `ExtraContent` root is part of the search order.

`--corescripts-dir` keeps its existing meaning: a user-supplied directory of
`.luau` core scripts. It is not the package cache and is not required to use
these content roots.

## 6. Fonts

### 6.1 Family descriptors

A family is a JSON object. Fields not listed are ignored.

```json
{
  "name": "Example Sans",
  "loadStrategy": "familyFallback",
  "faces": [
    {
      "name": "Regular",
      "weight": 400,
      "style": "normal",
      "assetId": "rbxasset://fonts/ExampleSans-Regular.otf"
    },
    {
      "name": "Bold",
      "weight": 700,
      "style": "normal",
      "assetId": "rbxasset://fonts/ExampleSans-Bold.otf"
    }
  ]
}
```

- `name` is required and non-empty. It is the display name, not necessarily
  the file stem.
- `loadStrategy` is optional. `"sameFamilyOnly"` (case-insensitive, also
  accepted with `_` or `-` separators) means the family never falls through
  to another family for a missing glyph. Every other value, including a
  missing field, means `familyFallback`.
- `faces` is required and must contain at least one usable face.
- A face's `name` is optional; an empty name becomes `"<family> <weight>"`.
- `weight` is optional, 1 through 1000; an invalid or missing value is 400.
- `style` is optional, `normal` or empty for upright, `italic` or `oblique`
  for slanted. Any other style makes the face unusable.
- `assetId` is required and must contain `://`. A face with an empty or
  non-URI reference is skipped.
- Faces keep document order; that order is the final tie-breaker.

A descriptor with no name, invalid JSON, or no usable face is unavailable.
The registry treats an unavailable family as absent; it does not fail the
whole font set.

### 6.2 Family references

`Font.Family` (and the richer `FontFace.Family`) accepts:

- `rbxasset://fonts/families/<Stem>.json`: read the family descriptor at that
  URI (percent-decoded) and use its faces. The descriptor is read; it is not
  just a spelling of the stem. This supersedes the older behaviour in
  `docs/spec/assets.md` section 8.6.
- Any other `rbxasset://...json` reference: read and parse that file as a
  family descriptor. Builder Icons names
  `rbxasset://LuaPackages/Packages/_Index/BuilderIcons/BuilderIcons/BuilderIcons.json`,
  which is not under `fonts/families`, so a `FontFace` naming the package file
  must resolve its family. A reference that is not a readable descriptor is
  unresolved.
- A plain family name, tried in this order:
  1. the name as a stem (`<name>.json`);
  2. the name with whitespace removed;
  3. the name with all non-alphanumeric characters removed;
  4. the descriptor display names and stems listed by the source, matched
     case-insensitively.
- A comma-separated list of alternatives. Each alternative is tried in order;
  an empty alternative is skipped. An alternative containing `://` is read
  when it names a family descriptor and is otherwise unresolved.
- When no alternative resolves, the default chain is used.

The default chain is `BuilderSans`, `SourceSansPro`, `LegacyArial`, `Arimo`,
`Roboto`. The first one whose descriptor yields at least one parsed face is
the default family. For the pinned packages this is Builder Sans.

The source lists family stems from:

1. `<content-dir>/rbxasset/fonts/families/*.json`;
2. `<content-dir>/fonts/families/*.json`;
3. the unpacked `content-fonts.zip` directory (`content/fonts/families/`),
   ensuring that package is fetched first when fetching is enabled.

### 6.3 Face selection

Within a family, faces are ranked by:

1. exact italic match first (an upright request prefers upright faces; an
   italic request prefers italic faces);
2. absolute weight distance from the requested weight;
3. heavier face on a tie;
4. document order.

The first ranked face is the selected face. A request for weight 900 on a
family with only 400 and 700 therefore selects 700. An upright request never
selects an italic face while any upright face exists.

### 6.4 Fallback chain and glyph coverage

The face chain is:

1. the selected face of the requested family, then that family's other faces
   in the same ranking order;
2. when the family's strategy is `familyFallback`, the selected and other
   faces of each family in the default chain, in chain order;
3. duplicates are removed by `assetId`, so a face reachable from two
   descriptors is tried once.

For each character, the first face in the chain with a non-zero glyph id is
used. If no face has the character, the character has no package font: the
player delegates the whole cluster to the platform font set, and if that is
also unavailable uses a synthetic half-em advance and draws no glyph.

A missing glyph never aborts layout. It is not replaced by a visible box or
placeholder.

### 6.5 Builder Sans and Builder Icons

The pinned `content-fonts.zip` ships Builder Sans, Builder Extended, Builder
Mono, Arimo and the legacy families. `BuilderSans.json` declares:

| Face | Weight | Style | Asset |
|:-----|:-------|:------|:------|
| Thin | 100 | normal | `rbxassetid://...` |
| Light | 300 | normal | `rbxassetid://...` |
| Regular | 400 | normal | `rbxasset://fonts/BuilderSans-Regular.otf` |
| Medium | 500 | normal | `rbxasset://fonts/BuilderSans-Medium.otf` |
| Semi Bold | 600 | normal | `rbxassetid://...` |
| Bold | 700 | normal | `rbxasset://fonts/BuilderSans-Bold.otf` |
| Extra Bold | 800 | normal | `rbxasset://fonts/BuilderSans-ExtraBold.otf` |

The asset-id faces are not downloaded by this release because the package
source only serves setup-CDN packages, not asset delivery. A request for 100,
300 or 600 therefore falls back to the nearest shipped local weight (400 or
700). Adding `rbxassetid://` font delivery is open question 1.

Builder Icons is in `extracontent-luapackages.zip`:

- family JSON: `Packages/_Index/BuilderIcons/BuilderIcons/BuilderIcons.json`;
- faces: Regular (`BuilderIcons-Regular.ttf`) and Bold
  (`BuilderIcons-Filled.ttf`);
- `loadStrategy` is `sameFamilyOnly`, so an icon glyph that is absent from
  the icon font falls back only to the other Builder Icons face, never to
  Builder Sans.

### 6.6 Metrics and rasterisation

The same `FontRegistry` answers both metric and glyph queries:

- **Size scale:** `TextSize` is a line height. One requested pixel is
  `1 / (ascender - descender)` of the face's design units, the same scale
  `ab_glyph` uses for outlines and advances; shaping uses it too. BuilderSans
  has a line height of 1.26 em, so `TextSize = 64` measures and rasterises at
  an em square of about 50.8 px. Applying `unitsPerEm` instead would draw the
  right glyphs on 1.26x too-wide advances.
- **Advance:** for each character, take the selected face's horizontal
  advance at the requested pixel size; when two consecutive characters use
  the same face, add that face's pair kerning. The cluster advance is the sum.
  This is the fallback used when a run cannot be shaped.
- **Shaping:** when the selected face maps every character of a run, the run
  is shaped as one run using the font's GSUB `liga`/`rlig` features. The result is the substituted glyph-id sequence, its
  per-glyph pixel advances and the byte cluster of each glyph. `FontMetrics`
  gets the run advance through `shaped_advance`, so `TextBounds`, line width,
  alignment and the `TextScaled` fit test all use the shaped extent.
  Builder Icons' icon names are single long ligatures: a 20-character name is
  one glyph whose advance is the icon's em width.
- **Shaped rasterisation:** the renderer draws the glyph ids from shaping
  through `rasterize_glyph`, which consults only the face that shaped the run.
  Glyph ids are face-local; substituting a glyph of the same id from another
  face would draw a different outline.
- A run whose characters do not all resolve in the selected face is not
  shaped; layout sums per-character advances and the renderer places each
  character through the fallback chain. This is the only path where a run may
  mix faces.
- **Vertical metrics:** ascent, descent (negative) and line gap of the
  selected face.
- **Rasterisation:** the first face in the chain with an outline for the
  character. The coverage bitmap is a top-down array of `width * height`
  bytes in `0..=255`; `left` and `top` are pixel bounds relative to the pen
  origin and baseline. A space has no outline and returns no bitmap.
- **Errors:** a character with no package glyph yields `None`, never a panic
  and never a fabricated advance.

The player quantises every size to `FontSizeKey` (one sixteenth of a pixel)
before asking the registry. `PackageFonts::advance`/`shaped_advance` (used by
layout and `TextBounds`) and `PackageFonts::rasterize`/`rasterize_glyph` (used
by the glyph cache) both quantise the same way and use the same registry
instance and the same shape cache. This is the metric consistency guarantee: a
label's measured width is the sum of the advances of the glyphs the atlas
receives, including a substituted ligature.

A platform font set, when present, is the fallback provider for a face the
packages do not resolve and for a cluster with no package coverage. It is
loaded lazily; loading it does not affect the package path.

### 6.7 `TextBounds` and `TextService`

`Engine::install_package_fonts` installs one `PackageFonts` for a windowed
host. The engine's GUI layout writes `TextBounds` from that object, and
`PlayHost::gui_font` gives the same object to the window overlay. The frame
driver rebuilds the GUI with `GuiOverlay::font()`, so the measured and drawn
text cannot diverge.

The script host currently has no `TextService:GetTextSize` or
`GetTextBoundsAsync` implementation (see `docs/spec/script-api.md`). When it
gains one it must call the same `Engine::gui_font` provider, not a second font
stack. This is open question 2.

### 6.8 Missing fonts

| Situation | Observable result |
|:----------|:------------------|
| No family resolves | The platform font set is used. |
| Family resolves but a character has no glyph in the chain | The platform font set is tried for the cluster; otherwise a synthetic half-em advance and no bitmap. |
| Face asset is `rbxassetid://` (delivery not installed) | The face is skipped; the next ranked local face is used. |
| Face bytes are malformed or larger than 16 MiB | The face is skipped. |
| Package fetch fails | The reference is missing, as if no package contained it. The existing content failure path reports it; no fabricated font is drawn. |

## 7. Player flags and defaults

The flags are accepted on `run`, `session` and `play`; the last occurrence
wins and the `--name=value` form is accepted.

```text
--content-packages <on|off>     Fetch official client content packages on
                                demand (default on for play, off otherwise)
--content-cache-dir <DIR>       Client package cache (default
                                ./rbx-corescripts-cache)
--client-version-upload <HASH>  Override the pinned client deploy hash
```

- `--content-packages off` still reads the unpacked cache and any archive
  already present under `dl/`; it never opens a socket. This is the offline
  mode for a warm cache.
- `--content-packages on` requires only the same HTTPS access as the existing
  public asset fetching. It does not imply `--fetch-assets on`.
- `--content-cache-dir` is resolved against the process working directory,
  not the place directory. The directory is created on the first write.
- `--client-version-upload` is validated during argument parsing. A malformed
  value exits with status 2 before a place is opened.
- The existing `--content-dir` keeps its meaning and its precedence. It is
  never created or modified.
- A missing `--content-dir` is not an error; the package source still works.

The production host installs the package source for `player play` and for
`play --join`; the headless `run` and `session` commands leave it off by
default so their default runs remain deterministic and offline. In every
windowed `play` the engine installs `PackageFonts` after the session is
constructed and before the first presented frame.

## 8. Failure behaviour

| Failure | Result |
|:--------|:-------|
| Malformed deploy manifest | Typed manifest error; package resolution fails; the reference is missing. |
| HTTP 401/403 | Typed unauthorized/forbidden failure; never retried. |
| HTTP 429 or 5xx | Typed rate-limit/server failure; no built-in retry. |
| Body larger than the manifest packed size + 1 | Typed too-large failure. |
| MD5 mismatch | Typed MD5 failure; the archive is not written and no marker is created. |
| Size mismatch | Typed size failure; nothing is unpacked. |
| Unsafe ZIP entry | Typed unsafe-entry failure; the package aborts. |
| Request budget exhausted | Typed budget failure. |
| Filesystem error | Typed I/O failure with the path. |
| Fetching off and no cache | Typed `FetchDisabled` failure. |
| Font family JSON malformed | Family unavailable; the next alternative or default chain is used. |
| Font face malformed | Face unavailable; the next ranked face is used. |

A failed package never leaves its completion marker behind. A package that
unpacks successfully but whose files are later deleted is re-unpacked only if
its marker is missing or stale; a file deleted under a valid marker is
treated as absent, which is the normal missing-reference path.

## 9. Tests

Default tests use synthetic ZIPs, a fake `PackageTransport` and the
CC0-licensed Open Test Sans fonts in `crates/rbx-gui/testdata`; they never
touch the network or Roblox files.

Covered:

- manifest parsing, CRLF handling, bad MD5, truncated groups, duplicate and
  unsafe package names;
- ZIP entry normalisation, leading root markers, backslashes, unsafe paths
  and symlink rejection;
- package-to-directory mapping for `content/`, `PlatformContent/pc/` and
  `ExtraContent/`;
- MD5 and unpacked-size mismatch, no marker on failure;
- warm-cache reuse without requests, and the request budget shape;
- content-directory overlay winning over the directory root, which wins over
  the package cache, which fetches only the package it needs;
- family JSON fields, skipped faces, unknown styles and weights;
- weight and italic selection, display-name and comma alternatives,
  `sameFamilyOnly`;
- advance equality with a direct `ab_glyph` measurement of the same font;
- `TextLayout` bounds equality with `FontRegistry::advance`;
- `TextBounds` written by the engine and glyphs packed by the overlay both
  coming from one `PackageFonts` object.

One ignored live test, `crates/player/tests/font_live.rs`, fetches the pinned
packages, resolves `rbxasset://fonts/families/BuilderSans.json`, renders
`Hello` with real Builder Sans glyphs and writes
`target/font-check.png`:

```text
cargo test -p player --test font_live -- --ignored --nocapture
```

## 10. Open questions

1. **Asset-id font faces.** Builder Sans Thin, Light and Semi Bold and some
   third-party families reference `rbxassetid://`. This release skips them,
   so those weights fall back to the nearest local face. Should the existing
   public asset-delivery fetch be extended to font assets, and should the
   result be cached with the package cache?
2. **`TextService`.** The script host does not yet expose `GetTextSize` or
   `GetTextBoundsAsync`. The integration contract is `Engine::gui_font`;
   adding the service should consume it rather than introducing a second
   font stack.
3. **Official root precedence.** `content/`, `PlatformContent/pc/` and
   `ExtraContent/` are searched in that order. The observed overlaps are
   byte-identical, so the order is not observable today; if a future package
   set ships different copies, the official client's order needs an
   observation.
4. **Remaining shaping limits.** OpenType ligatures and GPOS kerning are
   applied for a run the selected face covers completely.
   Bidirectional reordering, combining-mark positioning across fallback faces
   and per-cluster fallback inside a shaped run are still future work; such a
   run falls back to per-character placement. `TextBounds` and the drawn
   glyphs stay consistent because both use the same shaped extent, or both
   use the per-character sum.
5. **Platform package maps on macOS, Android and Linux.** The cache uses the
   Windows map (`PlatformContent/pc/`). The pinned client is WindowsPlayer;
   another platform would need its own package map and platform root name.
6. **Manifest freshness.** A cached manifest is trusted for its cache key.
   The CDN may rotate a package under the same deploy hash only by changing
   the manifest, which is normal for a deploy. `--client-version-upload`
   selects a new key rather than overwriting an old one.
7. **Disk use.** `content-textures2.zip` and `extracontent-textures.zip`
   overlap by 78 byte-identical files. They are unpacked independently, so
   the cache holds duplicate copies. Deduplication is not implemented.
