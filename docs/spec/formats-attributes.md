# Attribute and tag blobs (`AttributesSerialize`, `Tags`)

Status: draft for implementation.

## 1. Scope

This document specifies the two opaque byte blobs that place and model files
carry as string-valued properties:

- `AttributesSerialize`: the per-instance attribute map;
- `Tags`: the per-instance `CollectionService` tag set.

It covers the blob layouts, the numeric type IDs used inside the attribute
blob, the text rules for tags, writer requirements, reader requirements and
hexadecimal test vectors. It also states the policy used by the `rbx-formats`
bridge when a blob cannot be represented by the live instance tree.

Out of scope:

- the binary and XML containers that carry the blobs (`formats-binary.md`,
  `formats-xml.md`);
- the reflection record that names the properties, their stored types and
  their `NotScriptable`/`Hidden` tags (`reflection.md`);
- the live `rbx-dom` attribute and tag APIs, and the documented value-type
  and name restrictions (`dom-instance.md`);
- the meaning of individual attributes or tags.

## 2. Sources

| Tag | Source | Used for |
|:---:|:-------|:---------|
| S1 | [rbx-dom, "Roblox Attributes Binary Format"](https://github.com/rojo-rbx/rbx-dom/blob/master/docs/attributes.md), MIT | Attribute record order, type IDs and value layouts, the CFrame selector idea |
| S2 | [rbx-dom](https://github.com/rojo-rbx/rbx-dom), MIT; its tag container joins members with NUL bytes | The NUL-delimited tag representation |
| S3 | [Roblox Creator Hub — Attributes](https://create.roblox.com/docs/studio/properties#instance-attributes) | The engine-level set of attribute value types and the number-is-double rule |
| S4 | [Roblox Creator Hub — `CollectionService`](https://create.roblox.com/docs/reference/engine/classes/CollectionService) | Tags are strings and form a set |
| S5 | [rbx-dom XML format](https://github.com/rojo-rbx/rbx-dom/blob/master/docs/xml.md), MIT | `Tags` is written as an opaque `BinaryString` |
| S6 | This repository, `docs/spec/formats-binary.md` §3.1, §3.15, §3.26 | The container's String/SharedString types and the CFrame special-rotation table |

The source projects are cited for facts only. The wording, tables and test
vectors below were written for this project; no prose or code was copied.

## 3. Where the blobs live

Both blobs are serialized properties rather than a separate chunk or element
type. Their names, stored types and flags come from the reflection database:

| Property | Reflection stored type | Tags | Binary type | XML form |
|---|---|---|---|---|
| `AttributesSerialize` | `BinaryString` | Hidden, NotReplicated, NotScriptable | `String` (`0x01`) | `<BinaryString name="AttributesSerialize">` |
| `Tags` | `SharedString` | Hidden, NotScriptable | `String` (`0x01`) or `SharedString` (`0x1C`) | `<BinaryString name="Tags">` |

- The binary container does not interpret either byte sequence; §3.1 of the
  binary specification names both as opaque `String` payloads, and §3.26
  allows `Tags` to use the shared-string pool instead.
- The XML container carries `AttributesSerialize` as its usual Base64
  `BinaryString`, and `Tags` as a Base64 `BinaryString` even though reflection
  declares the engine value to be a shared string. Writers that know the
  property name must not emit a `<SharedString>` key for `Tags`.
- A file may omit either property. An absent property and a present empty blob
  both mean "no attributes" / "no tags". Writers in this project omit the
  property when the live set is empty.
- Both properties are `NotScriptable`. Script-facing writes refuse them; a
  deserializer restores and clears them through `Instance::load_property` and
  `Instance::clear_property_for_load` (see `dom-instance.md` §14). Loader
  writes still check that the property exists and that the value has the
  declared type.
- The blob length is the surrounding property value's length; neither blob
  begins with a length that includes the whole blob.

## 4. Attribute blob layout

All integers and floats are little-endian. Signed integers are two's
complement; floats are IEEE-754 binary32/binary64 as noted.

```
AttributesSerialize
├── Count : u32
└── Record[Count]
    ├── Name  : String       // u32 byte length, then that many bytes
    ├── Type  : u8
    └── Value : layout selected by Type
```

A `String` is a `u32` byte length followed by exactly that many bytes. Names
are expected to be UTF-8; the engine restricts names to
`[A-Za-z0-9._/-]{1,100}` and reserves the `RBX` prefix at the API boundary,
but the blob itself carries a raw byte string.

There is no version field. A reader must recognise the type byte before it
can consume a value, so a new value type cannot be skipped without knowing its
length. An unknown type therefore ends decoding of the whole blob; it is not
safe to continue with the next record.

Record order is not significant to a map reader. Writers should sort records
by name so equivalent instances produce identical bytes.

## 5. Attribute type IDs

These IDs are private to the attribute blob. They are not the property type
IDs of `formats-binary.md`; for example, `String` is `0x02` here but `0x01`
there.

| ID | Type | Value layout | Live representation |
|:--:|:-----|:-------------|:--------------------|
| `0x02` | String | `String` (length-prefixed bytes) | `Variant::String`; non-UTF-8 bytes have no live attribute form |
| `0x03` | Bool | `u8`; `0x00` is false, any nonzero byte is true | `Variant::Bool` |
| `0x04` | Int32 | `i32` | `Variant::Float64` after an exact widening |
| `0x05` | Float32 | `f32` | `Variant::Float64` after an exact widening |
| `0x06` | Float64 | `f64` | `Variant::Float64` |
| `0x09` | UDim | `f32` scale, `i32` offset | `Variant::UDim` |
| `0x0A` | UDim2 | `f32` X scale, `i32` X offset, `f32` Y scale, `i32` Y offset | `Variant::UDim2` |
| `0x0E` | BrickColor | `u32` palette number | `Variant::BrickColor`; numbers above 65535 are rejected |
| `0x0F` | Color3 | three `f32` channels, R, G, B | `Variant::Color3`, unclamped |
| `0x10` | Vector2 | two `f32`, X, Y | `Variant::Vector2` |
| `0x11` | Vector3 | three `f32`, X, Y, Z | `Variant::Vector3` |
| `0x14` | CFrame | position `Vector3`, `u8` selector, then a matrix only when the selector is zero | `Variant::CFrame` |
| `0x15` | EnumItem | `String` enumeration name, `u32` item value | no live attribute type; unsupported |
| `0x17` | NumberSequence | `u32` keypoint count, then that many `(f32` envelope, `f32` time, `f32` value)` records | `Variant::NumberSequence` |
| `0x19` | ColorSequence | `u32` keypoint count, then that many `(f32` envelope, `f32` time, `Color3` value)` records | `Variant::ColorSequence`; the envelope is ignored |
| `0x1B` | NumberRange | `f32` minimum, `f32` maximum | `Variant::NumberRange` |
| `0x1C` | Rect | `Vector2` minimum, `Vector2` maximum | `Variant::Rect` |
| `0x21` | Font | `u16` weight, `u8` style, `String` family, `String` cached face id | `Variant::Font` |

Notes:

- IDs `0x01`, `0x07`, `0x08`, `0x0B`–`0x0D`, `0x12`, `0x13`, `0x16`,
  `0x18`, `0x1A`, `0x1D`–`0x20`, and every value above `0x21` have no
  meaning in this document. They are unknown types.
- The public write-up lists `String` as a byte string. The live attribute API
  only has UTF-8 strings, so a non-UTF-8 string value cannot be converted
  losslessly and the whole blob is preserved or rejected instead.
- The live attribute API documents numbers as double-precision Luau numbers.
  `Int32` and `Float32` are accepted by the engine; converting them to `f64`
  is exact for both.
- `EnumItem` exists in the blob layout but the documented attribute API does
  not expose enum items. A blob containing one cannot be represented in the
  live map.
- `BrickColor` uses the palette number, not packed RGB. The live
  `BrickColor` stores a `u16`, so a larger blob value is rejected rather than
  truncated.
- `NumberSequence` and `ColorSequence` keep their wire order. The live math
  types validate the documented endpoint and ordering rules; a blob that
  violates them cannot be loaded into the live value.
- `ColorSequence`'s per-keypoint envelope is always zero in practice. Readers
  must consume the four bytes and discard the value.
- `Rect` corners may arrive in either order on the wire; the live `Rect`
  constructor normalises them to component-wise minimum and maximum.
- `Font.CachedFaceId` is always present in the blob but may be an empty
  string. The live `Font` uses `None` for an empty cached face id. The style
  byte is `0` for normal and `1` for italic; other values are unknown.

### 5.1 CFrame selector and matrix

The CFrame record is:

| Field | Type | Contents |
|:------|:-----|:---------|
| Position | `Vector3` | three `f32`, X, Y, Z |
| Selector | `u8` | `0` = full matrix follows; otherwise one of the 24 axis-aligned rotation IDs |
| Matrix | nine `f32`, present only when selector is `0` | row-major `R00`, `R01`, `R02`, `R10`, `R11`, `R12`, `R20`, `R21`, `R22` |

The selector values and matrices are the same 24 special rotations used by
the binary property encoding; `formats-binary.md` §3.15 contains the table.
Selectors not in that table are invalid, not identity. A writer emits a
special selector only when every matrix entry is exactly `0.0`, `1.0` or
`-1.0` and matches the table; near-identity matrices must be written as
selector `0` with all nine values.

The matrix is row-major here, just as in the binary property encoding. The
position is a plain record, not an interleaved stream.

## 6. Tag blob layout

`Tags` is a sequence of tag names separated by single NUL bytes (`0x00`).
There is no count and no length prefix.

```
Tags
└── Tag (UTF-8 bytes) ( 0x00 Tag (UTF-8 bytes) )*
```

- An empty blob is the empty tag set.
- Tag names are UTF-8 strings. They are case-sensitive and compared exactly.
- Empty segments are ignored: a leading, trailing or repeated NUL does not
  create an empty tag. Writers in this project join the set with single NULs
  and never write a trailing NUL.
- The live tag set stores each name once; a blob that repeats a name loads
  the name once.
- A tag name containing a NUL cannot be represented by this layout. The live
  tree also rejects embedded NULs.
- Tag order is not semantically meaningful, but preserving wire order is
  deterministic and harmless.

## 7. Writer requirements

1. Omit `AttributesSerialize` when the attribute map is empty; omit `Tags`
   when the tag set is empty. A reader must accept a present empty blob.
2. Write the attribute count first, then all records. Sort records by name so
   equal maps produce equal bytes.
3. Write only attribute values that have a type ID in §5. The live attribute
   map's supported types are exactly the representable subset; an
   unrepresentable value is a writer error, not a reason to drop silently.
4. Write `String` names and values as length-prefixed bytes. The name must be
   valid UTF-8 at the engine boundary; a UTF-8 string value may be written
   directly.
5. Write `Int32`/`Float32` only when their original type matters. Once loaded
   into a live double, write them as `Float64` (`0x06`); the numeric value is
   unchanged.
6. Write a CFrame's position and selector; write the matrix only for selector
   `0`, and only after checking exact special-rotation equality.
7. Write tag names joined by single NULs, with no trailing separator.
8. Never write a type or value the target engine version cannot read; for
   this project, the table in §5 is the complete writer set.

## 8. Reader requirements

1. Reject a blob shorter than its declared fields. The count is untrusted:
   each record needs at least six bytes (a zero-length name, a type byte and
   one value byte), so a count larger than `remaining / 6` is malformed.
2. Read every name with its `u32` length; reject invalid UTF-8. Reject a name
   length or value length that overruns the blob.
3. Reject a duplicate attribute name. The engine does not write duplicates;
   silently keeping one of two values is ambiguous.
4. Reject bytes left over after the declared record count.
5. Reject an unknown type ID. Because a type's length is not self-describing
   for unknown types, continuing would misalign every later record.
6. Validate the live value before accepting a record:
   - `BrickColor` numbers above 65535, unknown CFrame selectors, negative or
     NaN sequence envelopes, inverted or NaN `NumberRange` endpoints,
     out-of-gamut `ColorSequence` colours, and unsupported sequence counts
     are invalid.
   - `Color3` values are preserved, including out-of-gamut and HDR channels.
   - `Int32` and `Float32` widen exactly to `Float64`.
7. Read tags as NUL-separated UTF-8. Ignore empty segments. Reject invalid
   UTF-8.
8. A reader that cannot represent the blob in its live model has two safe
   policies: preserve the original bytes as the opaque property, or report a
   diagnostic and leave the live map empty. It must not partially decode a
   blob into a half-filled map.
9. Do not use the blob as a versioned container. There is no version field;
   a future layout change is a new property type or a separate format.

## 9. Policy in `rbx-formats`

The conversion module (`crates/rbx-formats/src/dom`) decodes both blobs while
importing a `Tree` and encodes them while exporting:

- Input may already be semantic (`Variant::Attributes`, `Variant::Tags`) or a
  raw `BinaryString`, `SharedString` or `String`.
- Decoding is strict. If any record cannot be decoded or stored, the live
  attribute map or tag set is left empty and the blob is kept as a raw
  property through `Instance::load_property`. Loader writes accept the
  `NotScriptable` carrier. When the instance tree validates property types and
  the incoming carrier differs from the reflected stored type (the XML reader
  supplies a `BinaryString` for `Tags`, while reflection declares
  `SharedString`), import rewraps the same bytes in the declared carrier. The
  decision is reported as a malformed-blob note.
- Import replaces the live set: entries not named by the blob are removed.
  This matters when the destination is an existing service instance. A
  successful decode also clears the stored blob with
  `Instance::clear_property_for_load`, so only a malformed or host-written raw
  value can reach export.
- Export writes non-empty attributes under `AttributesSerialize` as
  `BinaryString` and non-empty tags under `Tags` as `SharedString`, matching
  the reflection-declared stored types. A stored non-empty raw property wins
  over the live map. A stored blob that carries no entries is not serialized
  data; export ignores it, so the empty blobs materialised at creation cannot
  shadow the live set.
- Rotation selectors use the shared 24-entry table in
  `crates/rbx-formats/src/dom/rotations.rs`.
- Attribute `Int32`/`Float32` values become `Float64`; `EnumItem` values and
  non-UTF-8 strings cannot be represented in the live map.

## 10. Test vectors

All vectors are complete `AttributesSerialize` or `Tags` payloads. Hex bytes
are uppercase and space-separated; line breaks are cosmetic.

**V1 — empty attribute map.**

```hex
00 00 00 00
```

**V2 — one Bool attribute, `On` = true.**

```hex
01 00 00 00
02 00 00 00 4F 6E
03
01
```

Decodes to `{ "On": Bool(true) }`.

**V3 — one Float64 attribute, `N` = 1.5.**

```hex
01 00 00 00
01 00 00 00 4E
06
00 00 00 00 00 00 F8 3F
```

**V4 — one String attribute, `S` = `hi`.**

```hex
01 00 00 00
01 00 00 00 53
02
02 00 00 00 68 69
```

**V5 — one UDim attribute, `U` = scale `0.5`, offset `-100`.**

```hex
01 00 00 00
01 00 00 00 55
09
00 00 00 3F 9C FF FF FF
```

**V6 — one Vector3 attribute, `V` = `(1, 2, 3)`.**

```hex
01 00 00 00
01 00 00 00 56
11
00 00 80 3F 00 00 00 40 00 00 40 40
```

**V7 — one CFrame attribute, `C` = identity at `(1, 2, 3)`.**

```hex
01 00 00 00
01 00 00 00 43
14
00 00 80 3F 00 00 00 40 00 00 40 40
02
```

The selector `02` is the identity rotation, so no matrix follows.

**V8 — one BrickColor attribute, `B` = 194.**

```hex
01 00 00 00
01 00 00 00 42
0E
C2 00 00 00
```

**V9 — two attributes, `A` = false and `B` = -2.5.**

```hex
02 00 00 00
01 00 00 00 41
03
00
01 00 00 00 42
06
00 00 00 00 00 00 04 C0
```

**V10 — one NumberSequence attribute, `N`, two keypoints:**
`(envelope 0, time 0, value 0)` and
`(envelope 0.25, time 1, value 2)`.

```hex
01 00 00 00
01 00 00 00 4E
17
02 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00
00 00 80 3E 00 00 80 3F 00 00 00 40
```

**V11 — tags `A` and `B`.**

```hex
41 00 42
```

**V12 — tags after ignoring empty segments.**
`41 00 00 42 00` decodes to the same set as V11: a repeated NUL and a
trailing NUL do not create empty tags.

**V13 — empty tag set.**

```hex
```

A zero-length blob (the property present with zero bytes) is the empty set.

**V14 — malformed vectors.**

| Bytes | Outcome |
|---|---|
| `01 00 00 00` | truncated: count is one but no record follows |
| `01 00 00 00 01 00 00 00 41 02 05 00 00 00 68` | truncated String value: length says five bytes, one remains |
| `01 00 00 00 01 00 00 00 41 01 00` | unknown type `0x01` |
| `01 00 00 00 01 00 00 00 41 03 00 00` | trailing byte after one Bool record |
| `02 00 00 00 02 00 00 00 4F 6E 03 01 02 00 00 00 4F 6E 03 01` | duplicate name `On` |
| `41 FF` as a tag blob | invalid UTF-8 in a tag |

## 11. Open questions

1. **Duplicate attribute names.** The engine does not produce them. This
   project rejects the blob; keeping the first or last record would also be
   defensible.
2. **Trailing bytes.** This project rejects extra bytes. The engine's own
   tolerance is not publicly documented.
3. **Non-UTF-8 strings.** The layout is byte-oriented, but the live
   `rbx-dom` attribute map only stores UTF-8 `String` values. It is unknown
   whether Studio saves non-UTF-8 String attributes; this project preserves
   the blob or reports it rather than replacing bytes.
4. **`EnumItem` attributes.** The blob has a type ID, but the public attribute
   API does not list enum items. A future live representation would define
   whether the enum name is validated against the database.
5. **Attribute type IDs not listed here.** The public write-up and current
   implementations vary in which IDs they accept. This document treats every
   unlisted ID as unsupported and stops decoding.
6. **Empty tags.** The layout cannot distinguish "no tags" from a single
   empty tag; empty segments are ignored. Studio's treatment of an explicitly
   empty tag name is not publicly specified.
7. **Duplicate tags.** The live set removes duplicates. Whether wire order is
   ever significant to Studio is unknown; this project preserves it on read
   but writes a set.
8. **`Tags` storage type.** Reflection declares `SharedString`; the XML
   format writes the same bytes under a `BinaryString` element. Our writer
   accepts the `SharedString` value and emits the XML `BinaryString` form.
   Whether current Studio accepts a `<SharedString>` key for `Tags` is
   unverified.
9. **Empty property versus absent property.** This project omits both blobs
   when the live set is empty and reads either form as empty. Studio's
   canonical output for an empty set is not publicly confirmed.
10. **`Rect` normalisation.** The blob can carry inverted corners; the live
    `Rect` constructor normalises them, so the original corner order does not
    survive a load. Whether the engine preserves the wire order is unknown.
11. **Sequence validation.** The live math types enforce endpoint and
    ordering rules; a file with malformed keypoints is preserved as raw bytes
    instead of being repaired. The engine's repair policy is unknown.
12. **CFrame special-rotation table.** The 24 selectors are shared with the
    binary property format. Whether attribute blobs ever contain selectors
    outside that set is unverified; they are rejected here.
13. **Raw carrier normalisation.** A malformed `Tags` blob read from XML
    arrives as `BinaryString` while reflection declares `SharedString`. The
    bridge rewraps the same bytes in the declared carrier when the tree
    validates writes. Whether a future loader should expose the original
    carrier form is an API question, not a wire-format one.
