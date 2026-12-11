# The Roblox mesh asset container (FileMesh)

Status: draft for implementation. This file is the contract for decoding the
proprietary mesh container that Roblox's asset delivery service returns for a
mesh asset, and for mapping that container onto the engine's triangle meshes.
It is the companion of `docs/spec/assets.md` (content resolution and
normalisation) and `docs/spec/rendering.md` / `docs/spec/physics.md` (the
consumers).

## 1. Scope

This spec covers:

- the container signature and every known version: `1.00`, `1.01`, `2.00`,
  `3.00`, `3.01`, `4.00`, `4.01`, `5.00`, `6.00` and `7.00`;
- the version-1 text encoding and the version-2 through version-5 binary
  headers, vertex records, face records, LOD tables, skinning, bones, subsets
  and the trailing FACS block;
- the version-6/7 chunk framing and the chunk payloads, including the Draco
  payload of a version-7 `COREMESH` chunk;
- how to derive an indexed triangle mesh, including the implicit faces of
  version 1 and the LOD face ranges of version 3 and later;
- the meaning of the source positions (studs, Y-up, right-handed, `-Z`
  forward), the source bounding box, `MeshPart.MeshSize`, `MeshPart.Size` and
  `MeshPart.CFrame`, and the unit-box normalisation shared with the renderer;
- the `SpecialMesh` / `FileMesh` path, the `MeshType` values and the
  `Scale`/`Offset` conventions;
- what the renderer and physics need from a decoded mesh;
- the failure categories for a truncated, malformed or unsupported asset.

Out of scope:

- the open glTF 2.0/GLB and Wavefront OBJ mesh import path; that is
  `docs/spec/assets.md` §6.2–6.3 and §7;
- creating, encoding or uploading FileMesh files;
- rendering equations, material response, texture sampling and the GPU upload
  path (`docs/spec/rendering.md`);
- animation, skeletal pose evaluation, FACS pose evaluation and mesh
  deformation; only the on-disk skinning and FACS framing is described;
- `.rbxm`/`.rbxl` model containers that reference a mesh asset
  (`docs/spec/formats-binary.md`, `docs/spec/formats-xml.md`);
- CSG and `UnionOperation` collision/`MeshData` blobs, `EditableMesh`,
  terrain, particles and solid modelling;
- the asset-delivery HTTP protocol and cache; that is `docs/spec/assets.md`
  §5.5.

The local content directory and the asset cache are user-supplied. rustblox
commits no mesh asset bytes, and test vectors in this file are synthetic.

### 1.1 Relationship to `assets.md`

`assets.md` defines the `mesh` asset kind for glTF/OBJ and the unit-box
normalisation that `rbx-render` consumes. This spec adds the proprietary
FileMesh container that asset delivery serves for the same kind, and fixes the
container-specific rules (version 1 scaling, UV flip, LOD face ranges, source
bounds). After decoding, both paths produce the same `Mesh` contract. For a
FileMesh asset, this spec wins where the two documents disagree; for content
resolution, aliases, missing-asset behaviour and the unit-box formula,
`assets.md` wins.

## 2. Sources

### 2.1 Public documentation

The Creator Documentation snapshot is commit
`8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10), the same snapshot
used by the other specs in this directory.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Developer Forum, *Roblox FileMesh Format Specification*, topic 326114, latest revision 2025-03-30: <https://devforum.roblox.com/t/roblox-filemesh-format-specification/326114> | The primary community description of versions 1.00–7.00: signatures, header fields, vertex/face layouts, LOD offsets, skinning, bones, subsets, FACS framing, chunk framing and the Draco attribute table |
| S2 | Roblox Wiki (Fandom), *Mesh*: <https://roblox.fandom.com/wiki/Mesh> | Historical summary of the eight pre-6.00 versions and the three-line version-1.00 form; corroborates S1 |
| S3 | GitHub Gist, uyjulian, *Roblox binary mesh file format.md*: <https://gist.github.com/uyjulian/c10b3a80e02059803e16> | An independent capture of a `version 2.00` file (`content/fonts/head.mesh`) showing the bytes after the signature and the 12-byte header / 36-byte vertex sizes |
| S4 | Roblox Creator Hub, `TriangleMeshPart`: <https://create.roblox.com/docs/reference/engine/classes/TriangleMeshPart> | `MeshSize`, the original source-mesh size, and the statement that `Size / MeshSize` is the applied scale |
| S5 | Roblox Creator Hub, `BasePart`: <https://create.roblox.com/docs/reference/engine/classes/BasePart> | `Size` as the visual dimensions, the 0.001 lower bound, `CFrame` and the world transform |
| S6 | Roblox Creator Hub, `DataModelMesh`: <https://create.roblox.com/docs/reference/engine/classes/DataModelMesh> | `Scale`, `Offset` and `VertexColor`; the per-`MeshType` scaling rules, including the FileMesh rule |
| S7 | Roblox Creator Hub, `SpecialMesh`: <https://create.roblox.com/docs/reference/engine/classes/SpecialMesh> | The `SpecialMesh` / `FileMesh` relationship, `MeshType` behaviour, parent `Size` not scaling a FileMesh, and collision remaining the parent's |
| S8 | Roblox Creator Hub, `MeshType` enum: <https://create.roblox.com/docs/reference/engine/enums/MeshType> | The numeric values 0–11 and the deprecated tags |
| S9 | Roblox Creator Hub, `MeshPart`: <https://create.roblox.com/docs/reference/engine/classes/MeshPart> | `MeshContent`/`MeshId`, `TextureContent`/`TextureID`, `RenderFidelity`, `DoubleSided`, `ApplyMesh`, and the immutability of `MeshContent` |
| S10 | Roblox Creator Hub, `FileMesh`: <https://create.roblox.com/docs/reference/engine/classes/FileMesh> | The legacy `MeshId` / `TextureId` properties inherited by `SpecialMesh` |
| S11 | Roblox Creator Hub, `RenderFidelity` enum: <https://create.roblox.com/docs/reference/engine/enums/RenderFidelity> | `Automatic`, `Precise`, `Performance` and the camera-distance table |
| S12 | Roblox Creator Hub, `CollisionFidelity` enum: <https://create.roblox.com/docs/reference/engine/enums/CollisionFidelity> | The collision-fidelity values used by `MeshPart` physics |
| S13 | Roblox Creator Hub, *Meshes*: <https://create.roblox.com/docs/parts/meshes> | MeshPart concepts, texture and LOD roles, and the difference between MeshPart and SpecialMesh |
| S14 | Roblox Creator Hub, *General specifications*: <https://create.roblox.com/docs/art/modeling/specifications> | Upload-time geometry and skinning constraints (20,000 triangles, at most four bone influences per vertex) |
| S15 | Roblox Creator Hub, *Asset Delivery API v2* (legacy domain reference): <https://create.roblox.com/docs/cloud/legacy/assetdelivery/v2> | Mesh assets are served by asset delivery by asset id; the delivery response is the container described here |
| S16 | Roblox Developer Forum, *Importing a Mesh should include an 'Origin' Attachment...*, topic 63282: <https://devforum.roblox.com/t/importing-a-mesh-should-include-an-origin-attachment-if-the-geometry-gets-shifted-from-its-original-position/63282> | A mesh import uses the bounding box and centroid for the MeshPart's size and position; the newer importer can preserve an authored pivot |
| S17 | Roblox Developer Forum, *MeshPart:GetOriginalSize()*, topic 58179: <https://devforum.roblox.com/t/meshpartgetoriginalsize/58179> | "Original size" is the `Size` a blank MeshPart receives when the mesh id is applied; the request was later implemented as `MeshSize` |

### 2.2 Format references

| Key | Source | Used for |
|:---:|:-------|:---------|
| F1 | Google, *Draco Bitstream Specification*: <https://google.github.io/draco/spec/> | The version-7 `COREMESH` v2 Draco bitstream: encoded attributes, indices and decoding rules |

### 2.3 Public observations

These are observations of public assets, used only where the written
documentation is silent. The assets themselves were fetched to a temporary
directory and are not committed. Only derived facts are recorded here.

| Key | Input | Observation |
|:---:|:------|:------------|
| O1 | Public mesh asset id `1086413449` (asset-type id 4), fetched 2026-12-11 from asset delivery | A `version 1.00` file with a `\r\n` after the signature and after the face count; 2,343 faces; the source bounding box is centred on `(0, 0, 0)`; every face's `(b - a) × (c - a)` points in the same hemisphere as its three authored vertex normals |
| O2 | Public mesh assets ids `1374148` and `28463033` (asset-type id 4), fetched 2026-12-11 | Both are `version 1.00`, use `\r\n`, and have bounding-box centres within a few hundredths of a stud of `(0, 0, 0)` |
| O3 | The `version 2.00` capture in S3 | After `version 2.00\n`, the bytes are `0C 00 24 0C` (header size 12, vertex size 36, face size 12), followed by the vertex and face counts |

O1's winding check is an observation about the stored face order: with the
right-handed, Y-up convention of §7.1, `(b - a) × (c - a)` agrees with the
authored outward normals, so `(a, b, c)` is treated as counter-clockwise when
seen from outside. This is evidence for version 1.00; §10 lists the remaining
winding uncertainty for later versions.

## 3. Container

### 3.1 Signature and version detection

Every FileMesh begins with 12 printable ASCII bytes followed by a line
terminator:

```text
offset 0  12 bytes  "version " + four version characters, e.g. "1.00"
offset 12 1 or 2 bytes  LF (0x0A), CRLF (0x0D 0x0A), or CR (0x0D)
```

The observed canonical form is `version X.YY\n`; O1 and O2 show that real
version-1.00 assets use CRLF, and S3 records a reader that accepted CR, LF and
CRLF. A decoder MUST accept all three terminators and MUST treat the binary
body as starting immediately after the terminator. There is no BOM, length
prefix, checksum or padding before the body.

The 12-byte prefix is exactly `version ` followed by a major digit, `.`, and a
two-digit minor, for the known versions. A body that does not match this shape
is not a FileMesh. The asset layer must sniff the bytes before decoding:

- a body beginning with `glTF` or a JSON object is handled by the glTF path;
- a body beginning with `version ` and a valid four-character version is this
  container;
- other bodies fall back to the OBJ path in `assets.md` §6.3.

A body that begins with `version ` but has an unknown version or a malformed
version line MUST fail as a FileMesh error; it MUST NOT be retried as OBJ.
The `.mesh` extension is conventional, not authoritative.

Asset delivery (S15) may apply HTTP `Content-Encoding: gzip`. That is removed
by the HTTP layer in `rbx-assets`; this spec applies to the decompressed body.
A truncated HTTP body that decompresses to fewer bytes than the declared
structures is a decode failure, not a different format.

### 3.2 Version table

| Signature | Encoding | Confidence | Structural notes |
|:----------|:---------|:-----------|:-----------------|
| `1.00` | ASCII text | HIGH | Three-line text form; positions are twice the intended size and are scaled by `0.5`; UV `v` is flipped |
| `1.01` | ASCII text | HIGH | Same form as 1.00; positions are already at the intended scale |
| `2.00` | binary | HIGH | 12-byte header, fixed 36- or 40-byte vertices, 12-byte faces; no LOD, skinning or bones |
| `3.00` | binary | HIGH | 16-byte header, LOD offset table after the faces |
| `3.01` | binary | MED | No documented layout difference from 3.00; parsed identically |
| `4.00` | binary | MED | 24-byte header, optional skinning after the vertices, faces, LOD offsets, bones, bone-name table, subsets |
| `4.01` | binary | MED | No documented layout difference from 4.00; parsed identically |
| `5.00` | binary | MED | 32-byte header (4.00 header plus the FACS fields), same body as 4.00, optional FACS bytes appended after the subsets |
| `6.00` | chunked | MED | No fixed header after the signature; `COREMESH` v1 plus optional `LODS`, `SKINNING`, `FACS` and `HSRAVIS` chunks |
| `7.00` | chunked | LOW/MED | Same chunk framing as 6.00; `COREMESH` becomes version 2 and carries a Draco bitstream |

A version not in the table, including a plausible future `8.00`, is
unsupported. A version in the table whose layout fields or chunk versions do
not match the documented values is unsupported or malformed according to §8.

### 3.3 Primitive encoding

All binary versions are little-endian and packed; there is no implicit
alignment padding between fields or records. The primitive types are:

| Name in this spec | Width | Encoding |
|:------------------|:-----:|:---------|
| `u8`, `i8` | 1 | Unsigned / two's-complement byte |
| `u16` | 2 | Little-endian unsigned |
| `u32` | 4 | Little-endian unsigned |
| `u64` | 8 | Little-endian unsigned |
| `f32` | 4 | IEEE-754 binary32, little-endian |

Every `f32` position, UV, bone matrix/translation and FACS value must be
finite; a NaN or infinity there is a decode error, not a value to clamp. A
non-finite normal is the one exception: it is discarded and recomputed from
the triangle geometry, because normals are derivable and a create-time error
there would reject an otherwise usable mesh. Integer counts are multiplied in
`u64` (or `usize` with checked arithmetic); any product that exceeds the
remaining body or the limits in §3.4 is a decode or `too_large` failure before
allocation.

### 3.4 Limits

| Limit | Value | Failure |
|:------|:------|:--------|
| Asset body | 512 MiB | `too_large` |
| Vertices after decoding | 4,000,000 | `too_large` |
| Triangles after decoding | 4,000,000 | `too_large` |
| Decoded vertex and index data | 128 MiB | `too_large` |
| Any count-times-record-size product | Must fit the remaining body and `usize` | `decode` |

The body cap and the 128 MiB decoded cap are the same constants as
`assets.md` §6.1 and §7.4. A vertex count or face count whose multiplication
overflows, or whose byte range exceeds the body, fails before any vector is
allocated.

## 4. Version 1.00 and 1.01 (text)

Confidence: HIGH for the grammar, the `0.5` scale of 1.00 and the UV flip
(S1, S2, O1, O2). The only uncertainty is how tolerant a parser should be of
whitespace and exponent notation; §4.1 fixes a deterministic grammar.

### 4.1 Form

```text
"version " <major> "." <minor> <EOL>
<num_faces> <EOL>
<data>
```

`num_faces` is a non-negative decimal integer. The data is a concatenation of
bracketed three-component vectors:

```text
[x,y,z][x,y,z][x,y,z]...
```

There are exactly `num_faces * 9` such vectors: for each face, three vertices,
and for each vertex the position vector, the normal vector, and the UV vector.
The vectors are not separated by commas or newlines in the canonical form;
whitespace between them is insignificant. The end of the file may contain
trailing ASCII whitespace only.

The canonical minimal encoding has no spaces:

```text
[1,2,3][0,0,1][0,0]
```

A decoder MUST reject:

- a count line that is not a non-negative decimal integer;
- a count whose implied vertex count (`3 * num_faces`) or triangle count
  (`num_faces`) exceeds the limits in §3.4;
- fewer than `num_faces * 9` vectors;
- a vector with a component count other than three;
- a component that is not a finite decimal number;
- any non-whitespace byte after the last required vector.

Additional whitespace inside a vector, before a bracket or after the last
vector is accepted. Signs, a leading `+`, a decimal point without a fractional
part, and exponent notation are accepted through normal float parsing; the
canonical encoder emits plain decimal text.

### 4.2 Vertex order

For face `f`, vertices `3f`, `3f + 1` and `3f + 2` are consecutive groups of
three vectors. There is no index array: the triangle is exactly
`(3f, 3f + 1, 3f + 2)` in the file's vertex order. This is S1 and the answer
in S1 post 33 ("Every 3 vertices form a face").

The face order is the stored order; the vertex order is preserved. The
triangle is treated as counter-clockwise outside for version 1.00, supported
by O1. See §10 for the later-version winding question.

### 4.3 Position, normal and UV

For version 1.00 only, every position component is multiplied by `0.5` after
parsing. This is the documented correction for the original format, which
stored positions at twice the intended size. Version 1.01 does not apply this
scale.

The normal vector is used as authored and is expected to be unit length. If it
is zero or non-finite after parsing, it is replaced by a triangle-derived
normal under §7.6.

The UV vector's third component (`w`) is unused and is ignored. Version 1's
`v` coordinate is upside down relative to the later texture convention, so the
stored UV is converted as:

```text
u' = u
v' = 1 - v
```

The later versions' UVs are already in the engine convention and are not
flipped. Version 1 has no tangent and no vertex colour; tangents are absent and
the colour is opaque white `(255, 255, 255, 255)`.

### 4.4 Version 1.01

`version 1.01` uses the same three-line text form, the same vector grammar, the
same normal handling and the same UV flip. The only difference is that
positions are not multiplied by `0.5`. A parser dispatches on the four version
characters, not on the body length.

## 5. Versions 2.00 through 5.00 (binary)

### 5.1 Common vertex record

Confidence: HIGH for the field order and widths (S1, S3, O3). The colour field
is optional in 2.00/3.00; the bias of the packed tangent is MED (see §5.1.2).

| Offset | Size | Type | Field |
|:------:|:----:|:-----|:------|
| 0 | 12 | `f32[3]` | position `(x, y, z)` |
| 12 | 12 | `f32[3]` | normal `(nx, ny, nz)` |
| 24 | 8 | `f32[2]` | UV `(u, v)` |
| 32 | 4 | `u8[4]` | biased tangent and bitangent sign: `(tx, ty, tz, ts)` |
| 36 | 4 | `u8[4]` | optional RGBA colour `(r, g, b, a)` |
| | 36 or 40 | | total; a 36-byte vertex has no colour |

The size is `40` when the colour is present and `36` when it is absent. In
version 2.00 and 3.00 the size is stored in the header; a missing colour is
equivalent to `(255, 255, 255, 255)`. In version 4.00 and later the header no
longer stores an element size; §5.5 adopts the fixed 40-byte form and §10
records the residual uncertainty.

Positions are in studs and in the engine coordinate system of §7.1. They are
not rescaled for version 2.00 or later. Normals are expected to be unit length.
UVs are in the later-version convention (`u` right, `v` down) and may lie
outside `[0, 1]`; repeat wrapping is a renderer rule.

**Source disagreement.** S3's 2015 decoder multiplies version-2.00 positions by
`2` (and its encoder divides by `2`), which would make version 2.00 behave like
version 1.00. S1's current, revised description has no such scale for version
2.00 or later, and S3 predates the revisions that corrected the version-1
scale. Candidate A (adopted): only version 1.00 is scaled. Candidate B: version
2.00 also needs a `0.5` position scale. A version-2.00 capture with a known
physical size would distinguish them; §10 records the residual risk.

#### 5.1.1 Colour

The optional RGBA bytes are a per-vertex tint. A value of `255` means full
intensity. If the record is 36 bytes, the default is opaque white. The renderer
multiplies the sampled texture RGB by the vertex RGB; the alpha byte is stored
but is not used for mesh transparency in this implementation (`[INFERENCE]`,
see §10).

#### 5.1.2 Packed tangent

The four tangent bytes are a **biased** encoding, not ordinary two's-complement
scale:

```text
x = (tx - 127) / 127
y = (ty - 127) / 127
z = (tz - 127) / 127
sign = (ts - 127) / 127
```

The source prose in S1 calls these "signed-byte values in [-127, 127]" but its
two worked examples only agree with the biased formula: bytes `7F 7F 00 FE`
decode to `(0, 0, -1)` with sign `+1`, and four zero bytes decode to
`(-1, -1, -1)` with sign `-1`. The tangent vector is expected to be unit
length and the sign is expected to be `+1` or `-1`. All-zero bytes are the
common pre-PBR invalid value; a non-unit vector or an invalid sign means "no
usable tangent". In that case the renderer may omit normal mapping or compute
a tangent basis from the positions and UVs; it must not use the invalid data
as-is. This is a `[INFERENCE]` from the two examples; see §10.

### 5.2 Common face record

Confidence: HIGH.

| Offset | Size | Type | Field |
|:------:|:----:|:-----|:------|
| 0 | 4 | `u32` | first vertex index `a` |
| 4 | 4 | `u32` | second vertex index `b` |
| 8 | 4 | `u32` | third vertex index `c` |
| | 12 | | total |

Indices are zero-based into the vertex array. Each face is a triangle; there
is no polygon-size field. Every index must be `< num_verts`; an out-of-range
index is a decode failure. The triangle order `(a, b, c)` is preserved.

### 5.3 Version 2.00

Confidence: HIGH for the header (S1, S3, O3) and the body order.

```text
signature and EOL
FileMeshHeaderV2
FileMeshVertex verts[num_verts]
FileMeshFace faces[num_faces]
```

| Offset | Size | Type | Field | Value / meaning |
|:------:|:----:|:-----|:------|:----------------|
| 0 | 2 | `u16` | `header_size` | 12 |
| 2 | 1 | `u8` | `vertex_size` | 36 or 40 |
| 3 | 1 | `u8` | `face_size` | 12 |
| 4 | 4 | `u32` | `num_verts` | |
| 8 | 4 | `u32` | `num_faces` | |
| | 12 | | total | |

The header is followed immediately by `num_verts` vertices of `vertex_size`
bytes, then `num_faces` faces of 12 bytes. There are no LOD offsets, bones,
subsets or trailing fields. A file with extra bytes after the last face is
malformed; the canonical encoder emits none.

S3's capture is consistent with this layout: after the signature the bytes
`0C 00 24 0C` are `header_size = 12`, `vertex_size = 36`, `face_size = 12`.
S3's prose then labels the following two `u32` values as vertex and face
counts, which is exactly the header's `num_verts` and `num_faces`.

### 5.4 Version 3.00 and 3.01

Confidence: HIGH for the header and body order; MED for the LOD boundary
interpretation (one source, but the worked range example is explicit).

```text
signature and EOL
FileMeshHeaderV3
FileMeshVertex verts[num_verts]
FileMeshFace faces[num_faces]
u32 lod_offsets[num_lod_offsets]
```

| Offset | Size | Type | Field | Value / meaning |
|:------:|:----:|:-----|:------|:----------------|
| 0 | 2 | `u16` | `header_size` | 16 |
| 2 | 1 | `u8` | `vertex_size` | 36 or 40 |
| 3 | 1 | `u8` | `face_size` | 12 |
| 4 | 2 | `u16` | `lod_offset_size` | 4 (unused; the field is always 4) |
| 6 | 2 | `u16` | `num_lod_offsets` | |
| 8 | 4 | `u32` | `num_verts` | |
| 12 | 4 | `u32` | `num_faces` | |
| | 16 | | total | |

The face array is shared by all LODs. The trailing `lod_offsets` array has
`num_lod_offsets` entries of 4 bytes. The offsets are boundaries into the face
array, not per-LOD counts. The accepted forms are:

```text
num_lod_offsets == 0:
    one LOD: faces [0, num_faces)
num_lod_offsets == 1:
    offsets[0] must be 0; one LOD: faces [0, num_faces)
num_lod_offsets >= 2:
    offsets[0] must be 0
    offsets must be strictly increasing
    offsets[num_lod_offsets - 1] must equal num_faces
    LOD i: faces [offsets[i], offsets[i + 1])   for i in 0 ..= num_lod_offsets - 2
```

The example in S1 is `{0, 1820, 2672, 3045}` with 3,045 faces: the main mesh is
faces 0–1819, the first LOD 1820–2671, and the second LOD 2672–3044. The last
offset is therefore the end boundary and equals `num_faces`. A zero offset, a
non-monotonic list, an offset above `num_faces`, or a last boundary other than
`num_faces` is malformed. The single-offset form is accepted because the
header may carry only the leading zero for a mesh with no LOD split.

Version 3.01 is parsed exactly like 3.00. The source documents no layout
change for the `.01` increment.

### 5.5 Version 4.00 and 4.01

Confidence: MED. The header and the order of the body come from S1; the bone
matrix convention and the weight normalisation are `[INFERENCE]`.

```text
signature and EOL
FileMeshHeaderV4
FileMeshVertex verts[num_verts]
FileMeshSkinning skinning[num_verts]?     // present only if num_bones > 0
FileMeshFace faces[num_faces]
u32 lod_offsets[num_lod_offsets]
FileMeshBone bones[num_bones]
u8 bone_names[bone_names_size]
FileMeshSubset subsets[num_subsets]
```

| Offset | Size | Type | Field | Value / meaning |
|:------:|:----:|:-----|:------|:----------------|
| 0 | 2 | `u16` | `header_size` | 24 |
| 2 | 2 | `u16` | `lod_type` | 0 none, 1 unknown, 2 simplifier, 3 mesh optimiser |
| 4 | 4 | `u32` | `num_verts` | |
| 8 | 4 | `u32` | `num_faces` | |
| 12 | 2 | `u16` | `num_lod_offsets` | |
| 14 | 2 | `u16` | `num_bones` | 0 means no skinning records |
| 16 | 4 | `u32` | `bone_names_size` | bytes in the bone-name table |
| 20 | 2 | `u16` | `num_subsets` | |
| 22 | 1 | `u8` | `num_high_quality_lods` | number of leading high-quality LODs |
| 23 | 1 | `u8` | `unused` | 0 |
| | 24 | | total | |

There is no vertex-size field in v4. This spec fixes the v4 vertex record at 40
bytes (the full record including RGBA): with no element-size field, a single
fixed record is the only self-describing choice, and v4/v5 are the versions
that introduced per-vertex colour as a normal part of the format. If a v4 file
is found whose vertices are 36 bytes, it cannot be disambiguated from the file
alone; treat it as unsupported or malformed rather than guessing. This is an
`[INFERENCE]`; §10 records the residual uncertainty.

`lod_type` is generation metadata and does not change decoding or rendering.

#### 5.5.1 Skinning record

Present only when `num_bones > 0`; there is exactly one record per vertex,
immediately after the vertex array.

| Offset | Size | Type | Field | Meaning |
|:------:|:----:|:-----|:------|:--------|
| 0 | 4 | `u8[4]` | `subset_indices` | indices into the owning subset's `bone_indices` table |
| 4 | 4 | `u8[4]` | `bone_weights` | influence weights |

Each vertex belongs to one subset (the subset whose `[verts_begin,
verts_begin + verts_length)` contains the vertex index). For each of the four
slots, `subset_indices[j]` picks a bone index from
`subset.bone_indices[subset_indices[j]]`; the corresponding
`bone_weights[j]` is the influence.

The four-influence limit matches the upload specification [S14]. Every
`subset_indices[j]` must be `< 26` and `< num_bone_indices` when
`bone_weights[j] != 0`; an out-of-range index is malformed. A slot with weight
zero is ignored.

`[INFERENCE]` weight normalisation: a byte weight of 255 is full influence.
This implementation sums the four byte weights and divides each by that sum;
if the sum is zero, the vertex is treated as unweighted (identity bind pose).
An alternative reading is to divide each byte by 255 without renormalising;
§10 records the difference. The source only shows the bytes as relative
weights and does not state the normalisation.

#### 5.5.2 Bone record

`num_bones` records follow the LOD offsets. Each is 60 bytes.

| Offset | Size | Type | Field | Meaning |
|:------:|:----:|:-----|:------|:--------|
| 0 | 4 | `u32` | `bone_name_index` | byte offset into `bone_names` |
| 4 | 2 | `u16` | `parent_index` | parent bone index; `0xFFFF` = rooted at the MeshPart |
| 6 | 2 | `u16` | `lod_parent_index` | parent used when the skeleton is collapsed at low LOD; `0xFFFF` = none |
| 8 | 4 | `f32` | `culling` | distance from the bone to its furthest influenced vertex, for frustum bounds |
| 12 | 36 | `f32[9]` | rotation matrix `r00..r22` | row-major in this spec |
| 48 | 12 | `f32[3]` | translation `(x, y, z)` | world-space |
| | 60 | | total | |

The rotation and translation have the semantics of a Roblox `CFrame`: Y-up,
`-Z` forward, right-handed. `[INFERENCE]` the nine floats are row-major in the
order written (`r00, r01, r02, r10, ...`), and the matrix columns are the
bone's right, up and back axes, matching the columns of a `CFrame` rotation
matrix. The source says the CFrame is world-space; a skin matrix therefore
uses `R^T * (v - translation)` to bring a world-space bind vertex into the
bone's local frame before weighting. If a decoder finds the transposed
convention instead, §10 records the alternative. A non-finite matrix or
translation is malformed.

`parent_index` and `lod_parent_index` index the bone array. A cycle, an index
`>= num_bones` (other than `0xFFFF`), or a `bone_name_index >= bone_names_size`
is malformed.

#### 5.5.3 Bone-name table

`bone_names_size` bytes of null-terminated UTF-8 strings. `bone_name_index` is
the byte offset of the first byte of a name; the name runs to the next `0x00`.
The table may contain unused bytes between strings. A name offset that does not
land on a string start, or a final string with no terminator, is malformed.
Names are informational for the renderer; they do not affect geometry.

#### 5.5.4 Subset record

`num_subsets` records follow the name table. Each is 72 bytes.

| Offset | Size | Type | Field | Meaning |
|:------:|:----:|:-----|:------|:--------|
| 0 | 4 | `u32` | `faces_begin` | first face index |
| 4 | 4 | `u32` | `faces_length` | face count |
| 8 | 4 | `u32` | `verts_begin` | first vertex index |
| 12 | 4 | `u32` | `verts_length` | vertex count |
| 16 | 4 | `u32` | `num_bone_indices` | 1–26 |
| 20 | 52 | `u16[26]` | `bone_indices` | bone indices; unused slots are `0xFFFF` |
| | 72 | | total | |

The subset's face range and vertex range must lie inside the arrays. The first
`num_bone_indices` entries must be `< num_bones`; the remaining slots are
`0xFFFF`. `num_bone_indices` outside `1..=26` is malformed. The 26-entry limit
is a historical GPU limit: a subset uses no more than 26 distinct bones.

#### 5.5.5 Version 4.01

Version 4.01 is parsed exactly like 4.00. The source documents no layout
change for the `.01` increment.

### 5.6 Version 5.00

Confidence: MED for the header and framing; LOW for the FACS body semantics,
which this implementation skips.

Version 5.00 extends the v4 header by 8 bytes and appends an optional FACS
blob after the subsets.

| Offset | Size | Type | Field | Meaning |
|:------:|:----:|:-----|:------|:--------|
| 0–23 | 24 | | `FileMeshHeaderV4` | exactly the §5.5 header |
| 24 | 4 | `u32` | `facs_data_format` | 0 = no valid FACS data, 1 = FACS data present |
| 28 | 4 | `u32` | `facs_data_size` | bytes of FACS data after the subsets |
| | 32 | | total | |

The body before the FACS blob is exactly the v4 body:
vertices, optional skinning, faces, LOD offsets, bones, bone names, subsets.
Then, if `facs_data_format == 1`, `facs_data_size` bytes follow. If the format
is 0, `facs_data_size` must be 0 and nothing follows. Any other format value is
unsupported. A `facs_data_size` that is not exactly the remaining body length,
or a format/size disagreement, is malformed.

The FACS blob is skipped by this implementation. Its framing is:

```text
u32 sizeof_face_bone_names_blob
u32 sizeof_face_control_names_blob
u64 sizeof_quantized_transforms
u32 sizeof_two_pose_correctives
u32 sizeof_three_pose_correctives
u8  face_bone_names[sizeof_face_bone_names_blob]
u8  face_control_names[sizeof_face_control_names_blob]
u8  quantized_transforms[sizeof_quantized_transforms]
u8  two_pose_correctives[sizeof_two_pose_correctives]
u8  three_pose_correctives[sizeof_three_pose_correctives]
```

The two name buffers are null-terminated UTF-8 strings with no count. The
quantized transforms are six `QuantizedMatrix` values (position x/y/z and
rotation x/y/z); each starts with a `u16 version`, a `u32 rows` and a `u32
cols`, followed by either raw `f32` values (version 1) or `f32 min`, `f32 max`
and `u16` quantized values (version 2). Two- and three-pose correctives are
`u16` control-index tuples (`2` or `3` entries). The whole block is bounded by
`facs_data_size`, so a skip does not need to interpret these values, but the
inner size fields must stay inside the blob and the resulting block must end
exactly at the blob boundary. Facial animation and `FaceControls` evaluation
are out of scope (`docs/spec/humanoid-character.md`).

### 5.7 Shared derivation rules for 2.00–5.00

1. Read the signature, then the version-specific header using the documented
   fixed size. If `header_size` is less than the documented size, the body is
   truncated: `decode`. If it is greater, the file uses a header extension this
   version does not know: `unsupported_format`. The field is not a
   forward-compatibility skip.
2. Validate `vertex_size` (`36` or `40` in v2/v3; fixed `40` in v4/v5),
   `face_size == 12` in v2/v3, and `lod_offset_size == 4` in v3.
3. Read `num_verts` vertices, then the optional skinning array, then
   `num_faces` faces, then the LOD offsets.
4. Preserve vertex order and index values. Every index must be in range.
5. Build the LOD face ranges from §5.4. With no offsets, one range covers all
   faces. The main/highest-detail mesh is range 0.
6. A file with no vertices or no faces is malformed.
7. Trailing bytes are malformed, except for the v5 FACS blob and trailing
   ASCII whitespace in the text versions.

## 6. Versions 6.00 and 7.00 (chunked)

Confidence: MED for the framing and the v1 chunk payloads; LOW/MED for the
version-7 Draco payload.

### 6.1 Chunk framing

After the signature and line terminator there is no fixed header. The rest of
the file is a sequence of chunks, read until end of file:

| Offset | Size | Type | Field |
|:------:|:----:|:-----|:------|
| 0 | 8 | `u8[8]` | chunk type, ASCII, zero/space padded |
| 8 | 4 | `u32` | chunk version |
| 12 | 4 | `u32` | data size in bytes |
| 16 | `size` | `u8[]` | chunk data |

The chunk header is 16 bytes. `size` excludes the header and there is no
padding between chunks. There is no chunk count and no global checksum: a
decoder reads the next header after exactly `size` bytes and stops at EOF. A
truncated 16-byte header, a `size` that extends past EOF, or a final
zero-length remnant is malformed.

The 8-byte type field is compared after trimming trailing NUL (`0x00`) and
space (`0x20`) bytes; the known names are `COREMESH`, `LODS`, `SKINNING`,
`FACS` and `HSRAVIS`. This trimming rule is `[INFERENCE]`: the source declares
an 8-byte field but writes names of 4, 7 and 8 characters. An unknown type is
skipped by its `size`; a known type with an unsupported chunk version is
unsupported, except `HSRAVIS`, which is disabled and may always be skipped.
The canonical order is `COREMESH`, `LODS`, `SKINNING`, `FACS`, `HSRAVIS`, but
the decoder does not require it; it requires exactly one `COREMESH` chunk and
at most one of each other known chunk.

### 6.2 `COREMESH` version 1 (version 6.00)

```text
u32 num_verts
FileMeshVertex verts[num_verts]
u32 num_faces
FileMeshFace faces[num_faces]
```

The vertex and face records are exactly §5.1 and §5.2. In version 6.00 the
`COREMESH` chunk version is 1. `num_verts` and `num_faces` are inside the chunk,
not in a file header. The chunk has no vertex-size field; this implementation
uses the fixed 40-byte full vertex form of §5.5 (`[INFERENCE]`; see §10). The
chunk must contain exactly these arrays; a shorter or longer payload is
malformed.

### 6.3 `LODS` version 1

```text
u16 lod_type
u8  num_high_quality_lods
u32 num_lod_offsets
u32 lod_offsets[num_lod_offsets]
```

The offsets have the same boundary semantics as §5.4. This implementation uses
the packed layout above, with `num_lod_offsets` at offset 3. A C compiler would
insert one padding byte before that field; the source declaration does not say
whether the stored chunk is packed. Candidate B (one pad byte) is recorded in
§10. The chunk is optional; without it, the mesh has one LOD covering all
faces. `lod_type` and `num_high_quality_lods` are metadata.

### 6.4 `SKINNING` version 1

```text
u32 num_skinnings            // must equal COREMESH num_verts
FileMeshSkinning skinning[num_skinnings]
u32 num_bones
FileMeshBone bones[num_bones]
u32 name_table_size
u8  name_table[name_table_size]
u32 num_subsets
FileMeshSubset subsets[num_subsets]
```

The records and validation rules are exactly §5.5.1–§5.5.4. The chunk is
optional; a skinned mesh without it has no skeleton and uses the bind pose.
`num_skinnings` must equal the `COREMESH` vertex count.

### 6.5 `FACS` version 1

```text
u32 facs_data_size
u8  facs_data[facs_data_size]
```

The payload is the same FACS blob as §5.6. It is optional and skipped by this
implementation. The inner `facs_data_size` must equal the chunk payload length
minus four bytes.

### 6.6 `HSRAVIS` version 1

```text
u32 num_always_visible_bit_flags
u8  always_visible_bit_flags[(num_always_visible_bit_flags + 7) / 8]
```

The source describes this chunk as currently disabled: one bit per face, used
to flag faces that hidden-surface removal must keep. This implementation
ignores it. If present, validate the byte count and skip it; do not let it
affect rendering or physics.

### 6.7 Version 7.00: `COREMESH` version 2

Version 7.00 keeps the v6 chunk framing and raises `COREMESH` to chunk version
2. Its payload is:

```text
u32 draco_bit_stream_size
u8  draco_bit_stream[draco_bit_stream_size]
```

The Draco stream is decoded with a Draco decoder (F1). The source fixes the
attribute mapping:

| Unique id | Attribute type | Data type | Byte stride | Components | Meaning |
|:---------:|:---------------|:----------|:-----------:|:----------:|:--------|
| 0 | Position | FLOAT32 | 12 | 3 | vertex positions |
| 1 | Generic | FLOAT32 | 12 | 3 | normals |
| 2 | TexCoord | FLOAT32 | 8 | 2 | UVs |
| 3 | Generic | UINT8 | 4 | 4 | tangents |
| 4 | Color | UINT8 | 4 | 4 | colours |

The decoder must expose the decoded index buffer as triangles. The positions
are in the same studs/Y-up/`-Z` space as §7.1. The tangent and colour byte
semantics are the same as §5.1.2 and §5.1.1; the Draco attribute may be
quantized internally, and the decoder is responsible for producing the
dequantized `f32`/byte values. `LODS`, `SKINNING`, `FACS` and `HSRAVIS` chunks
may follow and have the same payloads as version 6.00.

Confidence is LOW for the unique-id mapping and for whether the Draco index
order is the engine's front-face order. If the Draco decoder is unavailable,
or if the stream uses a Draco feature the decoder does not support, the asset
is unsupported rather than partially drawn. See §10.

### 6.8 Deriving triangles for 6.00 and 7.00

For version 6.00, use the `COREMESH` v1 vertex and face arrays exactly as in
§5.7. For version 7.00, use the Draco decoder's positions and indices, then
apply the same index-range and LOD rules. If a `LODS` chunk is present, its
offsets partition the decoded face array; if absent, one LOD covers all faces.
A `COREMESH` chunk with the wrong chunk version, a missing `COREMESH`, a
`SKINNING` count mismatch, or a known optional chunk with a corrupt payload is
malformed.

## 7. Mesh semantics and consumers

### 7.1 Coordinate system

FileMesh positions are in Roblox studs, in a right-handed Y-up space with `-Z`
forward and `+X` right, the same convention as `CFrame` and `Vector3` in
`docs/spec/math-cframe.md`. There is no unit conversion and no axis conversion
at decode time. Unlike glTF/OBJ, whose front is `+Z` and which `assets.md`
§6.3 rotates 180° about Y, a FileMesh is already authored in engine space and
MUST NOT be rotated by the FileMesh decoder. `[INFERENCE]` this follows from
S1's bone statement ("same behavior as Roblox's CFrames (Y-up, -Z forward)")
and from the fact that the upload pipeline has already converted the source
model into engine space; the raw asset carries no source-axis metadata.

Version 1.00's `0.5` position scale is applied before any bounds or
normalisation. Version 1.01 and all later versions are used as stored.

The asset has no pivot, origin attachment or axis field. The only spatial
reference is the vertex coordinate system; §7.4 fixes the engine-side origin.

### 7.2 Bounding box and `MeshSize`

For a decoded mesh, compute the axis-aligned bounding box over every decoded
vertex position, including vertices not referenced by a face (`[INFERENCE]`;
the alternative is to include only referenced vertices, §10):

```text
min = component-wise minimum of all positions
max = component-wise maximum of all positions
center = (min + max) / 2
extent = max - min
```

`MeshPart.MeshSize` is this `extent`, in studs, with no clamp and without
regard to the part's current `Size` [S4]. A component may be zero for a flat
mesh; it is not raised to `0.001` here. The bounding box is computed after the
version-1.00 `0.5` scale and after any version-1 UV conversion, but before the
unit-box normalisation and before `MeshPart.Size` or `SpecialMesh.Scale`.

For skinned meshes the bounding box is the bind-pose bounding box of the
vertices; bones and skinning do not extend it. The `culling` field on a bone is
additional per-bone frustum metadata, not part of `MeshSize`.

### 7.3 `MeshPart`: `Size`, `CFrame` and scaling

A `MeshPart` is a `BasePart` whose local geometry is the decoded mesh. The
renderer uses:

```text
s_i    = max(Size_i, 0.001) / extent_i        // per axis, if extent_i > 1e-6
local_i(p) = (p_i - center_i) * s_i
```

Equivalently, with the unit position of §7.4:

```text
local(p) = unit(p) * max(Size, 0.001)         // component-wise
```

Consequences:

- The source bounding box maps exactly to `[-Size/2, +Size/2]` on each axis.
  The mesh is centred on the part origin; `CFrame` places that origin in the
  world.
- Non-uniform `Size` stretches the mesh independently on each axis. The
  source aspect ratio is not preserved.
- `MeshPart.Size` defaults to `MeshSize` when a mesh is first applied to an
  empty `MeshPart`, so a freshly created part has scale factor 1. Editing
  `Size` afterwards changes the scale factor to `Size / MeshSize` [S4][S17].
- `CFrame` is the part's local-to-world transform. A vertex's world position is
  `CFrame * local(p)`. Rotating the part rotates the mesh; it does not change
  `MeshSize` or the local bounding box.
- If `extent_i <= 1e-6`, the axis collapses to local coordinate `0` regardless
  of `Size_i`; do not divide by zero. `MeshSize_i` is `0` in that case.
- The 0.001 lower bound is the `BasePart.Size` drawing limit [S5]. Physics uses
  its own 0.05 clamp (`docs/spec/physics.md` §3.4.3), not the drawing clamp.

`[INFERENCE]` the source bbox centre is the part origin. S16 records that a
mesh import uses the bounding box and centroid for the MeshPart's size and
position; this spec extends that to the decoded FileMesh. A Studio importer may
preserve an authored pivot separately, but that pivot is not present in the
FileMesh container. The asset itself stores no separate origin. See §10.

Normals transform with the inverse-transpose of the local scale:

```text
n_local_i = normalize(n_source_i / s_i)
```

If an axis is degenerate, or the resulting normal is zero/non-finite, the
renderer recomputes the normal from the scaled triangles as in §7.6.

The renderer uses `TextureContent`/`TextureID` for the albedo texture and the
mesh UVs, with repeat wrapping; a child `SurfaceAppearance` replaces the
texture and material response (`docs/spec/rendering.md` §3.6.1 and §3.7). The
part `Color`, a `SurfaceAppearance.Color`, and per-vertex colour multiply the
sampled albedo. `DoubleSided = true` draws both triangle orientations and
negates the geometric normal for the back side; it does not reverse the stored
indices or affect physics [S9].

### 7.4 Normalisation to the unit box

Every decoded mesh is normalised to the canonical unit box
`[-0.5, 0.5]^3` before it reaches `rbx-render`, using the same formula as
`assets.md` §7.1:

```text
center = (min + max) / 2
extent = max - min

unit_i(p) = (p_i - center_i) / extent_i   if extent_i > 1e-6
          = 0                             otherwise
```

The result has `-0.5 <= unit_i <= 0.5` on every non-degenerate axis. A fully
degenerate axis collapses to zero. The normalisation stretches each axis
independently; it never preserves the source aspect ratio. Version 1.00's
`0.5` scale and version 1's UV flip are applied before this step, so `extent`
is the corrected source size. No 180° Y rotation is applied to a FileMesh.
`center` and `extent` are retained alongside the unit positions because
`SpecialMesh` and `MeshPart.MeshSize` need them.

### 7.5 LOD ranges

The renderer receives a list of LOD ranges over the shared face array:

| Version | LOD source |
|:--------|:-----------|
| 1.00, 1.01 | One LOD: the whole implicit face list |
| 2.00 | One LOD: all faces |
| 3.00, 3.01, 4.00, 4.01, 5.00 | The `lod_offsets` boundary array of §5.4; absent/empty means one LOD |
| 6.00, 7.00 | The `LODS` chunk if present; absent means one LOD |

Level 0 is the highest-detail/main mesh and is the only level physics may use.
`RenderFidelity` selects the drawing level [S11][S9]:

| Value | Behaviour |
|:------|:----------|
| `Automatic` (0) | Below 250 studs from the camera to the part's bounding-box centre, the highest available LOD; 250–500 the medium LOD; 500 or more the lowest. **rustblox choice:** distance to the centre. |
| `Precise` (1) | The highest available LOD. |
| `Performance` (2) | The lowest available LOD. |

With `n` LODs, this implementation maps "highest" to level 0, "lowest" to
level `n - 1`, and "medium" to level `n / 2` (integer division), clamped to the
available range. With one LOD, all three choices draw it. With two LODs,
"medium" picks level 1 (the same as lowest). `num_high_quality_lods` is not
used by this renderer; §10 records the ambiguity. Physics always uses level 0,
independent of `RenderFidelity` (`docs/spec/physics.md` §3.4.3.4). The renderer
must not draw all faces of a multi-LOD v3/v4/v5/v6 file at once; that would
overdraw the LOD shells.

### 7.6 What the renderer and physics need

| Consumer | Needs from the decoded mesh | Explicitly not needed |
|:---------|:----------------------------|:----------------------|
| `rbx-render` | Vertex positions, normals, UVs, optional tangents and colours; index buffer; per-LOD face ranges; `center`, `extent`, `MeshSize`; a stable mesh key; `DoubleSided`; the texture/PBR references | Bone hierarchy for a static draw; FACS data; source bytes after decode |
| `rbx-physics` | Level-0 positions and triangle indices; `center`, `extent`; `MeshSize`; the part `Size`, `CFrame`, `CollisionFidelity`; material density/friction/elasticity | Normals, UVs, tangents, colours, LOD levels 1+, `RenderFidelity`, `DoubleSided` |

Normals are required for lighting but not for collision. If a vertex normal is
zero or non-finite, or if all normals of a face are unusable, compute the
geometric face normal from the positions in part-local space and accumulate it
per vertex, then normalise; keep a zero normal for a degenerate triangle. This
matches the existing `assets.md` §7.2 fallback. Tangents are optional for
non-PBR draws; for PBR, recompute a tangent basis from the positions and UVs
when the packed tangent is invalid.

Physics builds collision geometry from level-0 positions scaled to the
physical `Size` (with the 0.05 clamp), not from the unit box and not from a
LOD shell. The broadphase box is the part's `Size` box. The collision-fidelity
rules (Box, Hull, Default, PreciseConvexDecomposition, Tunable) are owned by
`docs/spec/physics.md` §3.4.3 [S12]. Skinning and bones do not change static
collision in this implementation; a skinned mesh is collided in its bind pose
(§10).

The renderer and physics may share one decoded `Mesh` behind an immutable
`Arc` keyed by `(asset id, asset version or content hash)`. The decoded mesh
must be deterministic: the same bytes produce the same vertex order, index
order and bounds.

### 7.7 `SpecialMesh` and the `FileMesh` path

`SpecialMesh` inherits `FileMesh`, which inherits `DataModelMesh` [S7][S10].
Unlike a `MeshPart`, a `SpecialMesh` decorates a parent `BasePart` and does not
own collision or `Size` [S13]. The relevant properties are:

| Property | Owner | Default | Use |
|:---------|:------|:--------|:----|
| `MeshContent` / `MeshId` | `FileMesh` | empty | The mesh asset |
| `TextureContent` / `TextureId` | `FileMesh` | empty | The albedo texture |
| `MeshType` | `SpecialMesh` | `Head` (0) | Selects generated geometry or a FileMesh |
| `Scale` | `DataModelMesh` | `(1, 1, 1)` | Multiplies the source dimensions |
| `Offset` | `DataModelMesh` | `(0, 0, 0)` | Part-local translation after scaling |
| `VertexColor` | `DataModelMesh` | `(1, 1, 1)` | Per-mesh tint that multiplies the texture |

The `MeshType` values are [S8]:

| Value | Name | MeshId used? | Geometry |
|:-----:|:-----|:-------------|:---------|
| 0 | `Head` | no | Generated head primitive; non-standard scaling, out of scope |
| 1 | `Torso` | no | Generated torso primitive; non-standard scaling, out of scope |
| 2 | `Wedge` | no | Generated wedge scaled from the parent `Size` |
| 3 | `Sphere` | no | Generated ellipsoid scaled from the parent `Size` |
| 4 | `Cylinder` | no | Generated cylinder, axis along local X, circular cross-section |
| 5 | `FileMesh` | yes | The decoded FileMesh, scaled by `Scale` relative to its source bounds |
| 6 | `Brick` | no | Generated block scaled from the parent `Size` |
| 7 | `Prism` | deprecated | Deprecated; this implementation may draw a wedge or a loaded MeshId |
| 8 | `Pyramid` | deprecated | Deprecated; this implementation may draw a corner wedge or a loaded MeshId |
| 9 | `ParallelRamp` | deprecated | Deprecated; this implementation may draw a wedge or a loaded MeshId |
| 10 | `RightAngleRamp` | deprecated | Deprecated; this implementation may draw a wedge or a loaded MeshId |
| 11 | `CornerWedge` | deprecated | Deprecated; this implementation may draw a corner wedge or a loaded MeshId |

Only `FileMesh` (5) is required to read `MeshId`. For values 7–11, the
rendering spec allows a non-empty `MeshId` to be used when it loads; if it does
not load, draw the closest primitive. For values 0–4 and 6, `MeshId` is
ignored for geometry.

For a `FileMesh`:

```text
special_local(p)_i = (p_i - center_i) * max(Scale_i, 0.001) + Offset_i
```

This is the same as `unit(p) * extent * Scale + Offset`. The parent part's
`Size` does NOT scale a FileMesh [S6][S7]; the parent `CFrame` positions the
mesh, and `Offset` is applied in part-local studs after scaling. The formula
recentres the source bounding box on the parent origin before applying
`Offset`; `[INFERENCE]` this is the engine's origin convention (§10). A
`SpecialMesh` changes appearance only: the parent's collision model, `Size`
and mass are unchanged [S7]. If a `FileMesh` asset is missing or malformed,
the parent's primitive shape is drawn instead; the fallback is immediate and
not retried automatically (`docs/spec/assets.md` §7.4).

`Scale` components at or below zero are clamped to `0.001` for drawing;
`Offset` is not clamped. `VertexColor` and the mesh's per-vertex colours
multiply the sampled texture RGB. The FileMesh texture comes from `TextureId`;
the parent's `Material` texture is not used for a FileMesh in this
implementation (`docs/spec/rendering.md` §3.6.2).

### 7.8 Textures, UVs and vertex attributes

- Version 1's UV `v` is flipped at decode (`v' = 1 - v`); versions 2–7 use the
  stored `(u, v)` directly.
- The engine's texture convention is top-left origin: `(0, 0)` is the top-left
  of the image and `+v` points down. This is the same convention as
  `docs/spec/rendering.md` §3.7.1. The FileMesh container does not store an
  origin flag, so this is a fixed engine convention; §10 records the residual
  uncertainty for versions 2+.
- UVs are allowed outside `[0, 1]` and use repeat wrapping.
- Per-vertex colours multiply the albedo RGB. The alpha byte is stored but is
  not used for mesh transparency in this implementation.
- Tangents are optional. A valid packed tangent from §5.1.2 supplies the
  tangent and bitangent sign; an invalid or absent tangent is replaced by a
  computed basis when a `SurfaceAppearance` normal map needs one.
- `MeshPart.TextureContent`/`TextureID` and a child `SurfaceAppearance` use the
  same mesh UVs. An empty texture applies no albedo texture.
- `DoubleSided` is a renderer state; it does not alter the decoded triangles,
  the UVs or the physics body.

## 8. Failure modes

A decoder must be total: every input either produces a complete `Mesh` or a
typed `LoadError` with one of the categories in `crates/rbx-assets/src/error.rs`.
It must never panic, read out of bounds, allocate from an unchecked count, or
return a partially decoded mesh.

| Condition | Kind | Observable result |
|:----------|:-----|:------------------|
| Body larger than 512 MiB | `too_large` | Asset load fails before decoding |
| Vertex/face/index count over 4,000,000 or decoded data over 128 MiB | `too_large` | Asset load fails |
| Body shorter than the 12-byte signature plus terminator | `decode` | `MeshPart` draws a block of its `Size`; `FileMesh` draws the parent primitive |
| Signature is not `version ` | Not dispatched to this decoder | The caller tries the glTF/OBJ sniffers; this is not a FileMesh error |
| Version is not one of §3.2 | `unsupported_format` | Same fallback; detail names the version |
| Version-line terminator missing or not LF/CRLF/CR | `decode` | Fallback |
| Version 1 count is not a decimal integer, negative, or too large | `decode` / `too_large` | Fallback |
| Version 1 has fewer than `9 * num_faces` vectors, a non-3-component vector, a non-finite component, or trailing non-whitespace | `decode` | Fallback |
| Binary header is shorter than its documented size | `decode` | Fallback |
| `header_size` is larger than the documented value, or `face_size`/`lod_offset_size` differs from the documented constant | `unsupported_format` | Fallback: a layout extension this decoder does not know |
| `vertex_size` is not 36 or 40 in v2/v3, or a v4/v5 file is found to use a 36-byte vertex | `unsupported_format` | Fallback |
| `num_verts == 0` or `num_faces == 0` | `decode` | Fallback |
| A face index is `>= num_verts` | `decode` | Fallback |
| A position, UV, bone matrix or translation is NaN or infinite | `decode` | Fallback |
| LOD offsets do not start at `0`, are not strictly increasing, exceed `num_faces`, or the last boundary is not `num_faces` (when there are two or more) | `decode` | Fallback |
| v4/v5 has `num_bones > 0` but the skinning array is missing or short | `decode` | Fallback |
| A bone parent or `lod_parent_index` is out of range or forms a cycle; a bone name offset is out of range or unterminated | `decode` | Fallback |
| A subset range is out of bounds, `num_bone_indices` is outside `1..=26`, or a used bone index is `>= num_bones` | `decode` | Fallback |
| v5 has `facs_data_format` other than 0 or 1 | `unsupported_format` | Fallback |
| v5 FACS size disagrees with the remaining body, or the inner FACS fields overflow their blob | `decode` | Fallback |
| v6/v7 chunk header truncated, chunk `size` exceeds EOF, or a known chunk payload is short | `decode` | Fallback |
| v6/v7 has no `COREMESH`, or more than one `COREMESH`, or a duplicate known optional chunk | `decode` | Fallback |
| v6 `COREMESH` chunk version is not 1, or a known optional chunk version is not 1 (except `HSRAVIS`) | `unsupported_format` | Fallback |
| `SKINNING` chunk `num_skinnings` differs from `COREMESH num_verts` | `decode` | Fallback |
| v7 `COREMESH` chunk version is not 2 | `unsupported_format` | Fallback |
| v7 Draco decoder unavailable, or the stream uses an unsupported Draco feature | `unsupported_format` | Fallback |
| v7 Draco stream is truncated, malformed, or has no positions/indices | `decode` | Fallback |
| Any trailing bytes after the documented structures | `decode` (except v5 FACS and text whitespace) | Fallback |

The fallback is the consumer's existing rule: a `MeshPart` whose mesh fails
draws a block of its `Size` with its colour/material; a `FileMesh`
`SpecialMesh` draws the parent's primitive shape. It is not fatal to the place
or model load. A later explicit assignment or `PreloadAsync` may retry. HTTP
`401`, `403`, `429` and `5xx` are handled by `rbx-assets` as
`unauthorized`, `forbidden`, `rate_limited` and `server_error`; they are not
mesh decode failures.

## 9. Test vectors

All vectors are synthetic and constructed from the rules above. Hex bytes are
shown in file order; every multi-byte binary field is little-endian.

### 9.1 Version 1.00: one triangle

This file is 78 bytes. It uses the canonical LF terminator, one face, three
vertices with positions `(0,0,0)`, `(1,0,0)`, `(0,1,0)`, normals `(0,0,1)`,
and stored UVs `(0,0)`, `(1,0)`, `(0,1)`. The version-1.00 rules then halve
the positions and flip `v`.

```text
0000  76 65 72 73 69 6f 6e 20 31 2e 30 30 0a 31 0a 5b
0010  30 2c 30 2c 30 5d 5b 30 2c 30 2c 31 5d 5b 30 2c
0020  30 2c 30 5d 5b 31 2c 30 2c 30 5d 5b 30 2c 30 2c
0030  31 5d 5b 31 2c 30 2c 30 5d 5b 30 2c 31 2c 30 5d
0040  5b 30 2c 30 2c 31 5d 5b 30 2c 31 2c 30 5d
```

The bytes `76 65 72 73 69 6f 6e 20 31 2e 30 30 0a` are `version 1.00\n`;
`31 0a` is `1\n`; the remaining 63 bytes are the nine `[x,y,z]` vectors, seven
bytes each.

Expected decode:

| Quantity | Value |
|:---------|:------|
| vertices | 3 |
| faces | 1 |
| indices | `(0, 1, 2)` |
| source positions after `0.5` | `(0,0,0)`, `(0.5,0,0)`, `(0,0.5,0)` |
| source normals | `(0,0,1)` for all three |
| source UVs after `v' = 1 - v` | `(0,1)`, `(1,1)`, `(0,0)` |
| bounds min / max | `(0,0,0)` / `(0.5,0.5,0)` |
| `center` / `extent` (`MeshSize`) | `(0.25,0.25,0)` / `(0.5,0.5,0)` |
| unit positions | `(-0.5,-0.5,0)`, `(0.5,-0.5,0)`, `(-0.5,0.5,0)` |
| `MeshPart.Size = (1,1,1)` local positions | `(-0.5,-0.5,0)`, `(0.5,-0.5,0)`, `(-0.5,0.5,0)` |
| `SpecialMesh.Scale = (2,1,1)` local positions | `(-0.5,-0.25,0)`, `(0.5,-0.25,0)`, `(-0.5,0.25,0)` |

The same body with `version 1.01` instead of `version 1.00` has source
positions `(0,0,0)`, `(1,0,0)`, `(0,1,0)`, bounds max `(1,1,0)`, `MeshSize`
`(1,1,0)`, and the same unit positions. A real version-1.00 asset uses CRLF
(O1); replacing the first `0a` with `0d 0a` must produce the same result.

### 9.2 Version 1.01 header

```text
76 65 72 73 69 6f 6e 20 31 2e 30 31 0a
```

This is `version 1.01\n`; the rest of the file is the same text form as §9.1.
For a 13-byte CRLF variant, the last two bytes are `0d 0a`.

### 9.3 Version 3.00: header and one-triangle file

The complete file is 157 bytes. It uses `vertex_size = 36` (no per-vertex
colour), one LOD boundary pair `{0, 1}`, one face, and three vertices with
positions `(0,0,0)`, `(1,0,0)`, `(0,1,0)`, normals `(0,0,1)`, UVs `(0,0)`,
`(1,0)`, `(0,1)`, and the valid packed tangent `7f 7f 00 fe`
(`(0,0,-1)`, sign `+1`).

Header bytes (29 bytes):

```text
76 65 72 73 69 6f 6e 20 33 2e 30 30 0a 10 00 24 0c 04 00 02 00 03 00 00 00 01 00 00 00
```

Breakdown:

| Offset | Bytes | Field |
|:------:|:------|:-----|
| `0x00` | `76 65 72 73 69 6f 6e 20 33 2e 30 30 0a` | `version 3.00\n` |
| `0x0d` | `10 00` | `header_size = 16` |
| `0x0f` | `24` | `vertex_size = 36` |
| `0x10` | `0c` | `face_size = 12` |
| `0x11` | `04 00` | `lod_offset_size = 4` |
| `0x13` | `02 00` | `num_lod_offsets = 2` |
| `0x15` | `03 00 00 00` | `num_verts = 3` |
| `0x19` | `01 00 00 00` | `num_faces = 1` |

Complete file:

```text
0000  76 65 72 73 69 6f 6e 20 33 2e 30 30 0a 10 00 24
0010  0c 04 00 02 00 03 00 00 00 01 00 00 00 00 00 00
0020  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0030  00 00 00 80 3f 00 00 00 00 00 00 00 00 7f 7f 00
0040  fe 00 00 80 3f 00 00 00 00 00 00 00 00 00 00 00
0050  00 00 00 00 00 00 00 80 3f 00 00 80 3f 00 00 00
0060  00 7f 7f 00 fe 00 00 00 00 00 00 80 3f 00 00 00
0070  00 00 00 00 00 00 00 00 00 00 00 80 3f 00 00 00
0080  00 00 00 80 3f 7f 7f 00 fe 00 00 00 00 01 00 00
0090  00 02 00 00 00 00 00 00 00 01 00 00 00
```

Layout of the body:

| Offset | Size | Contents |
|:------:|:----:|:---------|
| `0x1d` | 36 | vertex 0: position `(0,0,0)`, normal `(0,0,1)`, UV `(0,0)`, tangent `7f 7f 00 fe` |
| `0x41` | 36 | vertex 1: position `(1,0,0)`, normal `(0,0,1)`, UV `(1,0)`, tangent `7f 7f 00 fe` |
| `0x65` | 36 | vertex 2: position `(0,1,0)`, normal `(0,0,1)`, UV `(0,1)`, tangent `7f 7f 00 fe` |
| `0x89` | 12 | face `(0, 1, 2)` |
| `0x95` | 8 | LOD boundaries `0`, `1` |

Expected decode:

| Quantity | Value |
|:---------|:------|
| vertices | 3, colour defaults to `(255,255,255,255)` |
| faces | 1, indices `(0,1,2)` |
| tangent | vector `(0,0,-1)`, sign `+1` |
| LODs | one level, faces `[0, 1)` |
| source positions | `(0,0,0)`, `(1,0,0)`, `(0,1,0)` |
| bounds min / max | `(0,0,0)` / `(1,1,0)` |
| `center` / `extent` (`MeshSize`) | `(0.5,0.5,0)` / `(1,1,0)` |
| unit positions | `(-0.5,-0.5,0)`, `(0.5,-0.5,0)`, `(-0.5,0.5,0)` |
| `MeshPart.Size = (2,2,1)` local positions | `(-1,-1,0)`, `(1,-1,0)`, `(-1,1,0)` |
| `SpecialMesh.Scale = (1,2,1)` local positions | `(-0.5,-1,0)`, `(0.5,-1,0)`, `(-0.5,1,0)` |

### 9.4 Version 2.00, 4.00 and 5.00 header prefixes

These are header-only vectors for the same three vertices and one face. They
are not complete files; the body follows the documented order.

Version 2.00, 12-byte header, `vertex_size = 36`:

```text
76 65 72 73 69 6f 6e 20 32 2e 30 30 0a 0c 00 24 0c 03 00 00 00 01 00 00 00
```

Version 4.00, 24-byte header, no bones, no subsets, two LOD boundaries:

```text
76 65 72 73 69 6f 6e 20 34 2e 30 30 0a 18 00 00 00 03 00 00 00 01 00 00 00 02 00 00 00 00 00 00 00 00 00 00 00
```

Version 5.00, 32-byte header, no bones, no subsets, two LOD boundaries, no
FACS data (`facs_data_format = 0`, `facs_data_size = 0`):

```text
76 65 72 73 69 6f 6e 20 35 2e 30 30 0a 20 00 00 00 03 00 00 00 01 00 00 00 02 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```

The v4 bytes after the signature break down as `18 00` (header size 24),
`00 00` (lod type 0), `03 00 00 00` (verts), `01 00 00 00` (faces), `02 00`
(LOD offsets), `00 00` (bones), `00 00 00 00` (name-table size), `00 00`
(subsets), `00` (high-quality LODs), `00` (unused). The v5 prefix repeats
those 24 bytes and adds `00 00 00 00` for `facs_data_format` and `00 00 00 00`
for `facs_data_size`.

### 9.5 Negative vectors

| Input | Expected |
|:------|:---------|
| `version 1.00\n2\n` followed by §9.1's nine vectors | `decode`: one face of data, count says two |
| `version 3.00\n` followed by the header of §9.3 truncated after `num_faces` | `decode`: header shorter than 16 bytes |
| §9.3 with the face's first index changed to `03 00 00 00` | `decode`: index 3 is outside 3 vertices |
| §9.3 with `num_verts` changed to `ff ff ff ff` | `too_large` or `decode`: count/byte range overflows |
| `version 8.00\n` | `unsupported_format`: unknown version |
| A body beginning `version 1.00` with no line terminator | `decode` |
| `version 6.00\n` followed by `COREMESH` and `size = ff ff ff ff` | `decode`: chunk extends past EOF |
| `version 7.00\n` with a `COREMESH` v2 chunk whose Draco decoder is unavailable | `unsupported_format` |

## 10. Open questions

1. **v4/v5 vertex size.** The v4 header dropped `sizeof_FileMeshVertex`. This
   spec fixes v4/v5 at the 40-byte full record because that is the only
   self-describing choice and because a v4 file cannot otherwise be
   disambiguated. Candidate B: 36-byte records also occur in v4/v5. A real
   v4/v5 capture with a 36-byte vertex would settle it.
2. **Skin-weight normalisation.** Candidate A (adopted): divide each byte by
   the sum of the four. Candidate B: divide each byte by 255 and leave the sum
   as authored. The source only describes relative weights.
3. **Bone matrix order.** Candidate A (adopted): row-major floats, columns are
   right/up/back, world-space CFrame. Candidate B: column-major or a transposed
   CFrame. The source gives the field order but not the mathematical
   orientation.
4. **LOD boundary sentinel.** Candidate A (adopted): the array is `n + 1`
   boundaries for `n` levels, starts at 0, ends at `num_faces`. Candidate B:
   the array is `n` starts and the final LOD runs to `num_faces`, with the last
   entry ignored as a sentinel. The S1 example is consistent with A; a file
   whose last offset is less than `num_faces` would distinguish them.
5. **`num_high_quality_lods`.** The source gives the field name and position
   but not the selection rule. This implementation ignores it.
6. **Version 1.01, 3.01 and 4.01 deltas.** The source calls the `.01`
   increments miscellaneous and documents no layout change. There may be
   generation-side changes (LOD thresholds, tangent generation, skin weights)
   that are not visible in the container.
7. **Winding for versions 2–7.** O1 supports counter-clockwise outside for
   version 1.00; the source does not state the convention for indexed versions.
   Candidate A (adopted): preserve `(a,b,c)` as counter-clockwise outside.
   Candidate B: the indexed versions store clockwise faces and the renderer
   must reverse them. A capture with authored normals would settle it.
8. **UV origin for versions 2–7.** Candidate A (adopted): top-left, matching
   the engine's texture convention; only version 1 needs the flip. Candidate
   B: the binary versions store bottom-left UVs and the renderer must flip them
   too. The source only says version 1's `v` is upside down.
9. **Mesh origin for a `SpecialMesh`.** Candidate A (adopted): recentre the
   source bounding box on the parent origin, then apply `Scale` and `Offset`.
   Candidate B: preserve the raw vertex origin and only apply `Scale`/`Offset`.
   Import behaviour (S16) and the existing rendering spec support A, but the
   FileMesh container has no pivot field and a raw capture cannot distinguish
   the two for a nearly centred mesh.
10. **Bounding-box membership.** Candidate A (adopted): include every decoded
    vertex. Candidate B: include only vertices referenced by a face. An asset
    with an unreferenced far-away vertex would distinguish them.
11. **`MeshPart.Size` default.** This spec follows S4/S17: a newly applied mesh
    sets `Size = MeshSize`, so the initial scale is 1. The exact timing of that
    assignment when loading a serialized place is engine state, not container
    data.
12. **Degenerate `MeshSize`.** Candidate A (adopted): a zero-extent axis
    collapses to local 0 and `MeshSize_i = 0`; the `Size_i / MeshSize_i` ratio
    is not evaluated. Candidate B: the engine substitutes a minimum extent.
    A flat mesh's rendered/collision result would distinguish them.
13. **v6 chunk-type padding.** Candidate A (adopted): trim trailing NUL and
    space bytes before comparing the eight-byte type. Candidate B: the type is
    exactly eight bytes with a different padding convention. The source only
    shows the field declaration.
14. **v6 chunk order and duplicates.** Candidate A (adopted): order is not
    significant, exactly one `COREMESH`, at most one of each optional known
    chunk. Candidate B: the canonical order is required. The source says only
    "keep reading until the end".
15. **v7 Draco attribute mapping.** The unique ids and types come from one
    table in S1. A Draco stream may expose attributes by name or by a different
    unique id; a decoder should prefer the table but may fall back to the
    Draco attribute semantics. The tangent and colour byte encodings are
    assumed to match §5.1.1–§5.1.2.
16. **v7 winding and LODs.** Draco may reorder points/faces; the source does
    not say whether the decoded index order is the engine's front-face order,
    nor whether `LODS` offsets refer to the decoded face order. Candidate A
    (adopted): preserve the decoded order and apply the same boundary rules.
17. **FACS body details.** The framing in §5.6/§6.5 is enough to skip the
    block, but the quantized-matrix layout, corrective-pose composition and
    `FaceControls` mapping are not implemented. `docs/spec/humanoid-character.md`
    records that rustblox has no facial animation.
18. **Skinned collision.** This implementation collides a skinned mesh in its
    bind pose. The original may build collision from the posed/deformed mesh or
    from a separate collision asset. The FileMesh container has no separate
    collision payload; `CollisionFidelity` is a MeshPart property.
19. **v1 trailing data.** The canonical form ends after `num_faces * 9`
    vectors. A historical asset may append a newline or other whitespace; this
    spec accepts trailing ASCII whitespace and rejects other bytes. An asset
    with a different trailer would need a compatibility exception.
20. **Asset-delivery variants.** The public captures in O1/O2 are version 1.00
    assets. Newer mesh assets may be served with an asset version number and a
    different HTTP encoding; the container itself is expected to be the same.
21. **Version-2.00 position scale.** Candidate A (adopted): S1's current rule,
    with no scale for 2.00 and later. Candidate B: S3's older decoder, which
    multiplies 2.00 positions by `2`. A version-2.00 asset with a known
    physical size would settle it.
22. **v6 `LODS` padding.** Candidate A (adopted): packed fields, so
    `num_lod_offsets` starts at chunk-data offset 3. Candidate B: one padding
    byte before the `u32`, so it starts at offset 4. The source declaration is
    C-like but does not say whether the serialized chunk is packed.
23. **v6 `COREMESH` vertex size.** Candidate A (adopted): fixed 40 bytes, like
    v4/v5. Candidate B: 36-byte vertices occur, with no header field to signal
    them. A version-6 capture with a 36-byte vertex would distinguish them.

## 11. Implementation notes (`rbx-assets`)

This section records how the crate implements the contract above. It does not
change the normative rules.

- **Entry point and routing.** `rbx_assets::decode_mesh_bytes` sniffs a
  self-contained mesh. A body beginning `version ` is always routed to the
  FileMesh decoder, even when the version line is malformed, so it is never
  retried as OBJ. The asset pipeline reaches the same function through
  `mesh::decode_mesh`; the remote sniffer classifies the `version ` signature
  as a mesh instead of rejecting it.
- **Versions decoded.** `mesh_roblox.rs` decodes 1.00, 1.01, 2.00, 3.00,
  3.01, 4.00, 4.01 and 5.00. Versions 6.00 and 7.00 are recognised as chunked
  containers: the framing is checked (truncated headers, chunk sizes past EOF,
  duplicate known chunks, `COREMESH` presence and chunk version), then the
  asset fails as `unsupported_format` naming the version and offset. There is
  no Draco dependency and no v6/v7 payload output.
- **Output value.** Every FileMesh version produces the shared
  `rbx_assets::Mesh`: unit-box positions, engine-space normals, top-left UVs,
  triangle indices, source `bounds`/`center`/`extent`, and `Mesh::lods` face
  ranges. No 180-degree Y rotation is applied. Version 1.00 positions are
  halved and version 1 UV `v` is `1 - v`; 1.01 and later use the stored
  values. Bounds include every decoded vertex, including unreferenced ones.
- **LODs.** Version 3.00 and later boundary lists are validated (first offset
  zero, strictly increasing, last equal to `num_faces`) and become `MeshLod`
  ranges over the shared triangle buffer. A zero- or one-entry list, and every
  version 1/2 file, yields one range covering all faces. glTF and OBJ files
  also yield one range, so consumers see one shape of metadata.
- **Vertices and attributes.** The shared `Mesh` has no tangent, colour,
  skinning or FACS fields. The 4 packed tangent bytes and optional RGBA bytes
  are consumed and ignored; the colour default is not observable. Skinning
  records, bones, the bone-name table and subsets are parsed and validated
  for v4/v5 (including parent/LOD-parent cycles, name termination, subset
  ranges and bone indices), then discarded. The v5 FACS blob is skipped after
  checking its 24-byte header and that its inner sizes end exactly at the blob
  boundary. A weighted vertex outside every subset is rejected.
- **Residual confidence.** The v4/v5 vertex record is fixed at the full
  40-byte form, as §5.5 and open question 1 choose; a real 36-byte v4/v5 file
  cannot be decoded from the header alone and is treated as malformed. The
  packed tangent bias (`(byte - 127) / 127`) is not evaluated because no
  tangent survives into `Mesh`. Bone matrices and weights are range-checked
  but not interpreted, because no skin output exists. The v3.01, 4.01 and
  5.00 `.01` deltas remain unobservable in the container.
- **Errors and limits.** Every FileMesh decode error is a `LoadError` with
  kind `decode`, `too_large` or `unsupported_format`, and its detail names
  the four-character version and the byte offset. Counts are multiplied in
  `u64` and compared with the remaining body and the 4,000,000
  vertex/triangle, 512 MiB body and 128 MiB decoded-data limits before any
  vector is allocated.
- **Tests.** `crates/rbx-assets/tests/mesh_roblox.rs` builds the complete
  78-byte 1.00 and 157-byte 3.00 files, the 1.01/2.00/4.00/5.00 header
  prefixes and bodies, LOD partitions for v3-v5, the negative vectors, and a
  truncation sweep at every byte offset of the complete files. The remote
  integration test fetches a synthetic FileMesh through a fake transport and
  asserts the decoded bounds. No Roblox asset bytes are committed.
