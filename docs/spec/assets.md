# Assets, content references and the local content store

Status: draft for implementation. This file is the contract for content
resolution in rustblox: the `Content`/`ContentId` URI forms, the local store
behind them, the open formats each asset kind accepts, and the asynchronous
loading state that scripts observe.

## 1. Scope

This spec covers:

- the content-reference forms `rbxassetid://`, `rbxasset://`, `http://`,
  `https://`, `rbxthumb://`, `file://` and the project-relative
  `rbxlocal://` form defined here;
- canonicalisation of a content string, including which strings are invalid;
- a read-only local content directory with an id-to-file manifest, SHA-256
  verification, and an in-process decoded-asset cache;
- image assets from PNG, JPEG and TGA files;
- mesh assets from glTF 2.0 (`.gltf`/`.glb`) and Wavefront OBJ files;
- audio assets from WAV, Ogg Vorbis, FLAC and MP3 files;
- system fonts and the treatment of font-family URIs;
- `KeyframeSequence`/`Animation` assets stored as `.rbxm`/`.rbxmx` files;
- `MeshPart` and `SpecialMesh` mesh loading and normalisation to the unit box
  used by `rbx-render`;
- `SurfaceAppearance` PBR maps;
- `Decal`, `Texture`, `ImageLabel` and `ImageButton` images;
- `Sound` and `AudioPlayer` loading;
- the asynchronous load contract: `IsLoaded`, `ContentProvider:PreloadAsync`,
  `ContentProvider.RequestQueueSize`, `AssetFetchStatus`, the status signal and
  failure events;
- `InsertService:LoadAsset` against the local store;
- the `--content-dir` command-line option;
- the observable behaviour when an asset is missing, malformed or of the
  wrong kind;
- runtime fetching of public asset ids through Roblox's asset delivery
  service, its redirect to the CDN, the on-disk asset cache, the request
  policy, offline mode, and the `--fetch-assets` and `--asset-cache-dir`
  options (section 5.5).

Out of scope:

- authenticated, private, moderated-away or otherwise non-public assets, plus
  every web API other than the public asset-delivery route in section 5.5.1;
  there is no cookie jar and no account authentication;
- asset upload, moderation, permissions, ownership and marketplace behaviour;
- rendering equations, material response, texture sampling, mesh LOD policy
  and the GPU upload path (`docs/spec/rendering.md`);
- the audio mixer, resampling, distance attenuation and playback state machine
  (`docs/spec/audio.md`);
- animation track playback and pose evaluation (`docs/spec/tween-animation.md`);
- the byte layout of `.rbxl`/`.rbxm` and `.rbxlx`/`.rbxmx`
  (`docs/spec/formats-binary.md`, `docs/spec/formats-xml.md`);
- video, terrain, solid modelling, packages, plugins, `EditableImage`,
  `EditableMesh`, skinned meshes and mesh deformation;
- the exact decoder implementation, performance and threading; only the
  accepted inputs and decoded results are fixed;
- Studio's Asset Manager and importer tools.

The local content directory is entirely user-supplied. rustblox ships no
Roblox asset, texture, mesh, sound or font file.

## 2. Sources

### 2.1 Public documentation

The Creator Documentation snapshot is commit
`8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10), the same snapshot
used by the other specs in this directory.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, *Assets*: <https://create.roblox.com/docs/projects/assets> | The `rbxassetid`, `rbxasset`, `rbxthumb`, `rbxhttp`, `rbxtemp`, `rbxgameasset`, `http(s)` URI forms and thumbnail types |
| S2 | Roblox Creator Hub, `Content` datatype: <https://create.roblox.com/docs/reference/engine/datatypes/Content> | None, URI and object source values; `fromUri` and `fromAssetId` conventions |
| S3 | Roblox Creator Hub, `ContentSourceType` enum: <https://create.roblox.com/docs/reference/engine/enums/ContentSourceType> | `None`, `Uri`, `Object` and `Opaque` numeric values |
| S4 | Roblox Creator Hub, `ContentProvider` class reference: <https://create.roblox.com/docs/reference/engine/classes/ContentProvider> | `PreloadAsync`, `Preload`, `RequestQueueSize`, `BaseUrl`, `GetAssetFetchStatus`, the status signal, and `AssetFetchFailed` |
| S5 | Roblox Creator Hub, `AssetFetchStatus` enum: <https://create.roblox.com/docs/reference/engine/enums/AssetFetchStatus> | The five statuses and the none-to-loading-to-terminal transition |
| S6 | Roblox Creator Hub, `InsertService` class reference: <https://create.roblox.com/docs/reference/engine/classes/InsertService> | `LoadAsset` yields, returns an `Instance`, and raises on failure |
| S7 | Roblox Creator Hub, `MeshPart` class reference: <https://create.roblox.com/docs/reference/engine/classes/MeshPart> | `MeshContent`/`MeshId`, `TextureContent`/`TextureID`, `RenderFidelity`, `DoubleSided` |
| S8 | Roblox Creator Hub, `SurfaceAppearance` class reference: <https://create.roblox.com/docs/reference/engine/classes/SurfaceAppearance> | PBR map property names, `Color`, `AlphaMode`, `ResampleMode` |
| S9 | Roblox Creator Hub, `Decal` class reference: <https://create.roblox.com/docs/reference/engine/classes/Decal> | `TextureContent`/`Texture`, `ColorMapContent`/`ColorMap`, PBR map properties, `ResampleMode` |
| S10 | Roblox Creator Hub, `Texture` class reference: <https://create.roblox.com/docs/reference/engine/classes/Texture> | `StudsPerTile`, `OffsetStuds`; `Texture` inherits `Decal` |
| S11 | Roblox Creator Hub, `ImageLabel` class reference: <https://create.roblox.com/docs/reference/engine/classes/ImageLabel> | `Image`/`ImageContent`, `IsLoaded`, `ContentImageSize` |
| S12 | Roblox Creator Hub, `Sound` class reference: <https://create.roblox.com/docs/reference/engine/classes/Sound> | `SoundId`/`AudioContent`, `IsLoaded`, `TimeLength`, `Loaded` |
| S13 | Roblox Creator Hub, *Audio assets*: <https://create.roblox.com/docs/audio/assets> | The four accepted audio file formats and the mono/stereo/2.0/3.0/5.1 guidance |
| S14 | Roblox Creator Hub, *Texture specifications*: <https://create.roblox.com/docs/art/modeling/texture-specifications> | PNG, JPG and TGA as separately uploaded image formats; 4096×4096 maximum |
| S15 | Roblox Creator Hub, *PBR textures*: <https://create.roblox.com/docs/art/modeling/surface-appearance> | Map roles, channel use, OpenGL tangent-space normals, alpha modes |
| S16 | Roblox Creator Hub, `KeyframeSequence` class reference: <https://create.roblox.com/docs/reference/engine/classes/KeyframeSequence> | Sequence inheritance, `Loop`, `Priority`, keyframe methods |
| S17 | Roblox Creator Hub, `Animation` class reference: <https://create.roblox.com/docs/reference/engine/classes/Animation> | `AnimationContent`/`AnimationId` |
| S18 | Roblox Creator Hub, `ImageButton` class reference: <https://create.roblox.com/docs/reference/engine/classes/ImageButton> | `Image`/`ImageContent` and the hover and pressed image properties |
| S19 | Roblox Creator Hub, `AudioPlayer` class reference: <https://create.roblox.com/docs/reference/engine/classes/AudioPlayer> | `Asset`/`AudioContent`, `AutoLoad`, `IsReady`, `TimeLength` |
| S20 | Roblox Creator Hub, *Asset Delivery Api v2* (legacy domain reference): <https://create.roblox.com/docs/cloud/reference/domains/assetdelivery> | `GET /v1/asset` and `GET /v1/assetId/{assetId}` exist on `assetdelivery.roblox.com`; `/v1/asset` "retrieves an asset by ID ... and redirects to its download location"; the documented 401 response |
| S21 | ArchiveTeam wiki, *Roblox*, section *Asset Delivery API*: <https://wiki.archiveteam.org/index.php/Roblox> | A captured 2025-01-10 exchange: HTTP/2 `302`, `location: https://sc2.rbxcdn.com/<hash>?__token__=...`, `roblox-assetid` and `roblox-assetversionnumber` response headers; the v2 JSON shape whose `locations[].location` is also a signed `*.rbxcdn.com` URL |
| S22 | Roblox Developer Forum, *Asset Delivery API Documentation?* (topic 2623930): <https://devforum.roblox.com/t/asset-delivery-api-documentation/2623930> | The community form `https://assetdelivery.roblox.com/v1/asset/?ID={id}` returning the asset as a binary blob when the requester may fetch it |
| S23 | Roblox Developer Forum, *Creator Action Required: New Asset Delivery API Endpoints for Community Tools* (topic 3574403): <https://devforum.roblox.com/t/creator-action-required-new-asset-delivery-api-endpoints-for-community-tools/3574403> | The newer `apis.roblox.com/asset-delivery-api/v1/assetId/{assetId}` JSON `location` alternative, and the community warning that the legacy domain can change without notice |

### 2.2 Tracker reference

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | `MaximumADHD/Roblox-Client-Tracker`, `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041`, as recorded in the generated `rbx-reflection` database | Exact member names, types, tags and defaults for `ContentProvider`, `InsertService`, `MeshPart`, `SurfaceAppearance`, `Decal`, `Texture`, `ImageLabel`, `Sound`, `AudioPlayer`, `FileMesh`, `Animation`, `KeyframeSequence` and the `AssetFetchStatus` enum |

Only functional facts (names, types, enum values, tags and defaults) were taken
from the tracker. No description text is copied.

### 2.3 Format references

| Key | Source | Used for |
|:---:|:-------|:---------|
| F1 | W3C, *Portable Network Graphics (PNG) Specification, Third Edition*: <https://www.w3.org/TR/png-3/> | PNG chunks, colour types, bit depths, interlacing and alpha |
| F2 | ITU-T Recommendation T.81, *Digital compression and coding of continuous-tone still images*: <https://www.w3.org/Graphics/JPEG/itu-t81.pdf> | Baseline and progressive JPEG decoding |
| F3 | Truevision, *TGA File Format Specification, Version 2.0* (public mirror): <https://github.com/DEAKSoftware/Truevision-TGA> | TGA header, image types, origin bits, RLE packets |
| F4 | Khronos Group, *glTF 2.0 Specification*: <https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html> | `.gltf`/`.glb`, accessors, node transforms, coordinate system, UV origin, flat normals when normals are absent |
| F5 | Library of Congress, *Wavefront OBJ File Format*: <https://www.loc.gov/preservation/digital/formats/fdd/fdd000507.shtml>, and Paul Bourke, *OBJ format*: <https://paulbourke.net/dataformats/obj/> | OBJ vertex, texture-coordinate, normal and face records |
| F6 | McGill University, *Wave File Specifications*: <https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/WAVE.html> | RIFF/WAVE chunk layout, PCM and IEEE-float sample formats |
| F7 | IETF RFC 3533, *The Ogg Encapsulation Format Version 0*: <https://www.rfc-editor.org/rfc/rfc3533> | Ogg page framing and codec identification |
| F8 | Xiph.Org, *Vorbis I Specification*: <https://xiph.org/vorbis/doc/Vorbis_I_spec.html> | Vorbis identification and audio packets |
| F9 | IETF RFC 9639, *Free Lossless Audio Codec (FLAC)*: <https://www.rfc-editor.org/rfc/rfc9639> | Native FLAC stream and frame decoding |
| F10 | ISO/IEC 11172-3:1993, *Information technology — Coding of moving pictures and associated audio for digital storage media at up to about 1.5 Mbit/s — Part 3: Audio*: <https://www.iso.org/standard/22412.html> | MPEG-1 Audio Layer III bitstream and sample rate tables |
| F11 | IETF RFC 8259, *The JavaScript Object Notation (JSON) Data Interchange Format*: <https://www.rfc-editor.org/rfc/rfc8259> | Manifest syntax |
| F12 | IETF RFC 3986, *Uniform Resource Identifier (URI): Generic Syntax*: <https://www.rfc-editor.org/rfc/rfc3986> | General URI components and percent-encoding |
| F13 | IETF RFC 8089, *The "file" URI Scheme*: <https://www.rfc-editor.org/rfc/rfc8089> | Absolute local `file://` paths |
| F14 | NIST FIPS 180-4, *Secure Hash Standard*: <https://nvlpubs.nist.gov/nistpubs/FIPS/FIPS180-4.pdf> | SHA-256 |
| F15 | IETF RFC 9110, *HTTP Semantics*: <https://www.rfc-editor.org/rfc/rfc9110> | Status-code classes, redirect `Location`, conditional requests, `ETag` and `If-None-Match` |
| F16 | IETF RFC 9111, *HTTP Caching*: <https://www.rfc-editor.org/rfc/rfc9111> | Freshness lifetime and revalidation concepts used by the asset cache |

### 2.4 Internal specifications

| Key | File | Used for |
|:---:|:-----|:---------|
| R1 | `docs/spec/rendering.md` | Mesh scaling, face UVs, PBR map conventions, alpha modes, material fallbacks and system-font resolution |
| R2 | `docs/spec/audio.md` | The `Sound` loading and playback state machines, `TimeLength`, and the advanced audio objects |
| R3 | `docs/spec/tween-animation.md` | `KeyframeSequence` structure, validation, and synchronous animation resolution |
| R4 | `docs/spec/formats-binary.md` | The binary `.rbxm` container |
| R5 | `docs/spec/formats-xml.md` | The XML `.rbxmx` container |
| R6 | `docs/spec/player-run.md` | Existing `player` command-line conventions, exit statuses and help output |
| R7 | `docs/spec/dom-instance.md` | The `DataModel`, ancestry and instance identity |
| R8 | `docs/spec/frame-pipeline.md` | Frame phases and the ordering of the content phase |
| R9 | `docs/spec/script-host.md` | Yielding methods, `warn` records and script error reporting |

## 3. Terms and policy

### 3.1 Content references and keys

A **content reference** is the string stored in a `ContentId` property or the
URI of a non-empty `Content` value. A `Content` value has a source type (S3):

| Source type | Stored value | rustblox treatment |
|:------------|:-------------|:-------------------|
| `None` (0) | none | empty reference; no request |
| `Uri` (1) | string | parsed and canonicalised as in section 4 |
| `Object` (2) | object reference | already in memory; no provider request; a consumer that knows the object type may use it directly |
| `Opaque` (3) | opaque blob | unsupported; treated as missing by every consumer |

For a pair of alias properties, one holding a `Content` value and one holding
a `ContentId`, the `Content` value wins when its source type is not `None`.
Section 8 gives the exact precedence for each class.

The **canonical content key** is the stable string produced by section 4. The
provider's status map, request queue, cache lookup, signals and event
arguments all use the canonical key. Two spellings that canonicalise to the
same key share one request.

### 3.2 Kinds

Every request has one expected **kind**:

| Kind | Decoded value |
|:-----|:--------------|
| `image` | width, height and tightly packed RGBA8 pixels |
| `mesh` | indexed triangle positions, normals, UVs and bounds |
| `audio` | interleaved `f32` samples, channel count and sample rate |
| `animation` | a validated `KeyframeSequence` snapshot |
| `model` | a parsed instance tree used by `InsertService` |

A manifest entry records its kind. A consumer whose expected kind differs from
the entry's kind gets a failure; rustblox never reinterprets the bytes.

### 3.3 Resolution order and network policy

Resolution consults three sources in this order:

1. the content directory of section 5 (a manifest entry, a direct file, or the
   thumbnail fallback tree);
2. the on-disk asset cache of section 5.5.3;
3. the remote asset-delivery service of section 5.5.1, and only for
   `rbxassetid://<id>` references, only when fetching is enabled.

`rbxasset`, `rbxlocal`, `file`, `rbxthumb`, `http` and `https` references never
reach the cache or the network. `http` and `https` remain **lookup keys in the
local manifest only**, exactly as section 4.6 says. A remote URL with no
manifest entry is missing content, not a download to attempt. Thumbnails are
not generated or rendered from a model; only local or cached images are used.
`ContentProvider.BaseUrl` is stored but never used for resolution.

A present but invalid content-directory entry is authoritative: it fails the
load and does not fall through to the cache or network. Only the absence of a
local entry permits the later sources.

When fetching is disabled (`--fetch-assets off`, section 5.5.7), no socket is
opened. The cache is still read, ignoring its TTL, so previously fetched
content keeps loading. A cache miss is the typed `fetch_disabled` failure.

When fetching is enabled, resolution is deterministic for a fixed content
directory, cache directory and server state, but it is no longer a function of
local files alone. The request policy, failures and the cache layout are fixed
by section 5.5 so the observable result of one run can be replayed in tests
with a fake transport and synthetic bytes.

## 4. Content URI forms

### 4.1 Accepted forms

| Scheme | Form | Resolution target |
|:-------|:-----|:------------------|
| `rbxassetid` | `rbxassetid://<decimal id>` | a manifest entry with that id |
| `rbxasset` | `rbxasset://<path>` | `<content-dir>/rbxasset/<path>` |
| `rbxlocal` | `rbxlocal://<path>` | `<project-root>/<path>` |
| `file` | `file:///<absolute path>` | that absolute local path |
| `rbxthumb` | `rbxthumb://type=<Type>&id=<id>&w=<w>&h=<h>` | a manifest entry, or the thumbnail convention in 4.5 |
| `http`, `https` | `http://<authority>/<path>` | a manifest entry whose key is the canonical URL |
| anything else | scheme followed by `://` | parsed as an unsupported scheme and always fails |

The scheme match is ASCII case-insensitive. `RBXASSETID://1` is the same
reference as `rbxassetid://1`.

A string that contains no `://` is not a content URI, even if it looks like a
relative path. `images/icon.png`, `asset:pixel` and raw Windows paths are
invalid references rather than project-relative ones; the project-relative
form is `rbxlocal://`. `asset://pixel` does contain a scheme separator, so it
is parsed as an unsupported scheme instead.

### 4.2 Canonicalisation algorithm

Canonicalisation runs before any request is created, any status is recorded or
any manifest key is compared. It proceeds as follows:

1. Trim ASCII space, tab, carriage return and line feed from both ends.
   An empty result is the empty reference.
2. Find the first `://`. If there is none, the reference is invalid and its
   **raw key** is the trimmed string.
3. Lower-case the scheme. A scheme that is not listed in 4.1 is an
   unsupported scheme; its raw key is `<lowercase scheme>://<rest>` and any
   request for it fails.
4. Apply the scheme-specific rules in 4.3 to 4.6.
5. Reject any reference containing an ASCII control character, a raw ASCII
   space, or a malformed percent escape. For `rbxasset`, `rbxlocal` and
   `file`, percent escapes are decoded to UTF-8 before path normalisation and
   invalid UTF-8 is a rejection. For `http`, `https` and `rbxthumb`, percent
   escapes are validated and then handled by the scheme-specific rule above.
   Reject a NUL byte anywhere.

A reference rejected by one of the scheme-specific rules keeps the trimmed
original string as its key. A syntactically valid but unsupported scheme keeps
`<lowercase scheme>://<rest>`. Requesting a rejected key moves it through
`Loading` to `Failure` like any other request, so the failure is observable
through the ordinary status and event surface.

### 4.3 `rbxassetid`

The path part must be one or more ASCII decimal digits. There is no query, no
fragment and no trailing slash. Leading zeros are stripped; an all-zero id
stays `0`. The canonical key is `rbxassetid://<normalised digits>`.

`rbxassetid://0` is a valid key, not an empty reference. It resolves like any
other id and normally fails because no manifest entry exists. This matches the
common authoring use of id zero as a deliberately silent asset.

`rbxassetid://12a`, `rbxassetid://`, `rbxassetid://12/` and
`rbxassetid://12?x=1` are invalid.

The legacy default-avatar animation values use
`http://www.roblox.com/asset/?id=<id>`. The animation loader rewrites exactly
that form (and its `https://` and `roblox.com` spellings) to
`rbxassetid://<id>` before resolving it; the generic content-reference parser
keeps treating other `http(s)` strings as remote URLs. This is a runtime
compatibility rule, not a second manifest key.

### 4.4 `rbxasset`, `rbxlocal` and `file`

The rest of the string is a path. For `rbxasset` and `rbxlocal` a leading
`/` is ignored. For `file` the path must be absolute:

- Unix: `file:///tmp/a.png` names `/tmp/a.png`.
- Windows: `file:///C:/assets/a.png` names `C:\assets\a.png`.

`file://host/path` with a non-empty host is rejected. A relative
`file://a.png` is rejected; use `rbxlocal://a.png`.

Percent escapes are decoded before path normalisation, so `%2F` produces a
separator and `%20` produces a space in the file name. Each path is then
normalised:

- split on `/`;
- drop empty segments and `.` segments;
- `..` removes the previous segment; a `..` with no previous segment escapes
  the root and is rejected;
- a trailing slash disappears; a path that becomes empty is invalid;
- backslashes are literal characters on Unix and separators on Windows, but a
  URI supplied by a place should use `/` on every platform.

For `rbxasset` and `rbxlocal`, the normalised path is relative to the content
directory's `rbxasset` subdirectory and the project root respectively. A
normalised path that escapes its root after resolving symlinks is rejected.

The canonical key is `rbxasset://<normalised path>`,
`rbxlocal://<normalised path>`, or the platform's absolute `file:///` form.
Paths are case-sensitive.

### 4.5 `rbxthumb`

The rest of the string is a query string. Split it on `&`, then each item on
the first `=`. Percent-decode both sides. Unknown parameters are ignored.
When a parameter occurs more than once, the last value wins. The required
parameters are:

| Parameter | Meaning |
|:----------|:--------|
| `type` | one of the thumbnail types in the table below; matched case-insensitively |
| `id` | one or more decimal digits; leading zeros are stripped |
| `w`, `h` | positive decimal pixel dimensions |

The canonical key is always
`rbxthumb://type=<CanonicalType>&id=<digits>&w=<w>&h=<h>` in that order.
The size must be one of the documented pairs:

| Type | Supported sizes (`w`×`h`) |
|:-----|:--------------------------|
| `Asset` | 150×150, 420×420 |
| `Avatar` | 48×48, 60×60, 100×100, 150×150, 180×180, 352×352, 420×420, 720×720 |
| `AvatarBust` | 50×50, 60×60, 75×75, 100×100, 150×150, 180×180, 352×352, 420×420 |
| `AvatarHeadShot` | 48×48, 60×60, 100×100, 150×150, 180×180, 352×352, 420×420 |
| `BadgeIcon` | 150×150 |
| `BundleThumbnail` | 150×150, 420×420 |
| `FontFamily` | 1200×80 |
| `GameIcon` | 50×50, 150×150 |
| `GamePass` | 150×150 |
| `GameThumbnail` | 256×144, 384×216, 480×270, 576×324, 768×432 |
| `GroupIcon` | 150×150, 420×420 |
| `Look` | 150×150, 150×200, 150×225, 180×180, 250×250, 300×450, 352×352, 420×420, 720×720 |
| `Outfit` | 150×150, 420×420 |

An unknown type or an unsupported size pair is an invalid reference. The type
names and sizes come from S1.

A thumbnail key resolves in this order:

1. a manifest entry whose canonical id is the thumbnail key;
2. `<content-dir>/thumbnails/<CanonicalType>/<id>_<w>x<h>.<ext>`, trying the
   extensions `.png`, `.jpg`, `.jpeg`, `.tga` in that order and taking the
   first existing file;
3. the public thumbnails API, when a remote manager with network enabled is
   installed: `https://thumbnails.roblox.com/v1/{users|assets|games}/...`
   returns a JSON `data[0].imageUrl` for the first `state == "Completed"`
   row, and that image URL is fetched from the CDN. The user families
   (`AvatarHeadShot`, `Avatar`, `AvatarBust`), `Asset` and `GameIcon` (the
   `GameId`/universe id) are supported; a type the public API does not expose
   by id is a typed failure.

The API response is never committed or cached as JSON; only the image bytes
enter the fetch cache. Thumbnail entries share the fetch manager's request
budget, retry policy, TTL and disk cache, keyed by a namespaced hash of the
canonical `rbxthumb://` reference so a thumbnail id can never collide with an
`rbxassetid://` entry. Offline, a key with no local entry fails and the
consumer draws its own fallback (the CoreScripts' `LoadableImage` renders the
default-user silhouette).

A thumbnail image from any source whose decoded dimensions are not exactly
`w`×`h` is a failure. Thumbnails are always `image` kind.

### 4.6 `http` and `https`

The rest of the string must contain a non-empty authority. The fragment
(`#...`) is removed. The scheme is lower-cased; the authority, path and query
are preserved byte-for-byte. The canonical key is
`<scheme>://<authority><path>[?<query>]`.

Raw spaces and control characters are rejected; a URL with a space must
percent-encode it. No other URL normalisation is applied: host case, percent
escape case, default ports and dot segments are compared exactly as written.
This keeps manifest keys predictable and avoids inventing a URL-normalisation
policy the original engine does not expose.

A URL is resolved only by an exact manifest entry. With no entry it is missing
content. Nothing is fetched.

### 4.7 Unsupported schemes

`rbxhttp`, `rbxgameasset`, `rbxtemp` and every other scheme fail with the
reason category `unsupported_scheme`. They are canonicalised only to
`<lowercase scheme>://<rest>` so that status queries and failures are stable.
`rbxhttp` is not rewritten through `ContentProvider.BaseUrl`, and
`rbxgameasset` is not searched by name.

### 4.8 Font families are not content references

The `Font` datatype is not resolved through the content provider. Its
`family` field is handled by section 8.6. A font-family string that looks like
a URI does not create a request and does not affect `RequestQueueSize`.

## 5. The local content store

### 5.1 Directory layout

A content directory has this optional layout:

| Path | Required | Meaning |
|:-----|:---------|:--------|
| `manifest.json` | no | id-to-file map and hashes |
| `rbxasset/` | no | direct tree for `rbxasset://` references |
| `thumbnails/` | no | direct fallback tree for `rbxthumb://` references |
| any other file or directory | no | referenced by manifest `path` fields |

`manifest.json` is optional. Without it the store has no id, thumbnail or
remote entries, while `rbxasset://`, `rbxlocal://` and `file://` still resolve
directly. A missing `manifest.json` is not an error.

The content directory is read-only. rustblox never creates, modifies, deletes
or locks a file inside it. Decoded assets are cached in memory only. Fetched
remote bytes use a separate cache directory (section 5.5.3), never the content
directory.

The `<content-dir>/rbxasset/` tree is how a user supplies files that would
otherwise live in the original application's content folder. rustblox bundles
none of them. `rbxasset://textures/face.png` resolves from
`rbxasset/textures/face.png` in the content directory first; when that misses,
the official client package source is consulted (`client-content.md`), and
then the unpacked package cache or an on-demand setup-CDN package may supply
the file.

### 5.2 Manifest schema

`manifest.json` is UTF-8 JSON (F11). An optional UTF-8 byte-order mark is
ignored. The digest values in the example below are illustrative, not a test
fixture. The top-level value is an object:

```json
{
  "version": 1,
  "entries": [
    {
      "id": "rbxassetid://123",
      "kind": "image",
      "path": "files/123.png",
      "sha256": "6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b",
      "size": 68
    },
    {
      "id": "rbxassetid://500",
      "kind": "model",
      "path": "files/500.rbxmx",
      "sha256": "d4735e3a265e16eee03f59718b9b5d03019c07d8b6c51f90da3a666eec13ab35",
      "name": "Crate"
    },
    {
      "id": "https://example.invalid/textures/grass.png",
      "kind": "image",
      "path": "mirror/grass.png",
      "sha256": "4e07408562bedb8b60ce05c1decfe3ad16b72230967de01f640b7e4729b49fce"
    }
  ]
}
```

Rules:

- `version` MUST be the integer `1`. Any other value is a fatal manifest
  error.
- `entries` MUST be an array. An empty array is valid. Unknown top-level
  fields are ignored.
- Every entry has `id` (string), `kind` (string), `path` (string) and
  `sha256` (string). `size` and `name` are optional.
- `kind` MUST be one of `image`, `mesh`, `audio`, `animation`, `model`.
  Unknown kinds are a fatal manifest error.
- `sha256` is exactly 64 hexadecimal digits, case-insensitive. It names the
  SHA-256 digest (F14) of the file's exact bytes.
- `size`, when present, is a non-negative integer and names the exact byte
  length. A mismatch is a load failure even when the digest also disagrees.
- `path` is a relative path using `/` separators. It is resolved against the
  directory containing `manifest.json`. It MUST NOT be absolute, MUST NOT
  escape that directory after normalisation or symlink resolution, and MUST
  name a regular file when loaded.
- `name`, when present on a `model` entry, is used for the wrapper `Model`
  returned by `InsertService:LoadAsset`. It is ignored for other kinds.
- `id` is canonicalised by section 4. A malformed id string is a fatal
  manifest error. An entry whose id is syntactically valid but uses a scheme
  other than `rbxassetid`, `rbxthumb`, `http` or `https` is ignored with a
  warning and does not make the manifest invalid.
- After canonicalisation, a duplicate id keeps the first entry. Later entries
  with the same canonical id are ignored with a warning.
- An entry that is structurally malformed, has an unknown kind, has a
  non-relative or escaping path, or has a malformed digest is a fatal manifest
  error at startup. rustblox does not silently skip such an entry.

The manifest itself is not hashed and is read once at startup. A malformed
manifest prevents the player from starting; it never degrades into an empty
store.

### 5.3 Hash verification

For every request resolved through a manifest entry, rustblox:

1. opens the entry's file;
2. checks `size` when present;
3. computes SHA-256 over the exact bytes;
4. compares the digest case-insensitively with `sha256`;
5. only then hands the bytes to the decoder.

A missing file, a size mismatch, a digest mismatch or a read error is a
terminal failure with the corresponding reason category. There is no fallback
to another file or to `rbxasset://`. A content-directory entry that exists but
fails verification is also not retried through the remote cache or network: a
present local entry is authoritative, as section 3.3 states. A hash failure is
reported before decoding; malformed bytes are never passed to a decoder.

Files reached through direct schemes (`rbxasset`, `rbxlocal`, `file`) have no
expected digest, but rustblox still computes SHA-256 over the bytes for the
decoded-cache key. The digest is not exposed to scripts.

### 5.4 Decoded cache

The provider keeps two layers:

- **status records**, one per canonical key, holding the current status and the
  failure reason category;
- **decoded artifacts**, keyed by `(kind, sha256)`, so two keys that reference
  byte-identical files share one decoded image, mesh, audio buffer or tree.

Default cache budgets are soft limits:

| Kind | Budget |
|:-----|-------:|
| `image` | 64 MiB of RGBA8 pixels |
| `mesh` | 128 MiB of vertex and index data |
| `audio` | 256 MiB of `f32` samples |
| `animation` | 32 MiB of parsed clips |
| `model` | 64 MiB of parsed trees |

Least-recently-used artifacts are evicted first. An artifact currently
referenced by a live consumer (an uploaded texture, a playing sound, an active
animation track, an in-flight `InsertService` clone) is pinned and is never
evicted while that reference exists. An artifact larger than its budget is
decoded and used but is not retained after its last consumer releases it.
Eviction is not observable to scripts except as the cost of a later reload,
which does not change any status.

Success statuses also record the decoded artifact. If that artifact was evicted
while the status remains `Success`, a later consumer re-reads the same file and
re-decodes it transparently; the status never moves backwards and no signal
fires for the reload. A status of `Failure` is retained so automatic consumers
do not retry it; an explicit request (9.4) clears the failure and starts a new
attempt.

### 5.5 Remote source

This section defines the only network path in rustblox. It is opt-in for
`run` and `session`, on by default for `play`, and always restricted to public
assets.

#### 5.5.1 Endpoint and redirect

Only a canonical `rbxassetid://<id>` reference is fetchable. The request is:

```text
GET https://assetdelivery.roblox.com/v1/asset?id=<decimal id>
User-Agent: rustblox/0.1.0 (+https://github.com/freegamerskids/rustblox)
Accept: */*
Accept-Encoding: gzip
```

There is no `Cookie`, no `Authorization`, no query parameter beyond `id`, and
no request body. S20 and S22 document this route; S22 shows the community
spelling with a trailing slash, which is equivalent on the server. A later
implementation may use the equivalent path form, but it must not add
authentication or private-asset behaviour.

The service answers with either the asset bytes or a redirect to the CDN:

| Status | Meaning | Handling |
|:-------|:--------|:---------|
| `200` | asset body | accept; `Content-Type`, `Content-Encoding` and `ETag` are read |
| `301`, `302`, `303`, `307`, `308` | redirect | follow `Location` under the rule below |
| `304` | not modified | only valid after a conditional request; refresh the cache entry |
| `401` | authentication required | terminal `unauthorized`; not retried |
| `403` | refused or not public | terminal `forbidden`; not retried |
| `404` | no such asset | terminal `missing`; not retried |
| `429` | rate limited | retry per 5.5.5, then `rate_limited` |
| `5xx` | server failure | retry per 5.5.5, then `server_error` |
| other | unexpected | terminal `http_status` |

A redirect target MUST be an absolute `https` URL whose host is exactly
`rbxcdn.com` or a subdomain of it (`*.rbxcdn.com`). The captured exchange in
S21 shows the form
`https://sc2.rbxcdn.com/<hash>?__token__=exp=...&Signature=...`; the hash,
host index (`c0`–`c7`, `sc*`, …), token and query string are not part of the
contract. The `Location` is used verbatim, query included, and is never
persisted beyond the request that follows it. A redirect to any other host,
a non-`https` target, a missing `Location`, or more than 5 redirects is a
terminal `network` failure and no request is made to the refused host.

The v2 JSON response (S21) and the Open Cloud
`apis.roblox.com/asset-delivery-api/v1/assetId/{assetId}` JSON `location`
route (S23) are documented alternatives. rustblox does not use them: the v1
redirect gives the same bytes without parsing a second representation, and
the legacy domain is explicitly allowed to change (S20, S23). See open
question 21.

The only response headers consulted are `Content-Type`, `Content-Encoding`
and `ETag`. The captured `roblox-assetid` and `roblox-assetversionnumber`
headers are ignored.

#### 5.5.2 Content type and byte sniffing

The expected kind fixes the decoder; the server's `Content-Type` is only a
hint. Bytes are always checked against the decoders of section 6. A known
content type that contradicts the expected kind is a failure, and a body that
matches no accepted container is a failure. The accepted media types are:

| Expected kind | Accepted `Content-Type` values | Byte check |
|:--------------|:-------------------------------|:-----------|
| `image` | `image/png`, `image/jpeg`, `image/jpg`, `application/octet-stream`, absent | PNG signature or JPEG `FF D8 FF` |
| `audio` | `audio/ogg`, `application/ogg`, `audio/wav`, `audio/x-wav`, `audio/wave`, `audio/flac`, `audio/x-flac`, `audio/mpeg`, `audio/mp3`, `application/octet-stream`, absent | Ogg `OggS`; RIFF/WAVE; FLAC `fLaC`; MP3 `ID3` or an MPEG frame sync |
| `mesh` | `model/gltf+json`, `model/gltf-binary`, `text/plain`, `application/octet-stream`, absent | `glTF` magic, JSON object with a glTF `asset`, a `version ` FileMesh line, or OBJ text with `v`/`f` records |
| `animation`, `model` | `model/x-rbxm`, `application/x-rbxm`, `application/xml`, `text/xml`, `application/octet-stream`, absent | binary `<roblox!` or XML `<roblox version="4">` |

`image/tga`, `image/webp`, `image/bmp`, `text/html`, `application/json` (for a
non-glTF kind) and every other known type that is not listed above are
`unsupported_format` before decoding. TGA is excluded because it has no magic
and remote content has no file extension; PNG and JPEG are the only remote
image formats.

A fetched `mesh` whose body is a `version ` FileMesh container is accepted by
the sniffer and decoded by section 6.3.3 (see `docs/spec/mesh-format.md`), so
an ordinary mesh asset from asset delivery loads through the same `mesh` kind
as glTF and OBJ content. A body matching none of the three containers is a
typed `unsupported_format` failure whose detail names the asset id and the
expected glTF/OBJ/FileMesh forms. The failure is terminal for that key until an
explicit retry (9.4); it is not retried automatically and is not cached.

An empty body, a body over 512 MiB, or a body whose declared content type
contradicts its bytes is a failure. The existing section 6 decoders then
produce the decoded artifact.

**Wire content encoding.** A `200` response may carry
`Content-Encoding: gzip` (the live CDN redirect for a mesh asset uses
`encoding=gzip`). The transport returns the wire bytes unchanged and the
fetch manager decompresses them before any sniffing, size accounting or cache
write. `identity` and an absent header mean no transform; `gzip` and `x-gzip`
(case-insensitive) are decoded; any other encoding, including a
comma-separated list, is the typed `unsupported_encoding` failure and the
body is not sniffed or cached.

A gzip stream that cannot be decoded is `decode`. The 512 MiB cap applies to
both the wire bytes and the decompressed payload: a wire body over the limit
fails before inflation, and a decompression bomb stops once the inflater has
produced more than the limit. Both failures are `too_large`. The cache stores
the decompressed payload and records the wire encoding in metadata
(5.5.3).

#### 5.5.3 Cache layout

Fetched bytes live outside the content directory, under the asset cache
directory (`--asset-cache-dir`, default `./rbx-assets-cache`). The default
directory is gitignored. The layout is:

```text
<asset-cache-dir>/v1/<decimal asset id>/body.bin
<asset-cache-dir>/v1/<decimal asset id>/meta.json
```

`<decimal asset id>` is the canonical id from section 4.3 with no leading
zeros. `body.bin` holds the decompressed payload, never a wire-encoded
stream. `meta.json` is UTF-8 JSON:

```json
{
  "version": 1,
  "sha256": "6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b",
  "size": 68,
  "content_type": "image/png",
  "content_encoding": "gzip",
  "etag": "\"a1b2c3\"",
  "fetched_at": 1765432100
}
```

- `version` MUST be `1`.
- `sha256` is the digest of `body.bin`; a mismatch or a `size` mismatch makes
  the entry invalid and it is treated as a miss.
- `content_type`, `content_encoding` and `etag` may be `null` or absent.
  `content_encoding` records how the server sent the bytes; the body itself is
  always the decoded form.
- `fetched_at` is Unix seconds.
- The cache key is the asset id alone. The expected kind is not part of the
  key; a body that only fails the expected kind is not served as another kind.

Writes are atomic: the bytes are written to a uniquely named temporary file in
the same directory, flushed, synchronised, and renamed over the destination;
`body.bin` is renamed before `meta.json` is written the same way. A process
crash may leave a body without metadata or a temporary file; both are ignored
and may be removed. Cache writes are best-effort: a write failure never turns
a successful load into a failure, and the bytes are still decoded from memory.
Failures are never cached.

The cache never stores a body over 512 MiB, stores only the decompressed
payload, and never follows a redirect by reading cached metadata. The signed
CDN URL and its expiry are not stored.

#### 5.5.4 Freshness, TTL and size caps

The default freshness lifetime (TTL) is 24 hours. An entry whose
`fetched_at + TTL` is after the current time is fresh and is used without any
network request.

A stale entry is revalidated when fetching is enabled:

1. if `etag` is present, request the asset with `If-None-Match: <etag>`;
2. a `304` refreshes `fetched_at` and keeps the existing body;
3. a `200` replaces the body and metadata;
4. a `401`, `403` or `404` removes the entry and fails the load;
5. a retryable failure keeps the stale entry for a later attempt and fails
   this load.

A stale entry is never served while fetching is enabled, even when
revalidation fails. When fetching is disabled, TTL is ignored and any valid
cache entry is served (5.5.7).

The default total cache cap is 2 GiB. After a successful write, entries are
evicted oldest `fetched_at` first until the total is within the cap. The entry
just written is the newest and is normally preserved. The per-asset cap is
512 MiB, matching section 6.1, and applies to the wire body and to the
decompressed payload independently. Both caps are configuration, not
observable script state; see section 15.13.

#### 5.5.5 Request policy

The transport is polite by default:

| Rule | Default |
|:-----|:--------|
| Concurrent requests | at most 4; the synchronous provider issues one at a time |
| Attempts per asset | 4 (the initial request plus 3 retries) |
| Retry trigger | `429`, any `5xx`, transport failure and timeout |
| Backoff | 0.5 s, 1 s, 2 s, doubling and capped at 8 s |
| Per-run network budget | 256 requests |
| Request timeout | 30 s |
| Redirects | at most 5, CDN hosts only (5.5.1) |
| User agent | `rustblox/0.1.0 (+https://github.com/freegamerskids/rustblox)` |

Every network request counts against the budget, including retries and a
conditional `304` request. Cache hits, cache reads and decode work do not.
When the budget is exhausted the load fails with `budget_exhausted` and no
further request is made for the rest of the run. `Retry-After` is ignored:
the backoff schedule is fixed so tests and users see the same delays.

The transport sends no cookies, no authentication header and no referrer.

#### 5.5.6 Failure states and observable events

A remote failure is a normal asynchronous load failure. The key moves
`None → Loading → Failure`, the queue is decremented, the status signal fires
`Failure`, and `ContentProvider.AssetFetchFailed` fires with the key and the
reason category. `--verbose` prints one line with the category and detail.
The categories are:

| Condition | Reason category | Retried |
|:----------|:----------------|:--------|
| fetching disabled and no valid cache entry | `fetch_disabled` | no |
| `401` | `unauthorized` | no |
| `403` | `forbidden` | no |
| `404` | `missing` | no |
| `429` after the attempt schedule | `rate_limited` | yes |
| `5xx` after the attempt schedule | `server_error` | yes |
| budget exhausted | `budget_exhausted` | no |
| timeout, DNS, TLS, refused redirect, too many redirects | `network` | yes for timeout/transport, no for redirect refusal |
| content type or bytes not accepted | `unsupported_format` | no |
| content encoding other than `identity`/`gzip` | `unsupported_encoding` | no |
| body over 512 MiB, wire or decompressed | `too_large` | no |
| malformed gzip stream | `decode` | no |
| parse or decoder failure after sniffing | `decode` | no |
| unexpected status | `http_status` | no |

Every category above is terminal for the request. A retry happens inside the
same request, before the terminal status, so scripts observe one `Loading`
event and one terminal event. `TimedOut` remains unused; a timeout is
`network`, not the enum's `TimedOut` value.

A fetched animation or model container is passed to the existing parser
unchanged. Its failure categories then follow section 6.5. A fetched image or
audio body follows section 6.2/6.4. A synchronous `Animation` lookup (8.8)
uses the same remote path but creates no status and no event, exactly as the
local path.

#### 5.5.7 Precedence and offline mode

For an `rbxassetid://` reference the lookup order is:

1. a content-directory manifest entry (and its verification);
2. a valid cache entry;
3. the remote service, when fetching is enabled.

The order is observable through `AssetFetchStatus`, `AssetFetchFailed`, the
number of transport requests and the cache contents. A local entry means zero
requests even when the cache is cold. A fresh cache entry means zero requests.
A stale cache entry means one conditional request; a `304` means no new bytes
are written to the cache body.

`--fetch-assets off` is the offline mode:

- no connection is attempted for any reference;
- the content directory and the cache are still read;
- cache TTL is ignored, so stale entries load;
- a cache miss is `fetch_disabled` for an asset-id reference, or the ordinary
  local-store failure for every non-fetchable reference.

With `--fetch-assets on`, only `rbxassetid://` references can reach the
network. Everything else keeps the local-only rules of sections 4 and 5.

#### 5.5.8 Command-line options

The two options are defined with the others in section 11:

- `--fetch-assets <on|off>`; default `on` for `play` and `off` for `run` and
  `session`;
- `--asset-cache-dir <DIR>`; default `./rbx-assets-cache`, resolved against
  the process working directory.

## 6. Asset formats

### 6.1 Kind-to-format table

The bytes determine the decoder; file extensions are hints only. The one
exception is TGA, which has no reliable magic and therefore requires a `.tga`
path or manifest path.

| Kind | Accepted containers | Rejected examples |
|:-----|:--------------------|:------------------|
| `image` | PNG, JPEG, TGA | BMP, GIF, WebP, DDS, KTX, SVG |
| `mesh` | glTF 2.0 JSON (`.gltf`), GLB (`.glb`), Wavefront OBJ | FBX, STL, PLY, ZIP |
| `audio` | RIFF/WAVE PCM or float, Ogg Vorbis, native FLAC, MPEG-1/2/2.5 Layer III | AAC, Opus, Speex, MIDI, compressed WAVE |
| `animation` | `.rbxm` or `.rbxmx` containing a `KeyframeSequence` | raw keyframe blobs, JSON animation |
| `model` | `.rbxm` or `.rbxmx` | image, mesh, audio, empty file |

A file larger than 512 MiB is rejected as `too_large` before decoding. A file
whose content does not match its expected kind is a failure; it is never
guessed into another kind.

### 6.2 Images

Accepted image files decode to a top-left-origin, straight-alpha, sRGB RGBA8
buffer with exactly `width * height * 4` bytes.

| Format | Accepted subset | Conversion |
|:-------|:----------------|:-----------|
| PNG (F1) | All standard colour types and bit depths; `tRNS`; Adam7 interlace | Palette expanded; grayscale replicated to RGB; 16-bit samples rounded to 8-bit; alpha preserved |
| JPEG (F2) | Baseline and progressive; grayscale, RGB and CMYK | Converted to RGB; alpha is 255 |
| TGA (F3) | Type 2 and type 10 (RLE) true-colour, 24- or 32-bit | BGR(A) reordered to RGBA; origin bits honoured, with bottom-left data flipped to top-left; alpha 255 for 24-bit |

Colour management is deliberately minimal: PNG gamma, ICC profiles and JPEG
EXIF orientation are ignored; pixel values are treated as sRGB-encoded and are
not transformed. A JPEG with an EXIF orientation tag is decoded in its stored
orientation. This is a **rustblox choice**; see open question 5.

Dimensions must be at least 1×1 and at most 4096×4096. Larger images,
zero-dimension images, truncated files and unsupported TGA types fail. The
decoder never pads, crops or resamples an image.

`rbxthumb` images additionally must have exactly the requested `w`×`h`
dimensions.

### 6.3 Meshes

#### 6.3.1 glTF 2.0

rustblox accepts glTF 2.0 JSON and GLB (F4). It reads the core mesh data and
ignores material and image references. The rules are:

- `asset.version` must be `"2.0"`. `asset.minVersion`, when present, must not
  require a newer version.
- Unknown entries in `extensionsRequired` cause a failure because their effect
  on geometry cannot be honoured. Unknown `extensionsUsed` entries are
  ignored.
- The default scene is read when `scene` is present; otherwise every scene is
  read; when there are no scenes, all root nodes are read. Every reachable
  node with a mesh contributes.
- Node transforms are applied. A node's `matrix` is column-major and takes
  precedence over its `translation`/`rotation`/`scale`, as F4 specifies.
- Only `TRIANGLES` primitives (mode 4 or an absent mode) contribute. Points,
  lines, line strips, line loops, triangle strips and triangle fans are
  skipped. A file with no triangle primitive fails.
- `POSITION` is required. `NORMAL` and `TEXCOORD_0` are optional. Sparse
  accessors are read. Indices are optional; without them, vertices are
  consumed in order.
- When `NORMAL` is absent, flat face normals are generated, as F4 requires.
  Supplied normals are transformed by the inverse-transpose of the node
  transform and normalised. A zero-length normal is replaced by the flat face
  normal.
- Missing `TEXCOORD_0` yields `(0, 0)` for every vertex. Non-finite UV
  components are replaced by `(0, 0)`.
- Skinning (`JOINTS_0`, `WEIGHTS_0`), morph targets, vertex colours, tangents
  and animation channels are ignored.
- `.gltf` external buffer URIs are percent-decoded and resolved relative to
  the mesh file itself. They must stay inside the mesh file's directory tree
  or the content directory. `data:` buffers are accepted. External image URIs
  are ignored without reading them. GLB buffer chunks are accepted.
- A primitive with an index outside `POSITION`, a non-finite position or an
  unsupported component type fails the whole asset.

#### 6.3.2 Wavefront OBJ

rustblox accepts the geometry subset of OBJ (F5):

- `v x y z` and optional homogeneous `w`; `w` is ignored.
- `vt u v [w]`; `u` and `v` are kept, `w` is ignored.
- `vn x y z`.
- `f` records with `v`, `v/vt`, `v//vn` or `v/vt/vn` corners.
- Negative (relative) indices are resolved from the current array length.
- Polygons with more than three corners are triangulated as a fan.
- `o`, `g`, `s`, `usemtl` and `mtllib` are accepted but do not split the
  output or load materials. `mtllib` and `usemtl` never read another file.
- Comments (`#`) and blank lines are ignored. Unknown record types are
  ignored.

OBJ texture coordinates use a bottom-left origin by convention, so the stored
`v` is converted to the renderer's top-left origin as `v' = 1 - v`. U is
unchanged. When normals are absent, flat face normals are generated. Smoothing
groups do not change the generated normals in this version; see open
question 9. Non-convex polygons are triangulated as a fan; see open question 9.

#### 6.3.3 Roblox FileMesh container

A mesh body that begins with `version ` is the Roblox FileMesh container
described by `docs/spec/mesh-format.md`; that document is binding for its byte
layout and failure categories. `rbx-assets` decodes versions 1.00, 1.01, 2.00,
3.00, 3.01, 4.00, 4.01 and 5.00. The chunked versions 6.00 and 7.00 are
recognised for framing and rejected as `unsupported_format`, because their
payloads require a Draco decoder.

A FileMesh differs from the open formats in three ways:

- It is already authored in Roblox local space (Y up, -Z forward, right-
  handed), so the 180-degree Y rotation of section 6.3.4 is not applied.
- Version 1.00's text positions are halved and its UV `v` is converted to
  `1 - v`; versions 1.01 through 5.00 are used as stored.
- Version 3.00 and later carry an LOD boundary table. The decoded `Mesh`
  retains the face ranges in `Mesh::lods`; level 0 is the highest-detail face
  range and the only one physics may use. A file with no boundary table has
  one range covering every face.

After decoding, a FileMesh obeys the same unit-box normalisation, vertex and
triangle limits, `MeshPart.Size` scaling and `SpecialMesh.Scale` scaling as the
open formats. Bounds cover every decoded vertex, including vertices no face
references. Invalid signatures, counts, indices, LOD boundaries, version
fields and truncated bodies are typed load errors, never panics.

#### 6.3.4 Common mesh rules

Both formats are interpreted as +Y up, +Z forward and -X right, following
glTF's documented coordinate system. Roblox local space is +Y up, -Z forward
and +X right, so every position and normal is rotated by 180 degrees about
+Y before bounds are computed:

```text
x' = -x
y' =  y
z' = -z
```

The rotation is a proper rotation, so triangle winding and handedness are
preserved. **rustblox choice:** OBJ has no official front direction; applying
the glTF convention to it keeps both formats consistent and makes a model's
front face the part's `Front` (-Z) face. See open question 7.

After conversion:

- Positions must be finite; indices must be in range.
- At least one triangle is required.
- UVs beyond `[0, 1]` are allowed and use repeat wrapping.
- Winding is taken as counter-clockwise outside faces, as both formats
  conventionally define. rustblox does not auto-detect or reverse clockwise
  files.
- A mesh has one geometry detail level in this version. Its `RenderFidelity`
  choice in R1 always uses that single level.
- There are at most 4,000,000 vertices and 4,000,000 triangles. Larger files
  fail before allocation.

The declared file extension is not used to select glTF versus OBJ; the bytes
are sniffed (`glTF` magic for GLB, a leading `{` with a glTF `asset` object for
JSON, otherwise OBJ text).

### 6.4 Audio

Accepted audio decodes to interleaved `f32` samples clamped to `[-1, 1]`, a
channel count from 1 to 8, and a sample rate from 1 to 192,000 Hz. The decoded
sample rate and channel count are preserved; the content provider does not
resample or downmix. Duration is `frame_count / sample_rate` seconds.

| Format | Accepted subset | Sample conversion |
|:-------|:----------------|:------------------|
| WAV (F6) | RIFF/WAVE with `fmt ` format 1 (PCM) or 3 (IEEE float), 8/16/24/32-bit integer or 32/64-bit float, 1–8 channels | Integer samples scaled by `1/2^(bits-1)`; 8-bit unsigned centred by subtracting 128; floats clamped only to `[-1, 1]` |
| Ogg (F7) | Ogg pages carrying a Vorbis I stream (F8) | Vorbis decoder output, planar channels interleaved |
| FLAC (F9) | Native FLAC stream, 1–8 channels, 4–32 bits per sample | Lossless integer samples converted to `f32` |
| MP3 (F10) | MPEG-1, MPEG-2 and MPEG-2.5 Layer III, with or without an `ID3` tag, 1–2 channels | Layer III decoder output, mono or stereo interleaved |

Compressed WAV codecs (ADPCM, A-law, mu-law), Ogg streams carrying Opus,
Theora or Speex, FLAC-in-Ogg and MPEG Layers I and II are not accepted and
fail as `unsupported_format`.

MP3 gapless metadata (the LAME/Xing delay and padding) is ignored; the decoded
length is the decoder's frame count. Ogg Vorbis likewise includes codec
padding. Only FLAC and WAV therefore promise an exact sample count. See open
question 11.

### 6.5 Animation and model containers

`animation` and `model` files use the containers in R4 and R5. The reader
sniffs the binary magic `<roblox!` or an XML document whose root is
`<roblox version="4">`. A mismatch between the bytes and the declared kind
fails.

Loading a container never runs a script, creates a service, resolves another
asset, or touches the network. A model is data until a script parents it into
a `DataModel`; at that point R9's script lifecycle applies normally.

## 7. Mesh normalisation

### 7.1 The renderer's unit box

R1 expects a mesh positioned in the part's local space. rustblox normalises
every loaded mesh to the canonical unit box `[-0.5, 0.5]^3` before handing it
to the renderer:

```text
center = (bounds.min + bounds.max) / 2
extent = bounds.max - bounds.min
unit(p) = component-wise:
    extent[i] > 1e-6  ->  (p[i] - center[i]) / extent[i]
    otherwise         ->  0
```

The result has `-0.5 <= unit[i] <= 0.5` on every axis with a non-degenerate
extent. A fully degenerate axis collapses to coordinate zero. This
normalisation deliberately stretches each axis independently; it does not
preserve the source aspect ratio, because `MeshPart.Size` is the shape the
author asked for.

### 7.2 `MeshPart`

For a `MeshPart` whose effective mesh reference is non-empty and loads:

```text
part_local(p) = unit(p) * Size
```

`Size` is the part's `Size` property, with each component clamped to at least
`0.001` for drawing exactly as R1 clamps primitive parts. The mesh is centred
on the part origin and the normalised source bounding box maps exactly to
`[-Size/2, +Size/2]` on each axis. Non-uniform `Size` therefore stretches the
mesh.

Normals are transformed by the inverse-transpose of the composed transform
from source-node space to part-local space (the node transform, the unit
normalisation and the `Size` scale), then normalised. If that transform is
singular on an axis, the affected normals are recomputed from the triangles.
The renderer uses the mesh UVs for `TextureContent`/`TextureID` and for a
child `SurfaceAppearance`.

`MeshPart.InitialSize`, `VertexCount` and `PhysicsData` are not modified by
content loading. They remain authored metadata; see open question 8.

The same unit positions feed collision geometry. `docs/spec/physics.md`
§3.4.3 builds the `CollisionFidelity` body from `unit(p) * physical_size` and
its triangle indices, with the per-fidelity hull, decomposition and box rules
there. `ContentHost::mesh_collision` caches one `Arc<PartCollision>` per
`(mesh key, physical size, fidelity)`, so a physics part and the renderer
share the decoded mesh but do not recompute a hull when only the frame moves.
The `0.001` drawing clamp above is not used for physics; the physics clamp
raises every component to `0.05`.

### 7.3 `SpecialMesh`

A `FileMesh` `SpecialMesh` uses the same unit-normalised geometry but scales
it by the source bounds and the mesh's own `Scale`:

```text
special_local(p) = unit(p) * extent * Scale
```

Each `Scale` component is clamped to at least `0.001` for drawing, matching
R1. The parent part's `Size` does not scale a `FileMesh`. The result is then
translated by the parent's `CFrame` and the mesh's `Offset` by the renderer.

The other `MeshType` values are primitives generated by `rbx-render` and do not
read `MeshId`. The deprecated values 7–11 fall back to primitive shapes per
R1; for those values a non-empty `MeshId` may be used when it loads, as R1
states.

### 7.4 Missing or invalid mesh assets

A `MeshPart` whose mesh is empty, missing, malformed or the wrong kind is drawn
as a block of its `Size` with its colour and material, as R1 requires. A
`FileMesh`/`SpecialMesh` falls back to the parent's primitive shape. The
fallback is immediate at the first render attempt and is not retried
automatically; an explicit request (a script-writable property assignment or
`PreloadAsync`) may retry.

## 8. Consumers

### 8.1 Alias precedence

Unless a class-specific rule below says otherwise, the first non-empty value
wins:

| Consumer | Order |
|:---------|:------|
| `MeshPart` mesh | `MeshContent`, `MeshId` |
| `MeshPart` texture | `TextureContent`, `TextureID` |
| `FileMesh`/`SpecialMesh` mesh | `MeshContent`, `MeshId` |
| `FileMesh`/`SpecialMesh` texture | `TextureContent`, `TextureId` |
| `Sound` | `AudioContent`, `SoundId` |
| `AudioPlayer` | `AudioContent`, `Asset` |
| `ImageLabel`/`ImageButton` image | `ImageContent`, `Image` |
| `Animation` | `AnimationContent`, `AnimationId` |
| `Decal`/`Texture` albedo | `ColorMapContent`, `TextureContent`, `ColorMap`, `Texture` |
| PBR map role | `<Role>Content`, `<Role>` |

A `Content` value wins only when its source type is not `None`; a `ContentId`
wins when it is not the empty string. If both alias values are non-empty and
different, the `Content` value is used and the `ContentId` is ignored for
resolution. rustblox does not rewrite the other property. **Decision:** the
original engine likely keeps the two views synchronised; see open question 1.

`Content.Object` values do not go through the local store. `EditableImage` and
`EditableMesh` are out of scope, so an image or mesh property holding an object
value is treated as missing here. R2 owns any in-memory audio content object;
this spec does not override it.

### 8.2 `Decal`, `Texture` and other image surfaces

`Decal` and `Texture` use the albedo precedence in 8.1. A non-empty image
reference is requested when the instance is a descendant of the `DataModel`,
or when `PreloadAsync` names it. The renderer draws the decoded image using
the face mapping, UV transforms, tint, transparency and `ResampleMode` in R1.

The optional PBR maps on a `Decal` are `NormalMapContent`/`NormalMap`,
`RoughnessMapContent`/`RoughnessMap`,
`MetalnessMapContent`/`MetalnessMap` and `EmissiveMaskContent`. Each follows
the same precedence and is an `image` request. If no PBR map is non-empty the
decal is a plain albedo surface. If any is non-empty, R1's PBR decal rules
apply; an empty role uses its default from R1.

`Texture` inherits `Decal`, so all of the above applies. Its
`StudsPerTileU/V` and `OffsetStudsU/V` properties change sampling, not
loading.

A decal whose image is missing draws nothing: no placeholder, no error texture
and no tinted rectangle. The parent part keeps its own surface. A missing
optional PBR map falls back to the corresponding default from R1.

### 8.3 `ImageLabel` and `ImageButton`

`ImageLabel` and `ImageButton` use `ImageContent` then `Image`. `ImageButton`
also has hover and pressed images; each is an independent image reference and
loads under the same rules.

The observable image state is:

| Situation | `IsLoaded` | `ContentImageSize` | Drawn |
|:----------|:-----------|:-------------------|:------|
| empty reference | false | `(0, 0)` | nothing beyond background |
| request loading | false | `(0, 0)` | nothing beyond background |
| request failed | false | `(0, 0)` | nothing beyond background |
| request succeeded | true | decoded `(width, height)` | the image |

Assigning a new non-empty reference resets the image to the loading row
immediately; the previous image is not kept. Assigning the same reference
while loading or loaded is a no-op. Assigning the same reference after a
failure is an explicit retry (9.4). Assigning the empty string clears the
image and does not change the status of the old key.

`ContentImageSize` is read-only and hidden (T1). Its value is only a
consequence of a successful load; setting it has no effect.

### 8.4 `SurfaceAppearance`

A `SurfaceAppearance` is a PBR override for its parent `MeshPart`. The first
`SurfaceAppearance` child in depth-first order is used; later ones are
ignored, as R1 states. Its presence replaces the `MeshPart` base texture even
when some of its maps are empty.

| Role | Property precedence | Decoded as | Default when empty |
|:-----|:--------------------|:-----------|:-------------------|
| Albedo | `ColorMapContent`, `ColorMap` | image | parent `Color`/material albedo, alpha 1 |
| Normal | `NormalMapContent`, `NormalMap` | image | geometric normal |
| Roughness | `RoughnessMapContent`, `RoughnessMap` | image | material roughness |
| Metalness | `MetalnessMapContent`, `MetalnessMap` | image | material metalness |
| Emissive | `EmissiveMaskContent` | image | no emission |

The channel conventions, `Color`, `AlphaMode`, `ResampleMode` and the
combination with part transparency are R1's. `TexturePackContent` and
`TexturePack` are processed texture-pack assets and are not supported by this
version; when a role has no direct map, the default applies and the texture
pack is ignored (open question 12).

`SurfaceAppearance` maps are **not** collected by `PreloadAsync` (S4). A
`PreloadAsync({surfaceAppearance})` call returns immediately and does nothing.
The maps are requested when the parent `MeshPart` is first rendered on the
client; a map that is still loading or missing uses the default for that role
until it arrives. `AssetFetchStatus` tracks those map requests once the
renderer starts them.

Maps are decoded independently; differing dimensions are allowed. R1 samples
every map on the colour map's pixel grid when `ResampleMode` is `Pixelated`,
so same-sized maps are recommended but not enforced.

### 8.5 `Sound` and `AudioPlayer`

`Sound` uses `AudioContent` then `SoundId`. `AudioPlayer` uses `AudioContent`
then `Asset`. Loading follows R2:

- Assigning a non-empty reference to a `Sound` that is a descendant of the
  `DataModel` starts a request. An unparented sound stores the reference and
  starts when it enters the `DataModel`, unless `PreloadAsync` forces it
  earlier.
- `IsLoaded` is false while empty or loading, true after a successful decode,
  and false after a failure.
- `TimeLength` is 0 until success, then the decoded duration from 6.4. It does
  not change with `PlaybackSpeed`.
- On success the `Loaded(soundId)` event fires once with the effective content
  string. On failure no `Loaded` event fires; `ContentProvider.AssetFetchFailed`
  fires and the sound stays unloaded.
- Replacing the reference stops playback, resets the position and clears
  `IsLoaded`/`TimeLength`, as R2 requires.
- Reassigning the same reference after a failure is an explicit retry.
- `Play()` while loading is allowed; the sound is silent until the decode
  succeeds, and returns to `Playing = false` without an event if it fails, as
  R2 states.

`AudioPlayer` uses the same provider and expected `audio` kind. Its `AutoLoad`,
`IsReady` and `TimeLength` behaviour is R2's; this spec only fixes where the
bytes come from and how failures are reported. A `Content.Object` audio value
is an in-memory source owned by R2; it creates no store request.

### 8.6 Fonts

Font data comes from the official client content packages through the
`rbxasset://fonts/...` path described in `docs/spec/client-content.md` section
6. When no package source is installed, or a requested family or glyph has no
package coverage, the platform font set through `fontdb` is the fallback.
Family resolution, style and weight distance within the fallback set are R1's;
the package path's family JSON, face ranking and fallback chain are
`client-content.md`'s.

The `Font.family` field accepts:

- one or more comma-separated family names, tried in order;
- `rbxasset://fonts/families/<Stem>.json`, which names the family descriptor
  to read. The path is percent-decoded; the descriptor supplies the faces.
- any other string containing `://`, which is treated as an unresolved family
  and skipped in favour of the next alternative or the default chain.

`Font.cached_face_id` is ignored. A `Font` value never creates a
`ContentProvider` request, changes `RequestQueueSize`, or produces
`AssetFetchFailed`: package downloads happen in the package source, not in the
script-visible content status map. See `docs/spec/client-content.md` open
question 1 for `rbxassetid://` face assets.

### 8.7 Other image users

`Sky`, `Beam`, `Trail`, `ParticleEmitter` and similar image-bearing classes use
the same `image` kind and precedence (`<Role>Content` then `<Role>`). They are
requested when first rendered or when named by `PreloadAsync`. Their rendering
rules are out of scope. `VideoFrame` and video-content properties are not
supported: they are not collected by `PreloadAsync` and draw nothing.

### 8.8 `Animation` and `KeyframeSequence`

An `Animation` uses `AnimationContent` then `AnimationId`. Its data is resolved
by `Animator:LoadAnimation` as R3 requires: a `KeyframeSequence` child of the
`Animation` wins, and otherwise the effective content reference is looked up in
the local store. Resolution is synchronous; no `IsLoaded` property or
`Loaded` event exists on `Animation`.

An `animation` entry is a `.rbxm`/`.rbxmx` file. After parsing:

1. search every root and its descendants in document order for the first
   `KeyframeSequence`;
2. if none exists, search for the first `Animation` and then its descendants;
3. clone and validate the found sequence under R3's rules.

The first sequence in document order wins; extra roots are ignored and are
reported only under `--verbose`. The file's other instances are never parented
to the live tree, and an `AnimationId` inside the file is never followed.
Invalid keyframe times, non-finite poses or an absent sequence fail the load.
A failure reaches `LoadAnimation` as `AnimationNotResolved` or
`InvalidAnimationData`, exactly as R3 describes.

Synchronous `LoadAnimation` resolution uses the same file reader, hash
verification and decoded cache as the provider, but it is **not** an
asynchronous request: it does not change `AssetFetchStatus`, does not affect
`RequestQueueSize`, does not fire the status signal and does not fire
`AssetFetchFailed`. Its failure is the R3 script error. A missing or malformed
file therefore fails `LoadAnimation` without creating a `Failure` status. It
also ignores a previous `Failure` recorded by `PreloadAsync` and tries the
file again.

`PreloadAsync` on an `Animation` is the asynchronous path. It parses and
caches the same sequence so the later `LoadAnimation` call does not read the
file again, and it does create a status. The parsed sequence is cached under
`(animation, sha256)`; edits to the source asset file after the first
resolution are not observed in this session.

## 9. Asynchronous loading contract

### 9.1 Request lifecycle

A content key moves through these states:

| State | `AssetFetchStatus` | Meaning |
|:------|:-------------------|:--------|
| never requested | `None` (2) | no consumer has asked for it |
| queued or decoding | `Loading` (3) | one request exists |
| decoded | `Success` (0) | the artifact is available to every consumer |
| failed | `Failure` (1) | missing, unreadable, mismatched, unsupported or undecodable |

`TimedOut` (4) exists in the enum but rustblox does not produce it: local file
reads have no wall-clock deadline, and a remote request timeout is the
`network` failure category of section 5.5.6. See open question 14.

Request rules:

- A new request for a key whose status is `None` or `Failure` sets it to
  `Loading` synchronously, increments `RequestQueueSize`, and enqueues one
  job. A `Failure` is therefore retried by an explicit request, not by an
  automatic renderer observation.
- A request for a key whose status is `Loading` or `Success` is a no-op. It
  does not increment the queue, restart work, or change the status.
- Different consumers requesting the same key share one job and one terminal
  result. The kind carried by the first request fixes the kind of the shared
  record. If a later consumer expects a different kind, its consumer-level
  lookup is a kind mismatch while `GetAssetFetchStatus` keeps the shared
  record; it does not create a second job. A retry after `Failure` adopts the
  retrying request's kind. Sharing a string across kinds is unusual; see open
  question 16.
- A request enqueued during frame N is not applied before the content phase of
  frame N+1. This guarantees that a script that assigns a reference and reads
  `IsLoaded` in the same frame observes `false`, even when the file is tiny.
- Requests enqueued before the first frame (for example while loading the
  place) may complete in the first frame's content phase.

### 9.2 Content phase and frame order

The provider may decode on a worker, but terminal transitions are applied in
**request order**, not completion order. The **content phase** runs once per
frame, after replication receive and before `PreAnimation` (R8). It processes
every completed request in request order:

1. set the terminal status and decrement `RequestQueueSize`;
2. update every consumer still interested in that request;
3. fire the consumer event, if any (`Sound.Loaded`);
4. fire the status-changed signal for the key;
5. on failure, fire `ContentProvider.AssetFetchFailed`;
6. after all transitions in the phase, run the `PreloadAsync` callbacks whose
   snapshot is now entirely terminal.

A yielding `PreloadAsync` thread resumes at the waiting-threads drain later in
the same frame (R8), so a script sees the terminal status and the callback
result when the call returns.

`RequestQueueSize` is exactly the number of distinct canonical keys whose
status is `Loading`. It is read-only. It is decremented before that request's
signals fire, so a signal handler or callback observes the queue without its
own request.

`IsLoaded`, `TimeLength` and `ContentImageSize` change before the associated
event or signal handler runs. A handler that reads them sees the new value.

### 9.3 Automatic request points

| Consumer | When it requests |
|:---------|:-----------------|
| `Decal`, `Texture`, `ImageLabel`, `ImageButton`, `MeshPart`, `FileMesh`, `SpecialMesh` | when the reference is set (by script where writable, or by place/model loading) on a `DataModel` descendant, or when the instance enters the `DataModel` with a pending reference |
| `Sky`, `Beam`, `Trail`, `ParticleEmitter` | when first rendered, or when named by `PreloadAsync` |
| `Sound` | per R2: assignment while a `DataModel` descendant, or when it enters the `DataModel` |
| `AudioPlayer` | per R2's `AutoLoad` rule |
| `SurfaceAppearance` maps | when the parent `MeshPart` is first rendered |
| `Animation` | synchronous only, at `Animator:LoadAnimation` (8.8); `PreloadAsync` is the asynchronous path |
| `InsertService:LoadAsset` | when the method is called |

`PreloadAsync` and the deprecated `Preload` request content regardless of
ancestry or visibility. A request already in flight continues if the consumer
is detached or destroyed; the consumer simply stops observing it.

**rustblox choice:** local decoding starts when a model/UI instance enters the
`DataModel`, not when it becomes visible in a viewport. The original engine may
defer texture and mesh streaming until the instance is on screen; the local
store makes eager loading deterministic and cheap enough for rustblox.

### 9.4 Explicit retries

These actions retry a key whose status is `Failure`:

- assigning a non-empty reference to the consuming property, when that
  property is script-writable, even if the new string is the same as the
  failed one;
- calling `ContentProvider:PreloadAsync` with the asset;
- calling the deprecated `ContentProvider:Preload` with the asset;
- calling `InsertService:LoadAsset` for the id.

A retry clears the failure record, sets `Loading`, increments the queue and
starts a fresh file read and hash verification. If the retry fails again,
`AssetFetchFailed` fires again. If it succeeds, the consumer updates normally.

The renderer and the audio mixer never retry a failed key on their own. This
is the "does not retry during the session" rule in R1, expressed at the
provider level.

### 9.5 `ContentProvider:PreloadAsync`

`PreloadAsync(contentIdList, callbackFunction?)` collects content references
from every instance in the list and its descendants, in depth-first pre-order.
For each instance it examines the properties in the table below. Empty, object
and opaque values are skipped. The first occurrence of a canonical key wins;
duplicates are visited once. An `Animation` that has a `KeyframeSequence`
child contributes no asset key, because the child wins under 8.8.

| Class | Properties (precedence order) | Kind |
|:------|:------------------------------|:-----|
| `Decal`, `Texture` | albedo per 8.1; `NormalMapContent`, `NormalMap`; `RoughnessMapContent`, `RoughnessMap`; `MetalnessMapContent`, `MetalnessMap`; `EmissiveMaskContent` | `image` |
| `MeshPart` | `MeshContent`, `MeshId` | `mesh` |
| `MeshPart` | `TextureContent`, `TextureID` | `image` |
| `FileMesh`, `SpecialMesh` | `MeshContent`, `MeshId` | `mesh` |
| `FileMesh`, `SpecialMesh` | `TextureContent`, `TextureId` | `image` |
| `Sound` | `AudioContent`, `SoundId` | `audio` |
| `AudioPlayer` | `AudioContent`, `Asset` | `audio` |
| `ImageLabel`, `ImageButton` | `ImageContent`, `Image`; `ImageButton` hover and pressed images | `image` |
| `Animation` | `AnimationContent`, `AnimationId` | `animation` |
| `Sky` | all skybox, sun and moon `Content`/`ContentId` pairs | `image` |
| `Beam`, `Trail`, `ParticleEmitter` | `TextureContent`, `Texture` | `image` |
| `SurfaceAppearance` | **ignored**, including when reached as a descendant | — |
| anything else | ignored | — |

`SurfaceAppearance` is skipped because S4 documents that it relies on processed
texture-pack assets rather than individual textures. Its maps still stream in
during rendering.

Behaviour:

- `contentIdList` must be an array-like table whose entries are `Instance`
  values; otherwise the call raises an argument error. `callbackFunction` must
  be `nil` or a function; otherwise it raises.
- If no key is collected, the call returns immediately and invokes no
  callback.
- Every collected key is requested (retrying `Failure` as in 9.4).
- If every collected key is already `Success` after that step, the callbacks
  run synchronously in collection order and the call returns without yielding.
- Otherwise the call yields. At the content phase where every key in the
  snapshot is terminal, the callbacks run once each in collection order and
  the thread resumes at the waiting-threads drain.
- A callback receives the canonical key string (the trimmed raw string for an
  invalid reference) and the terminal status (`Success` or `Failure`).
- Asset failures do not make `PreloadAsync` raise. For each failed key the
  provider writes one `warn` output record naming the key and reason, then
  invokes the callback with `Failure`.
- A callback that raises aborts the remaining callbacks and makes the resumed
  `PreloadAsync` raise that error. The loads themselves continue in the
  background. See open question 14.

`ContentProvider:Preload(contentId)` is the deprecated single-key form. It
creates or retries one request and returns immediately; it has no callback and
does not yield.

### 9.6 Status signals and failure events

`ContentProvider:GetAssetFetchStatus(contentId)` returns the current status.
An empty string returns `None`. An invalid non-empty reference returns `None`
until it is requested, then `Failure`.

`ContentProvider:GetAssetFetchStatusChangedSignal(contentId)` returns a stable
signal for that canonical key. It fires with one `Enum.AssetFetchStatus`
argument on every transition (`None` is not fired on subscription; the first
fire is `Loading` when a request starts). An empty string returns a signal
that never fires.

`ContentProvider.AssetFetchFailed(assetId)` fires once for every
`Loading` → `Failure` transition, with the canonical key (or the trimmed raw
string for an invalid reference). It fires for implicit property loads,
`PreloadAsync`, `Preload` and `InsertService` failures alike. A later explicit
retry that fails again fires it again.

## 10. `InsertService:LoadAsset`

`InsertService:LoadAsset(assetId)` loads one `model` entry from the local
store. It does not contact Roblox and performs no ownership or permission
check: every model entry in the content directory is authorised. This is a
**rustblox choice**; there is no creator identity to compare.

The contract is:

- `assetId` is an `int64` greater than zero. Zero, negative values and
  non-integral values raise a script error before any request.
- The content key is `rbxassetid://<decimal id>`. A manifest entry with a
  different kind is a failure.
- The file must be a `.rbxm` or `.rbxmx` model container and must parse under
  R4/R5. An empty file, a malformed container or a file containing no roots is
  a failure.
- On success, the return value is a fresh deep clone:
  - if the file has exactly one root and that root is a `Model`, that `Model`
    is cloned and returned directly, with its original `Name`;
  - otherwise a new `Model` is created and every root is cloned as its child.
    Its name is the entry's optional `name`, or `Asset<id>` when `name` is
    absent.
- The returned instance has `Parent = nil` and is not inserted into the
  service or the workspace. The caller parents it.
- Successive calls return distinct instance trees; editing one does not change
  the cache or a later result.
- A failure raises a script error whose message names the asset id. The
  canonical rustblox message is
  `InsertService: asset <id> could not be loaded`; the exact text is not part
  of the contract. The provider records
  `Failure`, fires `AssetFetchFailed`, and logs the reason only under
  `--verbose`.
- If the key is already `Success`, the call returns without yielding. If the
  key is `None`, `Loading` or `Failure`, it requests the key (retrying
  `Failure`) and yields until the content phase that makes it terminal.

`loadAsset` is the deprecated lowercase alias and behaves identically.
`LoadAssetVersion` and `GetLatestAssetVersionAsync` are not supported against
the local store; they raise `InsertService: asset versions are not supported`
(open question 13). `AllowInsertFreeModels` is stored and ignored.

## 11. Content and asset-cache directories

### 11.1 Syntax

The `player` binary accepts `--content-dir <DIR>`, `--fetch-assets <on|off>`
and `--asset-cache-dir <DIR>` (each also in the `--name=value` form) on `run`,
`session` and `play`:

```text
player run <place> [--frames N] [--dt SECONDS] [--context server|client]
                   [--content-dir DIR] [--fetch-assets on|off]
                   [--asset-cache-dir DIR] [--strict] [--verbose]
player session <place> [--clients N] [--frames N] [--dt SECONDS]
                       [--content-dir DIR] [--fetch-assets on|off]
                       [--asset-cache-dir DIR] [--strict] [--verbose]
player play <place> [--width PIXELS] [--height PIXELS] [--fps-cap N]
                    [--session-clients N] [--content-dir DIR]
                    [--fetch-assets on|off] [--asset-cache-dir DIR]
```

The flags are accepted anywhere among that subcommand's options but before a
`--` separator. Repeating one keeps the last value. Their help text is:

```text
--content-dir <DIR>  Local content directory (default <place-directory>/content)
--fetch-assets <on|off>  Fetch public assets from Roblox (default on for play, off otherwise)
--asset-cache-dir <DIR>  Asset cache directory (default ./rbx-assets-cache)
```

`--fetch-assets` is on by default for `play` and off by default for `run` and
`session`. `--asset-cache-dir` defaults to `./rbx-assets-cache` for every
subcommand.

### 11.2 Resolution and errors

- With the flag, `<DIR>` is resolved against the process's current working
  directory, not the place's directory. `~` and environment variables are not
  expanded.
- If `<DIR>` does not exist, the process prints
  `error: content directory <DIR> does not exist` to stderr and exits with
  status 1.
- If `<DIR>` exists but is not a directory, it prints
  `error: content directory <DIR> is not a directory` and exits with status 1.
- An omitted value, an empty value or a second positional argument after the
  flag is a usage error: status 2.
- A malformed or invalid `manifest.json` is a startup failure:
  `error: content manifest <path>: <reason>`, status 1.
- A valid directory with no `manifest.json` starts with an empty id store.
  `rbxasset://`, `rbxlocal://` and `file://` still work.
- With no flag, the default is `<project-root>/content`, where the project
  root is the directory containing the place file after canonicalisation. If
  that directory is absent, the run starts with an empty store and no error.
  If it exists but is not a directory, the run starts with an empty store and
  prints a note only under `--verbose`.
- The content directory is never created or modified.
- The project root used by `rbxlocal://` is always the place file's directory;
  `--content-dir` does not move it.
- `--fetch-assets` accepts exactly `on` and `off`, compared case-insensitively.
  Any other value is a usage error: status 2. The flag never enables a source
  other than the public asset-delivery route of section 5.5.1.
- `--asset-cache-dir <DIR>` is resolved against the process's current working
  directory, like `--content-dir`. `~` and environment variables are not
  expanded. An omitted or empty value is a usage error: status 2.
- With fetching on, a missing cache directory is created on startup. If it
  cannot be created, or the named path exists but is not a directory, the
  process prints `error: asset cache directory <DIR>: <reason>` and exits with
  status 1. With fetching off, an absent cache directory is not created and
  the cache is simply empty.
- The asset cache directory must not be the content directory or a directory
  inside it. rustblox does not enforce this with an error; a user who chooses
  such a path still gets the section 5.5 precedence, with local manifest
  entries winning. See open question 23.
- In `session`, the server and all in-process clients share one provider,
  status map, request budget, cache directory and decoded cache.
  **rustblox choice:** see open question 18.

## 12. Missing content

Missing content never becomes a visible placeholder. The following table is
the complete observable fallback:

| Consumer | Empty reference | Missing, malformed or wrong kind |
|:---------|:----------------|:----------------------------------|
| `Decal`, `Texture` | draws nothing | draws nothing |
| `ImageLabel`, `ImageButton` | background only; `IsLoaded = false`; `ContentImageSize = (0, 0)` | same |
| `MeshPart` | block of `Size` | block of `Size` |
| `FileMesh`, `SpecialMesh` | parent primitive | parent primitive |
| `MeshPart` texture | no texture; `Color`/material only | same |
| `SurfaceAppearance` role | role default from 8.4 | role default from 8.4 |
| `Sound` | `IsLoaded = false`, `TimeLength = 0` | same; `Play()` is silent and ends without `Loaded` |
| `AudioPlayer` | `IsReady = false`, `TimeLength = 0` | same |
| `Animation` | with no `KeyframeSequence` child, `LoadAnimation` raises `AnimationNotResolved` | same |
| `InsertService:LoadAsset` | raises | raises |
| `Sky`, `Beam`, `Trail`, `ParticleEmitter` | no image, no substitute | same |

No consumer substitutes a magenta checkerboard, a missing-texture checker, a
default Roblox image, an extra network request beyond the section 5.5 attempt
policy, or a generated thumbnail. A failed asynchronous key still appears in
`GetAssetFetchStatus` as `Failure`, still fires `AssetFetchFailed`, and is
still retried by an explicit request (9.4).
A synchronous `Animation` failure has no status and no
`AssetFetchFailed`, as 8.8 states.

`--verbose` prints one stderr line per first failure with the reason category.
Without `--verbose`, ordinary renderer and audio failures are silent apart
from the status map and events. `PreloadAsync` always emits a `warn` record for
a failure, as 9.5 states.

## 13. Test vectors

All paths use `<content>` for the content directory and `<project>` for the
place file's directory. Status values use the numeric `AssetFetchStatus`
values in parentheses.

### 13.1 URI canonicalisation and resolution

| # | Input | Canonical key | Targeted file or result |
|:-:|:------|:--------------|:------------------------|
| U1 | `""` | none | empty reference; status `None`; no request |
| U2 | `"   "` | none | empty reference |
| U3 | `"rbxassetid://123"` | `rbxassetid://123` | manifest entry for 123 |
| U4 | `"  RBXASSETID://000123  "` | `rbxassetid://123` | same entry as U3 |
| U5 | `"rbxassetid://0"` | `rbxassetid://0` | normal id key; no special empty handling |
| U6 | `"rbxassetid://12a"` | `rbxassetid://12a` (raw) | invalid; request ends `Failure` |
| U7 | `"rbxassetid://123/"` | `rbxassetid://123/` (raw) | invalid |
| U8 | `"rbxasset://textures/face.png"` | `rbxasset://textures/face.png` | `<content>/rbxasset/textures/face.png` |
| U9 | `"rbxasset://textures/../textures/face.png"` | `rbxasset://textures/face.png` | same as U8 |
| U10 | `"rbxasset://../face.png"` | raw | invalid: escapes the root |
| U11 | `"rbxasset://textures/a%20b.png"` | `rbxasset://textures/a b.png` | `<content>/rbxasset/textures/a b.png` |
| U12 | `"rbxlocal://models/../models/crate.glb"` | `rbxlocal://models/crate.glb` | `<project>/models/crate.glb` |
| U13 | `"rbxlocal://../../etc/passwd"` | raw | invalid: escapes the project root |
| U14 | `"file:///tmp/a.png"` | `file:///tmp/a.png` | `/tmp/a.png` |
| U15 | `"file://relative.png"` | raw | invalid: not absolute |
| U16 | `"file:///tmp/a%20b.png"` | `file:///tmp/a b.png` | `/tmp/a b.png` |
| U17 | `"https://example.invalid/a.png"` | `https://example.invalid/a.png` | exact manifest key only |
| U18 | `"https://example.invalid/a.png#frag"` | `https://example.invalid/a.png` | fragment removed; exact key |
| U19 | `"rbxthumb://type=Asset&id=24813339&w=150&h=150"` | same | manifest entry, else `<content>/thumbnails/Asset/24813339_150x150.png` |
| U20 | `"rbxthumb://h=150&w=150&id=24813339&type=asset"` | `rbxthumb://type=Asset&id=24813339&w=150&h=150` | same as U19 |
| U21 | `"rbxthumb://type=Asset&id=1&w=150&h=200"` | raw | invalid: unsupported size pair |
| U22 | `"rbxthumb://type=Nope&id=1&w=150&h=150"` | raw | invalid: unknown type |
| U23 | `"rbxhttp://Thumbs/x"` | `rbxhttp://Thumbs/x` | unsupported scheme; `Failure` |
| U24 | `"rbxtemp://1"` | `rbxtemp://1` | unsupported scheme; `Failure` |
| U25 | `"rbxgameasset://Images/Potion"` | `rbxgameasset://Images/Potion` | unsupported scheme; `Failure` |
| U26 | `"asset://pixel"` | `asset://pixel` | unsupported scheme; `Failure` |
| U27 | `"images/a.png"` | raw | invalid: no scheme |
| U28 | `"http://example.invalid/a b.png"` | raw | invalid: raw space |
| U29 | `"rbxasset://textures/face.PNG"` | `rbxasset://textures/face.PNG` | path is case-sensitive; does not match `face.png` |

R1: a request for U3 where no manifest entry exists transitions
`None -> Loading -> Failure`; `AssetFetchFailed("rbxassetid://123")` fires
once and `RequestQueueSize` returns to 0. R2: U17 performs no network I/O; a
network-capture test observes no socket.

### 13.2 Manifest and hash

Setup: `<content>/manifest.json` with entry
`rbxassetid://100 -> files/a.png`, correct SHA-256 and size.

| # | Change | Expected |
|:-:|:-------|:---------|
| M1 | none | `PreloadAsync` callback `("rbxassetid://100", Success)`; queue 0 |
| M2 | one byte of `files/a.png` changed | `Failure`; decoded-cache empty; one warning |
| M3 | `size` set one byte too high | `Failure`; digest is not checked after a size mismatch |
| M4 | `path` points at a missing file | `Failure` |
| M5 | `path` is `../outside.png` | player exits 1 at startup with a manifest error |
| M6 | `version` is `2` | player exits 1 at startup |
| M7 | entry `kind` is `"text"` | player exits 1 at startup |
| M8 | two entries canonicalise to `rbxassetid://100` | first wins; second ignored with a warning |
| M9 | entry id is `rbxassetid://000100` | canonicalises to `rbxassetid://100`; matches M1 |
| M10 | entry id is `rbxlocal://x` | entry ignored with a warning; manifest remains valid |
| M11 | manifest JSON is truncated | player exits 1 at startup |
| M12 | manifest absent, `<content>/rbxasset/a.png` exists | `rbxasset://a.png` succeeds; `rbxassetid://100` fails |

### 13.3 Image decoding

| # | Input | Expected decoded value |
|:-:|:------|:-----------------------|
| I1 | 1×1 PNG, RGBA texel `(10, 20, 30, 40)` | width 1, height 1, RGBA8 bytes `[10, 20, 30, 40]` |
| I2 | 16-bit grayscale PNG with sample `0x8000` | RGBA8 `(128, 128, 128, 255)` by rounding |
| I3 | 8×8 red JPEG | width 8, height 8; every sampled pixel within 2 of `(255, 0, 0)` |
| I4 | 2×2 24-bit bottom-left-origin TGA, stored rows bottom-first: lower row blue, green; upper row red, white | decoded top-left red, top-right white, bottom-left blue, bottom-right green; alpha 255 |
| I5 | I4 encoded with TGA RLE packets | identical to I4 |
| I6 | 32-bit TGA with alpha `0x00`, `0x7F`, `0x80`, `0xFF` | alpha bytes preserved |
| I7 | 4097×1 PNG | `Failure` (`too_large`) |
| I8 | 0×0 or truncated PNG | `Failure` |
| I9 | valid BMP renamed to `.png` | `Failure` (`unsupported_format`); no BMP decoder |
| I10 | TGA bytes in a path without `.tga` extension | `Failure`; TGA sniffing requires the extension |

### 13.4 Audio decoding

| # | Input | Expected |
|:-:|:------|:---------|
| A1 | WAV PCM 16-bit mono 8000 Hz, samples `0, 16384, -32768, 32767` | samples `0.0, 0.5, -1.0, 32767/32768`; `TimeLength == 0.0005` |
| A2 | WAV PCM 24-bit value `0x800000` | sample `-1.0` |
| A3 | WAV IEEE float32 mono 48000 Hz, sample `0.25` | sample `0.25`; duration exact |
| A4 | WAV with format 2 (ADPCM) | `Failure` (`unsupported_format`) |
| A5 | FLAC mono 44100 Hz, 4410 frames | 4410 samples; `TimeLength == 0.1` |
| A6 | Ogg Vorbis stereo 48000 Hz, nominal 0.1 s | 2 channels, 48000 Hz; decoded duration within ±0.02 s |
| A7 | MP3 Layer III mono 44100 Hz, nominal 0.1 s | 1 channel, 44100 Hz; decoded duration within 0.09–0.12 s |
| A8 | Ogg Opus stream | `Failure` (`unsupported_format`) |
| A9 | 9-channel WAV | `Failure` (`unsupported_format`) |
| A10 | 0-byte audio or random bytes | `Failure` |

### 13.5 Mesh normalisation

`M1.` An OBJ quad mesh has source vertices

```text
A = (0, 0, 0)
B = (2, 0, 0)
C = (0, 4, 0)
D = (0, 0, 6)
```

After the 180-degree Y rotation:

```text
A' = (0, 0, 0)
B' = (-2, 0, 0)
C' = (0, 4, 0)
D' = (0, 0, -6)
bounds = min (-2, 0, -6), max (0, 4, 0)
center = (-1, 2, -3)
extent = (2, 4, 6)
```

The unit coordinate of `B'` is

```text
((-2 - (-1)) / 2, (0 - 2) / 4, (0 - (-3)) / 6)
= (-0.5, -0.5, 0.5)
```

For a `MeshPart` with `Size = (10, 8, 4)`, the part-local vertex is
`(-5, -4, 2)`, and the whole mesh bounds map to
`[-5, 5] × [-4, 4] × [-2, 2]`.

For a `FileMesh` `SpecialMesh` with `Scale = (2, 0.5, 1)`, the same vertex is

```text
(-0.5 * 2 * 2, -0.5 * 4 * 0.5, 0.5 * 6 * 1)
= (-2, -1, 3)
```

and the geometry bounds are `[-2, 2] × [-1, 1] × [-3, 3]`.

`M2.` A source mesh whose Y extent is zero (all vertices at `y = 2`) has
`center.y = 2` and `extent.y = 0`. Every normalised vertex has `unit.y = 0`;
a `MeshPart` of `Size.Y = 8` still places every vertex at part-local `y = 0`,
producing a flat mesh.

`M3.` A glTF root node with translation `(1, 2, 3)` and a child mesh vertex
`(1, 0, -1)` produces the world position `(2, 2, 2)`, then the rotated
position `(-2, 2, -2)`.

`M4.` Using M1's bounds, a source vertex `B' = (-2, 0, 0)` with normal
`(0, 0, 1)` has unit coordinate `(-0.5, -0.5, 0.5)` and rotated normal
`(0, 0, -1)`. After a `MeshPart` scaling by `Size = (10, 8, 4)`, the position
is `(-5, -4, 2)` and the normal remains `(0, 0, -1)` after inverse-transpose
normalisation.

`M5.` A mesh with bounds `min = max = (5, 5, 5)` has zero extent on every
axis; every unit coordinate is `(0, 0, 0)` and the rendered mesh collapses to
the part origin rather than dividing by zero.

`M6.` A `MeshPart` loaded from a place whose mesh entry is missing draws a
block of its `Size`; after five frames its status is still `Failure`,
`RequestQueueSize` is 0 and no new `AssetFetchFailed` has fired.
`PreloadAsync({meshPart})` starts a new request and fires a new
`AssetFetchFailed` if it fails again. `MeshPart.MeshContent` and `MeshId` are
not script-writable (T1), so a script cannot retry them by assignment.

### 13.6 Animation extraction

`N1.` A `.rbxmx` with one root `KeyframeSequence` named `Wave`, `Loop = true`,
`Priority = Action`, and keyframes at 0 and 1 second yields a track with
`Length == 1.0`, `Looped == true`, `Priority == Action`, and the poses from
that sequence.

`N2.` A `.rbxm` whose roots are a `Folder` and then a `KeyframeSequence`
extracts the sequence; the folder is ignored.

`N3.` A `.rbxmx` with a root `Animation` containing a `KeyframeSequence` child
extracts the child. The `AnimationId` is not followed.

`N4.` A `.rbxmx` with two root `KeyframeSequence` instances extracts the first
in document order and emits a warning under `--verbose`.

`N5.` A model file with no `KeyframeSequence` anywhere makes
`Animator:LoadAnimation` raise `AnimationNotResolved`.

`N6.` A `.rbxmx` with a non-finite `Keyframe.Time` makes `LoadAnimation` raise
`InvalidAnimationData`, per R3.

### 13.7 SurfaceAppearance

Setup: a place contains a `MeshPart` with `TextureID = "rbxassetid://10"` (image
A) and a child `SurfaceAppearance` with `ColorMapContent = "rbxassetid://11"`
(image B) and empty normal, roughness, metalness and emissive maps.

| # | Observation | Expected |
|:-:|:------------|:---------|
| SA1 | Effective albedo | image B |
| SA2 | Effective normal | geometric normal |
| SA3 | Effective roughness and metalness | parent material values |
| SA4 | Effective emission | none |
| SA5 | `PreloadAsync({surfaceAppearance})` | no requests, no callbacks, queue unchanged |
| SA6 | `PreloadAsync({meshPart})` | requests mesh and `TextureContent`/`TextureID` only; not SA maps |
| SA7 | Parent `MeshPart` first rendered | SA map keys move to `Loading`, then terminal; missing roles keep defaults |
| SA8 | SA exists but every map is empty, `MeshPart.TextureID` is A | A is not drawn; the SurfaceAppearance defaults replace it |

### 13.8 Load-state sequences

Frame notation: `F0` is the frame in which the listed operation runs; the
content phase of `F0` may already have passed. `F1` is the next frame.

`L1. ImageLabel success.`

```text
Setup: the status-changed signal for rbxassetid://100 is subscribed before F0.
F0: label.Image = "rbxassetid://100"; label.Parent = playerGui
    IsLoaded = false
    ContentImageSize = (0, 0)
    GetAssetFetchStatus("rbxassetid://100") = Loading (3)
    RequestQueueSize = 1
F1 content phase:
    status = Success (0)
    RequestQueueSize = 0
    IsLoaded = true
    ContentImageSize = (2, 2)     -- manifest image is 2x2
    status signal values: Loading, Success
F1 after the phase:
    label.Image = "rbxassetid://100"   -- same value
    no request, no signal, IsLoaded stays true
    label.Image = ""
    IsLoaded = false, ContentImageSize = (0, 0)
    status of rbxassetid://100 remains Success, queue 0
```

`L2. Failure and explicit retry.`

```text
F0: label.Image = "rbxassetid://404" (no entry); label.Parent = playerGui
    Loading, queue 1, IsLoaded false
F1: Failure, queue 0, IsLoaded false
    AssetFetchFailed("rbxassetid://404") fired once
F1 later: label.Image = "rbxassetid://404"
    Loading, queue 1, IsLoaded false
F2: Failure, queue 0
    AssetFetchFailed fired a second time
```

If an entry for 404 is added between F0 and F2, F2 is `Success` and the second
retry emits no failure.

`L3. Request before any consumer.`

```text
GetAssetFetchStatus("rbxassetid://100") = None (2)
RequestQueueSize = 0
```

`L4. Duplicate consumers.`

```text
F0: two ImageLabels with rbxassetid://100 become DataModel descendants
    one request, queue 1, status Loading
F1: both IsLoaded = true; status Success; queue 0
```

`L5. PreloadAsync, mixed cached and missing.`

```text
Setup: rbxassetid://200 is already Success; rbxassetid://201 has no entry.
F0: ContentProvider:PreloadAsync({decal200, sound201}, callback)
    sound201 status Loading; queue 1
    PreloadAsync yields; no callback yet
F1 content phase:
    sound201 Failure; queue 0
    warn record for rbxassetid://201
    callback("rbxassetid://200", Success)
    callback("rbxassetid://201", Failure)
F1 waiting-thread drain:
    PreloadAsync returns nil
```

`L6. PreloadAsync, all cached.`

```text
F0: ContentProvider:PreloadAsync({decal200}, callback)
    callback("rbxassetid://200", Success) runs synchronously
    PreloadAsync returns without yielding
    a print immediately after the call runs in F0
```

`L7. Sound success and failure.`

```text
Setup: the manifest audio for rbxassetid://300 is 1.5 s long.
F0: sound.SoundId = "rbxassetid://300"; sound.Parent = partInWorkspace
    IsLoaded = false, TimeLength = 0, status Loading, queue 1
F1: IsLoaded = true, TimeLength = 1.5, Loaded("rbxassetid://300") once
    status Success, queue 0
F1 later: sound.SoundId = "rbxassetid://301" (missing)
    IsLoaded = false, TimeLength = 0, status Loading, queue 1
F2: status Failure, queue 0
    no Loaded event
    AssetFetchFailed("rbxassetid://301") once
    if Play() was called during F1, Playing is now false
```

`L8. Invalid reference.`

```text
F0: label.Image = "rbxassetid://12a"; label.Parent = playerGui
    status Loading for the raw key, queue 1, IsLoaded false
F1: Failure, queue 0, IsLoaded false
    AssetFetchFailed("rbxassetid://12a") once
    no file was opened
```

`L9. SurfaceAppearance preload.`

`PreloadAsync({surfaceAppearance})` in F0 returns in F0 with zero callbacks and
`RequestQueueSize` unchanged. Rendering the parent `MeshPart` in F1 moves each
non-empty map key to `Loading`; F2 applies the terminal statuses.

### 13.9 InsertService

`P1.` Manifest entry `rbxassetid://500`, kind `model`, file with one root
`Model` named `Doge`. `InsertService:LoadAsset(500)` returns a `Model` named
`Doge` with `Parent == nil` and the same child structure. A second call returns
a different instance with equal structure.

`P2.` Manifest entry `rbxassetid://501`, kind `model`, file with two root
`Part` instances and no `name`. `LoadAsset(501)` returns a new `Model` named
`Asset501` containing both parts.

`P3.` `P2` with entry `name = "Crate"` returns a `Model` named `Crate`.

`P4.` `LoadAsset` for a missing id raises; `pcall` is false; the message
contains the decimal id; `AssetFetchFailed("rbxassetid://<id>")` fired once.

`P5.` `LoadAsset` for an entry whose kind is `image` raises and does not
attempt an image decode.

`P6.` `LoadAsset(0)`, `LoadAsset(-1)` and `LoadAsset(1.5)` raise before any
request.

`P7.` `InsertService.loadAsset(500)` behaves exactly like P1.

`P8.` `LoadAssetVersion(500)` raises the unsupported-version error.

### 13.10 Command line

| # | Invocation | Expected |
|:-:|:-----------|:---------|
| C1 | `player run place.rbxlx --frames 0 --content-dir content` | status 0 when `content/` is a directory |
| C2 | `player run place.rbxlx --frames 0 --content-dir=content` | same as C1 |
| C3 | `player run place.rbxlx --content-dir` | status 2; `error: --content-dir expects a path` |
| C4 | `player run place.rbxlx --content-dir=` | status 2 |
| C5 | `player run place.rbxlx --content-dir missing` | status 1; `error: content directory missing does not exist` |
| C6 | `player run place.rbxlx --content-dir place.rbxlx` | status 1; `error: content directory place.rbxlx is not a directory` |
| C7 | C1 with a malformed `manifest.json` | status 1; the message starts `error: content manifest` |
| C8 | place at `/p/place.rbxlx`, no flag, `/p/content/manifest.json` present | the default store is used |
| C9 | place at `/p/place.rbxlx`, no flag, `/p/content` absent | boots; id, thumbnail and remote references fail; direct schemes work |
| C10 | `player session place.rbxlx --clients 2 --frames 0 --content-dir content` | both contexts share one queue and decoded cache |
| C11 | `player --help` | the help text contains the `--content-dir` line |
| C12 | `player run place.rbxlx --frames 0` with no fetch flag | fetching is off; no socket is opened; the default cache directory is `./rbx-assets-cache` |
| C13 | `player play place.rbxlx --fetch-assets off` | the window starts; fetching is off |
| C14 | `player run place.rbxlx --fetch-assets on` | fetching is on |
| C15 | `player session place.rbxlx --clients 2 --fetch-assets=on` | fetching is on; both contexts share one request budget |
| C16 | `player run place.rbxlx --fetch-assets maybe` | status 2 |
| C17 | `player run place.rbxlx --fetch-assets` | status 2; `error: --fetch-assets requires a value` |
| C18 | `player run place.rbxlx --asset-cache-dir=` | status 2 |
| C19 | `player run place.rbxlx --asset-cache-dir cache` | cache root is `./cache`; it is created if a fetch succeeds |
| C20 | `player run place.rbxlx --asset-cache-dir place.rbxlx` with fetching on | status 1; `error: asset cache directory place.rbxlx: ...` |
| C21 | `player play place.rbxlx` with no fetch flag | fetching is on by default |
| C22 | C12 with a cache hit for `rbxassetid://100` | the cached bytes load with no network |
| C23 | C12 with no cache entry for `rbxassetid://100` | `Failure` with reason `fetch_disabled`; no network |

### 13.11 Missing content

| # | Setup | Expected |
|:-:|:------|:---------|
| X1 | `Decal.ColorMapContent = "rbxassetid://404"` on a part | nothing drawn; no placeholder; status `Failure`; `AssetFetchFailed` once |
| X2 | `ImageLabel.Image = "rbxassetid://404"` | background only; `IsLoaded = false`; `ContentImageSize = (0, 0)` |
| X3 | a place-loaded `MeshPart` with missing `MeshContent` and `Size = (4, 2, 1)` | block of `(4, 2, 1)`; no retry after five frames |
| X4 | `SpecialMesh.MeshType = FileMesh`, `MeshId = "rbxassetid://404"` | parent primitive |
| X5 | `Sound.SoundId = "rbxassetid://404"`; `Play()` | silence; `IsLoaded = false`; no `Loaded`; `AssetFetchFailed` once |
| X6 | `Animation.AnimationId = "rbxassetid://404"`; `Animator:LoadAnimation` | `AnimationNotResolved` error |
| X7 | `InsertService:LoadAsset(404)` | `pcall` false; `AssetFetchFailed` once |
| X8 | a place-loaded `SurfaceAppearance` with `NormalMapContent = "rbxassetid://404"` | geometric normal; no placeholder normal map |
| X9 | `rbxasset://textures/face.png` with no file | missing; no bundled fallback |

### 13.12 Fonts

| # | Setup | Expected |
|:-:|:------|:---------|
| F1 | `Font.new("Arimo")` | the package family `Arimo.json` when the package source is installed, otherwise system Arimo; no `ContentProvider` request; `RequestQueueSize` unchanged |
| F2 | `Font.new("rbxasset://fonts/families/Arimo.json")` | the descriptor is read and its faces render the text; the package source may fetch `content-fonts.zip`; no status entry and no `ContentProvider` request |
| F3 | `Font.new("rbxassetid://123")` | the URI family is unresolved; the next alternative or the default chain is used; no status entry and no request |
| F4 | `Font.new("NoSuchFamily, BuilderSans.json")` | the second alternative resolves after the missing family; see `client-content.md` section 6.2 |

### 13.13 Remote source, cache and policy

These vectors use a scripted fake transport and synthetic bytes; no test opens
a socket. "Request count" means calls to the fake transport, each standing for
one HTTP request. A synthetic 1×1 PNG texel `(10, 20, 30, 40)` is the image
fixture. The default policy is the table in 5.5.5; a vector that names a
different budget or attempt count uses a configured policy.

| # | Setup | Expected |
|:-:|:------|:---------|
| R1 | fetch on; cold cache; transport returns `200`, `image/png`, the PNG | exactly one `RemoteRequest` for asset id 100; request URL `https://assetdelivery.roblox.com/v1/asset?id=100`; `User-Agent` is the 5.5.5 string; no `Cookie`/`Authorization`; decoded 1×1 RGBA `(10, 20, 30, 40)` |
| R2 | transport answers `302` with `Location: https://sc2.rbxcdn.com/abc?__token__=x`, then `200` from that URL | two requests; the second is the exact `Location`; success |
| R3 | `302` with `Location: https://evil.invalid/a` | failure `network`; zero requests to `evil.invalid` |
| R4 | `302` to `http://sc2.rbxcdn.com/a` | failure `network`; no non-TLS request |
| R5 | six chained `302`s to `*.rbxcdn.com` | failure `network`; at most 5 redirects were followed |
| R6 | `200`, `image/png`, PNG bytes | success; decoded image |
| R7 | `200`, `image/png`, BMP bytes | failure `unsupported_format`; no BMP decoder |
| R8 | `200`, `image/tga`, valid TGA | failure `unsupported_format`; remote TGA is never attempted |
| R9 | expected mesh; `200`, `application/octet-stream`, a synthetic version 1.01 FileMesh body | success; decoded bounds match the FileMesh vectors; no `unsupported_format` |
| R10 | `401` | failure `unauthorized`; exactly one request; no retry; nothing cached |
| R11 | `403` | failure `forbidden`; exactly one request; no retry; nothing cached |
| R12 | `404` | failure `missing`; exactly one request; no retry |
| R13 | `429`, `429`, `200` | three requests; recorded sleeps `[0.5 s, 1 s]`; success; one `Loading` and one `Success` event |
| R14 | four `500`s | four requests; recorded sleeps `[0.5 s, 1 s, 2 s]`; failure `server_error`; one `AssetFetchFailed` |
| R15 | budget 2, four `500`s | two requests; sleeps `[0.5 s, 1 s]`; the third attempt fails `budget_exhausted` without a request |
| R16 | fresh cache entry (age 1 h) | success; zero requests; decoded from the cached body |
| R17 | stale cache entry with `etag: "abc"`, transport returns `304` | one conditional request carrying `If-None-Match: "abc"`; success from the existing body; `fetched_at` refreshed; body bytes unchanged |
| R18 | stale cache entry, transport returns `200` with different valid bytes | one request; success from the new body; cache body and metadata replaced |
| R19 | stale cache entry, transport returns `403` | failure `forbidden`; the cache entry is removed |
| R20 | stale cache entry, transport returns `500` four times | failure `server_error`; the stale entry is retained |
| R21 | content manifest entry and a cold cache | success from the manifest; zero requests |
| R22 | content manifest entry with a wrong digest | failure `hash_mismatch`; zero requests; no cache or network fallback |
| R23 | fetch off; fresh or stale cache entry | success from the cache; zero requests; TTL ignored |
| R24 | fetch off; no cache entry | failure `fetch_disabled`; zero requests |
| R25 | fetch on; `https://example.invalid/a.png` with no manifest entry | failure `missing`; zero requests; only `rbxassetid://` is fetchable |
| R26 | first run fetches and caches a 1×1 PNG; second run uses a transport that fails the test if called | second run succeeds from the cache; zero requests |
| R27 | cache `meta.json` has a wrong `sha256` | the entry is treated as absent; one network request |
| R28 | cache `meta.json` is truncated | the entry is treated as absent; one network request |
| R29 | fetched body is 1 byte over the configured per-asset cap | failure `too_large`; nothing written to the cache |
| R30 | `200` with `Content-Type: text/html` for an image | failure `unsupported_format`; the body is not decoded |
| R31 | `200`, `Content-Encoding: gzip`, `binary/octet-stream`, gzipped version 1.01 FileMesh | success; the decompressed payload is sniffed as FileMesh, decoded with non-empty bounds, and `body.bin` is the decompressed payload; `meta.json` records `"content_encoding": "gzip"` |
| R32 | wire bytes begin `1f 8b 08` but there is no `Content-Encoding` | failure `unsupported_format`; no implicit inflation |
| R33 | `Content-Encoding: gzip` but the wire bytes are not a gzip stream | failure `decode`; nothing cached |
| R34 | `Content-Encoding: br` (or a comma-separated list) | failure `unsupported_encoding`; nothing sniffed or cached |
| R35 | compressed wire body over the configured per-asset cap | failure `too_large` before inflation |
| R36 | small gzip stream that inflates past the configured per-asset cap | failure `too_large`; inflation stops at the cap + 1 and nothing is cached |
| R37 | fresh cache entry whose `meta.json` records `content_encoding: gzip` | success from the decompressed `body.bin`; zero requests; no second inflation |
| R38 | manually invoked live check of `rbxassetid://1086413449` through the production transport | ignored by default because it needs network; a run decodes a FileMesh with non-empty bounds |

## 14. Open questions

1. **Alias synchronisation.** The original engine may keep
   `Content`/`ContentId` alias pairs synchronised when either is written.
   rustblox defines precedence instead and does not rewrite the other property.
   Should later implementations synchronise them, and if so, in which
   direction?
2. **`rbxasset` built-ins.** The original application ships a content folder
   with default textures. rustblox accepts a user-supplied `rbxasset/` tree but
   ships nothing. Should a later distribution ship its own freely licensed
   defaults or keep failing?
3. **`http(s)` policy.** This spec uses remote URLs only as local manifest
   keys. Is an optional, explicitly enabled HTTP fetch from user-approved hosts
   wanted later, or should rustblox remain permanently offline?
4. **Thumbnails.** rustblox uses mirrored thumbnail images and never renders a
   thumbnail from a model or avatar. Should a generated thumbnail path be
   added, and if so with what deterministic renderer state?
5. **Image details.** EXIF orientation, ICC profiles, PNG gamma, preserved
   16-bit precision, BMP support, grayscale and colormapped TGA, and 16-bit
   TGA are all currently unsupported or ignored. Which of these should be
   accepted?
6. **`rbxassetid` syntax.** Should `rbxassetid://123?query`, a trailing slash,
   the legacy `http://www.roblox.com/asset/?id=123` form or whitespace inside
   the digits ever be accepted? The current rule is digits only.
7. **OBJ orientation and units.** glTF's +Y up/+Z forward convention is
   applied to OBJ as well. Is there a better convention for OBJ, and should
   source units be scaled from metres to studs for glTF?
8. **Mesh metadata.** `MeshPart.InitialSize`, `VertexCount`, `PhysicsData` and
   glTF `MSFT_lod` are ignored. Should content loading populate them or expose
   multiple LODs?
9. **OBJ detail.** Smoothing groups, non-convex polygon triangulation, missing
   UVs, clockwise winding and `mtllib` material extraction are currently
   simplified. Which behaviours are needed for real assets?
10. **glTF detail.** Embedded materials and images are ignored; skinning,
    morph targets and vertex colours are unsupported. Which of these belong to
    a later mesh/avatar path?
11. **Audio detail.** Ogg Opus, compressed WAVE, MPEG Layer II, gapless MP3
    metadata, >8 channels and sample rates above 192 kHz are unsupported.
    Should the accepted set grow, and should MP3/Ogg padding be trimmed?
12. **Texture packs.** `TexturePackContent`/`TexturePack` and `MaterialVariant`
    are ignored. Should a processed texture-pack container be defined, or are
    individual maps sufficient for rustblox?
13. **InsertService scope.** `LoadAsset` is local and has no ownership check.
    `LoadAssetVersion`, `GetLatestAssetVersionAsync`, `Insert`,
    `CreateMeshPartAsync` and package loading are unsupported. Should versioned
    entries, a creator model, or a local package layout be added?
14. **Timeouts and callback errors.** `TimedOut` is never produced, and a
    `PreloadAsync` callback error aborts the remaining callbacks. Should local
    reads have a deadline, and should a callback error be isolated per asset?
15. **Scheme coverage.** `rbxhttp`, `rbxgameasset`, `rbxtemp`, bare relative
    paths, `Content.Object` for editable images/meshes and opaque content all
    fail. Which of these should gain local-store semantics?
16. **Status granularity.** A single key has one status shared by every
    consumer. Is per-consumer status or per-kind status needed when the same
    string is used as different kinds?
17. **Fonts.** Family JSON is now read through the official client package
    source (`client-content.md` section 6). Should faces whose `assetId` is an
    `rbxassetid://` reference also resolve through public asset delivery, and
    if so should they share the package cache or the separate asset cache?
18. **Session sharing.** The in-process session shares one provider across
    server and clients. A later networked session may need per-client content
    state and independent queues.
19. **Manifest policy.** The manifest currently requires SHA-256 on every
    entry and treats a malformed entry as fatal. Is a lenient mode wanted for
    hand-authored development stores?
20. **Hot reload.** Content files and the manifest are read once. Should a
    developer mode watch the directory and invalidate statuses, or is a restart
    the only supported workflow?
21. **Asset-delivery endpoint stability.** The v1 route is a legacy,
    cookie-authenticated API that Roblox may change or remove (S20, S23). The
    v2 JSON redirect and the Open Cloud JSON `location` route are documented
    alternatives. Should the transport prefer one, fall back between them, or
    make the endpoint configurable? The current choice is one route, one
    redirect hop type, no fallback.
22. **Proprietary `.mesh`.** Resolved by `docs/spec/mesh-format.md`: the
    FileMesh container is decoded for versions 1.00 through 5.00 and versions
    6.00/7.00 are rejected as `unsupported_format`. The remote sniffer accepts
    the `version ` signature, and a successful decode no longer fails the
    asset. Any residual layout uncertainty stays in the mesh spec's open
    questions.
23. **Cache placement.** The cache directory may be set inside the content
    directory. The precedence rules still hold, but tools that scan the
    content directory might treat cached files as authored content. Should the
    player reject an overlapping path, and should cache encryption or
    permissions be required?
24. **Authenticated assets.** Resolved by the 2026-12-12 header: local
    `play`, `run` and `session` accept `--credential-file <FILE>` and send the
    `.ROBLOSECURITY` cookie to `roblox.com` hosts only (never to `rbxcdn.com`
    or a look-alike host); without a credential every fetch is anonymous.
    `401`/`403` stay typed, terminal failures and are not retried. Fetched
    bytes are cached by asset id, so the cache is not partitioned per account;
    a restricted asset fetched with a credential stays readable from the
    local cache. The avatar API uses the same credential and host rule.

## 15. Implementation notes (`rbx-assets`)

This section records the choices made by the dom-independent implementation in
`crates/rbx-assets`. It does not change the observable rules above.

### 15.1 API surface

| Item | Covers |
|:-----|:-------|
| `ContentRef` | section 4 canonicalisation, raw and canonical keys, thumbnail fields |
| `ContentStore` | content directory, `manifest.json`, direct-scheme resolution, hash verification |
| `Manifest`, `ManifestEntry` | section 5.2 parsing and warnings |
| `Image`, `Mesh`, `AudioClip`, `AssetContainer` | decoded values of section 3.2 |
| `DecodedCache`, `Artifact`, `CacheBudgets` | section 5.4 artifacts, per-kind budgets and pinning |
| `ContentProvider`, `AssetFetchStatus`, `ProviderEvent` | section 9 statuses, queue, events, `step`, `load_sync` and `load_untracked` |
| `ContentStore::read` | returns the verified bytes and digest for the caller's decoder |
| `AssetContainer` | `.rbxm`/`.rbxmx` bytes passed through for `rbx-formats` to parse |
| `RemoteSource`, `RemoteRequest`, `RemoteResponse`, `RemoteStatus` | the injectable transport of section 5.5.1 |
| `FetchManager`, `FetchPolicy`, `FetchedAsset` | the retry/backoff/budget policy, cache precedence and offline mode of sections 5.5.4–5.5.7 |
| `DiskCache`, `CacheWrite`, `CachedAsset`, `CacheError` | the on-disk body/metadata layout, TTL, wire-encoding record and capacity eviction of section 5.5.3 |
| `Clock`, `Sleeper`, `ThreadSleeper`, `SystemClock` | deterministic test injection for TTL and backoff |

### 15.2 Canonicalisation details

- A `ContentRef` keeps the trimmed raw string, an optional canonical key and a
  source. Empty is the only reference without a key. Invalid references keep
  the trimmed raw string; unsupported schemes keep
  `<lowercase scheme>://<rest>`.
- Raw ASCII space, control characters and NUL are rejected before scheme
  dispatch. For path schemes the percent-decoded path is rejected for
  malformed escapes, invalid UTF-8 or NUL.
- `http`/`https` removes the fragment before percent-escape validation, so a
  malformed escape inside a discarded fragment does not reject the URL. The
  authority, path and query are otherwise kept byte-for-byte.
- Manifest paths are not URIs, so they are not percent-decoded. They use `/`
  separators; a leading `/`, a leading `\`, or a two-character drive prefix is
  treated as absolute and is fatal.
- `file://` parsing on Unix requires a path that starts with `/`. On Windows a
  leading drive component is retained and the canonical key uses forward
  slashes.

### 15.3 Store and manifest details

- The manifest is read once in `ContentStore::open`. A missing file is an
  empty store; a malformed one is a `ManifestError`.
- Symlink escapes for existing manifest targets are fatal at startup and are
  checked again on every read. Direct schemes canonicalise the target against
  their root and reject an escape after symlinks.
- An explicit JSON `null` for `size` or `name` is structurally malformed and
  fatal; it is not the same as omitting the field.
- A `rbxthumb` manifest entry is subject to the same exact-width/height check
  as the fallback thumbnail tree.
- A `size` mismatch is reported before hashing; a digest mismatch is only
  reported when the size matches.

### 15.4 Decoded cache

- Artifacts are `Arc` values keyed by `(kind, sha256)`. Each kind has the soft
  budget from 5.4, evicted least-recently-used first, skipping pinned entries.
- Status records store the kind, digest and failure category but not the
  artifact, so eviction is real. A later `ContentProvider::artifact` call
  reads and decodes the file again without changing the status and without
  firing a signal. An artifact larger than its budget is returned to the
  caller and not retained. A new request consults the cache by digest before
  decoding, so two keys that reference byte-identical files share one `Arc`.
- Pinning is explicit. dom integration pins while a texture, sound, animation
  track or `InsertService` clone holds an artifact.

### 15.5 Load-state machine

- `ContentProvider::request` performs the `None`/`Failure` to `Loading`
  transition synchronously, increments `RequestQueueSize`, queues one job and
  records one `StatusChanged(Loading)` event. A request for `Loading` or
  `Success` is a no-op.
- `ContentProvider::step` is the content phase. It decodes every job queued
  before the call in request order, applies terminal transitions in that
  order, decrements the queue size before returning the events, and returns
  the accumulated events. Section 9.2 permits worker decoding; decoding inside
  the content phase keeps request-order application exact and deterministic
  for the local store.
- Events are `StatusChanged` for every transition and then, on failure,
  `AssetFetchFailed`. Consumer events such as `Sound.Loaded` belong to the
  later dom integration. Because events are returned as one batch after the
  phase, a handler processing the batch observes the queue after every
  transition of that phase.
- `load_sync` is the synchronous test/CLI mode: it requests, runs one phase
  and returns the artifact. It is not the script-visible `PreloadAsync`, whose
  callback collection and yielding belong to the later integration.
- `load_untracked` reads, verifies, decodes and caches a reference without
  creating a status record, queue entry or event. This is the synchronous
  path for `Animator:LoadAnimation` under 8.8: a failure is the caller's
  error, not a `Failure` status, and a later asynchronous request for the
  same bytes reuses the cached artifact.
- Requests made before the first `step` complete in that first phase.
  Requests made after a phase complete in the next phase, which matches the
  frame rule when the caller drives one `step` per content phase.

### 15.6 Image decoder details

- PNG uses `png` with `EXPAND`. Palette and `tRNS` expansion, sub-byte
  grayscale expansion and Adam7 interlacing are handled by the crate. 16-bit
  samples round half-up with `(value + 128) / 257`.
- JPEG uses `jpeg-decoder`. A marker scan reads the frame dimensions before
  decoding so the 4096 limit is enforced before allocation. `L16` output is
  native-endian. CMYK input follows the inverted Adobe convention:
  `r = (255 - c) * (255 - k) / 255`, and likewise for green and blue.
  EXIF orientation, ICC profiles and gamma are ignored.
- TGA is implemented here: image types 2 and 10, 24- or 32-bit true colour,
  bottom-left and bottom-right origins, and RLE packets that may cross
  scanlines. TGA is only attempted when the path extension is `.tga`; PNG and
  JPEG are recognised by their signatures regardless of extension.
- Any other image bytes are `unsupported_format`.

### 15.7 Mesh decoder details

- glTF uses `gltf` without its filesystem importer. `.gltf` external buffers
  and `data:` buffers are resolved here with the containment rule in 6.3.1.
  All `extensionsRequired` entries fail because no extension is implemented.
  Node-graph cycles fail. Sparse accessors, accessor bounds and component types
  are validated by the crate reader.
- Node normals use the inverse-transpose of the node matrix. A singular node
  matrix produces zero normals, which are replaced by the incident flat face
  normal. A supplied zero-length normal is replaced by the first incident
  triangle's face normal.
- OBJ is parsed here. Each face corner is one output vertex and polygons are
  fanned, so shared corners are not deduplicated. Negative indices resolve
  against the current array; a missing UV is `(0, 0)`; `v` is converted to
  `1 - v`; the optional `w` components and smoothing groups are ignored.
  Unknown records and `mtllib`/`usemtl` are ignored.
- Both formats then rotate by 180 degrees about Y, compute bounds over
  referenced vertices, and normalise with the `1e-6` degenerate-extent rule.
  All positions must be finite. Normals are normalised after the rotation; a
  degenerate triangle keeps zero normals.
- `Mesh::part_local_position`/`part_local_normal` implement 7.2;
  `special_local_position`/`special_local_normal` implement 7.3. Both clamp
  their scale to at least `0.001`. The part normal transform is
  `diag(extent / size)`; the special normal transform is `diag(1 / scale)`
  because the extent cancels in 7.3. When an extent axis is degenerate the
  unit transform is singular, so part-local normals are recomputed from the
  triangles in part-local space; `part_local_normals` does this once for the
  whole mesh.
- Limits are 4,000,000 vertices, 4,000,000 triangles and the 512 MiB file
  limit, which is checked before decoding.
- The FileMesh decoder lives in `mesh_roblox.rs`. `mesh.rs` routes any body
  that begins with `version ` there before the glTF and OBJ sniffers; a body
  with that prefix is never retried as OBJ. The decoder handles 1.00, 1.01,
  2.00, 3.00, 3.01, 4.00, 4.01 and 5.00, applies the 1.00 half scale and UV
  flip, performs no axis rotation, and computes bounds over every decoded
  vertex. It validates the v4/v5 skins, bones, name table, subsets and v5
  FACS framing but does not retain them, because the shared `Mesh` value has
  no skin or FACS fields; tangents and vertex colours are likewise skipped.
  Version 3.00 and later boundary tables become `Mesh::lods` ranges; a FileMesh
  without a table gets one range covering every triangle. Versions 6.00 and
  7.00 are parsed only as far as the chunk framing (EOF, duplicate chunks,
  `COREMESH` presence and chunk version), then rejected as
  `unsupported_format`. Every FileMesh failure's detail names the version and
  byte offset.

### 15.8 Audio decoder details

- WAV is parsed here: RIFF/WAVE chunks, format 1 (PCM) or 3 (IEEE float), 8,
  16, 24 or 32-bit integer and 32 or 64-bit float, 1-8 channels and
  1-192,000 Hz. A trailing partial frame is ignored; non-finite float samples
  become zero. Other format tags are `unsupported_format`.
- Ogg, FLAC and MP3 use `symphonia` with only the `ogg`, `vorbis`, `flac` and
  `mp3` features. The first Ogg packet must be the Vorbis identification
  packet, so Ogg Opus, Speex and FLAC-in-Ogg are `unsupported_format` before
  decoding. MP3 frame layer bits are checked, so Layers I and II are
  `unsupported_format`. `ID3v2` tags are skipped before the first frame.
- Decoded samples are clamped to `[-1, 1]`; duration is `frames / rate`.

### 15.9 Container details

- A `.rbxm` starts with `<roblox!`. A `.rbxmx` must have a `<roblox
  version="4">` root after an optional UTF-8 BOM, XML declaration and
  comments. The bytes are passed through unchanged; `rbx-formats` parses the
  instance tree in the caller.
- An empty file is a decode failure; bytes that match no container are
  `unsupported_format`.

### 15.10 Test fixtures

Fixtures are synthetic and committed under `crates/rbx-assets/testdata`; none
were downloaded.

| File | Generation |
|:-----|:-----------|
| `red_8x8.jpg` | ImageMagick 8x8 solid red, 4:4:4, quality 95 |
| `cmyk_8x8.jpg` | ImageMagick 8x8 solid red, CMYK colour space, quality 95 |
| `gray_8x8.jpg` | ImageMagick 8x8 mid-gray, Grayscale colour space, quality 95 |
| `mono_44100_4410.flac` | ffmpeg sine, 44,100 Hz mono, exactly 4,410 samples |
| `stereo_48000.ogg` | ffmpeg `libvorbis`, 48 kHz stereo, 0.1 s nominal |
| `mono_44100.mp3` | ffmpeg `libmp3lame` 64 kbit/s mono, 3,000 input samples (0.068 s nominal); with gapless metadata ignored the decoder yields 4 frames (4,608 samples, 0.1045 s), which is inside A7's 0.09-0.12 s range |
| `stereo_48000.opus` | ffmpeg `libopus`, used only to check that Ogg Opus is rejected |

PNG, TGA, WAV, OBJ and GLB fixtures are built in test code. The FileMesh
vectors are built byte by byte from `docs/spec/mesh-format.md` section 9 in
`crates/rbx-assets/tests/mesh_roblox.rs`: the complete 78-byte 1.00 and
157-byte 3.00 files, the 1.01/2.00/4.00/5.00 prefixes and bodies, LOD
partitioning, the negative vectors, and a truncation sweep at every byte
offset of the complete files. Tests use unique temporary directories for the
store and manifest cases.

### 15.11 Dependencies and build cost

New workspace dependencies:

| Crate | Version | License | Used for |
|:------|:--------|:--------|:---------|
| `png` | 0.18 | MIT OR Apache-2.0 | PNG decoding |
| `jpeg-decoder` | 0.3 | MIT OR Apache-2.0 | JPEG decoding |
| `gltf` | 1.4 | MIT OR Apache-2.0 | glTF 2.0/GLB parsing and accessor readers |
| `symphonia` | 0.5.5 | MPL-2.0 | Ogg Vorbis, FLAC and MP3 decoding (the crate named in the assignment) |

`serde_json` and `sha2` were already workspace dependencies. With `gltf`'s
default features disabled except `utils`, a clean dev build of `rbx-assets`
and its 65 packages took 6.2 s on the development workstation (6.8 s for the
test build, 235-277 MiB of target artifacts); rebuilding only `rbx-assets`
after a source edit took 0.9 s (235 MiB of library artifacts, 277 MiB with
the test harness). These are wall-clock measurements from 2026-12-11 and are
not part of the contract.

### 15.12 Contract notes

No shared contract changed. `AssetContainer` deliberately exposes opaque bytes
plus the container format so the later `rbx-formats` integration can parse
models and extract `KeyframeSequence`s without adding an upward dependency
from `rbx-assets`.

### 15.13 Remote implementation

- `remote.rs` defines the transport-free request/response types and the
  `RemoteSource` trait. A request carries the asset id, the user agent and an
  optional `If-None-Match` value; a response carries a status, content type,
  content encoding, ETag and wire bytes. `RemoteStatus` keeps HTTP status
  classes distinct without exposing an HTTP crate. `ACCEPT_ENCODING` is the
  shared `gzip` token the player sends.
- `fetch.rs` owns `FetchManager`. It consults `DiskCache` first, then calls
  the transport, and maps every outcome to a `LoadErrorKind` from 5.5.6.
  Retries use the fixed delay schedule; `Sleeper` is injectable so tests
  record delays without sleeping. `Clock` is injectable for TTL tests. The
  budget is consumed per request attempt; the synchronous content phase
  issues one request at a time, below the configured concurrency cap. A
  `20x` body's `Content-Encoding` is parsed before sniffing: `gzip`/`x-gzip`
  is inflated with `flate2` under the same byte cap, unknown encodings fail
  as `unsupported_encoding`, and the decoded payload is what gets sniffed,
  digested, cached and returned.
- `disk_cache.rs` owns the `<root>/v1/<id>/body.bin` and `meta.json` layout.
  Writes use a temporary file in the same directory, `sync_all`, then rename;
  body before metadata. Reads verify size and SHA-256 and treat any error as a
  miss. After a write the cache scans metadata for total size and evicts the
  oldest `fetched_at` entries. `body.bin` always holds the decompressed
  payload; `content_encoding` records the wire form.
- Payload sniffing lives with the manager: the expected `AssetKind` selects
  the decoder family, the content type is checked for contradiction, and the
  bytes must match a known signature. A mesh body is accepted when it matches
  glTF/GLB, the `version ` FileMesh signature or OBJ; a body matching none of
  them produces an `unsupported_format` error whose detail names the asset id
  and the expected containers.
- `ContentProvider` gains an optional `FetchManager`. A local
  `ContentStore::resolve` miss for a `ContentSource::AssetId` falls through to
  the manager; every other resolution error is final. A decode failure of
  freshly fetched bytes discards the just-written cache entry, so a corrupt
  body is not served until TTL. `load_untracked`, the artifact re-read path
  and the asynchronous request path all use the same fallback.
- `ContentProvider` with no remote installed keeps the previous local-only
  behaviour, including a `missing` failure for an id with no manifest entry.
  A player run always installs a manager; with `--fetch-assets off` that
  manager reports `fetch_disabled` for an id cache miss.
- Tests that run in the gate touch no network. `FetchManager` unit tests use
  a scripted `RemoteSource` and a recording `Sleeper`; cache tests use
  temporary directories and fixed clocks. One player test is `#[ignore]`d
  with the reason "needs network": it fetches `rbxassetid://1086413449` and
  asserts a decoded FileMesh with non-empty bounds. It is run by hand to
  check the live endpoint and CDN encoding shape, never by `scripts/check.sh`.

## 16. Engine integration notes (`player`)

This section records how the `player` crate wires the store into one run or
one in-process session. It does not change the observable rules above.

### 16.1 Command line and startup

- `--content-dir <DIR>` and `--content-dir=<DIR>` are accepted by `run`,
  `session` and `play`. A missing or empty value is a usage error (status 2).
- `--fetch-assets on|off` and `--asset-cache-dir <DIR>` are accepted by all
  three subcommands. The first defaults to on for `play` and off otherwise;
  the second defaults to `./rbx-assets-cache`. An explicit cache directory is
  created when fetching is on; a failure to create it is a startup failure
  with the `asset cache directory <DIR>: <reason>` message and status 1.
- An explicit relative path is resolved against the process working directory.
  It must exist (`content directory <DIR> does not exist`) and be a directory
  (`... is not a directory`); both are startup failures with status 1.
- With no flag the default is `<place-directory>/content`. An absent directory
  starts an empty store; an existing non-directory only prints a note under
  `--verbose`.
- A malformed manifest fails startup with `content manifest <path>: <reason>`.
- `run` and `session` build one [`ContentHost`] before the script host boots.
  `session` gives the server and every client the same host, so statuses,
  queue size and the decoded cache are shared.
- `play` resolves the same config before opening the window and builds the
  session with it. `InsertService` clones and the native controller's sound
  requests therefore use the same store.

### 16.2 The content phase

`Engine::advance` runs the content phase once, before the scheduler frame:

1. the installed `ContextContentService` publishes the provider's new events
   into the shared host log and returns the events at this context's cursor;
2. `rbx-script` fires each key's `AssetFetchStatusChanged` signal, then
   `ContentProvider.AssetFetchFailed`;
3. parked `PreloadAsync` snapshots whose keys are terminal run their callbacks
   in collection order and resume their threads;
4. parked `InsertService:LoadAsset` calls clone their model or raise;
5. the engine takes the keys that became `Success` in this context's events
   and asks its audio host to retry those sounds and players; the audio row
   later in the same frame then fires `Loaded` and `TimeLength`.
6. `rbx-script`'s script-facing `GetAssetFetchStatus`, `RequestQueueSize` and
   the `ImageLabel`/`ImageButton` `IsLoaded`/`ContentImageSize` values read the
   same status map, so they agree with the signals.

Each context installs its own `ContextContentService` cursor over the shared
host. The host publishes every provider event once, with a global sequence
number; a context reads only the entries at or after its own cursor, and the
log drops entries every live cursor has already consumed. Each context's
content phase steps the provider before reading its cursor, so the first step
of a session frame publishes that frame's transitions and a later step in the
same frame is a no-op for an empty queue. Every context therefore observes
each `Loading` and terminal transition exactly once, even when only the server
requested the key. A request made after a context's content phase can be
applied by a later context's step of the same session frame and is observed by
the requesting context at its next phase. Success keys are per-context, so
every context's audio host retries its own consumers.

Requests made while loading a place are queued by `ContentHost::prime` before
the first frame and may complete in that first content phase, as section 9.1
allows. A request made by a script during a frame is applied in the next
frame's content phase.

### 16.3 Consumer mapping

- `MeshPart` uses `MeshContent`, `MeshId`. A successful mesh becomes
  part-local geometry with `unit(p) * Size`; the snapshot carries it as
  `rbx_render::Geometry::Mesh` and the GPU uploads it. A missing or malformed
  mesh keeps the block fallback.
- A `FileMesh` `SpecialMesh` uses `unit(p) * extent * Scale` and its `Offset`;
  the snapshot renders it instead of the parent primitive. Any other
  `MeshType` and a missing mesh keep the parent primitive.
- `MeshPart` base texture uses `TextureContent`, `TextureID`. A
  `SurfaceAppearance` child replaces it with its `ColorMapContent`/`ColorMap`
  albedo; empty roles use the renderer defaults. `SurfaceAppearance` maps are
  not collected by `PreloadAsync` (section 8.4), and the current scene shader
  samples only the albedo role; the other roles keep their geometric or
  material defaults.
- `Decal` and `Texture` use the albedo precedence of section 8.1. The decoded
  image becomes an RGBA8 texture sampled on a face quad with the overlay's UV
  transform; a missing image draws no overlay.
- `ImageLabel`/`ImageButton` images are resolved by
  `client::overlay::StoreImageResolver`, which reads the same host. A `Success`
  key yields a cached `rbx-render` image handle at the adapter level; loading
  and failure yield no command, never a placeholder.
- `Sound` and `AudioPlayer` resolve through
  `engine::assets::sound_resolver`. The resolver requests the key on the first
  observation and returns decoded PCM only after `Success`; the audio host
  then applies the decoded duration, `Loaded` and the playback state machine.
  A `Sound` or `AudioPlayer` whose asset property is written while unparented
  is recorded as a detached consumer, because the descendant walk cannot see
  it. When a `PreloadAsync` key becomes `Success`, the audio row applies it
  through a status-only probe that never starts a request: the sound reports
  `IsLoaded` and fires `Loaded`, and the player reports `IsReady` and its
  `TimeLength`. An already-successful key reaches a detached consumer the same
  way. Assigning the reference alone still starts no request.
- `Animator:LoadAnimation` uses an `Animation` child `KeyframeSequence` when
  present. Otherwise it resolves the effective `AnimationContent`/`AnimationId`
  synchronously through `ContentProvider::load_untracked`, parses the
  `.rbxm`/`.rbxmx` container with `rbx-formats`, and clones the first
  `KeyframeSequence` in document order. This path creates no status record and
  raises `AnimationNotResolved` on failure.
- `InsertService:LoadAsset` requests `rbxassetid://<id>` as `model`, yields
  until terminal, then parses the container and imports it detached into the
  live `Dom` under a temporary `Model`. One root `Model` is returned directly;
  otherwise the wrapper is named from the manifest `name` or `Asset<id>`.

### 16.4 Physics collision choice

`docs/spec/physics.md` §3.4.3 owns `MeshPart` and `PartOperation` collision
geometry. The player mirrors the serialized `CollisionFidelity` of a
`TriangleMeshPart` and asks the shared `ContentHost` for the matching
`PartCollision` body at the physical `Size`. `Box` fidelity, a missing or
invalid mesh, and a `PartOperation` without a mesh reference keep the primitive
box of `Size`. `SpecialMesh` still does not change collision; it remains a
render-only child, as in physics §3.4.3 and rendering §3.6.2. The mesh asset is
requested by the same content phase as the rendered mesh, so the physics body
appears only once the mesh is terminal; the renderer's block fallback is
mirrored by the box collision body.

### 16.5 Snapshot texture data

`rbx-render` adds `TextureData { width, height, rgba }`. `ScenePart` and
`DecalPlacement` carry an optional `Arc<TextureData>`; the snapshot's
`DrawItem` and `DecalDraw` copy the handle. The GPU backend uploads each
distinct allocation once into an `Rgba8UnormSrgb` texture, binds a cached
placeholder white texel when there is no map, samples the albedo in
`scene.wgsl`, and draws decal quads with the same mesh pipeline. Alpha and
transparency follow the existing blend passes.

### 16.6 Tests

`crates/player/tests/assets.rs` generates a temporary content directory with:

- a 2×2 PNG image entry;
- a glTF 2.0 quad whose rotated source bounds are the section 13.5 vector;
- a 16-bit PCM WAV of 0.25 s at 8 kHz;
- an `.rbxmx` `KeyframeSequence` and an `.rbxmx` `Model`.

It asserts the normalised `MeshPart` vertex bounds, the block fallback for a
missing mesh, an overlay image handle for an `ImageLabel`, `Sound.Loaded` and
`Ended` timing from the decoded length, `PreloadAsync` callback order,
`InsertService:LoadAsset`, and `LoadAnimation` from an animation container.
It also covers the per-context event fan-out: a `Session` test subscribes the
server and a client to one shared key and asserts each observes `Loading` and
`Success` exactly once. Two more tests pass an unparented `Sound` and an
unparented `AudioPlayer` to `PreloadAsync` and assert the sound's `IsLoaded`
and `Loaded` and the player's `IsReady`/`TimeLength` without a tree position.

### 16.7 Remote wiring

- `engine::assets::UreqRemoteSource` is the production transport. It builds a
  `ureq` agent with a 30 s request timeout, no automatic redirects and no
  cookie jar. It issues the section 5.5.1 request, follows at most five
  redirects itself, and only follows a redirect whose host is `rbxcdn.com` or
  a subdomain. It sends `Accept-Encoding: gzip` and returns the wire bytes
  with the `Content-Encoding` header for the manager to decode. It reads the
  body with a 512 MiB + 1 limit and maps transport failures, refused redirects
  and status codes to `RemoteError`/`RemoteStatus`.
- `ContentConfig` carries an optional `RemoteConfig`. `ContentHost::new`
  installs a `FetchManager` over `UreqRemoteSource` and a `DiskCache` at the
  configured cache directory. `ContentHost::with_remote_source` is the
  injection point used by tests: it replaces the transport and keeps the same
  cache and policy path. `ContentHost::with_remote_source_and_sleeper` also
  replaces the sleeper so a backoff test records delays without sleeping.
- `run`, `session` and `play` resolve the two flags in `main.rs` and pass the
  resulting `RemoteConfig` through `ContentConfig`. `PlayOptions` carries the
  same two values so the windowed client builds the same host as `run`.
- `player play --join <ID>` and the headless `join` build the same host before
  the join. A join by id has no place file, so the default local store is
  `<asset-cache-dir>/content` and the cache directory is the `rbxlocal://`
  project root; fetching defaults on. `PendingJoin::finish_with_content`
  primes the imported replica before boot, adding `SurfaceAppearance` maps
  and `Animation` containers to the place-load set. A tree-level observer
  records later content-property writes
  and attached subtrees; the live client requests them at the next frame
  start, before that frame's content phase. The same host backs the scene
  builder, `StoreImageResolver` and the sound resolver.
- `ContentHost::prime` no longer returns early when there is no content
  directory if a remote manager is installed; place-loaded asset ids can
  therefore be fetched before the first frame.
- The player tests use a scripted `RemoteSource` and temporary cache
  directories. They cover a cache hit, a cache miss, a recorded backoff
  schedule, budget exhaustion, a `403`, and content-directory precedence.
  The only test that constructs `UreqRemoteSource` is the `#[ignore]`d live
  FileMesh check described in 15.13, so no gate test opens a socket.
