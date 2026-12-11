# XML place and model format (`.rbxlx`, `.rbxmx`)

## Scope

This spec defines version 4 of the XML container that Roblox Studio writes for
places (`.rbxlx`) and models (`.rbxmx`): the document skeleton, how instances
and their properties are encoded, and how a reader should resolve references,
shared strings and unknown data.

It covers:

- the root element, version and document tree;
- `Item` / `Properties` structure, referents and the implicit root;
- the XML encoding of every property type that appears in public format
  documentation and public reflection metadata;
- the `SharedStrings` repository;
- reader behaviour for unknown types, unknown properties and malformed input;
- writer requirements that keep our output readable by Studio;
- test vectors and open questions.

Out of scope:

- the binary `.rbxl` / `.rbxm` formats (see the binary-format spec);
- class/property metadata and defaults (owned by `rbx-reflection`);
- engine-level validation of property values (for example whether a
  `PhysicalProperties` value is inside the ranges accepted by its constructor);
- Roblox Studio settings files that happen to use the same XML container.

The XML container is identical for places and models. The extension and the
caller's intent decide whether the top-level instances are place services or
model contents. `Meta name="ExplicitAutoJoints"` is written for models in
practice; it is metadata, not a format discriminator. [S2][S3]

## Sources

- [S1] Roblox Creator Hub, "Place files",
  <https://create.roblox.com/docs/projects/place-files> — `.rbxlx` is the
  XML-based place format; places are limited to 100 MB.
- [S2] rbx-dom, "Roblox XML Model Format, Version 4",
  <https://github.com/rojo-rbx/rbx-dom/blob/master/docs/xml.md> — community
  format reference for the document tree and every property encoding.
- [S3] RobloxAPI/spec, "Roblox XML file format",
  <https://github.com/RobloxAPI/spec/blob/master/formats/rbxlx.md> — community
  format reference, including text-container semantics and attribute rules.
- [S4] Dekkonot, "XML Schema for Roblox's XML files",
  <https://gist.github.com/Dekkonot/690231f6974f5867c4ce0287adfb6616> —
  community reconstruction of `roblox.xsd`; element names, child elements and
  numeric ranges.
- [S5] Roblox Creator Hub, "Content" datatype,
  <https://create.roblox.com/docs/reference/engine/datatypes/Content> — a
  content value is one of none, a URI, or an object reference.
- [S6] Roblox Creator Hub, "ContentSourceType",
  <https://create.roblox.com/docs/reference/engine/enums/ContentSourceType> —
  `None`, `Uri`, `Object` and `Opaque` source kinds.
- [S7] W3C, "Extensible Markup Language (XML) 1.0 (Fifth Edition)",
  <https://www.w3.org/TR/xml/> — well-formedness, entities, CDATA,
  end-of-line normalisation, the XML character range.
- [S8] W3C, "XML Schema Part 2: Datatypes Second Edition",
  <https://www.w3.org/TR/xmlschema-2/> — lexical forms for `float` and
  `double`, including `INF`, `-INF` and `NaN`.
- [S9] IETF RFC 2045, section 6.8,
  <https://www.rfc-editor.org/rfc/rfc2045#section-6.8> — Base64 transfer
  encoding.
- [S10] Roblox Creator Hub, "CFrame",
  <https://create.roblox.com/docs/reference/engine/datatypes/CFrame> — the
  rotation matrix layout; columns are RightVector, UpVector and `-LookVector`.
- [S11] Roblox Creator Hub, "Font",
  <https://create.roblox.com/docs/reference/engine/datatypes/Font> — font
  family, weight and style.
- [S12] Roblox Creator Hub, "PhysicalProperties",
  <https://create.roblox.com/docs/reference/engine/datatypes/PhysicalProperties>
  — density, friction, elasticity and their weights.
- [S13] Roblox Creator Hub datatype pages for `Color3`, `ColorSequence`,
  `NumberSequence` and `BrickColor`:
  <https://create.roblox.com/docs/reference/engine/datatypes/Color3>,
  <https://create.roblox.com/docs/reference/engine/datatypes/ColorSequence>,
  <https://create.roblox.com/docs/reference/engine/datatypes/NumberSequence>,
  <https://create.roblox.com/docs/reference/engine/datatypes/BrickColor>.
- [S14] Roblox-Client-Tracker, public API dump,
  <https://github.com/MaximumADHD/Roblox-Client-Tracker/blob/roblox/API-Dump.json>
  — the reflection-visible property types `Content`, `ContentId`,
  `SecurityCapabilities`, `BrickColor`, `NumberSequence`, and the enum item
  values used in the vectors.
- [S15] Roblox Developer Forum, "RBXLX should support self-closing tags",
  <https://devforum.roblox.com/t/rbxlx-should-support-self-closing-tags/114404>
  — a 2018 report that Studio rejected `<tag />` in files; current status is
  unknown.
- [S16] rbx-dom, "Roblox Binary Model Format, Version 0",
  <https://github.com/rojo-rbx/rbx-dom/blob/master/docs/binary.md> — the
  cross-format note about `UniqueId`'s random component.

These are public format write-ups and public metadata. No decompiled or
disassembled Roblox code was used to produce this spec.

## Conformance language

The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are used as defined by
RFC 2119. "Fatal" means that the reader MUST reject the whole document; a
"diagnostic" is a non-fatal report that names the offending element and its
position (byte offset or line/column).

The specification distinguishes the **wire form** from the **engine value**.
The reader is responsible for the wire form: lexical shape, integer widths,
base64 and structural child elements. It is not responsible for whether the
engine would accept the value. For example, a `CFrame` whose rotation matrix is
not orthonormal is wire-valid and MUST be preserved, and a `token` number that
no current enum item uses MUST be preserved rather than clamped.

## Document structure

A file is one XML document whose root element is `roblox`:

```
roblox
├── Meta*                 (metadata key/value pairs)
├── External*             (legacy, ignored)
├── Item*                 (instances)
│   ├── Properties        (exactly one; may be empty)
│   │   └── type element*
│   └── Item*             (children)
└── SharedStrings?        (shared bytes repository)
    └── SharedString*     (definitions)
```

The tree above is the shape Studio writes. Readers MUST NOT depend on the order
of sibling elements: an `Item` may have its child `Item` elements before its
`Properties` element, `SharedStrings` may appear before the `Item` elements,
and properties may be in any order. Writers SHOULD follow Studio's order.

Unknown elements at any known container level MUST be skipped with a
diagnostic, so that a file written by a newer Studio can still be loaded. The
exceptions are listed under "Malformed input".

### Root element

The root element MUST be named `roblox`. It MUST carry a `version` attribute
whose value is exactly `4`; a missing or different version is fatal. There is
no public documentation of the older versions, so they are not accepted. [S2]
[S3][S4]

Studio also writes these attributes. They are optional for readers, and their
values are not used:

| Attribute | Studio value |
|---|---|
| `xmlns:xmime` | `http://www.w3.org/2005/05/xmlmime` |
| `xmlns:xsi` | `http://www.w3.org/2001/XMLSchema-instance` |
| `xsi:noNamespaceSchemaLocation` | `http://www.roblox.com/roblox.xsd` |

The referenced schema is not fetched and not enforced. Namespace declarations
and namespace prefixes are ignored when matching element names: match on the
local name. Unknown attributes on any element are ignored.

A writer SHOULD start the file with the bytes `<roblox` (no XML declaration),
as Studio does. A reader MUST accept an optional UTF-8 BOM and an optional XML
declaration, because both are legal XML. [S3][S7]

A reader MUST reject non-UTF-8 input with a clear error; the format is written
as UTF-8, and UTF-16 support is an open question (Q11). [S7]

### `Meta`

`Meta` carries a key/value pair. It has a required `name` attribute; its text
content is the value. It may appear zero or more times directly under
`roblox`. Duplicate keys are fatal (the schema requires uniqueness).

The only key currently documented is `ExplicitAutoJoints`, whose value is
`true`, written for model files. Readers MUST preserve all metadata pairs, and
MUST NOT treat their presence as a semantic instruction. Places normally have
no `Meta` elements. [S2][S3]

### `External`

`External` is a legacy element that does nothing. Studio writes two of them,
containing `null` and `nil`. Readers MUST ignore the element and its content;
writers MAY reproduce the two elements for cosmetic compatibility. [S2][S3]

### `Item`

An `Item` represents one instance. Two attributes are defined: `class` is
required, and `referent` is required by the schema but is synthesised if
missing (see "Referents").

| Attribute | Meaning |
|---|---|
| `class` | the class name of the instance |
| `referent` | a file-unique identifier for this instance |

An `Item` has exactly one `Properties` child, which may be empty; a missing
`Properties` is tolerated as empty. It also has zero or more child `Item`
elements. Nesting defines parenting: the child's parent is the containing
`Item`. Sibling order is the child order and MUST be preserved.

Top-level `Item` elements are the file's root instances. A place loader
normally attaches them to an implicit `DataModel`; a model loader attaches them
to its model root. The XML file does not contain that container instance, and
the reader MUST NOT require a `DataModel` item to be present. [S2]

A `Parent` property is not serialized; the tree position is authoritative. If
a `Parent` property element is encountered anyway, it MUST be ignored with a
diagnostic (see open question Q6).

### `Properties`

`Properties` has no attributes. Each child is a type element representing one
property. A property element has a required `name` attribute; its tag names the
property type (advisory, see below); its content carries the value.

Property names are unique within one `Properties` element. A duplicate is
fatal. An empty `Properties` element is valid and means "no serialized
properties"; the engine supplies defaults.

A missing `Properties` element is treated as an empty one, with a diagnostic.
A second `Properties` element in the same `Item` is fatal.

### Referents

A referent is an opaque, case-sensitive string. It MUST be unique across the
whole file. Studio generates `RBX` followed by 32 uppercase hexadecimal digits
(a UUID with the dashes removed), but readers MUST NOT require that shape. The
literal string `null` is reserved and MUST NOT be used as an item referent;
`Ref` uses it as the "no value" sentinel. [S2][S3]

A reader that encounters an `Item` without a `referent` SHOULD synthesise one
that cannot collide with file referents, and continue. This is a deliberate
tolerance: the schema requires the attribute, but one public format write-up
calls it optional. [S2][S3] (Q7)

Referents are resolved after the whole document has been read, because a `Ref`
may point forwards. A `Ref` whose target does not exist is fatal by default.
A referent map is the only correct way to resolve references; do not assume
document order.

## Property encoding

### General rules

Every property is one element under `Properties`. Its `name` attribute is the
property name used by the reflection database. The element's tag is a type
hint. In priority order:

1. If reflection knows `(class, property)` and the property is serializable,
   the descriptor's type is authoritative. The element tag is ignored. This
   matches how Roblox reads files. [S2][S3]
2. If the class is known but the property is not, the property is skipped with
   a diagnostic. A descriptor-first reader must not invent properties.
3. If the class is unknown, the reader falls back to the element tag using the
   table below. This keeps newer classes loadable.
4. If neither a descriptor nor a tag is known, the property is skipped with a
   diagnostic.

The content must match the chosen type structurally. A known property whose
content cannot be parsed as its descriptor type is fatal, even if the element
tag suggests another type. Example: a `Part.BrickColor` property is encoded as
`<int name="BrickColor">194</int>`; the descriptor says `BrickColor`, so it is
parsed as a brick colour, not as an `int`.

A reader MUST NOT use the element tag to override a descriptor. Conversely, a
third-party writer SHOULD use the canonical tag so that reflection-less readers
have a chance.

### Canonical tags and fallback mapping

| Engine type | Canonical tag written by us | Fallback decoding when no descriptor exists |
|---|---|---|
| `bool` | `bool` | bool |
| `int` / `Int32` | `int` | Int32 |
| `int64` / `Int64` | `int64` | Int64 |
| `float` / `Float32` | `float` | Float32 |
| `double` / `Float64` | `double` | Float64 |
| `string` | `string` | String |
| `ProtectedString` | `ProtectedString` | ProtectedString |
| `Enum` / token | `token` | token (raw number) |
| `BrickColor` | `int` (Studio-compatible) | tag `BrickColor`; an `int` tag falls back to Int32 unless the descriptor says otherwise |
| `BinaryString` | `BinaryString` | BinaryString |
| `SharedString` | `SharedString` | SharedString |
| `NetAssetRef` | `NetAssetRef` | NetAssetRef |
| `ContentId` | `ContentId` | tag `ContentId`, or `Content` with `url` / `null` / `binary` / `hash` |
| `Content` | `Content` | tag `Content` with `uri` / `Ref` |
| `Ref` / `Instance` | `Ref` | Ref |
| `Vector2` | `Vector2` | Vector2 |
| `Vector3` | `Vector3` | Vector3 |
| `Vector2int16` | `Vector2int16` | Vector2int16 |
| `Vector3int16` | `Vector3int16` | Vector3int16 |
| `CFrame` | `CoordinateFrame` | CoordinateFrame |
| `Color3` | `Color3` | Color3 |
| `Color3uint8` | `Color3uint8` | Color3uint8 |
| `NumberRange` | `NumberRange` | NumberRange |
| `NumberSequence` | `NumberSequence` | NumberSequence |
| `ColorSequence` | `ColorSequence` | ColorSequence |
| `UDim` | `UDim` | UDim |
| `UDim2` | `UDim2` | UDim2 |
| `Rect` | `Rect2D` | Rect2D |
| `Ray` | `Ray` | Ray |
| `Axes` | `Axes` | Axes |
| `Faces` | `Faces` | Faces |
| `Font` | `Font` | Font |
| `PhysicalProperties` | `PhysicalProperties` | PhysicalProperties |
| `UniqueId` | `UniqueId` | UniqueId |
| `SecurityCapabilities` | `SecurityCapabilities` | SecurityCapabilities |
| `Optional<CFrame>` | `OptionalCoordinateFrame` | OptionalCoordinateFrame |
| `AssetContentMap` | `AssetContentMap` | AssetContentMap |

Tags are case-sensitive. `CoordinateFrame` is not `CFrame`, `Rect2D` is not
`Rect`, and `Color3uint8` has a lowercase `u`. The engine type names above are
the ones used by reflection; the XML tag names are the wire names. [S2][S3][S4]

Public reflection metadata also contains property data types that are not part
of the XML wire format, such as `DateTime`, `TweenInfo`, `Region3int16`,
`Path2DControlPoint`, `QDir`, `QFont` and `User`. They are runtime-only,
read-only or Studio-settings values; no public format source documents an XML
encoding for them, and they do not appear in saved place/model files. A reader
that meets such a tag treats it as unknown and skips it. If a future engine
version starts serialising one of them, that is a format extension and should
be added here after observation. [S14]

The reverse mapping — engine type `CFrame` to tag `CoordinateFrame`, `Rect` to
`Rect2D`, `Enum` to `token` — is required for compatibility. Roblox itself does
not depend on the tag, but older tools do. [S2][S3]

### Text and whitespace

XML parsers normalise line endings: CRLF and lone CR become LF before the
application sees character data. A writer that needs to preserve a CR MUST
write `&#xD;`; character references are not expanded inside CDATA, so a value
containing a CR cannot be written as CDATA without losing it.

The table below states how character data is interpreted. "Preserve" means the
characters between the start and end tags are the value, with XML entity and
CDATA processing applied but no trimming. "Trim" means XML whitespace (space,
tab, CR, LF) is removed from both ends before parsing.

| Context | Leading/trailing whitespace | Interior whitespace |
|---|---|---|
| `string` | preserve | preserve |
| `ProtectedString` | preserve | preserve |
| `BinaryString` | ignore | ignore (Base64 decoder) |
| numeric, bool, token, ref, key, URI | trim | not allowed / part of grammar |
| sequence lists (`NumberSequence`, `ColorSequence`, `NumberRange`) | trim | split tokens on runs of XML whitespace |
| element-only containers | ignore if whitespace-only | non-whitespace text is fatal |

This is stricter about preserving `string` than one public write-up, which
describes text content as trimmed. Preserving is the only way to round-trip a
name with leading or trailing spaces; see open question Q1. Encoders MUST NOT
pretty-print a text element by inserting newlines or indentation around its
value, because that changes the value.

`ProtectedString` is the raw-text type. It is used for script source. Its
content is preserved exactly; CDATA is the recommended encoding, but escaped
text is equally valid. [S2][S3]

### Escaping and CDATA

Readers rely on the XML parser:

- `&amp;`, `&lt;`, `&gt;`, `&apos;`, `&quot;` and numeric character references
  are decoded wherever they appear in character data or attribute values.
- CDATA sections contribute their contents literally.
- Comments and processing instructions are ignored.
- A DTD is not allowed. External entities MUST NOT be resolved and no network
  access may be performed. See "Security and limits".

Writers MUST escape `&` and `<` in text, and `"` in attribute values; escaping
`>` as `&gt;` is recommended so that `]]>` cannot appear accidentally.
For `ProtectedString`, writing CDATA is recommended. A literal `]]>` inside the
value must be split, for example as `]]]]><![CDATA[>`.

XML 1.0 cannot represent most C0 control characters: U+0000–U+0008, U+000B,
U+000C and U+000E–U+001F are outside the XML character range. Tab, LF and CR
are allowed. A writer that is asked to serialize a `string` or
`ProtectedString` containing another control character MUST fail rather than
silently corrupt the value. (Q10)

### Numbers

Integer text is an optional `-` followed by one or more decimal digits. A `+`
prefix is not accepted. Leading zeroes are accepted. The value must fit the
target width:

| Type | Range |
|---|---|
| `int` | −2 147 483 648 … 2 147 483 647 |
| `int64` | −9 223 372 036 854 775 808 … 9 223 372 036 854 775 807 |
| `token` | signed 32-bit; no enum validation at this layer |
| `BrickColor` | signed 32-bit number |
| `Color3uint8` | unsigned 32-bit packed value |
| `SecurityCapabilities` | unsigned 64-bit bitfield |
| `Vector2int16` components | −32 768 … 32 767 |
| `Vector3int16` components | −32 768 … 32 767 |
| `Axes` bitfield | 0 … 7 |
| `Faces` bitfield | 0 … 63 |

`float` and `double` accept the XML Schema lexical forms: an optional sign,
decimal digits with an optional fraction and an optional exponent, plus the
special values `INF`, `+INF`, `-INF` and `NAN`. The spelling of the special
values is accepted case-insensitively because at least one mature third-party
writer emits `inf` and `NaN`; writers MUST emit the uppercase forms. A numeric
value that overflows the target range becomes infinity; underflow becomes
zero, following IEEE 754 conversion. `-0` is preserved. [S2][S8]

Writers SHOULD use the shortest decimal string that round-trips the value
(7 significant digits are sufficient for `f32`, 17 for `f64`) and MUST NOT
write a leading `+`. [S2][S3]

### Base64

`BinaryString` values, `SharedString` definitions and the `data` fields of an
`AssetContentMap` use standard Base64 (RFC 2045 alphabet `A–Z a–z 0–9 + /`,
`=` padding). Whitespace anywhere in the encoded text is ignored, so a writer
may wrap long values and a reader must accept wrapped values. After whitespace
removal the length must be a multiple of four, padding must be correct, and any
other character is fatal. The empty string decodes to zero bytes. [S9]

The `md5` attribute of a `SharedString` definition is **not** decoded and not
validated as Base64. It is an opaque key.

## Type encodings

### Scalars

| Type | Encoding |
|---|---|
| `string` | Character data, preserved. |
| `ProtectedString` | Raw character data, preserved; CDATA recommended. |
| `bool` | Text `true` or `false`, accepted case-insensitively; writer emits lowercase. |
| `int`, `int64` | Decimal integer, see the range table. |
| `float`, `double` | Decimal or special value, see "Numbers". |
| `token` | Decimal integer: the numeric `Value` of the enum item. The element tag is `token`; writers write the number, never the item name. The reflection layer maps it to an enum item. An unknown number is preserved. [S14] |
| `BrickColor` | Decimal integer: the brick colour's `Number`, not a packed RGB value. Roblox writes this under the `int` tag; the descriptor identifies it as `BrickColor`. [S13] |
| `SecurityCapabilities` | Decimal unsigned 64-bit bitfield. Public sources are thin; see Q4. |

### Binary and shared data

**`BinaryString`** is the Base64 body of the element. It is used for opaque
byte payloads (for example serialized attribute or tag blobs). The XML layer
does not interpret the bytes; their layouts are specified in
`formats-attributes.md`.

**`SharedString`** (property) has as its text the key of a definition in the
file-level `SharedStrings` section. The key is matched literally after trimming
whitespace; the property's value is the decoded bytes of that definition.
See "SharedStrings".

**`NetAssetRef`** is encoded exactly like `SharedString` and uses the same
definitions, but its own element tag and engine type. [S2]

**`UniqueId`** is exactly 32 hexadecimal digits (16 bytes), case-insensitive,
in the order written. The first 8 bytes are the random component, the next 4
the time and the last 4 the index. Across the XML and binary formats the random
component is rotated differently; the XML reader only needs to preserve the
written byte order. [S2][S16]

A writer emits the 32 hex digits in the XML order. A converter between the XML
and binary formats is responsible for the rotation described by the binary
spec.

### References

**`Ref`** (engine type `Instance`) has as its text the referent of the target
`Item`, or the literal `null` for "no value". Empty text is also accepted as
"no value". Resolution is deferred until all items have been read. The value
is an instance reference, not the referent string itself.

**`Content`** is a reference to asset content. It has exactly one child element
and no meaningful text of its own: [S2][S5][S6]

| Child | Meaning |
|---|---|
| `<null></null>` | no value (`ContentSourceType.None`) |
| `<uri>…</uri>` | a URI string (`ContentSourceType.Uri`) |
| `<Ref>…</Ref>` | the referent of an `Item` representing an object (`ContentSourceType.Object`) |

The `ContentSourceType.Opaque` kind is not documented in the XML format; a
reader that meets an unknown child is fatal. (Q12)

**`ContentId`** is the older content type, renamed from `Content` in engine
release 645. Its element has one child: `url` (a URI), or `null` (empty). The
legacy children `binary` and `hash` MUST be treated as empty and MUST NOT be
written. A reader must accept the parent tag `Content` as well as `ContentId`,
because older files used it; a writer emits `ContentId`. [S2] (Q2)

When a descriptor exists, its type decides between `Content` and `ContentId`.
Only in tag-fallback mode does the child name decide: `uri` or `Ref` means
`Content`; `url`, `null`, `binary` or `hash` means `ContentId`. A bare
`<Content><null></null></Content>` is ambiguous between an empty `Content` and
an empty `ContentId`; the fallback chooses `ContentId` (legacy bias) and
records a diagnostic. (Q2)

### Vectors, colours and geometry

**`Vector2`**, **`Vector3`**, **`Vector2int16`**, **`Vector3int16`** contain
`X`, `Y` (and `Z`) child elements in that order. `Vector2`/`Vector3` children
are `float`; the `int16` variants are integers in the signed 16-bit range.

**`CoordinateFrame`** (engine type `CFrame`) contains twelve `float` children
in this order: `X`, `Y`, `Z`, `R00`, `R01`, `R02`, `R10`, `R11`, `R12`, `R20`,
`R21`, `R22`. They are the position followed by the rotation matrix in
row-major order. The matrix columns are the right vector, the up vector and the
negated look vector. [S2][S10]

The engine type name is `CFrame`; the canonical wire tag is `CoordinateFrame`,
and writers MUST use it. A descriptor-first reader accepts any tag on a known
`CFrame` property, because the descriptor supplies the type.

**`Color3`** has two accepted forms:

- child elements `R`, `G`, `B`, each a `float` (the canonical form); or
- a decimal 32-bit unsigned integer packed as `0xAARRGGBB`. The alpha byte is
  ignored. This legacy form is documented by one source and is accepted on
  read; writers emit the child form. [S3][S13] (Q15)

**`Color3uint8`** is a decimal 32-bit unsigned integer packed as `0xFFRRGGBB`.
The lower 24 bits are red, green and blue in that order. Readers MUST mask off
the upper byte rather than require `0xFF`; writers MUST set it to `0xFF`.
The child-element form (`R`, `G`, `B` as integers 0–255) is also accepted on
read. [S2][S3]

**`UDim`** contains `S` (float scale) and `O` (int offset). **`UDim2`**
contains `XS`, `XO`, `YS`, `YO` in that order; the `S` children are floats and
the `O` children are ints.

**`Rect2D`** (engine type `Rect`) contains `min` and `max`, each a `Vector2`.
The wire tag is `Rect2D`.

**`Ray`** contains `origin` and `direction`, each a `Vector3`.

**`Axes`** contains one `axes` child whose integer is a bitfield: bit 0 = X,
bit 1 = Y, bit 2 = Z. Valid range 0–7.

**`Faces`** contains one `faces` child whose integer is a bitfield: bit 0 =
Right, bit 1 = Top, bit 2 = Back, bit 3 = Left, bit 4 = Bottom, bit 5 = Front.
Valid range 0–63.

### Sequences and ranges

**`NumberRange`** is two whitespace-separated floats: `Min`, `Max`.

**`NumberSequence`** is whitespace-separated floats in groups of three:
`Time`, `Value`, `Envelope`. The number of tokens must be a multiple of three
and at least two keypoints must be present. Readers preserve the order and do
not require the times to start at 0 or end at 1; writers MUST emit sorted
keypoints whose first time is 0 and whose last time is 1. [S2][S3]

**`ColorSequence`** is whitespace-separated floats in groups of five: `Time`,
`Value.R`, `Value.G`, `Value.B`, `Envelope`. The envelope must be written as
`0` and is ignored on read. The same multiple/count and endpoint rules as
`NumberSequence` apply. [S2]

Trailing whitespace after the last number is normal (Studio writes a space) and
must be ignored. The schema states the endpoint requirement; whether Studio
rejects a file that violates it is unknown (Q14). [S2][S3][S13]

### Composite values

**`Font`** contains:

| Child | Type | Notes |
|---|---|---|
| `Family` | `Content` | URI to the font family; required |
| `Weight` | int | `FontWeight` numeric value, conventionally 100–900 in steps of 100 |
| `Style` | string | `Normal` or `Italic` |
| `CachedFaceId` | `Content` | optional cached font file |

`Family` and `CachedFaceId` are observed with a `<url>` child (the legacy
content form) even though the current type is `Content`. Readers MUST accept
both `<url>` and `<uri>` there, and `<null>` for an absent value. `Family`,
`Weight` and `Style` are required; `CachedFaceId` is optional. An unknown extra
child is skipped with a diagnostic, and `Style`/`Weight` values are preserved
for the font layer rather than validated here. [S2][S3][S11]

**`PhysicalProperties`** contains `CustomPhysics` (a `bool`) and, when it is
true, `Density`, `Friction`, `Elasticity`, `FrictionWeight` and
`ElasticityWeight` as floats. `AcousticAbsorption` is a later optional float;
when absent, readers use 1.0. When `CustomPhysics` is false, only that child is
required and any numeric children are ignored. `CustomPhysics` and the five
non-optional numeric children are required when custom; an unknown extra child
is skipped with a diagnostic. Values are not range-checked here.
[S2][S3][S12]

**`OptionalCoordinateFrame`** is empty (no child element) for `None`, or
contains exactly one `<CFrame>` child holding the twelve `CoordinateFrame`
components directly (not wrapped in a `CoordinateFrame` element). More than one
child, or an unknown child, is fatal. The tag convention is `Optional` plus the
type name; only the CFrame variant is publicly documented. [S2][S3] (Q5)

**`AssetContentMap`** is a JSON array in the element's text. Each entry is an
object with two string members: `key` and `data`, where `data` is Base64. Keys
must be unique; a repeated key rejects the whole value. Entry order is not
significant. Whitespace inside the JSON and inside `data` is ignored. An empty
map is `[]`. The XML form cannot represent a bundle-only asset ID, so a writer
must not encode such a value as if it were empty. [S2]

Example: `[{"key":"a","data":"AAEC"}]`. The encoding is documented by one
community source only; see Q13. [S2]

## SharedStrings

`SharedStrings` is an optional root-level section holding reusable byte values.
It contains zero or more `SharedString` definitions. Each definition has a
required `md5` attribute and Base64 text:

```xml
<SharedStrings>
	<SharedString md5="a2V5LTE=">aGVsbG8=</SharedString>
</SharedStrings>
```

- The `md5` value is an opaque key. It is unique within the file, is compared
  literally, and need not be a hash of the contents despite its name. Roblox
  historically used MD5 and now uses a truncated 128-bit BLAKE2b value, but
  readers MUST NOT verify it. [S3]
- The element's Base64 text is the shared value. Values are bytes, not
  necessarily text. Whitespace is ignored by the Base64 decoder.
- A `SharedString` property's text is a key into this table. `NetAssetRef` uses
  the same table.
- Definitions may appear before or after their uses, so resolution is deferred
  until the whole document is read.
- A key used by a property but not defined is fatal. Unused definitions are
  allowed. Duplicate keys are fatal.
- A file may contain at most one `SharedStrings` element. Empty definitions
  (empty Base64 text) are valid and decode to zero bytes. A definition's
  `md5` key must be non-empty; an empty key is malformed.

The type element and the definition element share the name `SharedString`; the
parent distinguishes them. Key comparison details are open (Q16).

## Reader algorithm

A conforming reader should perform these steps. The order matters because
references may point forwards and shared strings may appear last.

1. Parse the XML stream. Reject malformed XML, non-UTF-8 input, and a document
   with a DTD. Normalise line endings as XML requires.
2. Verify the root element and `version="4"`. Read `Meta` and ignore
   `External`.
3. Walk the root's `Item` elements. For each, create an instance with the
   `class` attribute, assign or read its referent, and append it to its parent
   (or to the file's root list). Decode `Properties` with the algorithm in
   "Property encoding".
4. While decoding, do not resolve `Ref`, `Content` object references or
   `SharedString` keys. Record them in per-file pending lists.
5. Collect every `SharedString` definition into a key → bytes map as it is
   encountered, regardless of position.
6. After the walk, build the referent map. Resolve every pending `Ref` and
   content-object reference. Resolve every `SharedString` and `NetAssetRef`
   against the definition map.
7. Emit the instance tree, preserving sibling order, plus the metadata. A
   diagnostic sink carries all non-fatal reports.

If the file is a place, the loader attaches the top-level items to an implicit
`DataModel`; if it is a model, to the model container. No XML element
represents either container.

Memory-relevant detail: do not copy the whole document into a DOM first if the
reader can stream. Streaming is possible because only references and shared
strings need a second pass; keep the pending lists small by storing indices or
handles rather than duplicate strings.

## Unknown classes, properties and types

These rules define forward compatibility.

| Situation | Behaviour |
|---|---|
| Unknown class | Create the instance with the file's class name. Decode properties by element tag (fallback table). This preserves unknown classes as far as possible. Studio's own behaviour is unknown (Q9). |
| Known class, unknown property name | Skip the property with a diagnostic. The descriptor set is authoritative; a newer file may contain properties this build does not know. |
| Known class and property, but the element tag is not the canonical tag | Parse according to the descriptor. If the content matches the descriptor's shape, accept it silently; otherwise fatal. |
| Known class and property, but the property is not serializable | Skip with a diagnostic. |
| Unknown element tag under `Properties` | Skip with a diagnostic because the tag is not a known type. |
| Known element tag, invalid content | Fatal. The reader claims to understand the type, so silent truncation would be worse than rejection. |
| Unknown element under `roblox` or under `Item` | Skip with a diagnostic. |
| Unknown attribute | Ignore. |

The default policy is "skip unknown properties, reject malformed known ones".
An optional read-unknown mode may attach skipped elements as raw XML or as
generic typed values, but it is not required and is not the default. Round-
tripping a newer file through a reader that skips unknown properties is lossy;
callers that need round-trip fidelity should use a raw-preserving mode.

## Malformed input

The following table is the reader contract. "Fatal" means no tree is produced.

| Input | Outcome |
|---|---|
| Not well-formed XML; mismatched tags; duplicate attributes; illegal characters; non-UTF-8 bytes | Fatal, with line/column. |
| Root element not named `roblox` | Fatal. |
| Missing `version`, or a value other than `4` | Fatal. |
| `Item` missing `class` | Fatal. |
| `Item` missing `referent` | Synthesise a referent; diagnostic. |
| Duplicate referent, or referent `null` | Fatal. |
| `Ref` text is neither an existing referent nor `null` / empty | Fatal. |
| `Ref` text is empty | Treat as no value; diagnostic. |
| `Content` object `Ref` targets a missing referent | Fatal. |
| A non-whitespace text node under `Properties`, or a known tag without `name` | Fatal. |
| Duplicate property name in one `Properties` | Fatal. |
| Second `Properties` element in one `Item` | Fatal. |
| Missing `Properties` element | Treat as empty; diagnostic. |
| Text content where only child elements are allowed, and it is not whitespace | Fatal. |
| Fixed-shape type element (vector, CFrame, Ray, Rect, Axes, Faces) with missing or extra components | Fatal. |
| Missing required child in `Font` or `PhysicalProperties` | Fatal. |
| Sequence token count not a multiple of 3/5, or fewer than two keypoints | Fatal. |
| Known type element with unparseable text | Fatal. |
| `Vector2int16` / `Vector3int16` component outside the 16-bit range | Fatal. |
| `Axes` outside 0–7, `Faces` outside 0–63 | Fatal. |
| `UniqueId` not exactly 32 hex digits | Fatal. |
| Invalid Base64 in `BinaryString`, `SharedString` definition, `NetAssetRef` or `AssetContentMap.data` | Fatal. |
| `SharedString` key used but not defined | Fatal. |
| Duplicate `SharedString` key | Fatal. |
| Empty `SharedString` key (`md5=""` or empty property text) | Fatal. |
| Second `SharedStrings` element | Fatal. |
| `OptionalCoordinateFrame` with more than one child, or an unknown child | Fatal. |
| `Content` with more than one child, or an unknown child | Fatal. |
| Unknown `Meta` name | Keep the pair; no error. |
| Duplicate `Meta` name | Fatal. |
| Unknown element at a container level | Skip; diagnostic. |
| Unknown property type element | Skip; diagnostic. |
| A `Parent` property element | Ignore; diagnostic (tree nesting wins). |
| An `Item` element inside `Properties` | Fatal (structural child of the wrong kind). |

Notes:

- A `CFrame` with a non-orthonormal rotation matrix, a `token` with a value no
  enum item uses, a `NumberSequence` with times outside 0–1, or a
  `PhysicalProperties` value outside its constructor's clamp range are all
  wire-valid. The reader preserves them; engine layers may reject or repair
  them.
- A document with zero `Item` elements is valid XML and parses to an empty
  tree. It is not an error, although the reconstructed schema requires at
  least one item.
- A missing `SharedStrings` section is fine when no property references it.
- The `class` attribute is case-sensitive.
- Self-closing tags are well-formed XML and MUST be accepted by readers, even
  though an old Studio report says Studio itself rejected them. [S15] Our
  writer avoids them for compatibility (Q3).

## Security and limits

The XML file is untrusted input.

- Do not process DTDs. Reject a document that contains one, or configure the
  parser to ignore it without entity expansion. This blocks external-entity
  and entity-expansion attacks. [S7]
- Do not resolve external entities, fetch the schema URL, or open any URI found
  in the file.
- Bound nesting depth and the total number of elements before recursing. A
  malicious file can otherwise exhaust the stack. A depth limit in the low
  thousands is sufficient for real places; make it configurable.
- Bound the decoded size of Base64 values. Decoding yields at most 0.75 times
  the encoded length, so the encoded length is the right limit.
- The platform limit for places is 100 MB. A reader MAY enforce a configurable
  size limit; model files have no published limit. [S1]
- Do not trust `md5` keys, referents or class names as filesystem paths or
  identifiers.

## Writer requirements

A writer that wants Studio-compatible output follows these rules.

1. Emit `<roblox ... version="4">` as the first element. The optional namespace
   attributes may be reproduced. Do not write an XML declaration if you want to
   match Studio's byte-for-byte conventions.
2. Emit `Meta name="ExplicitAutoJoints"` for models when that metadata is
   present on the source tree; emit place files without it. Emit
   `<External>null</External>` and `<External>nil</External>` if desired.
3. Assign a unique referent to every instance before writing properties, so
   forward references can be serialised. Use `RBX` plus 32 uppercase hex
   digits, or any other unique string.
4. Write each `Item` as `class`/`referent` attributes, then `Properties`, then
   child `Item` elements. Sort property elements by `name` for deterministic
   output (Studio does this; readers must not require it).
5. Use the canonical tag for each type. Write `CoordinateFrame`, `Rect2D`,
   `token`, `ContentId`, and `int` for `BrickColor`. Do not write self-closing
   tags; write `<BinaryString name="Tags"></BinaryString>` even when empty.
6. Escape text as described above. Write `ProtectedString` in CDATA unless the
   value contains a CR or the literal sequence `]]>`; in those cases write
   escaped text and use `&#xD;` for CR. Write `string` exactly, without added
   indentation, using character references where XML requires them.
7. Write numbers in the shortest round-tripping form. Write booleans
   lowercase. Write special floats as `INF`, `-INF`, `NAN` (uppercase, no `+`).
8. Write Base64 in one line, with padding. Empty bytes become empty text.
9. Write `Ref` values as the target referent, or `null` when the reference is
   absent or points outside the exported set. A reference outside the set gets
   `null` plus a diagnostic, because an XML file cannot point at an instance it
   does not contain. The same rule applies to a `Content` object reference:
   write `<null>` when its target is outside the set.
10. Collect `SharedString` values while writing. Emit one definition per
    distinct byte value, after all `Item` elements, with a unique key. Emit a
    definition only when a property uses it. The key may be a content hash or
    any other unique string; Studio does not verify it.
11. End the file with `</roblox>` and a trailing newline. Tabs are the
    conventional indentation. [S3]
12. Reject values that XML 1.0 cannot represent (control characters, invalid
    UTF-8) instead of writing a corrupt file.

A writer need not preserve unknown properties it skipped on read; lossless
round-trip of unknown data requires a separate raw-preserving representation.

## Test vectors

These vectors are small, self-written XML documents. They are format-level
tests: some use a real class and property so the reflection path is exercised,
and some use `FormatProbe`, an intentionally unknown class, so the tag-fallback
path is exercised. "Expected" values are wire values; engine semantics are not
tested here.

Floats are compared with an explicit tolerance (for example `1e-6` for `f32`).
`NaN` is checked with `is_nan`, not equality.

### V1 — nesting, metadata and descriptor-first property typing

```xml
<roblox version="4">
	<Meta name="ExplicitAutoJoints">true</Meta>
	<Item class="Folder" referent="RBX0000000000000000000000000000000A">
		<Properties>
			<string name="Name">Root</string>
		</Properties>
		<Item class="Part" referent="RBX0000000000000000000000000000000B">
			<Properties>
				<string name="Name">Brick</string>
				<bool name="Anchored">true</bool>
				<int name="BrickColor">194</int>
				<token name="Material">256</token>
				<token name="Shape">1</token>
				<int64 name="SourceAssetId">-1</int64>
				<float name="Transparency">0.5</float>
			</Properties>
		</Item>
	</Item>
	<Item class="NumberValue" referent="RBX0000000000000000000000000000000C">
		<Properties>
			<string name="Name">Answer</string>
			<double name="Value">-1.25e2</double>
		</Properties>
	</Item>
</roblox>
```

Expected:

- metadata `ExplicitAutoJoints` = `true`;
- two top-level items: a `Folder` named `Root`, and a `NumberValue` named
  `Answer`;
- the `Folder` has one child `Part` named `Brick`;
- `Anchored` = true;
- `BrickColor` = brick colour number 194, even though the element tag is
  `int` (the descriptor says `BrickColor`);
- `Material` = token 256 (Plastic), `Shape` = token 1 (Block);
- `SourceAssetId` = −1; `Transparency` = 0.5f;
- the `NumberValue`'s `Value` = −125.0 (double).

### V2 — geometric and packed values

```xml
<roblox version="4">
	<Item class="FormatProbe" referent="RBX2A">
		<Properties>
			<Vector2 name="V2"><X>1.5</X><Y>-2</Y></Vector2>
			<Vector3 name="V3"><X>INF</X><Y>-INF</Y><Z>NAN</Z></Vector3>
			<Vector2int16 name="V2i"><X>-32768</X><Y>32767</Y></Vector2int16>
			<Vector3int16 name="V3i"><X>1</X><Y>-2</Y><Z>3</Z></Vector3int16>
			<Color3 name="C3"><R>0.25</R><G>0.5</G><B>0.75</B></Color3>
			<Color3 name="C3Packed">16711680</Color3>
			<Color3uint8 name="C3u8">4281344016</Color3uint8>
			<UDim name="U"><S>0.5</S><O>-100</O></UDim>
			<UDim2 name="U2"><XS>0.5</XS><XO>-100</XO><YS>0.25</YS><YO>50</YO></UDim2>
			<Rect2D name="R"><min><X>1</X><Y>2</Y></min><max><X>3</X><Y>4</Y></max></Rect2D>
			<Ray name="Ray"><origin><X>1</X><Y>2</Y><Z>3</Z></origin><direction><X>0</X><Y>0</Y><Z>-1</Z></direction></Ray>
			<Axes name="A"><axes>5</axes></Axes>
			<Faces name="F"><faces>42</faces></Faces>
			<BrickColor name="B">194</BrickColor>
		</Properties>
	</Item>
</roblox>
```

Expected:

| Property | Value |
|---|---|
| `V2` | (1.5, −2.0) |
| `V3` | (+∞, −∞, NaN) |
| `V2i` | (−32768, 32767) |
| `V3i` | (1, −2, 3) |
| `C3` | (0.25, 0.5, 0.75) |
| `C3Packed` | (1.0, 0.0, 0.0) from `0x00FF0000`; the alpha byte is ignored |
| `C3u8` | (48, 32, 16) from `0xFF302010` |
| `U` | (0.5, −100) |
| `U2` | (0.5, −100, 0.25, 50) |
| `R` | min (1, 2), max (3, 4) |
| `Ray` | origin (1, 2, 3), direction (0, 0, −1) |
| `A` | bits 0 and 2 set: X and Z |
| `F` | 42 = bits 1, 3 and 5: Top, Left and Front |
| `B` | brick colour number 194 (tag-fallback mode) |

### V3 — CFrame and optional CFrame

```xml
<roblox version="4">
	<Item class="FormatProbe" referent="RBX3A">
		<Properties>
			<CoordinateFrame name="Value">
				<X>1</X><Y>2</Y><Z>3</Z>
				<R00>1</R00><R01>0</R01><R02>0</R02>
				<R10>0</R10><R11>0</R11><R12>-1</R12>
				<R20>0</R20><R21>1</R21><R22>0</R22>
			</CoordinateFrame>
			<OptionalCoordinateFrame name="Empty"></OptionalCoordinateFrame>
			<OptionalCoordinateFrame name="Set">
				<CFrame>
					<X>-1</X><Y>-2</Y><Z>-3</Z>
					<R00>1</R00><R01>0</R01><R02>0</R02>
					<R10>0</R10><R11>1</R11><R12>0</R12>
					<R20>0</R20><R21>0</R21><R22>1</R22>
				</CFrame>
			</OptionalCoordinateFrame>
		</Properties>
	</Item>
</roblox>
```

Expected:

- `Value`: position (1, 2, 3); rotation rows `[1,0,0]`, `[0,0,-1]`, `[0,1,0]`.
  The right vector is (1,0,0), the up vector is (0,0,1), and the look vector
  is (0,1,0).
- `Empty`: `None`.
- `Set`: `Some` CFrame at (−1, −2, −3) with identity rotation.

### V4 — references, content, shared strings and binary data

```xml
<roblox version="4">
	<Item class="FormatProbe" referent="RBX4A">
		<Properties>
			<string name="Name">Probe</string>
			<Content name="LegacyImage"><url>rbxasset://textures/face.png</url></Content>
			<Content name="EmptyLegacy"><null></null></Content>
			<Content name="TextureContent"><uri>rbxassetid://1234</uri></Content>
			<Content name="ObjectContent"><Ref>RBX4B</Ref></Content>
			<Ref name="Target">RBX4B</Ref>
			<Ref name="EmptyRef">null</Ref>
			<BinaryString name="Blob">AAEC/w==</BinaryString>
			<SharedString name="Shared">a2V5LTE=</SharedString>
			<NetAssetRef name="Net">a2V5LTE=</NetAssetRef>
		</Properties>
	</Item>
	<Item class="Script" referent="RBX4B">
		<Properties>
			<string name="Name">Hello</string>
			<ProtectedString name="Source"><![CDATA[print("hi")]]></ProtectedString>
		</Properties>
	</Item>
	<SharedStrings>
		<SharedString md5="a2V5LTE=">aGVsbG8=</SharedString>
	</SharedStrings>
</roblox>
```

Expected:

| Property | Value |
|---|---|
| `LegacyImage` | `ContentId::Uri("rbxasset://textures/face.png")` (fallback: `Content` with `url` is the legacy type) |
| `EmptyLegacy` | `ContentId::None` |
| `TextureContent` | `Content::Uri("rbxassetid://1234")` |
| `ObjectContent` | `Content::Object` referencing instance `RBX4B` |
| `Target` | `Ref` to instance `RBX4B` |
| `EmptyRef` | no value |
| `Blob` | bytes `00 01 02 FF` |
| `Shared` | bytes `"hello"` (`68 65 6C 6C 6F`) |
| `Net` | bytes `"hello"` from the same definition |
| `Script.Source` | exactly `print("hi")` |

The `SharedStrings` section is deliberately after the `Item` elements: a
streaming or single-pass implementation must defer resolution.

### V5 — sequences, font, physical properties, unique id and capabilities

```xml
<roblox version="4">
	<Item class="FormatProbe" referent="RBX5A">
		<Properties>
			<NumberRange name="Range">5 10</NumberRange>
			<NumberSequence name="Numbers">0 1 0 0.5 2 0.25 1 3 0</NumberSequence>
			<ColorSequence name="Colors">0 1 0 0 0 1 0 0 1 0</ColorSequence>
			<Font name="Font">
				<Family><url>rbxasset://fonts/families/Arial.json</url></Family>
				<Weight>700</Weight>
				<Style>Italic</Style>
				<CachedFaceId><url>rbxasset://fonts/Arial-BoldItalic.ttf</url></CachedFaceId>
			</Font>
			<PhysicalProperties name="Physics">
				<CustomPhysics>true</CustomPhysics>
				<Density>1</Density>
				<Friction>2</Friction>
				<Elasticity>0.5</Elasticity>
				<FrictionWeight>0.25</FrictionWeight>
				<ElasticityWeight>1.5</ElasticityWeight>
			</PhysicalProperties>
			<UniqueId name="Uid">00112233445566778899aabbccddeeff</UniqueId>
			<SecurityCapabilities name="Caps">0</SecurityCapabilities>
			<AssetContentMap name="AssetMap">[{"key":"a","data":"AAEC"},{"key":"b","data":""}]</AssetContentMap>
		</Properties>
	</Item>
</roblox>
```

Expected:

| Property | Value |
|---|---|
| `Range` | (5, 10) |
| `Numbers` | keypoints (0, 1, 0), (0.5, 2, 0.25), (1, 3, 0) |
| `Colors` | keypoints (0, RGB(1,0,0), 0), (1, RGB(0,0,1), 0) |
| `Font.Family` | URI `rbxasset://fonts/families/Arial.json` |
| `Font.Weight` | 700 |
| `Font.Style` | `Italic` |
| `Font.CachedFaceId` | URI `rbxasset://fonts/Arial-BoldItalic.ttf` |
| `Physics` | custom; density 1, friction 2, elasticity 0.5, friction weight 0.25, elasticity weight 1.5, acoustic absorption 1.0 (default) |
| `Uid` | bytes `00 11 22 33 44 55 66 77 88 99 AA BB CC DD EE FF` |
| `Caps` | 0 |
| `AssetMap` | `{"a": 00 01 02, "b": ""}` |

### V6 — escaping, whitespace and wrapped Base64

```xml
<roblox version="4">
	<Item class="FormatProbe" referent="RBX6A">
		<Properties>
			<string name="Name">  A &amp; B &lt;C&gt; &#x1F600;  </string>
			<ProtectedString name="Source">line1
line2 &#9; tab</ProtectedString>
			<BinaryString name="Blob">
				AAEC
				/w==
			</BinaryString>
			<string name="Empty"></string>
		</Properties>
	</Item>
</roblox>
```

Expected:

- `Name` = `  A & B <C> 😀  ` — two leading spaces, two trailing spaces, one
  emoji code point.
- `Source` = `line1\nline2 \t tab` — the literal newline is preserved and
  `&#9;` becomes a tab.
- `Blob` = bytes `00 01 02 FF`; the newlines and tabs inside the Base64 are
  ignored.
- `Empty` = the empty string.

If a reader trims `string` values, this vector fails, which is the point: the
preserve policy is deliberate (Q1).

### V7 — forward-compatible skipping and self-closing tags

```xml
<roblox version="4">
	<Item class="FormatProbe" referent="RBX7A">
		<Properties>
			<FutureType name="Mystery">opaque</FutureType>
			<BinaryString name="Blob"/>
			<string name="Name">Probe</string>
		</Properties>
	</Item>
</roblox>
```

Expected:

- the document loads;
- `Name` = `Probe`;
- `Blob` = empty bytes;
- `FutureType` is skipped with a diagnostic naming the property and element;
- the self-closing `BinaryString` is accepted as an empty value.

Our writer would emit `<BinaryString name="Blob"></BinaryString>` instead.

### Malformed-input vectors

Each fragment is a complete document when wrapped in `<roblox version="4">` …
`</roblox>` unless stated otherwise. Fragments that are property elements are
placed inside an `Item`/`Properties` wrapper in the obvious way.

| Fragment | Expected outcome |
|---|---|
| `<roblox version="3"></roblox>` | fatal: unsupported version |
| `<roblox></roblox>` | fatal: missing version |
| `<NotRoblox version="4"></NotRoblox>` | fatal: wrong root |
| `<Item class="Part" referent="RBX1"><Properties></Properties></Item>` | loads with an empty property set |
| the same `referent` on two `Item` elements | fatal: duplicate referent |
| `<Item class="Part" referent="null"><Properties></Properties></Item>` | fatal: reserved referent |
| an `Item` with `class="Part"` and no `referent` | loads with a synthesised referent |
| `<Ref name="X">RBXmissing</Ref>` | fatal: dangling reference |
| `<BinaryString name="X">%%%</BinaryString>` | fatal: invalid Base64 |
| `<SharedString name="X">missing</SharedString>` with no matching definition | fatal: undefined shared string |
| `<Content name="X"><bogus/></Content>` | fatal: unknown content child |
| `<OptionalCoordinateFrame name="X"><CFrame>…</CFrame><CFrame>…</CFrame></OptionalCoordinateFrame>` | fatal: two optional children |
| `<int name="X">1</int><int name="X">2</int>` in one `Properties` | fatal: duplicate property |
| `<Vector2 name="V"><X>1</X></Vector2>` | fatal: missing `Y` |
| `<int name="I">2147483648</int>` | fatal: out of `int` range |
| `<Vector2int16 name="V"><X>40000</X><Y>0</Y></Vector2int16>` | fatal: out of 16-bit range |
| `<Axes name="A"><axes>8</axes></Axes>` | fatal: axes out of range |
| `<UniqueId name="U">00</UniqueId>` | fatal: wrong length |
| `<Item class="Part" referent="RBX1"><Properties><Item class="Part"/></Properties></Item>` | fatal: `Item` inside `Properties` |
| `<Item class="Part" referent="RBX1"><Properties></Properties><Properties></Properties></Item>` | fatal: second `Properties` |
| `<Item class="Part" referent="RBX1"></Item>` | loads; missing `Properties` is treated as empty |
| `<Future name="X">whatever</Future>` inside `Properties` | loads; skipped with a diagnostic |
| `<Ref name="Parent">RBX1</Ref>` inside `Properties` | loads; ignored with a diagnostic |

## Open questions

The following points are not settled by public documentation. Where our reader
has a policy, the policy is stated above; these questions record the risk.

- **Q1. Whitespace in `string`.** One public write-up says text content is
  trimmed; another says the value is a literal sequence of characters. We
  preserve leading and trailing whitespace to make round-trips lossless. A
  black-box test of Studio with a `StringValue` named `" x "` would settle it.
- **Q2. `ContentId` parent tag.** Older files use `<Content><url>…</url>` and
  newer third-party writers use `<ContentId>`. We read both and write
  `ContentId`. It is not publicly confirmed what current Studio writes, nor
  whether Studio accepts `<ContentId>`.
- **Q3. Self-closing tags in Studio.** A 2018 report says Studio rejected
  `<tag />` with an attribute-parsing error. Readers must accept them as XML;
  our writer avoids them. Whether current Studio accepts them is unknown.
- **Q4. `SecurityCapabilities` width.** The reconstructed schema types it as a
  32-bit signed integer, but the engine exposes capabilities as a bitfield and
  the reconstruction may be too narrow. We read and write an unsigned 64-bit
  decimal. The correct width, and whether Studio accepts values above
  `2^31−1`, are unknown.
- **Q5. Other optional types.** Only `OptionalCoordinateFrame` is publicly
  documented. `Optional<T>` for other `T` (for example `OptionalContent`) may
  exist in newer files; the naming convention suggests `Optional` plus the tag,
  but the inner element names and shapes are not documented.
- **Q6. `Parent` property.** The tree encodes parenting, and Studio does not
  write `Parent`. If a hand-written file contains a `Parent` `Ref`, it is
  unknown whether Studio honours it or ignores it. We ignore it; nesting wins.
- **Q7. Missing referents.** The schema and one write-up require `referent`,
  another calls it optional. We synthesise one. Studio's behaviour with a
  missing referent is unknown.
- **Q8. Duplicate property names and duplicate `Meta` keys.** The schema
  requires uniqueness, but the reader behaviour for duplicates (first wins,
  last wins, or error) is not publicly specified. We reject both.
- **Q9. Unknown classes and properties on load.** It is unknown whether Studio
  errors, substitutes a placeholder, or drops unknown classes; and whether
  unknown properties survive a load/save cycle. We keep unknown classes,
  decode by tag, and skip unknown properties.
- **Q10. Control characters.** XML 1.0 cannot represent most C0 controls, but
  Roblox strings are byte strings and may contain them. It is unknown whether
  Studio rejects such values, drops the characters, or writes non-conforming
  numeric references. We reject them on write.
- **Q11. Non-UTF-8 input.** The format is written as UTF-8, but XML permits
  UTF-16. It is unknown whether Studio accepts UTF-16 or other encodings.
  We require UTF-8.
- **Q12. `Content` with an `Opaque` source.** `ContentSourceType.Opaque`
  exists in the API, but no XML encoding for it is documented. We treat an
  unknown `Content` child as fatal and do not write opaque content.
- **Q13. `AssetContentMap` details.** The JSON encoding is documented by one
  community source only. The treatment of bundle-only values, unknown members,
  duplicate keys, and whitespace inside `data` is not confirmed against
  Studio. No current public API-dump property uses this type, so its practical
  importance is unclear.
- **Q14. Sequence validation.** The format says sequences must have keypoints
  at times 0 and 1. It is unknown whether Studio rejects or repairs a file
  whose keypoints are out of order or missing an endpoint. We accept the wire
  shape and preserve the keypoints; our writer emits the valid shape.
- **Q15. Packed `Color3`.** The packed-integer form for `Color3` is documented
  by one community source but not the other. It is unclear whether current
  Studio still reads it. We accept it; writers emit the component form.
- **Q16. `SharedString` keys.** The key is opaque and one source says Studio
  does not verify the hash. Whether keys are trimmed, whether a key may
  contain non-Base64 characters, and whether an empty key is meaningful are
  not publicly specified. We trim, compare literally, and reject empty keys.

## Implementation notes (this repository)

These notes record the choices made by the first implementation in
`crates/rbx-formats/src/xml`. They clarify the sections above where the
shared value types cannot represent a wire value, and they are normative for
our implementation until the shared contract grows.

### Reader API, descriptors and limits

- `rbx_formats::xml::read` decodes every property by element tag. A caller
  that has descriptors constructs `XmlReader::new()` and calls
  `with_property_types`, which takes a `PropertyTypes` provider with
  `knows_class` and `property_type` methods. Descriptor-first behaviour then
  follows the rules above; the provider is the integration point for
  `rbx-reflection` and the XML layer does not depend on it.
- `read` and `XmlReader::read` return a `Tree`. `read_with_diagnostics` and
  `XmlReader::read_with_diagnostics` also return `Diagnostic { position,
  message }` entries, which is how the skip and tolerance reports above are
  exposed.
- `XmlReadOptions` configures the limits. Defaults are a nesting depth of
  1024, four million elements, and 64 MiB of decoded data for a single Base64
  value.
- In tag-fallback mode a `Content` element with `url`, `null`, `binary` or
  `hash` is read as `ContentId`; `uri` and `Ref` select `Content`; a bare
  `<null>` child is read as `ContentId` with a diagnostic, as Q2 says.
- `Ref`, `Content` object references and shared-string keys are collected in
  pending lists and resolved after the document has been read. Forward
  references and a `SharedStrings` section in any position work.
- The reader performs its own XML 1.0 character-range check over the whole
  input, so raw control characters are fatal even in skipped elements.
  Character references are checked when resolved.

### Shared value mapping

`Variant::NetAssetRef` and `Variant::AssetContentMap` carry the two engine
types that share a wire shape with another value:

- `NetAssetRef` decodes to `Variant::NetAssetRef` and uses the same
  `SharedStrings` definition table as `SharedString`. The writer emits the
  `NetAssetRef` element for that variant and `SharedString` for a
  `SharedString`, interning both into one table.
- `AssetContentMap` decodes to `Variant::AssetContentMap`, preserving entry
  order and exact payload bytes. The writer emits its JSON array and refuses
  a map with a bundle asset id, which the XML form cannot represent.
  `Variant::Attributes` is an engine attribute map, not an asset map, and has
  no XML encoding: the writer returns `XmlError::UnsupportedValue` for it.
- `PhysicalProperties.AcousticAbsorption` is an optional float. The reader
  stores it, defaulting to `1.0` when the child is absent; the writer emits
  the child only when the value differs from `1.0`. A file with a non-default
  value round-trips it.

The shared value types validate on construction, so the reader rejects wire
values the contract cannot hold instead of silently changing them:

- `NumberRange` requires `min <= max` and non-NaN endpoints.
- `Rect` normalizes its corners on construction: a wire rectangle whose `min`
  and `max` are reversed is stored with the component-wise minimum and
  maximum, and the writer emits that normalized form.
- `NumberSequence` and `ColorSequence` require 2 to 20 keypoints, a first
  time of exactly 0, a last time of exactly 1, non-descending times,
  non-negative envelopes and colour channels in `0..=1`. Out-of-order or
  endpoint-violating sequences are fatal even though Q14 calls them
  wire-valid; the writer always emits the valid shape.
- `BrickColor` numbers must fit `u16`; `Enum` tokens must be non-negative and
  fit the signed 32-bit range (the variant stores `u32`); `Font.Weight` must
  fit `u16`; `Font.Style` must be exactly `Normal` or `Italic`. Values
  outside those sets are fatal.

### `UniqueId` field mapping

The XML byte order is random (8 bytes), time (4 bytes), index (4 bytes). We
map the bytes to `UniqueId` as a big-endian `i64` random component, `u32`
time and `u32` index, and write them back in the same order. The rotation
described for the binary format is not applied in the XML layer.

### Unsupported value types

`Region3`, `Region3int16`, `Tags` and `Attributes` have no documented XML
property encoding. The tag-fallback reader skips the first three as unknown
tags; the writer returns `XmlError::UnsupportedValue` rather than inventing an
encoding.

### Writer specifics

- Output starts with `<roblox version="4">`, contains no XML declaration,
  then `Meta` elements for the metadata that is present, the two cosmetic
  `External` elements, the items, an optional `SharedStrings` section, and a
  trailing newline.
- Referents are `RBX` followed by the 32 uppercase hexadecimal digits of the
  tree's `Ref`.
- Properties are emitted sorted by name. `Parent` is skipped because nesting
  is authoritative.
- Empty leaf values are written as `<tag name="..."></tag>`; the writer never
  emits a self-closing tag.
- Base64 is written on one line, canonical and padded. Shared-string keys are
  `ssN` and a definition is emitted only for a value a property uses.
- A property reference, including a `Content` object reference, whose target
  is not reachable from the tree roots is written as `null`.
- Strings containing characters outside the XML 1.0 range are rejected with
  `XmlError::UnrepresentableCharacter`.
- The writer assigns each reachable item its own referent, so a shared child
  or a cycle in a caller-built tree is rejected as `XmlError::InvalidTree`.
