# Binary place and model format (`.rbxl`, `.rbxm`)

## Scope

This document specifies the binary container that Roblox uses for place files
(`.rbxl`) and model files (`.rbxm`): the file signature and header, chunk
framing and compression, the payload layouts of the known chunk types, and the
wire encoding of every property value type we know about.

It also states what a writer must emit and what a reader must tolerate, maps
the value encodings onto the `rbx-math` types, and provides hex test vectors.

Out of scope:

- The XML formats (`.rbxlx`, `.rbxmx`). They start with a different signature
  and are a separate document.
- The reflection database (which class has which property, and under what
  serialized name). The container only carries names and type IDs.
- The internal layout of blob properties that are stored as `String` values:
  `AttributesSerialize` (attributes), `Tags` (collection-service tags) and
  `MaterialColors` (terrain palette). `AttributesSerialize` and `Tags` are
  specified in `formats-attributes.md`; the other blobs have their own formats.
- Luau bytecode semantics. The container only carries bytecode as opaque
  bytes; it must never be executed without a valid signature.

## Sources

The specification below was written from public, community-maintained
documentation and MIT-licensed format implementations. No Roblox executable,
decompiled output or disassembly was used. The test vectors in section 7 were
computed from the rules in this document, not extracted from a Studio-saved
file.

| Tag | Source | Used for |
|:---:|:-------|:---------|
| S1 | [Roblox Binary Model Format, Version 0](https://github.com/rojo-rbx/rbx-dom/blob/master/docs/binary.md) (rbx-dom docs) | Container layout, chunk inventory, value types, CFrame rotation IDs, file-end rules |
| S2 | [rbx-dom `rbx_binary` implementation](https://github.com/rojo-rbx/rbx-dom/tree/master/rbx_binary/src) (MIT) | Exact ordering of component streams, nested optional blocks, newer chunk handling, CompressionType |
| S3 | [RobloxAPI/spec — Roblox binary file format](https://github.com/RobloxAPI/spec/blob/master/formats/rbxl.md) (community formalisation) | Independent cross-check of primitives, referent arrays, CFrame tables, UniqueId, Optional |
| S4 | [rbxfile — Go `rbxl` package](https://github.com/robloxapi/rbxfile) (MIT) | Independent cross-check of chunk decoding and integer/float transforms |
| S5 | [MaximumADHD/Roblox-File-Format](https://github.com/MaximumADHD/Roblox-File-Format) (MIT) | Independent cross-check of chunk payloads, transforms and post-order parenting |
| S6 | [Dekkonot/rbx-binary-format](https://github.com/Dekkonot/rbx-binary-format) (MIT) | Observed `SIGN` chunk attempts and reader strictness notes |
| S7 | [Roblox Creator Hub — CFrame](https://create.roblox.com/docs/reference/engine/datatypes/CFrame) | Rotation-matrix component order and Euler-order semantics |
| S8 | [Roblox Creator Hub — Faces](https://create.roblox.com/docs/reference/engine/datatypes/Faces) | Faces semantics |
| S9 | [Roblox Creator Hub — NormalId](https://create.roblox.com/docs/reference/engine/enums/NormalId) | Face bit numbering |
| S10 | [Roblox Creator Hub — Content](https://create.roblox.com/docs/reference/engine/datatypes/Content) | Content semantics (source kinds) |
| S11 | [LZ4 block format](https://github.com/lz4/lz4/blob/dev/doc/lz4_Block_format.md) | LZ4 block framing |
| S12 | [Zstandard compression format](https://github.com/facebook/zstd/blob/dev/doc/zstd_compression_format.md) | ZSTD frame magic |
| S13 | [RFC 1321 — MD5](https://www.rfc-editor.org/rfc/rfc1321) | Historical SSTR hash |
| S14 | [rbx-dom XML format docs](https://github.com/rojo-rbx/rbx-dom/blob/master/docs/xml.md) | `ExplicitAutoJoints` metadata is model-file metadata |
| S15 | [Luau](https://github.com/luau-lang/luau) | Bytecode type context |
| S16 | [Roblox Creator Hub — ContentSourceType](https://create.roblox.com/docs/reference/engine/enums/ContentSourceType) | Numeric content source kinds, including the newer `Opaque` value |

Where these sources disagree, this document picks one interpretation and
records the disagreement under "Open questions".

## Notation and conventions

- Hex bytes are uppercase, space-separated, in file order.
- `uN` is an unsigned integer of `N` bits, `iN` a two's-complement signed
  integer, `f32`/`f64` are IEEE-754 binary32/binary64.
- Unless explicitly marked **big-endian**, fixed-width integers in this
  document are little-endian. The transformed property streams are a
  deliberate exception and are big-endian; they are always marked.
- `n` is the number of values in a `PROP` chunk. It equals the instance count
  of the `INST` chunk with the same class ID. The value count is not stored in
  the `PROP` chunk.
- "Chunk payload" means the decompressed payload, i.e. what follows the
  16-byte chunk header after any decompression.
- A "component stream" is one scalar component for each of the `n` values.
  Many types are encoded as several component streams in a fixed order.
- All multi-byte integer lengths and counts are little-endian.
- `MUST`, `MUST NOT`, `SHOULD`, `SHOULD NOT` and `MAY` are used as in RFC 2119.

## Behaviour

### 1. Container layout

A file is a 32-byte header followed by a sequence of chunks. The sequence ends
with an `END` chunk. All offsets below are from the beginning of the file.

The container has no mode flag. `.rbxl` and `.rbxm` files use the same bytes;
the extension and the caller's context decide whether roots (parent `-1`) are
place roots (children of the engine's `DataModel`) or model roots to insert
under an existing instance.

#### 1.1 File header

| Offset | Size | Field | Contents |
|:------:|:----:|:------|:---------|
| 0 | 8 | Magic | The ASCII bytes `<roblox!` (`3C 72 6F 62 6C 6F 78 21`) |
| 8 | 6 | Signature | `89 FF 0D 0A 1A 0A` |
| 14 | 2 | Version | `u16` little-endian, currently `0` |
| 16 | 4 | Class count | `u32` little-endian |
| 20 | 4 | Instance count | `u32` little-endian |
| 24 | 8 | Reserved | Eight zero bytes |

The 14-byte magic-plus-signature sequence is deliberately PNG-like: the
high-bit bytes, CR/LF pair, end-of-file byte and LF make it unlikely that a
text-mode transfer or a naive text viewer will silently mangle the file (S3).

- The version is `0`. A reader MUST reject any other version rather than
  guessing.
- The class count is the number of `INST` chunks (one per class).
- The instance count is the total number of instances in the file.
- Both counts are advisory. A reader MAY use them to reserve memory, but MUST
  NOT trust them for allocation limits; validate them against the actual
  chunks and a configured maximum.
- The reserved bytes are always zero. A writer MUST write zeros. A reader
  SHOULD ignore them (they have never carried information) but MAY warn.
- XML files begin with `<roblox` followed by a different marker. They are not
  this format; reject them here and dispatch to the XML reader by extension or
  by prefix if one is available.

#### 1.2 Chunk framing

Every chunk starts with a 16-byte header:

| Offset in chunk | Size | Field | Contents |
|:---------------:|:----:|:------|:---------|
| 0 | 4 | Name | Four ASCII bytes; short names are padded with `00` |
| 4 | 4 | Compressed length | `u32` little-endian; `0` means "stored uncompressed" |
| 8 | 4 | Uncompressed length | `u32` little-endian; the size after decompression |
| 12 | 4 | Reserved | Four zero bytes |
| 16 | ... | Payload | `compressed length` bytes when compressed, otherwise `uncompressed length` bytes |

The payload is decoded as follows:

1. If **compressed length** is `0`, the payload is exactly **uncompressed
   length** raw bytes.
2. If **compressed length** is nonzero, the payload is exactly **compressed
   length** bytes. Look at its first four bytes:
   - `28 B5 2F FD` — the payload is a ZSTD frame (S12). Decompress it with a
     normal ZSTD decoder; the frame begins with that magic number.
   - Anything else — the payload is a raw LZ4 **block** (S11), not an LZ4
     frame. It carries no length header of its own; the output size is the
     chunk's **uncompressed length**.
3. The decompressed result MUST have exactly **uncompressed length** bytes. A
   mismatch, a truncated payload, or a decoder error is a malformed file.

Additional rules:

- If `compressed length` is nonzero but smaller than 4, the chunk cannot be
  identified and is malformed.
- The compression method is identified only by the first four bytes; there is
  no explicit method field. An LZ4 block whose first four bytes happen to
  equal the ZSTD magic would be misclassified. No known writer produces such a
  block, and this magic-number heuristic is what the community implementations
  use (S1, S2).
- A reader MUST enforce a maximum uncompressed size before allocating or
  decompressing, and a maximum chunk count. Both length fields are untrusted.
- A writer SHOULD store a chunk uncompressed (compressed length `0`) when
  compression does not make it smaller. It is never useful to write a
  compressed payload that is larger than the raw payload.
- A writer MUST NOT compress the `END` chunk.
- The reserved field is always zero in practice. A writer MUST write zero. A
  reader SHOULD accept a nonzero reserved field and ignore it; it does not
  change the framing and has never been defined. (A future format version that
  uses it should bump the version field instead.)
- Unknown chunk names are not an error: the framing is self-describing, so a
  reader can skip `compressed length ? compressed length : uncompressed
  length` bytes and continue. See section 6.
- Chunk names are compared as four raw bytes. `END` includes a trailing NUL
  byte, so the on-disk name is `45 4E 44 00`; do not compare it as the
  three-character string `END`.

#### 1.3 Chunk inventory

| Name (bytes) | Cardinality | Purpose |
|:-------------|:------------|:--------|
| `META` (`4D 45 54 41`) | 0 or 1 | String-to-string metadata |
| `SSTR` (`53 53 54 52`) | 0 or 1 | Shared-string pool |
| `INST` (`49 4E 53 54`) | 0 or more (one per class) | Class declaration and instance referents |
| `PROP` (`50 52 4F 50`) | 0 or more (one per property per class) | Property values for a whole class |
| `PRNT` (`50 52 4E 54`) | exactly 1 | Parent-child relationships |
| `SIGN` (`53 49 47 4E`) | 0 or 1 | Signature block for signed bytecode (opaque) |
| `END` (`45 4E 44 00`) | exactly 1, last | Terminator with the literal footer `</roblox>` |
| anything else | 0 or more | Reserved / future; skip |

A valid file has exactly one `PRNT` and one `END`, even if it contains zero
instances (in which case the `PRNT` count is zero).

#### 1.4 Chunk ordering

The canonical writer order, matching Roblox Studio and the community
descriptions, is:

1. Zero or one `META`
2. Zero or one `SSTR`
3. Zero or more `INST` chunks (one per class)
4. Zero or more `PROP` chunks
5. Exactly one `PRNT`
6. Zero or one `SIGN` (never emitted by this engine)
7. Exactly one `END`

Writers MUST emit chunks in this order, except that `META`, `SSTR` and `SIGN`
are omitted when empty. In particular:

- `SSTR` MUST precede any `PROP` that references it.
- `INST` for a class MUST precede any `PROP` with that class ID.
- `END` MUST be the last chunk and MUST NOT be followed by another chunk.

Readers:

- MUST accept the canonical order.
- MUST NOT require any particular position for `META`; its contents do not
  depend on order.
- SHOULD be able to resolve `SSTR` references even when the `SSTR` chunk
  appears after the `PROP` chunk. The simplest implementation is a first pass
  that collects `META`, `SSTR`, and the class/referent tables, followed by a
  second pass that decodes property values.
- MUST treat a file that ends before an `END` chunk as truncated and report an
  error.
- SHOULD ignore bytes after the `END` chunk (some tools append padding).
- MUST reject a second `PRNT`, a second `END`, or a second `META`/`SSTR` as
  malformed. Duplicate chunks have no defined merge semantics.

The order in which `PRNT` associations are listed matters to Studio because
parenting an instance can trigger engine side effects. Observed Studio output
writes parents in depth-first post-order (all children of a node before the
node itself, preserving sibling order), with the child and parent arrays paired
by position (S1). Section 5 makes this a writer recommendation; readers MUST
treat the two arrays as an unordered set of pairs for correctness, not depend
on the order for the resulting tree.

#### 1.5 `META` chunk

The decompressed payload is:

| Field | Type | Description |
|:------|:-----|:------------|
| Entry count | `u32` little-endian | Number of key/value pairs |
| Entries | *entry count* × (key: String, value: String) | Metadata pairs |

- Each String is a `u32` little-endian length followed by that many bytes
  (section 2.5). Keys and values are UTF-8 in practice.
- Keys are expected to be unique. A writer MUST NOT emit duplicates. A reader
  may keep the first or the last occurrence; neither is more correct.
- Unknown keys MUST be ignored (or retained for diagnostics); they do not
  affect loading.
- The only metadata key documented by the community sources is
  `ExplicitAutoJoints`, with the values `true` and `false` (S1, S14). Model
  files commonly carry it; place files commonly do not. It records whether the
  model was authored with explicit AutoJointsMode.
- There is at most one `META` chunk. A missing `META` chunk means no metadata.

#### 1.6 `SSTR` chunk

The decompressed payload is:

| Field | Type | Description |
|:------|:-----|:------------|
| Version | `u32` little-endian | Must be `0` |
| String count | `u32` little-endian | Number of entries |
| Entries | *string count* × entry | Shared strings |

Each entry is:

| Field | Type | Description |
|:------|:-----|:------------|
| Hash | 16 bytes | Historically MD5 of the string; currently often all zero |
| Value | String | The shared bytes |

- The version is `0`. A reader MUST reject other versions of `SSTR` rather
  than guess the layout.
- The hash is not a lookup key and is not needed to load a file. Readers MUST
  ignore it: do not reject a file because the hash is zero, wrong, or does not
  match the value. Writers SHOULD write sixteen zero bytes (current practice)
  and MAY write the MD5 of the value (S13); either is accepted.
- Shared strings are arbitrary byte strings, not necessarily UTF-8.
- `PROP` values of type `SharedString` (and `NetAssetRef`) are zero-based
  indices into this array, in file order. An out-of-range index is malformed.
- If no property uses a shared string, the chunk is omitted. An empty `SSTR`
  chunk (count zero) is legal but unnecessary.
- At most one `SSTR` chunk exists per file.

#### 1.7 `INST` chunk

The decompressed payload is:

| Field | Type | Description |
|:------|:-----|:------------|
| Class ID | `u32` little-endian | Arbitrary identifier for this class in this file |
| Class name | String | Class name, e.g. `Folder` or `Part` |
| Object format | `u8` | `0` = regular, `1` = service class |
| Instance count | `u32` little-endian | Number of instances declared here |
| Referents | Referent array, length = instance count | Instance IDs |
| Service markers | *instance count* bytes | Present only when object format is `1` |

Rules:

- Class IDs MUST be unique within a file and are what `PROP` chunks refer to.
  They are not referents and need not be sorted, although writing them in
  ascending first-use order is convenient.
- The class name is UTF-8. A writer MUST use the same class name for every
  instance of the same class; a reader that sees two `INST` chunks with the
  same name SHOULD merge them into one class if it supports that, but files
  produced by Studio have exactly one `INST` per class.
- The referent array uses the referent encoding of section 2.7 (delta,
  zigzag, big-endian, interleaved). The first value is relative to zero.
- Referents identify instances and MUST be unique across all `INST` chunks.
  The null referent `-1` MUST NOT appear in an `INST` referent array; it is
  only meaningful in `PROP` reference values, `PRNT` parents, and `Content`
  object references.
- The order of the referent array is the order used by the corresponding
  `PROP` chunks: the *i*-th value of a `PROP` chunk belongs to the *i*-th
  referent in the class's `INST` chunk.
- When object format is `1`, exactly *instance count* marker bytes follow the
  referent array. Studio writes `01` for each service instance. A reader MUST
  consume them; treat `0` as a non-service instance and any nonzero value as
  a service (S1, S3).
- When object format is `0`, the marker section is absent.
- Object format values other than `0` and `1` are reserved. A reader SHOULD
  reject or skip that `INST` chunk rather than guess whether a marker section
  follows; the field may grow into a general format selector in a future
  version.
- The file-header class count is the number of `INST` chunks; the instance
  count is the sum of their instance counts. A class with zero instances
  should simply be omitted by writers.
- A `PROP` chunk with a class ID that has not appeared in a prior `INST` chunk
  is malformed unless the reader performs a pre-pass over all chunks.

#### 1.8 `PROP` chunk

The decompressed payload is:

| Field | Type | Description |
|:------|:-----|:------------|
| Class ID | `u32` little-endian | Must match an `INST` class ID |
| Property name | String | Serialized property name |
| Type ID | `u8` | Value type, section 2.8 |
| Values | Type-dependent | Exactly *n* encoded values |

where *n* is the instance count of the class's `INST` chunk.

Rules:

- A `PROP` chunk describes exactly one property for all instances of one
  class. Every instance of a class that appears in an `INST` chunk must supply
  the same set of properties, because the value count is implicit. A writer
  that has a missing property for one instance MUST substitute that property's
  default value rather than omit it.
- The property name is the *serialized* name, which is not always the name
  exposed to Lua. Reflection metadata maps between them. The special name
  `Name` is the instance name; it is stored as an ordinary String property but
  is not an engine property in the reflection sense.
- The type ID determines the value layout. The value count is not encoded in
  the chunk; it is taken from the class's `INST` chunk.
- If the chunk ends immediately after the property name (no type ID byte), the
  whole chunk is ignored. This is how a reader survives a file produced by a
  newer engine that introduced a property type before the reader knew it
  (S2). Do not substitute an empty value; ignore the property.
- If the type ID is unknown, ignore the rest of this chunk and continue with
  the next chunk (section 6). The chunk boundary makes this safe.
- If the property name is unknown to the reflection database, the reader
  SHOULD skip the chunk. It cannot interpret the values and must not invent a
  property.
- A duplicate `PROP` for the same class ID and property name is not produced
  by Studio. If encountered, the last definition may win or the file may be
  rejected; do not merge the value lists.
- A zero-instance class cannot have a meaningful `PROP`; ignore any such
  chunk.

#### 1.9 `PRNT` chunk

The decompressed payload is:

| Field | Type | Description |
|:------|:-----|:------------|
| Version | `u8` | Must be `0` |
| Instance count | `u32` little-endian | Number of associations |
| Child referents | Referent array, length = instance count | Children |
| Parent referents | Referent array, length = instance count | Parents |

- Both arrays use the referent encoding of section 2.7 independently; each
  starts its delta accumulation from zero.
- The two arrays are paired by position: child *i* has parent *i*.
- A parent referent of `-1` means "no parent": the instance is a root of the
  model. In a place, root instances are children of the engine's `DataModel`;
  in a model, they are the roots to insert under the destination.
- Every instance in the file SHOULD appear exactly once as a child. A writer
  MUST emit exactly one association for every instance, including roots (with
  parent `-1`), and the count SHOULD equal the file header's instance count.
- A reader MUST reject a parent or child referent that does not name an
  instance declared by an `INST` chunk. A child that appears twice is
  malformed. An instance that never appears as a child has no parent
  information; the reader SHOULD treat it as a root and may warn (this is more
  useful than rejecting an otherwise loadable file).
- The version is `0`; reject other values.
- There is exactly one `PRNT` chunk. It is present even for an empty file.

#### 1.10 `END` chunk

| Field | Size | Value |
|:------|:-----|:------|
| Name | 4 | `45 4E 44 00` (`END` followed by NUL) |
| Compressed length | 4 | `00 00 00 00` (must be uncompressed) |
| Uncompressed length | 4 | `09 00 00 00` |
| Reserved | 4 | zero |
| Payload | 9 | `3C 2F 72 6F 62 6C 6F 78 3E` (`</roblox>`) |

- A writer MUST write this chunk uncompressed (`compressed length` zero) and
  as the final chunk. Studio's upload path uses the footer as a rough
  truncation check (S1).
- A reader MUST stop at `END`. It SHOULD verify the payload equals
  `</roblox>` when the chunk is uncompressed, but SHOULD NOT reject a file
  solely because the payload differs; the footer is a compatibility marker,
  not content.
- Reaching end-of-file before `END` is a truncation error.

#### 1.11 `SIGN` chunk

- Optional, at most one, and only meaningful for signed bytecode or signed
  protected strings. It is not needed to load the instance tree.
- Its internal layout is not reliably documented. Two community
  implementations describe different layouts (S5 and S6), and neither is
  authoritative. Treat the payload as opaque; skip it using the chunk framing.
- A writer in this project MUST NOT emit `SIGN`, because it cannot produce a
  valid signature. A reader MUST NOT execute unsigned bytecode; see section
  3.27.
- If a file is read and rewritten, the signature becomes stale; drop `SIGN`
  and treat the bytecode as unsigned rather than pretending it is signed.

#### 1.12 Unknown chunks

A chunk with a name other than the seven above is reserved for future use.
Readers MUST skip it using the framing (section 1.2) and continue. They MUST
NOT interpret the payload, and they MUST NOT abort a load just because a chunk
name is unknown. Writers MUST NOT emit unknown chunk names.

If a future chunk changes the meaning of the instance tree, skipping it may
produce a partially loaded file. That is preferable to refusing every newer
file, and it matches how Studio tolerates unknown chunks.

### 2. Primitive encodings

#### 2.1 Fixed-width integers and floating point

The format mixes endianness deliberately:

- Chunk framing, string lengths, chunk counts and class IDs are little-endian
  `u32`.
- `f64` values, `Ray` components, sequence components, CFrame rotation-matrix
  components, `PhysicalProperties` components, `Font.Weight` and
  `AssetContentMap` entry counts are **raw little-endian**.
- Transformed integers (`Int32`, `Int64`, referents, `UDim` offsets, etc.) and
  rotated `f32` streams are **big-endian**.
- `Enum`, `BrickColor` and `SharedString` values are untransformed
  big-endian `u32`.
- `Vector3int16` and `Vector2int16` components are little-endian `i16`.

There are no other implicit conversions. Do not apply the rotated-float
transform to the raw little-endian floats listed above, and do not apply the
integer transform to untransformed `u32` values.

#### 2.2 Zigzag (sign-bit fold) integers

Signed integers in the transformed streams are encoded by moving the sign bit
into the least-significant position:

```text
Z32(v) = ((v << 1) XOR (v >> 31))          interpreted as u32
Z64(v) = ((v << 1) XOR (v >> 63))          interpreted as u64

U32(z) = (z >> 1) XOR (-(z AND 1))         interpreted as i32
U64(z) = (z >> 1) XOR (-(z AND 1))         interpreted as i64
```

- `>>` in the encoding formula is an arithmetic shift on the signed value;
  the result is interpreted as unsigned. In Rust, use `i32::wrapping_shl` or
  plain `<<` and `>>` on the signed type and cast afterwards.
- The operations are 32-bit or 64-bit two's-complement operations with
  wrapping; `i32::MIN` and `i64::MIN` must round-trip.
- Decoding must cast the right shift to an unsigned type before shifting, or
  use the formula above, to avoid arithmetic-shift sign extension.
- The community sources call this operation "rotating the sign bit". It is
  the standard zigzag transform, not a circular rotate of the whole word.

Some sources refer to these values as little-endian LEB128 varints. That is
not correct for this format: the transformed integers are always fixed-width
(4 or 8 bytes) and big-endian on the wire. No LEB128 appears anywhere in the
container.

#### 2.3 Rotated 32-bit floats

Many `f32` component streams are stored with the sign bit moved to the end:

```text
rotl1(x) = ((x << 1) AND 0xFFFF_FFFF) OR (x >> 31)
rotr1(y) = (y >> 1) OR ((y AND 1) << 31)
```

The stored word is `rotl1(ieee_bits)`, written big-endian. Decoding reads a
big-endian `u32`, applies `rotr1`, and reinterprets the result as `f32` bits.
Equivalently, the layout is `eeeeeeee mmmmmmmm mmmmmmmm mmmmmmms`: exponent in
the high byte, then 23 mantissa bits, then the sign bit.

- This is a bit permutation, not a numeric conversion. Encode and decode with
  `to_bits`/`from_bits`; never parse a decimal string or round.
- NaN payloads and signed zeros survive if the implementation preserves bits.
  Rust `f32` comparisons consider NaN unequal, so test vectors should compare
  the recovered bit patterns, not float equality, for NaN and `-0.0`.
- The transform applies only to the `f32` streams identified as
  "rotated `f32`" in section 3. It does not apply to `f64`, to CFrame
  rotation-matrix values, or to the raw little-endian floats in `Ray`,
  sequences, `PhysicalProperties` and `Font`.

#### 2.4 Byte interleaving

For a component stream of *n* elements, each exactly *w* bytes, interleaving
stores all first bytes, then all second bytes, and so on:

```text
out[k * n + i] = element[i][k]        for i in 0..n, k in 0..w
element[i][k] = data[k * n + i]        when decoding
```

For `n = 1` interleaving is a no-op. For a four-byte integer stream it is the
difference between row-major `A0 A1 A2 A3 B0 B1 B2 B3` and column-major
`A0 B0 A1 B1 A2 B2 A3 B3`. The latter is on the wire.

Rules:

- Interleave each component stream independently. Do not concatenate the
  component records and then interleave the whole thing, except where a type
  is explicitly described as record-major (where each value is written in
  full, one after another).
- Interleaving applies after the value transform (zigzag or float rotation).
- Multi-byte values inside an element are written in the element's byte order
  before interleaving. For a big-endian transformed `i32` with value `1`, the
  element bytes are `00 00 00 01`; for an `i64` they are eight bytes.
- Types with several component streams write the streams one after another,
  each with its own interleaving. For example, `Vector3` is the X stream,
  then the Y stream, then the Z stream, each with width 4.

#### 2.5 Strings

A String is:

| Field | Type | Description |
|:------|:-----|:------------|
| Length | `u32` little-endian | Byte length |
| Bytes | *length* bytes | Contents |

- Strings are not NUL-terminated. A length of zero is the empty string.
- The bytes are not necessarily UTF-8. String properties may carry binary
  data (`BinaryString`, bytecode, blobs). Class names, property names,
  metadata keys/values and instance names are expected to be UTF-8; when a
  reader needs a Rust `String` for those fields, lossy UTF-8 decoding is the
  compatible choice.
- There is no per-string alignment or padding.

#### 2.6 Bool

A Bool is one byte per value: `00` false, `01` true. A reader SHOULD treat
any nonzero byte as true. A writer MUST write `00` or `01`.

#### 2.7 Referents and referent arrays

A referent is a signed 32-bit instance identifier. `-1` is the null referent.
Non-negative referents are assigned by the writer and must be unique across
the file. This engine assigns `0..N-1` but any unique non-negative `i32` is
valid.

A referent **array** is encoded as:

1. Delta-encode against the previous decoded value, starting from zero.
   `delta[i] = referent[i] - previous`, using wrapping 32-bit arithmetic;
   then `previous = referent[i]`.
2. Zigzag-transform each delta with `Z32`.
3. Write each transformed delta as a big-endian `u32`.
4. Interleave the resulting four-byte elements (section 2.4).

Decoding reverses the steps: deinterleave, read big-endian `u32`, untransform
with `U32`, then accumulate:

```text
previous = 0
for each stored delta d:
    referent = previous + U32(d)
    previous = referent
```

- The accumulation is independent for each array. `INST` referents, `PROP`
  reference values, `PRNT` children, `PRNT` parents, and `Content` object
  references all use this encoding, each with a fresh `previous = 0`.
- The null referent `-1` participates in the delta chain normally. It is not
  a terminator or a sentinel in the encoded bytes.
- Do not apply delta encoding to class IDs, enum values, `BrickColor`
  numbers, `SharedString` indices, or raw `Int32` property values.

#### 2.8 Type ID table

| ID | Name | Encoding shape | Notes |
|:--:|:-----|:---------------|:------|
| `0x00` | — | invalid | Never a property type |
| `0x01` | String | sequential strings | Also binary blobs, ContentId, Tags, Attributes, MaterialColors |
| `0x02` | Bool | one byte per value | |
| `0x03` | Int32 | zigzag, BE, interleaved 4 | |
| `0x04` | Float32 | rotated f32, BE, interleaved 4 | |
| `0x05` | Float64 | raw LE, record-major | no transform |
| `0x06` | UDim | scale f32 stream, offset i32 stream | |
| `0x07` | UDim2 | four component streams | |
| `0x08` | Ray | six raw LE f32 per value | |
| `0x09` | Faces | one byte per value | bit = NormalId |
| `0x0A` | Axes | one byte per value | X/Y/Z bits |
| `0x0B` | BrickColor | untransformed BE u32, interleaved 4 | |
| `0x0C` | Color3 | three rotated f32 streams | |
| `0x0D` | Vector2 | two rotated f32 streams | |
| `0x0E` | Vector3 | three rotated f32 streams | |
| `0x0F` | Vector2int16 | two LE i16 per value | Legacy; see 3.34 |
| `0x10` | CFrame | rotation selector + matrix, then three position streams | |
| `0x11` | CFrameQuat | quaternion variant | Legacy/unused; see 3.34 |
| `0x12` | Enum | untransformed BE u32, interleaved 4 | enum name not stored |
| `0x13` | Referent | referent array | |
| `0x14` | Vector3int16 | three LE i16 per value | |
| `0x15` | NumberSequence | count + keypoint triples | |
| `0x16` | ColorSequence | count + keypoint quintuples | |
| `0x17` | NumberRange | two raw LE f32 | |
| `0x18` | Rect | four rotated f32 streams | |
| `0x19` | PhysicalProperties | flags + optional custom block | |
| `0x1A` | Color3uint8 | three byte streams | |
| `0x1B` | Int64 | zigzag, BE, interleaved 8 | |
| `0x1C` | SharedString | untransformed BE u32, interleaved 4 | index into SSTR |
| `0x1D` | Bytecode | same as String | S1 documents it; absent from S2's type table; signed payload, never execute unsigned |
| `0x1E` | Optional | nested typed blocks | known use: OptionalCFrame |
| `0x1F` | UniqueId | 16-byte records, interleaved 16 | |
| `0x20` | Font | strings and numbers, sequential | |
| `0x21` | SecurityCapabilities | zigzag i64, BE, interleaved 8 | Newer; opaque bits |
| `0x22` | Content | source-type array plus pooled URIs/objects | Newer |
| `0x23` | AssetContentMap | flags plus bundle id or entries | Newer |
| `0x24`+ | — | unknown | skip the property chunk |

The vector for an unknown type is "ignore the rest of this `PROP` chunk". Do
not attempt to decode values you cannot delimit.

### 3. Property value encodings

For each type, the following sections describe the bytes **after** the
`PROP` header's type ID byte. A "vector" cross-reference points into section
7. All `n`-value examples assume the value count comes from the `INST` chunk.

#### 3.1 String (`0x01`)

`n` consecutive Strings (section 2.5), in value order. There is no count and
no interleaving.

This type also carries binary data that the reflection layer interprets:
`BinaryString`, `ContentId`, collection-service `Tags`, `Attributes` and
`MaterialColors` blobs. The container does not distinguish them; the
reflection metadata does. Vector: 7.3.1.

#### 3.2 Bool (`0x02`)

`n` bytes, each `00` or `01` (section 2.6). Vector: 7.2.6.

#### 3.3 Int32 (`0x03`)

One component stream of `n` values:

1. Transform each value with `Z32`.
2. Write the transformed value as a big-endian `u32`.
3. Interleave with width 4.

Vector: 7.3.3.

#### 3.4 Float32 (`0x04`)

One component stream of `n` values:

1. Apply `rotl1` to the IEEE-754 bit pattern.
2. Write the result as a big-endian `u32`.
3. Interleave with width 4.

Vector: 7.3.4. This is the "Roblox float format" mentioned in older
write-ups.

#### 3.5 Float64 (`0x05`)

`n` values, each a raw IEEE-754 binary64 written little-endian, record-major.
No transform and no interleaving. Vector: 7.3.5.

#### 3.6 UDim (`0x06`)

Two component streams, written in this order:

1. Scale: `n` `f32` values, rotated and interleaved with width 4.
2. Offset: `n` `i32` values, zigzag-transformed and interleaved with width 4.

Vector: 7.3.6.

#### 3.7 UDim2 (`0x07`)

Four component streams, written in this order:

1. `X.Scale` (`f32`, rotated, interleaved 4)
2. `Y.Scale` (`f32`, rotated, interleaved 4)
3. `X.Offset` (`i32`, zigzag, interleaved 4)
4. `Y.Offset` (`i32`, zigzag, interleaved 4)

Vector: 7.3.7.

#### 3.8 Ray (`0x08`)

For each value, six raw little-endian `f32` values in this order:

```text
Origin.X, Origin.Y, Origin.Z, Direction.X, Direction.Y, Direction.Z
```

Values are written one after another (record-major); there is no interleaving
and no float rotation. Vector: 7.3.8.

#### 3.9 Faces (`0x09`)

One byte per value. Bits 0..5 are the faces, indexed by the `NormalId` enum
value (S8, S9):

| Bit | Face |
|:---:|:-----|
| 0 | Right |
| 1 | Top |
| 2 | Back |
| 3 | Left |
| 4 | Bottom |
| 5 | Front |

Bits 6 and 7 are reserved and must be written as zero. A reader SHOULD mask
them off rather than reject a value with junk in the high bits. Vector:
7.3.9.

The community document S1 describes the faces in the order "Front, Bottom,
Left, Back, Top, Right" and gives an example that implies the opposite bit
mapping. The `NormalId` documentation (S9) and the independent implementations S2,
S4 and S5 all agree with the mapping above.
See the open questions.

#### 3.10 Axes (`0x0A`)

One byte per value:

| Bit | Axis |
|:---:|:-----|
| 0 | X |
| 1 | Y |
| 2 | Z |

Bits 3..7 are reserved, written as zero and masked off when reading. Vector:
7.3.10.

#### 3.11 BrickColor (`0x0B`)

One component stream of `n` untransformed `u32` values: the BrickColor
number. Each is written big-endian and interleaved with width 4. Vector:
7.3.11.

#### 3.12 Color3 (`0x0C`)

Three component streams in the order R, G, B. Each is `n` rotated `f32`
values, interleaved with width 4. Vector: 7.3.12.

#### 3.13 Vector2 (`0x0D`)

Two component streams, X then Y. Each is `n` rotated `f32` values, interleaved
with width 4. Vector: 7.3.13.

#### 3.14 Vector3 (`0x0E`)

Three component streams, X then Y then Z. Each is `n` rotated `f32` values,
interleaved with width 4. Vector: 7.3.14.

#### 3.15 CFrame (`0x10`)

A CFrame is a position (Vector3) plus a 3×3 rotation matrix. The wire encoding
has two phases.

**Phase 1 — rotation records, one per value, in value order.**

Each record begins with a one-byte selector:

- `00`: followed by nine **raw little-endian** `f32` values, in this order:

  ```text
  R00, R01, R02,
  R10, R11, R12,
  R20, R21, R22
  ```

  This is row-major. `R[row][col]` corresponds to the CFrame rotation matrix;
  `CFrame:GetComponents()` returns these nine values after x, y, z (S7).
  The columns are the right vector, the up vector, and the negation of the
  look vector (S7).

- A nonzero selector from the table below: the record ends immediately; the
  matrix is the listed constant. No floats follow.

- Any other selector is malformed. Do not guess.

**Phase 2 — position streams.**

After all rotation records, three component streams X, Y, Z, each `n` rotated
`f32` values interleaved with width 4. Note the asymmetry: the rotation
matrix is raw little-endian, while the position uses the rotated big-endian
float encoding.

The 24 special rotation IDs are exactly the proper rotations whose matrix
entries are all `0`, `+1` or `-1`. The Euler triples in the table are in
degrees and use the **YXZ** composition:

```text
R = Ry(ry) · Rx(rx) · Rz(rz)
```

with the usual right-handed elementary matrices

```text
Rx(a) = [ 1   0    0  ]   Ry(b) = [ c   0   s ]   Rz(c) = [ c  -s   0 ]
        [ 0   c   -s  ]           [ 0   1   0 ]           [ s   c   0 ]
        [ 0   s    c  ]           [-s   0   c ]           [ 0   0   1 ]
```

This is the order of `CFrame.fromEulerAnglesYXZ`, not the default XYZ order of
`CFrame.fromEulerAngles` (S7). The table below is therefore not to be read as
`CFrame.Angles(rx, ry, rz)`.

| ID | Euler (x, y, z) | Row 0 | Row 1 | Row 2 |
|:--:|:----------------|:------|:------|:------|
| `02` | (0, 0, 0) | `+1 +0 +0` | `+0 +1 +0` | `+0 +0 +1` |
| `03` | (90, 0, 0) | `+1 +0 +0` | `+0 +0 -1` | `+0 +1 +0` |
| `05` | (0, 180, 180) | `+1 +0 +0` | `+0 -1 +0` | `+0 +0 -1` |
| `06` | (-90, 0, 0) | `+1 +0 +0` | `+0 +0 +1` | `+0 -1 +0` |
| `07` | (0, 180, 90) | `+0 +1 +0` | `+1 +0 +0` | `+0 +0 -1` |
| `09` | (0, 90, 90) | `+0 +0 +1` | `+1 +0 +0` | `+0 +1 +0` |
| `0A` | (0, 0, 90) | `+0 -1 +0` | `+1 +0 +0` | `+0 +0 +1` |
| `0C` | (0, -90, 90) | `+0 +0 -1` | `+1 +0 +0` | `+0 -1 +0` |
| `0D` | (-90, -90, 0) | `+0 +1 +0` | `+0 +0 +1` | `+1 +0 +0` |
| `0E` | (0, -90, 0) | `+0 +0 -1` | `+0 +1 +0` | `+1 +0 +0` |
| `10` | (90, -90, 0) | `+0 -1 +0` | `+0 +0 -1` | `+1 +0 +0` |
| `11` | (0, 90, 180) | `+0 +0 +1` | `+0 -1 +0` | `+1 +0 +0` |
| `14` | (0, 180, 0) | `-1 +0 +0` | `+0 +1 +0` | `+0 +0 -1` |
| `15` | (-90, -180, 0) | `-1 +0 +0` | `+0 +0 +1` | `+0 +1 +0` |
| `17` | (0, 0, 180) | `-1 +0 +0` | `+0 -1 +0` | `+0 +0 +1` |
| `18` | (90, 180, 0) | `-1 +0 +0` | `+0 +0 -1` | `+0 -1 +0` |
| `19` | (0, 0, -90) | `+0 +1 +0` | `-1 +0 +0` | `+0 +0 +1` |
| `1B` | (0, -90, -90) | `+0 +0 -1` | `-1 +0 +0` | `+0 +1 +0` |
| `1C` | (0, -180, -90) | `+0 -1 +0` | `-1 +0 +0` | `+0 +0 -1` |
| `1E` | (0, 90, -90) | `+0 +0 +1` | `-1 +0 +0` | `+0 -1 +0` |
| `1F` | (90, 90, 0) | `+0 +1 +0` | `+0 +0 -1` | `-1 +0 +0` |
| `20` | (0, 90, 0) | `+0 +0 +1` | `+0 +1 +0` | `-1 +0 +0` |
| `22` | (-90, 90, 0) | `+0 -1 +0` | `+0 +0 +1` | `-1 +0 +0` |
| `23` | (0, -90, 180) | `+0 +0 -1` | `+0 -1 +0` | `-1 +0 +0` |

Writers:

- Writing selector `00` for every CFrame is always correct, including for
  identity rotations. Special IDs are an optimisation.
- A writer MAY emit a special ID only when the matrix is bit-exactly equal to
  the table matrix (all entries exactly `0`, `+1` or `-1`; treat `-0.0` as
  `0`). Do not round or snap near-identity matrices; that silently alters
  user data.
- The position is always encoded in phase 2, even for a special rotation.
- The matrix order `R00..R22` is row-major. Do not transpose it.

Vectors: 7.3.15 shows a special-ID CFrame, a full-matrix CFrame, and an
identity CFrame at a nonzero position.

#### 3.16 Enum (`0x12`)

One component stream of `n` untransformed `u32` values: the numeric enum item
value. Values are written big-endian and interleaved with width 4. The enum
name/type is not stored; reflection metadata supplies it. Vector: 7.3.16.

#### 3.17 Referent (`0x13`)

A referent array (section 2.7). The decoded value is an instance referent or
`-1` for the null referent. The null referent in a property means the property
is unset and the engine default applies. Vector: 7.3.17.

#### 3.18 Vector3int16 (`0x14`)

For each value, three little-endian `i16` components, X then Y then Z, written
one value after another (record-major). No transform, no interleaving. Vector:
7.3.18.

#### 3.19 NumberSequence (`0x15`)

For each value, record-major:

| Field | Type | Description |
|:------|:-----|:------------|
| Keypoint count | `u32` little-endian | Number of keypoints |
| Keypoints | *count* × (time `f32` LE, value `f32` LE, envelope `f32` LE) | |

No interleaving and no float rotation. The count is per value, so sequences
can have different lengths in the same `PROP` chunk. Vector: 7.3.19.

#### 3.20 ColorSequence (`0x16`)

For each value, record-major:

| Field | Type | Description |
|:------|:-----|:------------|
| Keypoint count | `u32` little-endian | Number of keypoints |
| Keypoints | *count* × (time `f32` LE, R `f32` LE, G `f32` LE, B `f32` LE, unused `f32` LE) | |

The fifth float is a historical envelope slot that carries no information;
writers MUST write `0.0` and readers MUST ignore it. No interleaving, no float
rotation.
Vector: 7.3.20.

#### 3.21 NumberRange (`0x17`)

For each value: `min` and `max` as raw little-endian `f32`, in that order.
Record-major, no interleaving. Vector: 7.3.21.

#### 3.22 Rect (`0x18`)

Four component streams, in this order:

1. `Min.X` (rotated `f32`, interleaved 4)
2. `Min.Y` (rotated `f32`, interleaved 4)
3. `Max.X` (rotated `f32`, interleaved 4)
4. `Max.Y` (rotated `f32`, interleaved 4)

Vector: 7.3.22.

#### 3.23 PhysicalProperties (`0x19`)

For each value, record-major:

| Field | Type | Description |
|:------|:-----|:------------|
| Flags | `u8` | Bit 0: custom properties present. Bit 1: acoustic absorption present. |
| Density | `f32` LE | Present if bit 0 |
| Friction | `f32` LE | Present if bit 0 |
| Elasticity | `f32` LE | Present if bit 0 |
| FrictionWeight | `f32` LE | Present if bit 0 |
| ElasticityWeight | `f32` LE | Present if bit 0 |
| AcousticAbsorption | `f32` LE | Present if bits 0 and 1 |

- Bit 0 clear means the value is the class default; bits 2..7 are reserved and
  should be written as zero and ignored on read.
- Bit 1 is only meaningful when bit 0 is set. If bit 0 is set and bit 1 is
  clear, the acoustic absorption is `1.0`. The format also allows a value with
  flag `02` (bit 0 clear, bit 1 set); readers must accept it and treat it as
  "no custom properties".
- A writer SHOULD set bit 1 when the custom acoustic absorption differs from
  `1.0`, and MAY clear it when the value is exactly `1.0`. Do not write the
  field without setting the bit.
- Vectors: 7.3.23.

#### 3.24 Color3uint8 (`0x1A`)

Three byte streams across the values, in this order: all R bytes, then all G
bytes, then all B bytes. No transform. This is equivalent to interleaving
three-byte records, but describe it as three separate byte arrays; the values
are not written R,G,B,R,G,B. Vector: 7.3.24.

#### 3.25 Int64 (`0x1B`)

One component stream:

1. Transform each value with `Z64`.
2. Write the transformed value as a big-endian `u64`.
3. Interleave with width 8.

Vector: 7.3.25.

#### 3.26 SharedString (`0x1C`)

One component stream of `n` untransformed `u32` indices, big-endian,
interleaved with width 4. Each index selects the entry at that position in the
file's `SSTR` chunk. An index outside `0..SSTR.count` is malformed (S1, S2).

`NetAssetRef` properties use the same type ID and encoding; the bytes are
interpreted by the reflection layer. Recent files can also store the `Tags`
blob in the shared-string pool and encode the property with this type; the
referenced bytes then follow the Tags blob layout, which is outside this
document. A reader should accept type `0x1C` for a `Tags` property as well as
type `0x01`. Vector: 7.3.26.

#### 3.27 Bytecode (`0x1D`)

Identical to String (`0x01`): a length-prefixed byte sequence per value.
The bytes are Luau bytecode, not UTF-8. The container does not interpret
them, and the engine must not execute unsigned bytecode. Signed bytecode is
associated with a `SIGN` chunk; since the signing scheme is undocumented and
cannot be reproduced, this project treats bytecode as opaque and never
executes it. (S1 calls this type Bytecode; S3 calls `0x1D` reserved or
`SignedString`; S15 is the bytecode language context. See the open questions.)
Vector: reuse 7.3.1.

#### 3.28 Optional (`0x1E`) and OptionalCFrame

The `0x1E` type is a generic optional wrapper. Its values section is:

| Field | Type | Description |
|:------|:-----|:------------|
| Inner type ID | `u8` | The type ID of the wrapped value block |
| Inner values | type-dependent | *n* encoded values of the inner type |
| Presence type ID | `u8` | Must be `0x02` (Bool) |
| Presence flags | *n* bytes | `00` = absent, nonzero = present |

Absent values still occupy an inner value slot; writers encode the type's
zero value there and mark it absent in the flag array.

The only optional type observed in files is `OptionalCoordinateFrame`:

- Inner type `0x10` (CFrame), encoded exactly as in section 3.15.
- The inner CFrame for an absent value is the identity matrix at position
  `(0, 0, 0)`.
- Presence type `0x02`, then *n* bytes (`01` present, `00` absent).

Readers MUST validate both nested type bytes and treat a mismatch as a
malformed property (ignore the chunk or reject the file, but do not silently
treat the bytes as CFrame data). A `PROP` chunk that ends before the inner
type ID is ignored like any other truncated/unknown type chunk. Vector:
7.3.28.

#### 3.29 UniqueId (`0x1F`)

One component stream of 16-byte records, interleaved with width 16. Each record
is:

| Field | Type | Description |
|:------|:-----|:------------|
| Index | `u32` big-endian | Sequential counter |
| Time | `u32` big-endian | Seconds since 2021-01-01 |
| Random | `i64` big-endian, transformed | Pseudo-random component |

The random field is a zigzag-transformed `i64` (`Z64`) according to S3.
`rbx-dom` instead applies a one-bit left rotation (`rotl1` on 64 bits); the
two are identical when the random value is non-negative, which is the
practical case. This document specifies `Z64`; see the open questions for
negative values.

- The 16-byte record is interleaved as a unit: all 16 first bytes across the
  values, then all 16 second bytes, and so on.
- Vectors: 7.3.29.

#### 3.30 Font (`0x20`)

For each value, record-major, no interleaving:

| Field | Type | Description |
|:------|:-----|:------------|
| Family | String | Font family URI/content |
| Weight | `u16` little-endian | Numeric weight, e.g. 400, 700 |
| Style | `u8` | `0` normal, `1` italic |
| CachedFaceId | String | Cached font-face URI; always present, may be empty |

The weight and style are stored as numbers even though they correspond to
enums. The cached face string is not optional; write a zero-length string when
there is no cached face. Vector: 7.3.30.

#### 3.31 SecurityCapabilities (`0x21`)

One component stream of `u64` bit patterns, each interpreted as an `i64`,
zigzag-transformed with `Z64`, written big-endian and interleaved with width
8. The value is an opaque capability bitfield. This type ID is documented in
the current rbx-dom implementation (S2) but not in the older community
document S1; treat unknown values as opaque and preserve the bits. Vector:
7.3.31.

#### 3.32 Content (`0x22`)

The values section is a single structure, not one structure per value:

| Field | Type | Description |
|:------|:-----|:------------|
| Source types | `n` × transformed `i32` (interleaved 4) | `0` = none, `1` = URI, `2` = object, `3` = opaque (newer) |
| URI count | `u32` little-endian | Number of pooled URI strings |
| URIs | *URI count* × String | Pooled URIs |
| Object count | `u32` little-endian | Number of object referents |
| Object referents | Referent array, length = object count | Pooled object references |
| External object count | `u32` little-endian | Internal-use external references |
| External referents | Referent array, length = external count | Internal use |

- The source-type array has exactly `n` entries. The URI and object pools are
  consumed in source-type order: every entry with type `1` takes the next URI,
  every entry with type `2` takes the next object referent (S1, S10).
- The current API defines source type `3` (`Opaque`) in addition to the three
  values listed by S1 (S16). An opaque value carries no URI and no object and
  therefore consumes no pool entry. A reader SHOULD accept `3` and represent
  it as empty/opaque content. Any other value is unknown: stop decoding this
  property (skip the rest of its `PROP` chunk) and keep the default, because
  the reader cannot know how many pool entries the value would consume. A
  writer MUST NOT emit a source type it cannot represent.
- The external section is for Roblox's internal copy/paste bookkeeping. A
  writer SHOULD write an external count of `0` and no external referents. A
  reader SHOULD skip the external referents; see the open questions for their
  exact encoding.
- The older community document S1 labels the source-type array as
  `Array(Enum)`; current implementations (S2, and this specification) use the
  transformed `i32` encoding. See the open questions.
- Vectors: 7.3.32.

#### 3.33 AssetContentMap (`0x23`)

Values are **not** interleaved; each is written in full, one after another:

| Field | Type | Description |
|:------|:-----|:------------|
| Flags | `u8` | Bit 0: bundle asset id present. Bit 1: inline entries present. |
| Bundle asset id | String | Present if bit 0; decimal digits of an asset id |
| Entry count | `i64` little-endian, untransformed | Present if bit 1; MUST be non-negative |
| Entries | *count* × (key: String, data: String) | Present if bit 1; data is opaque binary |

- An empty map is written as `02` followed by eight zero bytes (flags with
  only bit 1, count 0). The byte `00` (no flags) is also readable as an empty
  map.
- Writers SHOULD set exactly one of bits 0 and 1. Readers MUST accept both
  being set: the bundle id names an external store and the inline entries are
  additional content; the inline entries remain readable.
- Bits 2..7 are reserved; ignore them on read, write zero.
- If a key appears more than once, keep the first entry (S1, S2).
- The entry count is untransformed little-endian `i64`, not a zigzag value.
- Vectors: 7.3.33.

#### 3.34 Legacy and unused type IDs

Two type IDs appear in older community documentation but not in the current
rbx-dom type table:

**`0x0F` Vector2int16.** Two little-endian `i16` components per value, X then
Y, record-major. This is documented by S3 and implemented by S4, but the
current rbx-dom type table (S2) does not include it. A reader MAY support it;
a writer MUST NOT emit it unless explicitly asked to produce a legacy file.
Vector: 7.3.34.

**`0x11` CFrameQuat.** A quaternion representation described by S3 as unused
in practice: a selector byte, then (when the selector is `0`) four raw
little-endian `f32` quaternion components, then a raw little-endian position
triple; the selector otherwise uses the same special-rotation IDs as CFrame.
Because no current writer produces it and the details are unverified, this
project treats it as unsupported: skip the whole `PROP` chunk. It is listed
here so that a reader recognises the ID instead of mis-parsing it.

`0x1D` is listed as Bytecode in S1/S2 and as reserved/SignedString in S3; see
section 3.27 and the open questions. All unlisted IDs are unknown and cause
the property chunk to be skipped.

### 4. Mapping to `rbx-math`

The container stores engine values at 32-bit precision. Luau-facing `f64`
conversion is not part of this layer; load bits into `f32` and convert only
when the scripting boundary requires it.

| `rbx-math` type | Format type(s) | Mapping |
|:----------------|:---------------|:--------|
| `Vector2` | `0x0D` | X, Y rotated-f32 streams |
| `Vector3` | `0x0E` | X, Y, Z rotated-f32 streams |
| `Vector2int16` (if present) | `0x0F` | X, Y raw little-endian `i16`; legacy type, see 3.34 |
| `Vector3int16` | `0x14` | X, Y, Z raw little-endian `i16` |
| `CFrame` | `0x10`, optional `0x1E` | Position `Vector3` (rotated f32) plus a 3×3 row-major rotation matrix (raw LE f32, or a special ID). Decode the ID to the matrix in section 3.15 before constructing the math value. |
| `Color3` | `0x0C` | R, G, B rotated-f32 streams |
| `Color3uint8` (if present) | `0x1A` | three byte streams; compare/convert explicitly, do not treat as `Color3` bits |
| `UDim` | `0x06` | scale `f32` plus offset `i32` |
| `UDim2` | `0x07` | four streams, X/Y scale/offset |
| `Rect` (uses `Vector2`) | `0x18` | Min/Max `Vector2` streams |
| `Ray` (uses `Vector3`) | `0x08` | raw LE origin/direction |

The `CFrame` value in storage is a rotation matrix and a position, not Euler
angles. Do not convert a special ID to Euler angles and back; select the exact
constant matrix. Conversely, a full matrix must be preserved bit-for-bit
through load/save unless the user changes it; do not canonicalise or normalise
it.

### 5. Writer requirements

A writer that claims to emit this format MUST satisfy all of the following.

**Header and framing**

1. Write the 14-byte magic/signature, version `0`, the correct class and
   instance counts, and eight zero reserved bytes.
2. Write each chunk with a 4-byte zero-padded name, little-endian compressed
   and uncompressed lengths, and a zero reserved field.
3. Use `compressed length = 0` for uncompressed payloads. Otherwise compress
   the payload with LZ4 block or ZSTD frame, set `compressed length`, and set
   `uncompressed length` to the original size.
4. Never compress `END`. Do not emit an unknown chunk name.

**Chunk order and counts**

5. Emit `META` (optional), `SSTR` (optional), all `INST` chunks, all `PROP`
   chunks, one `PRNT`, and finally `END`. This project never emits `SIGN`.
   See section 1.4.
6. Keep class IDs unique and assign one `INST` chunk per class; write all
   `INST` chunks before any `PROP` that references them.
7. Write `SSTR` before any `PROP` that uses shared strings.
8. Write exactly one `PRNT` entry per instance, with parent `-1` for roots.
   Prefer Studio's depth-first post-order for the associations (children
   before parents) as it preserves side-effect ordering when Studio loads the
   file (S1).
9. Write exactly one `END` chunk, last, uncompressed, with the nine-byte
   payload `</roblox>`.

**Instances and properties**

10. Assign unique non-negative referents; this project uses `0..N-1` in
    traversal order. Encode all referent arrays as delta + zigzag +
    big-endian + interleaved.
11. Write `Name` as a String `PROP` for every class. If a class has an
    instance with a different property set, fill missing values with that
    property's default; every `PROP` must have exactly *n* values.
12. Write property names using the serialized names from the reflection
    database, not Lua canonical names, and use the type ID the reflection
    database prescribes.
13. Do not write properties or classes that the reflection database cannot
    represent, and never invent a type ID. Omit the property instead.
14. For model files, include `META` with `ExplicitAutoJoints` = `true`/`false`
    when that information is known (S14). Place files commonly omit `META`.
15. Write `SSTR` hashes as sixteen zero bytes (or the MD5 of the value);
    either is accepted. Index the strings from zero in file order.
16. Mark a class as a service (`object format = 1`) only when its instances
    are services, and then write one `01` marker byte per instance.
17. For CFrame values, write selector `00` plus the nine raw little-endian
    matrix floats unless the matrix exactly matches one of the 24 special
    rotations; then a special ID may be used. Always write the position in the
    rotated-f32 streams.
18. For `OptionalCFrame`, write the nested type IDs `0x10` and `0x02`, encode
    absent values as identity-at-origin, and write the presence bytes.
19. For `AssetContentMap`, write an empty map as `02` followed by eight zero
    bytes, set at most one of the two content flags, and write the entry count
    as untransformed little-endian `i64`.
20. For `Content`, write source types using the transformed `i32` encoding,
    pool URIs and object referents in source-type order, and write an external
    count of zero.
21. Do not execute, generate or sign bytecode. Do not write `SIGN`.
22. Do not write `UniqueId` in model (non-place) files if the target is a
    strict Studio-compatible model; see the open questions. If written, use
    the 16-byte record layout.

**Robustness of the produced file**

23. The file MUST be self-consistent: header counts match the chunks, every
    `PROP` class ID exists, every referent exists, every `PRNT` reference
    exists, and every `SSTR` index is in range.
24. Prefer LZ4 block compression by default, matching Studio's common output
    (S2). ZSTD is equally valid and detected by its magic number.

### 6. Reader requirements

A reader MUST validate the container before trusting its contents.

**Header and chunk loop**

1. Require at least 32 bytes and the exact 14-byte magic/signature. Reject a
   wrong prefix, a wrong version, or a truncated header.
2. Read the version as little-endian `u16`; accept only `0`.
3. Read the class and instance counts but do not use them as an allocation
   bound without a configurable maximum.
4. Loop reading 16-byte chunk headers until `END`. Reject a compressed chunk
   whose length is smaller than 4, and reject decompression that does not
   produce exactly the uncompressed length.
5. Enforce a maximum uncompressed chunk size and a maximum number of chunks.
   The length fields are attacker-controlled.
6. Skip unknown chunk names using the framing. Do not decompress a chunk you
   are not going to use, and do not fail on an unknown name.
7. Treat end-of-file before `END` as truncation. Ignore (or warn about) bytes
   after `END`.

**Chunk payloads**

8. `META`: read key/value strings; ignore unknown keys; tolerate duplicate
   keys (keep one value).
9. `SSTR`: require version `0`, read the hash and value of each entry, and
   ignore the hash for validation. Store values in order.
10. `INST`: require unique class IDs and unique non-negative referents. Read
    the service markers when object format is `1`. Reject an `INST` referent
    of `-1`.
11. `PROP`:
    - If the chunk ends before the type ID, ignore the whole chunk.
    - If the type ID is unknown, ignore the rest of the chunk. This is the
      forward-compatibility path for new property types.
    - If the property name is unknown to reflection, skip the chunk.
    - If the type is known, enforce the exact value count *n* and the exact
      byte length. A chunk with trailing or missing bytes is malformed.
    - Never interpret a `PROP` chunk for a class ID that has not been defined
      by an earlier `INST`, unless a pre-pass has collected the class table.
12. `PRNT`: require version `0`; reject unknown child or parent referents and
    duplicate children. Treat a child absent from `PRNT` as a root and warn.
13. `END`: stop. Optionally verify the payload is `</roblox>`; do not require
    it.
14. `SIGN`: skip. Do not use it to decide whether bytecode is safe to run;
    this project never executes bytecode from a file.

**Value-level safety**

15. Reject or ignore a CFrame with an unknown nonzero selector. Never treat it
    as identity or as a full matrix.
16. Validate the nested type IDs in `Optional`/`OptionalCFrame`; a mismatch
    makes the property malformed.
17. Mask the reserved high bits of `Faces` and `Axes`; do not reject a value
    with junk there.
18. Accept `PhysicalProperties` flag `02` (no custom block); default the
    acoustic absorption to `1.0` when its bit is clear.
19. Accept `AssetContentMap` flags `00`, `01`, `02` and `03`; reject a negative
    entry count. Ignore reserved flag bits.
20. Accept source types `0`, `1`, `2`; treat `3` (`Opaque`, S16) as
    empty/opaque content that consumes no pool entry. For any other value,
    stop decoding the property, skip the rest of its `PROP` chunk and keep the
    default rather than guessing its pool consumption. Skip the
    external-reference tail (see the open questions).
21. Enforce `SharedString` index bounds.
22. Preserve raw String bytes; only lossy-decode where a Rust `String` is
    required (names, class names, property names, metadata). Do not corrupt
    binary property data by forcing UTF-8.
23. Do not reject a file because an `SSTR` hash is zero, missing or wrong.
24. Do not reject a file because `META` contains unknown keys.
25. Enforce referent-array accumulation with wrapping arithmetic; do not panic
    on `i32::MIN` deltas.
26. Treat `f32` values as bit patterns while loading. Preserve NaNs and signed
    zeros; do not normalise them.

**Unknown chunks and property types**

- Unknown chunk name: skip by framing, continue. This is not an error.
- Unknown property type ID: ignore the remainder of that `PROP` chunk; the
  instance keeps the property's default. This is not an error.
- Known type ID but unsupported by this build (for example the legacy
  `Vector2int16` or `CFrameQuat`): same as unknown type — skip the chunk.
- Unknown class name: create an instance with that class name and no
  reflection properties, or report a recoverable warning; do not discard the
  rest of the file.
- Unknown property name: skip that property only; other properties of the
  class still load.

### 7. Test vectors

All vectors below were generated from the definitions in this document with a
small independent encoder, not copied from a Studio-saved file. Line breaks
inside a hex block are cosmetic: the bytes in one block are contiguous. Where
a vector is split into several blocks, each block is labeled. "Values" means
the bytes after the `PROP` header's type ID byte, unless stated otherwise.
Decode floats by bit pattern.

#### 7.1 Container vectors

**7.1.1 Header for a one-class, one-instance file.**

```hex
3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00
01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00
```

Decodes to: magic `<roblox!`, signature `89 FF 0D 0A 1A 0A`, version `0`,
class count `1`, instance count `1`, reserved zeros. Total 32 bytes.

**7.1.2 `META` payload and framed chunk for one entry.**

Payload (34 bytes):

```hex
01 00 00 00
12 00 00 00 45 78 70 6C 69 63 69 74 41 75 74 6F 4A 6F 69 6E 74 73
04 00 00 00 74 72 75 65
```

Decodes to: one entry, key `ExplicitAutoJoints`, value `true`.

Framed chunk (50 bytes; uncompressed length `0x22` = 34):

```hex
4D 45 54 41 00 00 00 00 22 00 00 00 00 00 00 00
01 00 00 00
12 00 00 00 45 78 70 6C 69 63 69 74 41 75 74 6F 4A 6F 69 6E 74 73
04 00 00 00 74 72 75 65
```

**7.1.3 `SSTR` payload with one entry.**

```hex
00 00 00 00 01 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
06 00 00 00 73 68 61 72 65 64
```

Decodes to: version `0`, one entry with an all-zero hash and value `shared`.

**7.1.4 `INST` payload for one `Folder` (referent 0).**

```hex
00 00 00 00
06 00 00 00 46 6F 6C 64 65 72
00
01 00 00 00
00 00 00 00
```

Decodes to: class ID `0`, class name `Folder`, object format `0`, one
instance, referent `0`.

**7.1.5 `INST` payload for two `Folder` instances (referents 0, 1).**

```hex
00 00 00 00
06 00 00 00 46 6F 6C 64 65 72
00
02 00 00 00
00 00 00 00 00 00 00 02
```

The referent array decodes as `[0, 1]` (deltas `0, 1`; zigzag `0, 2`;
interleaved big-endian).

**7.1.6 `PROP` payload for `Name` = `A` (one instance).**

```hex
00 00 00 00
04 00 00 00 4E 61 6D 65
01
01 00 00 00 41
```

Decodes to: class ID `0`, property `Name`, type `0x01` (String), one value
`A`.

**7.1.7 `PRNT` payload for one root instance.**

```hex
00
01 00 00 00
00 00 00 00
00 00 00 01
```

Decodes to: version `0`, one association, child referent `0`, parent `-1`
(delta `-1`; zigzag `1`).

**7.1.8 `PRNT` payload with two instances, post-order (child 1 under 0,
then 0 as a root).**

```hex
00
02 00 00 00
00 00 00 00 00 00 02 01
00 00 00 00 00 00 00 01
```

Decodes to: children `[1, 0]`, parents `[0, -1]`. Child array deltas are
`1, -1` (zigzag `2, 1`); parent array deltas are `0, -1` (zigzag `0, 1`).

**7.1.9 `END` chunk (25 bytes).**

```hex
45 4E 44 00 00 00 00 00 09 00 00 00 00 00 00 00
3C 2F 72 6F 62 6C 6F 78 3E
```

**7.1.10 Complete 159-byte file: one `Folder` named `A` at the root.**

Concatenate these five segments in order.

Header (32 bytes):

```hex
3C 72 6F 62 6C 6F 78 21 89 FF 0D 0A 1A 0A 00 00
01 00 00 00 01 00 00 00 00 00 00 00 00 00 00 00
```

`INST` chunk (39 bytes):

```hex
49 4E 53 54 00 00 00 00 17 00 00 00 00 00 00 00
00 00 00 00 06 00 00 00 46 6F 6C 64 65 72 00
01 00 00 00 00 00 00 00
```

`PROP` chunk (34 bytes):

```hex
50 52 4F 50 00 00 00 00 12 00 00 00 00 00 00 00
00 00 00 00 04 00 00 00 4E 61 6D 65 01
01 00 00 00 41
```

`PRNT` chunk (29 bytes):

```hex
50 52 4E 54 00 00 00 00 0D 00 00 00 00 00 00 00
00 01 00 00 00 00 00 00 00 00 00 00 01
```

`END` chunk (25 bytes):

```hex
45 4E 44 00 00 00 00 00 09 00 00 00 00 00 00 00
3C 2F 72 6F 62 6C 6F 78 3E
```

Decodes to one instance: class `Folder`, referent `0`, name `A`, no parent
(root). There is no `META` or `SSTR` chunk, which is legal when unused. The
header's class count is `1`, instance count is `1`, and the `PRNT` count is
`1`.

#### 7.2 Primitive vectors

**7.2.1 Zigzag `i32`, values `[0, -1, 2, -3]`.**

```hex
00 00 00 00 00 00 00 00 00 00 00 00 00 01 04 05
```

Transformed deltas are `[0, 1, 4, 5]`; the four byte columns are all zero
except the last column `00 01 04 05`.

**7.2.2 Zigzag `i64`, values `[0, -1, 2, -3]`.**

```hex
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 01 04 05
```

**7.2.3 Rotated `f32`, values `[0.0, 1.0, -1.0, 0.5, -0.15625]`.**

```hex
00 7F 7F 7E 7C 00 00 00 00 40 00 00 00 00 00 00 00 01 00 01
```

Single-value encodings useful for checking the transform:

| Value | Bits (IEEE) | Stored bytes |
|:------|:------------|:-------------|
| `0.0` | `00000000` | `00 00 00 00` |
| `1.0` | `3F800000` | `7F 00 00 00` |
| `-1.0` | `BF800000` | `7F 00 00 01` |
| `0.5` | `3F000000` | `7E 00 00 00` |
| `-0.15625` | `BE200000` | `7C 40 00 01` |
| `2.0` | `40000000` | `80 00 00 00` |
| `3.0` | `40400000` | `80 80 00 00` |
| `4.0` | `40800000` | `81 00 00 00` |
| `5.0` | `40A00000` | `81 40 00 00` |
| `6.0` | `40C00000` | `81 80 00 00` |

**7.2.4 Interleaving three `u32` values `[01020304, 11121314, 21222324]`.**

```hex
01 11 21 02 12 22 03 13 23 04 14 24
```

**7.2.5 Referent array `[7, 5, -1, 5]`.**

```hex
00 00 00 00 00 00 00 00 00 00 00 00 0E 03 0B 0C
```

Deltas are `[7, -2, -6, 6]`; zigzag `[14, 3, 11, 12]`; the first three byte
columns are zero and the final column is `0E 03 0B 0C`.

**7.2.6 String values `["hi", "A"]`.**

```hex
02 00 00 00 68 69 01 00 00 00 41
```

**7.2.7 Bool values `[true, false, true]`.**

```hex
01 00 01
```

#### 7.3 Type vectors

**7.3.1 String; also Bytecode (`0x01`, `0x1D`).** Same as 7.2.6. A
zero-length String is `00 00 00 00`.

**7.3.2 Bool (`0x02`).** Same as 7.2.7.

**7.3.3 Int32 (`0x03`), `[0, -1, 2, -3]`.** Same as 7.2.1.

**7.3.4 Float32 (`0x04`), `[0.0, 1.0, -1.0, 0.5]`.**

```hex
00 7F 7F 7E 00 00 00 00 00 00 00 00 00 00 01 00
```

**7.3.5 Float64 (`0x05`), `[1.0, -2.5]`.**

```hex
00 00 00 00 00 00 F0 3F 00 00 00 00 00 00 04 C0
```

**7.3.6 UDim (`0x06`), `[{0.5, -1}, {1.0, 2}]`.**

Scale stream `[0.5, 1.0]` then offset stream `[-1, 2]`:

```hex
7E 7F 00 00 00 00 00 00 00 00 00 00 00 00 01 04
```

**7.3.7 UDim2 (`0x07`).**

One value `{0.5, 2.0, -1, 3}` (X.Scale, Y.Scale, X.Offset, Y.Offset):

```hex
7E 00 00 00 80 00 00 00 00 00 00 01 00 00 00 06
```

Two values `{{0.5, -1}, {2.0, 3}}` and `{{1.0, 2}, {4.0, 4}}`:

```hex
7E 7F 00 00 00 00 00 00 80 81 00 00 00 00 00 00
00 00 00 00 00 00 01 04 00 00 00 00 00 00 06 08
```

**7.3.8 Ray (`0x08`), origin `(1, 2, 3)`, direction `(0, 0, -1)`.**

```hex
00 00 80 3F 00 00 00 40 00 00 40 40 00 00 00 00 00 00 00 00 00 00 80 BF
```

**7.3.9 Faces (`0x09`): Right, Front, Top+Back.**

```hex
01 20 06
```

**7.3.10 Axes (`0x0A`): X, X+Z.**

```hex
01 05
```

**7.3.11 BrickColor (`0x0B`), `[1004, 37]`.**

```hex
00 00 00 00 03 00 EC 25
```

**7.3.12 Color3 (`0x0C`), `[(1.0, 0.5, 0.0)]`.**

```hex
7F 00 00 00 7E 00 00 00 00 00 00 00
```

**7.3.13 Vector2 (`0x0D`), `[(1.0, 2.0)]`.**

```hex
7F 00 00 00 80 00 00 00
```

**7.3.14 Vector3 (`0x0E`), `[(1.0, 2.0, 3.0)]`.**

```hex
7F 00 00 00 80 00 00 00 80 80 00 00
```

**7.3.15 CFrame (`0x10`).**

Identity rotation at position `(1, 2, 3)` (special ID `02`):

```hex
02 7F 00 00 00 80 00 00 00 80 80 00 00
```

Special ID `20` (rotation `Ry(90°)`) at position `(4, 5, 6)`:

```hex
20 81 00 00 00 81 40 00 00 81 80 00 00
```

Full matrix: 30° rotation about +Z, position `(1, 2, 3)`. The matrix is

```text
[ 0.8660254  -0.5         0 ]
[ 0.5         0.8660254   0 ]
[ 0           0           1 ]
```

with f32 bits `3F5DB3D7 BF000000 00000000 3F000000 3F5DB3D7 00000000
00000000 00000000 3F800000`. Stored as selector `00`, the nine raw little-
endian floats, then the position streams:

```hex
00 D7 B3 5D 3F 00 00 00 BF 00 00 00 00 00 00 00 3F
D7 B3 5D 3F 00 00 00 00 00 00 00 00 00 00 00 00 00
00 80 3F 7F 00 00 00 80 00 00 00 80 80 00 00
```

Decoding the first 37 bytes yields the matrix and selector; the final 12
bytes yield position `(1, 2, 3)`. Note that only the position is
rotated-float-encoded; the matrix floats are raw little-endian.

**7.3.16 Enum (`0x12`), `[1, 0x0203]`.**

```hex
00 00 00 00 00 02 01 03
```

**7.3.17 Referent (`0x13`), `[7, 5, -1]`.**

```hex
00 00 00 00 00 00 00 00 00 0E 03 0B
```

**7.3.18 Vector3int16 (`0x14`), `[(1, 2, 3), (-1, -2, -3)]`.**

```hex
01 00 02 00 03 00 FF FF FE FF FD FF
```

**7.3.19 NumberSequence (`0x15`), two keypoints
`(0.0, 0.5, 0.0)` and `(1.0, 1.0, 0.25)`.**

```hex
02 00 00 00
00 00 00 00 00 00 00 3F 00 00 00 00
00 00 80 3F 00 00 80 3F 00 00 80 3E
```

**7.3.20 ColorSequence (`0x16`), two keypoints:
`(0.0, white)` and `(1.0, black)`.**

```hex
02 00 00 00
00 00 00 00 00 00 80 3F 00 00 80 3F 00 00 80 3F 00 00 00 00
00 00 80 3F 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```

**7.3.21 NumberRange (`0x17`), `[0.25, 0.75]`.**

```hex
00 00 80 3E 00 00 40 3F
```

**7.3.22 Rect (`0x18`), `[(1, 2), (3, 4)]`.**

```hex
7F 00 00 00 80 00 00 00 80 80 00 00 81 00 00 00
```

**7.3.23 PhysicalProperties (`0x19`).**

Default value (`0x00`):

```hex
00
```

Custom `(0.5, 0.2, 0.3, 1.0, 1.0)` without an acoustic value; flags `01`:

```hex
01 00 00 00 3F CD CC 4C 3E 9A 99 99 3E 00 00 80 3F 00 00 80 3F
```

Custom with acoustic absorption `0.25`; flags `03`:

```hex
03 00 00 00 3F CD CC 4C 3E 9A 99 99 3E 00 00 80 3F 00 00 80 3F 00 00 80 3E
```

No custom block but the acoustic bit set; flags `02`:

```hex
02
```

**7.3.24 Color3uint8 (`0x1A`), `[(255, 128, 0), (1, 2, 3)]`.**

```hex
FF 01 80 02 00 03
```

**7.3.25 Int64 (`0x1B`), `[0, -1, 2**40]`.**

```hex
00 00 00 00 00 00 00 00 02 00 00 00 00 00 00 00
00 00 00 00 00 00 01 00
```

The transformed values are `0`, `1`, and `0x0000020000000000`; the
interleaved columns place the nonzero bytes as shown.

**7.3.26 SharedString (`0x1C`), indices `[0, 3]`.**

```hex
00 00 00 00 00 00 00 03
```

**7.3.27 Bytecode (`0x1D`).** Same as String; see 7.2.6.

**7.3.28 OptionalCFrame (`0x1E`), two values: a present identity CFrame at
`(0, 0, 1)` and an absent value.**

Values section (30 bytes):

```hex
10 02 02
00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00
7F 00 00 00 00 00 00 00
02 01 00
```

Decodes as: nested type `0x10` (CFrame), two rotation selectors (`02` for
both, identity), X stream `[0, 0]`, Y stream `[0, 0]`, Z stream `[1, 0]`,
nested type `0x02` (Bool), presence `[01, 00]`. The second CFrame's wire
value is identity at the origin but it is discarded because its presence byte
is zero.

**7.3.29 UniqueId (`0x1F`), one value `(index 5, time 100, random 42)`.**

```hex
00 00 00 05 00 00 00 64 00 00 00 00 00 00 00 54
```

`Z64(42) = 84 = 0x54`. The random value is non-negative, so the zigzag and
one-bit-rotation interpretations agree here; this vector does not settle the
open question for negative randoms.

**7.3.30 Font (`0x20`), family `font`, weight 700, style 1, empty cached
face id.**

```hex
04 00 00 00 66 6F 6E 74 BC 02 01 00 00 00 00
```

**7.3.31 SecurityCapabilities (`0x21`), bits `5`.**

```hex
00 00 00 00 00 00 00 0A
```

**7.3.32 Content (`0x22`).**

Two values: a URI `rbxassetid://1`, then no content.

```hex
00 00 00 00 00 00 02 00
01 00 00 00
0E 00 00 00 72 62 78 61 73 73 65 74 69 64 3A 2F 2F 31
00 00 00 00
00 00 00 00
```

Source types are `[1, 0]` (transformed to `[2, 0]`); one URI; zero object
referents; zero external referents.

One object reference (referent `3`):

```hex
00 00 00 04 00 00 00 00 01 00 00 00 00 00 00 06 00 00 00 00
```

Source type `[2]` (transformed `4`), zero URIs, one object referent `[3]`
(delta `3`, zigzag `6`), zero external referents.

**7.3.33 AssetContentMap (`0x23`).**

Empty map:

```hex
02 00 00 00 00 00 00 00 00
```

One inline entry `k` -> `v`:

```hex
02 01 00 00 00 00 00 00 00 01 00 00 00 6B 01 00 00 00 76
```

Bundle asset id `123`:

```hex
01 03 00 00 00 31 32 33
```

**7.3.34 Legacy Vector2int16 (`0x0F`), `[(1, 2), (-1, -2)]`.**

```hex
01 00 02 00 FF FF FE FF
```

### 8. Open questions

These are places where the public sources do not fully agree or do not cover
the behaviour. Each records the choice made above so an implementer knows
exactly what this project currently assumes.

1. **Faces bit order.** S1's prose and example imply bit 0 = Front, while the
   `NormalId` documentation (S9) and the independent implementations S2, S4
   and S5 use bit 0 = Right, bit 5 = Front. This specification uses the
   `NormalId` mapping. A file produced by Studio that exercises a
   non-symmetric face set would settle it, but this project has not inspected
   one for this purpose (clean-room constraint).
2. **UniqueId random field on negative values.** S3 specifies zigzag (`Z64`);
   S2 applies a 64-bit one-bit rotation. They agree for non-negative values.
   This specification uses `Z64`. The generator's range and the intended
   treatment of negative randoms are unknown.
3. **UniqueId in model files.** S3 says properties of this type should be
   skipped outside place mode; S2 writes them in model files. This project
   writes them unless told otherwise; the engine-side effect of including
   them in a model is untested.
4. **Content source-type encoding.** S1 calls the field `Array(Enum)`
   (untransformed `u32`); S2 and this specification use transformed `i32`.
   S1 lists only source types `0..2`, while the current API adds `Opaque = 3`
   (S16); its wire presence and whether it consumes a pool slot are unverified.
   The sibling question is the pairing order of the URI and object pools;
   S1 describes them as sequential, while S2's object-pool consumption looks
   reversed. This specification follows S1's sequential description.
5. **Content external references.** S1 lists them as referents; S2 ignores
   their bytes (it reads `count * 4` bytes without decoding). If a file has a
   nonzero external count, the two treatments may disagree. This project
   writes zero and ignores the tail on read.
6. **`SIGN` payload layout.** S5 and S6 describe different internal layouts,
   and neither is authoritative. The chunk is treated as opaque. The only
   thing that matters for load correctness is that it is skipped.
7. **Type IDs `0x0F`, `0x11` and `0x1D`.** `0x0F` (Vector2int16) and `0x11`
   (CFrameQuat) are documented by S3/S4 but absent from the current S2 type
   table, so their use by current Studio output is unconfirmed. `0x1D` is
   Bytecode in S1, reserved/`SignedString` in S3, and absent from the current
   S2 type table. This implementation reads and writes `0x0F` through
   `Variant::Vector2int16`, reads `0x1D` as `BinaryString` and writes it only
   for binary strings, and skips `0x11`; see section 9.2.
8. **SSTR hash validation.** S1 says the hash is unused; S3 says it was MD5
   and is now zero; S6 validates it strictly. This project ignores it. It is
   unclear whether current Studio checks it during upload.
9. **Service markers.** S1 says the marker array contains `1` for each
   instance; other implementations read per-instance flags. This document
   treats any nonzero byte as a service and zero as a regular instance, and
   tells writers to write `1`. Whether Studio accepts `0` for a service-class
   chunk is unverified. This implementation consumes the markers on read but
   cannot represent them in a `Tree`, so it writes object format `0`; see
   section 9.3.
10. **Metadata keys beyond `ExplicitAutoJoints`.** S1 and S14 name only that
    key. Future or internal Studio builds may write other keys; readers
    ignore them, but a complete inventory is unknown.
11. **Missing `PRNT` entries and counts.** S1 says the count should equal the
    instance count; this project is lenient and treats an unlisted instance as
    a root. Whether Studio rejects such a file is unknown.
12. **Nonzero chunk reserved fields.** All sources say zero and S2 rejects
    nonzero. This project ignores the field. If a future format version uses
    it, the version field is the reliable discriminator.

## Summary of invariants

- Container integers and raw float fields are little-endian; transformed
  integer and rotated-f32 streams are big-endian. The two conventions must
  never be confused.
- Every `PROP` has exactly as many values as its class has instances; the
  count is never on the wire.
- Referent arrays are delta + zigzag + big-endian + interleaved, independently
  per array.
- The CFrame matrix is raw little-endian; only the position is rotated-f32.
- Unknown chunks are skipped; unknown property types cause the rest of that
  `PROP` chunk to be skipped; neither aborts the load.
- `END` is uncompressed, last, and its payload is `</roblox>`.

## 9. Implementation clarifications

This section records the choices made by the implementation in
`crates/rbx-formats/src/binary`. Where sections 1–8 leave a latitude or are
silent, these are the behaviours this project tests and maintains. They are
part of the specification, not notes about a particular build.

### 9.1 Referent identity in a `Tree`

- Binary referents are non-negative `i32` values, with `-1` as the null
  referent. The tree's `Ref` type is a nonzero `u64`. The reader maps binary
  referent `n` to `Ref(n + 1)`, and the writer maps `Ref(n + 1)` back to
  binary referent `n`, so a read/write round trip preserves referents exactly.
  `Option<Ref>::None` is the null referent.
- A `Ref` larger than `i32::MAX + 1` cannot be represented as a binary
  referent; writing it returns `BinaryError::UnsupportedReferent`.
- The writer preserves the caller's referent values rather than renumbering
  to `0..N-1`; section 2.7 allows any unique non-negative referent. A tree
  read from another binary file therefore keeps its identity on rewrite.

### 9.2 Value mapping and canonicalization

The container carries some information that a `Variant` cannot distinguish.
Without descriptors the reader picks the least surprising `Variant`; with a
property-type provider (the same `PropertyTypes` interface as the XML reader)
it uses the declared type to select the carrier. The writer selects the type
listed in section 2.8.

| Binary type | Reader produces | Writer accepts |
|:------------|:----------------|:---------------|
| `0x01` String | `String` when the bytes are UTF-8, otherwise `BinaryString`; with a declared type, `ProtectedString`, `ContentId` or `BinaryString` instead | `String`, `ProtectedString`, `ContentId`, and `BinaryString` in a mixed string-family property |
| `0x1C` SharedString | `SharedString`; `NetAssetRef` when the property's declared type is `NetAssetRef` | `SharedString` and `NetAssetRef` |
| `0x1D` Bytecode | `BinaryString` | `BinaryString` |
| `0x0F` Vector2int16 | `Vector2int16` | `Vector2int16` |
| `0x11` CFrameQuat | skipped | not writable |
| `0x23` AssetContentMap | `AssetContentMap`, with the bundle id and entries preserved | `AssetContentMap` |

Consequences:

- The difference between `String`, `ProtectedString` and `ContentId` is not
  present in the container. A plain reader (no descriptor provider) therefore
  yields `String` for text read back after writing any of the three. A
  descriptor-aware reader (`BinaryReader::with_property_types`, the same
  interface the XML reader uses) applies the reflection-declared type and
  produces the matching carrier. The dom bridge's import re-wrap is therefore
  only needed for callers that read without descriptors.
- Valid-UTF-8 binary blobs written with type `0x01` also return as `String`
  when no descriptor is available; the bytes are preserved, but the variant
  kind is not. A declared `BinaryString` property returns `BinaryString` for
  those bytes. Blobs whose bytes are not valid UTF-8 always return as
  `BinaryString` with their exact bytes.
- An invalid-UTF-8 value read from a `0x01` chunk becomes `BinaryString`.
  If every value of that property is a `BinaryString`, a rewrite uses
  `0x1D`; the bytes survive, but the original `0x01`/`0x1D` distinction is
  not recoverable without reflection metadata.
- One class may have a property whose instances hold `String` on some
  instances and `BinaryString` on others. Because both share the `0x01` byte
  layout, the writer chooses `0x01` when any value is a plain string and `0x1D`
  only when every value is a `BinaryString`. The reader's per-value UTF-8 rule
  then makes a mixed text/non-UTF-8 property round-trip exactly; a
  `BinaryString` holding valid UTF-8 canonicalizes to `String`.
- `Tags`, `Attributes`, `Region3` and `Region3int16` have no container
  encoding. Writing a tree containing them returns
  `BinaryError::UnsupportedValue(VariantType)`. A reader never produces them,
  because their wire forms are blobs or runtime-only values.
- `0x0F` is read and written because `Variant` has an exact representation
  for it. A tree that explicitly carries a `Vector2int16` is treated as the
  explicit request section 3.34 requires for a legacy encoding.
- `AssetContentMap` follows section 3.33: flags `00`, `01`, `02` and `03` are
  accepted, a negative entry count is malformed, reserved flag bits are
  ignored, and a repeated key keeps the first entry. It decodes to
  `Variant::AssetContentMap`, whose bundle id, entry keys and opaque payload
  bytes are preserved. An unknown future type is skipped without being
  decoded.
- An `Optional` value whose inner type is not CFrame is skipped; only
  `OptionalCFrame` has a `Variant`. For CFrame, the presence type byte must
  be `0x02`, and a mismatch is a malformed property.
- A `BrickColor` number larger than `u16::MAX` is a malformed property: the
  mapping in section 4 stores the palette number in 16 bits.
- `Font.cached_face_id` is `None` when the cached-face string is empty, and
  the writer emits an empty string for `None`. A `Some("")` value therefore
  reads back as `None`; the two are indistinguishable on the wire.
- `PhysicalProperties` has an `acoustic_absorption` field. Readers set it
  from the optional float when flag bit 1 is set and otherwise to `1.0`;
  flags `01`, `02` and `03` are all accepted. Writers emit flag `0x01`
  followed by the five custom floats for `Some` with the default `1.0`, flag
  `0x03` and a sixth float when the value differs, and `0x00` for `None`.
- `Content` source type `3` (opaque) becomes `Content::None`, as does an
  object entry whose referent is `-1`. Writers emit types `0`, `1` and `2`
  only, pool URIs and object referents in source-type order, and write an
  external count of zero.
- Sequence and range values are validated through the `rbx-math` types.
  A malformed keypoint count, ordering, envelope or range is a typed
  `InvalidProperty` error rather than a partial value. The fifth
  `ColorSequence` float is ignored on read and written as `0.0`.
- `CFrame` rotations are preserved bit-for-bit. The writer always emits
  selector `00` and the nine raw little-endian matrix values; it never
  substitutes a special rotation ID. This loses no information and avoids
  snapping near-identity matrices.

### 9.3 Writer behaviour

- Class IDs are assigned in first-use order during the depth-first post-order
  traversal; one `INST` chunk is written per class name.
- `PRNT` associations follow the same post-order (all descendants before
  their parent, siblings in tree order). A root has parent `-1`.
- Every class is written with object format `0`. The `Tree` has no service
  flag, so service markers read from a file are consumed and not preserved;
  a tree cannot ask the writer to emit format `1`.
- Every class gets a `Name` property of type String. If the tree omits it,
  the writer emits the empty string for every instance. If any instance's
  `Name` is not a string-family value, writing fails with
  `BinaryError::InvalidTree`.
- If instances of one class have different property sets, the missing values
  are filled with the type's zero value. This implementation has no
  reflection database, so these are format zero values (for example `""`,
  `0`, `false`, identity `CFrame`, a constant `NumberSequence`), not the
  class's documented defaults.
- A property with different `Variant` kinds on different instances of the
  same class is rejected unless the kinds share one binary type (`String`,
  `ProtectedString`, `ContentId` and `BinaryString` share the string layout,
  as described in 9.2).
- A property of type `Ref` or a `Content::Object` value must name an item
  present in the tree. The writer rejects a dangling property reference with
  `BinaryError::InvalidTree`; readers still load such files, so a malformed
  file can be inspected even though it cannot be rewritten unchanged.
- Shared strings are deduplicated by bytes in first-use order, and
  `NetAssetRef` values use the same pool and index stream. `SSTR` hashes are
  sixteen zero bytes.
- Properties are written in sorted serialized-name order within each class.
- `META` is written only when the tree's metadata is non-empty.
- Chunk payloads of at least 256 bytes are LZ4-block compressed when the
  result is smaller; otherwise they are stored with compressed length `0`.
  `END` is never compressed.

### 9.4 Reader behaviour and limits

- The header's class and instance counts are advisory and are not used for
  allocation or validation. The reader derives both from the chunks.
- A compressed chunk length of one to three bytes is rejected for every
  chunk name, including unknown names. A chunk this reader decodes whose
  declared compressed or uncompressed size exceeds `MAX_CHUNK_SIZE` is
  rejected before allocation. Unknown chunks and `SIGN` are skipped by their
  framing without being decompressed and are not subject to the output-size
  limit (their payload still has to be present in the file).
- Unknown chunk names are skipped. `SIGN` is skipped. The `END` footer bytes
  are not verified; only the presence of the chunk is required. Bytes after
  `END` are ignored. A second `META`, `SSTR` or `PRNT` is an error; a second
  `END` is not observable because reading stops at the first one.
- Exactly one `PRNT` is required. A second `PRNT` is an error.
- `INST` referents and `PRNT` children must be non-negative; `PRNT` parents
  may also be `-1`. Referents must be unique across `INST` chunks. A child
  listed more than once, an unknown child or parent, an instance that is its
  own parent, and any parent cycle are errors.
- An instance that no `PRNT` association lists is treated as a root and is
  appended after the listed roots.
- `PROP` chunks are decoded in a second pass, so `SSTR` and `INST` chunks may
  appear after them. A `PROP` that names a class with no `INST` chunk is an
  error. A chunk that ends after the property name, or whose type ID is
  unknown or unsupported, is ignored.
- A known property type with malformed bytes is an error, not a silent skip.
  This includes trailing bytes after the expected value count, unknown CFrame
  selectors, bad Optional presence types, out-of-range shared-string indexes,
  invalid sequences/ranges and oversized BrickColor numbers.
- Duplicate metadata keys keep the last value. Duplicate property chunks for
  the same class and name keep the last value.
- The configured limits are: `MAX_CHUNK_SIZE` = 512 MiB,
  `MAX_CHUNKS` = 1,000,000, `MAX_INSTANCES` = 16,777,216. Files exceeding
  them produce `ChunkTooLarge`, `TooManyChunks` or `InvalidInstance`.
- All referent arrays accumulate with wrapping arithmetic; the reader never
  panics on `i32::MIN` deltas.
