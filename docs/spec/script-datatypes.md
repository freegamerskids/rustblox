# Script datatypes

## Scope

This spec covers the engine value types that the Luau host exposes as
userdata: how they are constructed, what fields and methods they have, how
they print, compare and combine, and how they convert to and from the
`Variant` property values stored by the rest of the engine. It owns the
host-facing behaviour only; the value arithmetic itself is described by
`math-vectors.md`, `math-cframe.md`, `math-color-udim.md` and
`math-geometry.md`.

Types in scope:

`Vector2`, `Vector3`, `Vector2int16`, `Vector3int16`, `CFrame`, `Color3`,
`BrickColor`, `UDim`, `UDim2`, `Rect`, `Ray`, `Region3`, `Region3int16`,
`NumberRange`, `NumberSequence`, `NumberSequenceKeypoint`, `ColorSequence`,
`ColorSequenceKeypoint`, `Faces`, `Axes`, `Font`, `PhysicalProperties`.

Out of scope: the `Instance` userdata and the `Ref` property path (owned by
the DOM host), enum item userdata, serialization, and the engine classes that
consume these values.

## Sources

Roblox Creator Hub datatype reference pages:

| Datatype | Page |
|---|---|
| Vectors | <https://create.roblox.com/docs/reference/engine/datatypes/Vector3>, `Vector2`, `Vector2int16`, `Vector3int16` |
| Frames | <https://create.roblox.com/docs/reference/engine/datatypes/CFrame> |
| Colour | <https://create.roblox.com/docs/reference/engine/datatypes/Color3>, <https://create.roblox.com/docs/reference/engine/datatypes/BrickColor> |
| UI values | <https://create.roblox.com/docs/reference/engine/datatypes/UDim>, `UDim2`, `Rect` |
| Ranges | <https://create.roblox.com/docs/reference/engine/datatypes/NumberRange>, `NumberSequence`, `NumberSequenceKeypoint`, `ColorSequence`, `ColorSequenceKeypoint` |
| Geometry | <https://create.roblox.com/docs/reference/engine/datatypes/Ray>, `Region3`, `Region3int16`, `Faces`, `Axes` |
| Text and physics | <https://create.roblox.com/docs/reference/engine/datatypes/Font>, <https://create.roblox.com/docs/reference/engine/datatypes/PhysicalProperties> |

Repository specs that pin the value semantics:

- `math-vectors.md` for construction, constants, methods, operators and
  fuzzy equality of the four vector types.
- `math-cframe.md` for the frame layout, constructors and transforms.
- `math-color-udim.md` for `Color3`, `UDim`, `UDim2`, `Rect`, `NumberRange`
  and the sequences.
- `math-geometry.md` for `Ray`, `Region3`, `Region3int16`, `Faces`, `Axes` and
  the `BrickColor` palette.
- `script-host.md` section 9 for the global environment and `typeof`.

Luau and mlua:

- Luau library reference for `typeof`, `type` and `tostring`:
  <https://luau.org/library>.
- `mlua` userdata documentation: a userdata metatable field `__type` supplies
  the name returned by Luau's `typeof`: <https://docs.rs/mlua/0.12/mlua/>.

No Roblox binary was opened, run, disassembled or decompiled for this spec.
Where the public documentation is silent about script-boundary behaviour, the
choice made here is listed under open questions.

## Global tables and type names

`register` installs one global table per datatype. A table holds the
constructors, constants and static helpers listed below. The globals are
ordinary writable Lua tables; the engine's tables are read-only, which is
recorded as an open question.

The `__type` metafield of every userdata is the datatype name, so `typeof`
returns:

| Value | `typeof` result |
|---|---|
| `Vector2.new()` | `Vector2` |
| `Vector3.new()` | `Vector3` |
| `Vector2int16.new()` | `Vector2int16` |
| `Vector3int16.new()` | `Vector3int16` |
| `CFrame.new()` | `CFrame` |
| `Color3.new()` | `Color3` |
| `BrickColor.new(1)` | `BrickColor` |
| `UDim.new()` | `UDim` |
| `UDim2.new()` | `UDim2` |
| `Rect.new()` | `Rect` |
| `Ray.new()` | `Ray` |
| `Region3.new()` | `Region3` |
| `Region3int16.new()` | `Region3int16` |
| `NumberRange.new(0)` | `NumberRange` |
| `NumberSequence.new(0)` | `NumberSequence` |
| `NumberSequenceKeypoint.new(0, 0)` | `NumberSequenceKeypoint` |
| `ColorSequence.new(Color3.new())` | `ColorSequence` |
| `ColorSequenceKeypoint.new(0, Color3.new())` | `ColorSequenceKeypoint` |
| `Faces.new()` | `Faces` |
| `Axes.new()` | `Axes` |
| `Font.new("family")` | `Font` |
| `PhysicalProperties.new(0.7, 0.3, 0.5)` | `PhysicalProperties` |

Lua's own `type` still reports `userdata` for all of them.

## Constructors

Every constructor accepts omitted trailing arguments as described; a missing
required argument raises. Constructors never mutate their inputs.

| Call | Behaviour |
|---|---|
| `Vector3.new(x?, y?, z?)` | Components, omitted components zero. A whole userdata argument converts to zero, reproducing the engine's documented vector-constructor coercion (`Vector3.new(int16Vector)` is the zero vector). |
| `Vector2.new(x?, y?)` | Same rule with two components. |
| `Vector2int16.new(x?, y?)`, `Vector3int16.new(x?, y?, z?)` | Numbers are floored toward negative infinity and wrapped into the signed 16-bit range before storage. A userdata argument becomes zero. |
| `CFrame.new()` | Identity frame. |
| `CFrame.new(x, y, z)` | Position only. |
| `CFrame.new(position)` | Position only. |
| `CFrame.new(position, lookAt)` | Legacy look-at, world `+Y` up. |
| `CFrame.new(x, y, z, qx, qy, qz, qw)` | Seven-number quaternion form; the quaternion is normalized by the math layer. |
| `CFrame.new(x, y, z, r00, r01, r02, r10, r11, r12, r20, r21, r22)` | Twelve-number component form, stored verbatim. |
| `CFrame.Angles(rx?, ry?, rz?)` | `fromEulerAnglesXYZ`; omitted angles are zero. |
| `CFrame.fromEulerAnglesXYZ(rx?, ry?, rz?)` | XYZ order. |
| `CFrame.fromEulerAnglesYXZ(rx?, ry?, rz?)`, `CFrame.fromOrientation(...)` | YXZ order. |
| `CFrame.fromAxisAngle(axis, angle)` | Right-handed rotation about `axis`; zero axis is undefined. |
| `CFrame.fromMatrix(position, vx, vy, vz?)` | Columns as given; omitted `vz` is `normalize(vx cross vy)`. |
| `CFrame.fromComponents(x, y, z, r00, … r22)` | Twelve numbers, stored verbatim. |
| `CFrame.lookAt(at, target, up?)` | Looks from `at` toward `target`; default up is `Vector3.yAxis`. |
| `CFrame.lookAlong(at, direction, up?)` | `lookAt(at, at + direction, up)`. |
| `CFrame.fromRotationBetweenVectors(from, to)` | Shortest-arc rotation. |
| `Color3.new(r?, g?, b?)` | Raw channels, omitted channels zero, no clamping. |
| `Color3.fromRGB(r?, g?, b?)` | Channels divided by 255, no rounding or clamping. |
| `Color3.fromHSV(h?, s?, v?)` | Hue in turns, wrapped modulo one. |
| `Color3.fromHex(hex)` | Optional leading `#`, then three or six hexadecimal digits. Raises on bad length or digit. |
| `BrickColor.new(number)` | Code in `0..=65535`; undocumented codes are stored unchanged and display the fallback "Medium stone grey". |
| `BrickColor.new(name)` | Exact, case-sensitive palette name; an unknown name raises. Duplicate names resolve to the lowest code. |
| `BrickColor.new(color)` | Closest palette entry by summed channel distance. |
| `BrickColor.new(r, g, b)` | Closest palette entry; channels are not clamped. |
| `BrickColor.palette(index)` | Zero-based Studio palette index; out-of-range and non-palette indexes raise. |
| `UDim.new(scale?, offset?)` | Fractional offsets truncate toward zero. |
| `UDim2.new()` | All zero. |
| `UDim2.new(xScale, xOffset, yScale, yOffset)` | Four-number form. |
| `UDim2.new(x, y)` | Two `UDim` values, one per axis. |
| `UDim2.fromScale(x?, y?)`, `UDim2.fromOffset(x?, y?)` | Zero offsets or zero scales respectively. |
| `Rect.new()` | Zero rectangle. |
| `Rect.new(min, max)` | Two `Vector2` corners, normalized per axis. |
| `Rect.new(minX, minY, maxX, maxY)` | Four-number form, normalized per axis. |
| `Ray.new(origin?, direction?)` | Components default to zero; the direction is not normalized. |
| `Region3.new(min?, max?)` | Defaults to zero; one argument sets both corners. Corners are stored verbatim. |
| `Region3int16.new(min?, max?)` | Same defaults with int16 vectors. |
| `NumberRange.new(value)` | Equal endpoints; NaN is accepted here. |
| `NumberRange.new(min, max)` | Ordered endpoints. Raises if `min > max` or either endpoint is NaN. |
| `NumberSequence.new(value)` | Constant sequence with keypoints at times 0 and 1. |
| `NumberSequence.new(start, end)` | Two-point linear sequence. |
| `NumberSequence.new(keypoints)` | A table array of `NumberSequenceKeypoint` values. |
| `NumberSequence.new(k1, k2, …)` | Two or more keypoint arguments; the two-keypoint form is also accepted. |
| `NumberSequenceKeypoint.new(time, value)` | Zero envelope. |
| `NumberSequenceKeypoint.new(time, value, envelope)` | Envelope must be non-negative and not NaN. |
| `ColorSequence.new(color)` | Constant sequence. |
| `ColorSequence.new(start, end)` | Two-colour linear sequence. |
| `ColorSequence.new(keypoints)` | A table array of `ColorSequenceKeypoint` values. |
| `ColorSequence.new(k1, k2, …)` | Keypoint varargs. |
| `ColorSequenceKeypoint.new(time, color)` | Every colour channel must be in `0..1`; NaN is rejected. |
| `Faces.new(names…)` | Face names, case-insensitive; no arguments is the empty set. |
| `Axes.new(names…)` | Axis names (`X`, `Y`, `Z`) or face names; face names enable the face's axis. |
| `Font.new(family, weight?, style?)` | `family` is required. Weight defaults to 400; style to `Normal`. |
| `PhysicalProperties.new(density, friction, elasticity, frictionWeight?, elasticityWeight?)` | Weights default to 1. |

Constructor decisions that the public docs do not state explicitly:

- Vector constructors accept a whole userdata argument as zero, matching the
  observed engine coercion documented in `math-vectors.md`. Strings and other
  non-numeric values raise instead of being coerced.
- `CFrame.new` selects its overload by argument count, so there is no
  four-, five-, six-, eight-, nine-, ten- or eleven-argument form.
- `Faces` and `Axes` take name strings because the engine's `NormalId` and
  `Axis` enum items are not available to the datatype layer yet. Names are
  case-insensitive; the mapping is the one in `math-geometry.md`.
- `Font.Weight` accepts the documented numeric weights or the case-insensitive
  names `Thin`, `ExtraLight`, `Light`, `Regular`, `Medium`, `SemiBold`,
  `Bold`, `ExtraBold` and `Heavy`. `Font.Style` is the string `Normal` or
  `Italic`; the constructor also accepts the numeric enum values 0 and 1.
- `PhysicalProperties` enforces the documented ranges: density `0.01..100`,
  friction `0..2`, elasticity `0..1`, and both weights `0..100`. NaN and
  out-of-range values raise. The storage value's hidden `AcousticAbsorption`
  field is not part of the public datatype: the constructor leaves it at the
  documented `1.0` default, and a file-loaded value keeps whatever it stored.

## Fields and methods

Fields are read-only. Assigning to one raises. Unknown fields read as `nil`.

| Datatype | Fields | Methods |
|---|---|---|
| `Vector3` | `X`, `Y`, `Z`, `x`, `y`, `z`, `Magnitude`, `magnitude`, `Unit`, `unit` | `Abs`, `Ceil`, `Floor`, `Sign`, `Dot`, `Cross`, `Angle(other, axis?)`, `FuzzyEq(other, epsilon?)`, `isClose`, `Lerp(goal, alpha)`, `lerp`, `Max(others…)`, `Min(others…)` |
| `Vector2` | `X`, `Y`, `x`, `y`, `Magnitude`, `magnitude`, `Unit`, `unit` | `Abs`, `Ceil`, `Floor`, `Sign`, `Dot`, `Cross`, `Angle(other, isSigned?)`, `FuzzyEq`, `Lerp`, `lerp`, `Max`, `Min` |
| `Vector2int16` | `X`, `Y`, `x`, `y` | none |
| `Vector3int16` | `X`, `Y`, `Z`, `x`, `y`, `z` | none |
| `CFrame` | `Position`, `X`, `Y`, `Z`, `Rotation`, `RightVector`, `UpVector`, `LookVector` | `Inverse`, `Lerp(goal, alpha)`, `ToWorldSpace`, `ToObjectSpace`, `PointToWorldSpace`, `PointToObjectSpace`, `VectorToWorldSpace`, `VectorToObjectSpace`, `ToEulerAnglesXYZ`, `ToEulerAnglesYXZ`, `ToOrientation`, `ToAxisAngle`, `AngleBetween`, `FuzzyEq(other, epsilon?)`, `GetComponents`, `Orthonormalize` |
| `Color3` | `R`, `G`, `B` | `ToHSV`, `ToHex`, `Lerp(goal, alpha)`, `lerp` |
| `BrickColor` | `Number`, `Name`, `Color` | none |
| `UDim` | `Scale`, `Offset` | `Lerp(goal, alpha)`, `lerp` |
| `UDim2` | `X`, `Y`, `Width`, `Height` | `Lerp(goal, alpha)`, `lerp` |
| `Rect` | `Min`, `Max`, `Width`, `Height` | none |
| `Ray` | `Origin`, `Direction`, `Unit` | `ClosestPoint(point)`, `Distance(point)` |
| `Region3` | `CFrame`, `Size` | `ExpandToGrid(resolution)` |
| `Region3int16` | `Min`, `Max` | none |
| `NumberRange` | `Min`, `Max` | none |
| `NumberSequence` | `Keypoints` | none |
| `NumberSequenceKeypoint` | `Time`, `Value`, `Envelope` | none |
| `ColorSequence` | `Keypoints` | none |
| `ColorSequenceKeypoint` | `Time`, `Value` | none |
| `Faces` | `Right`, `Top`, `Back`, `Left`, `Bottom`, `Front` | none |
| `Axes` | `X`, `Y`, `Z` | none |
| `Font` | `Family`, `Weight`, `Style` | none |
| `PhysicalProperties` | `Density`, `Friction`, `Elasticity`, `FrictionWeight`, `ElasticityWeight` | none |

Static helpers on the constructor tables:

| Helper | Behaviour |
|---|---|
| `Vector3.FromAxis("X"/"Y"/"Z")`, `Vector3.fromAxis` | Unit vector along the named axis. |
| `Vector3.FromNormalId("Top")`, `Vector3.fromNormalId` | Unit vector along the face normal. |
| `Vector3.max(a, b, …)`, `Vector3.min(a, b, …)` | Component-wise fold; at least one argument. |
| `Vector2.max(a, b, …)`, `Vector2.min(a, b, …)` | Same for two components. |
| `Vector3.zero`, `one`, `xAxis`, `yAxis`, `zAxis` | Shared constant userdata. |
| `Vector2.zero`, `one`, `xAxis`, `yAxis` | Shared constant userdata. |
| `CFrame.identity` | Shared identity userdata. |

`Angle` on `Vector3` uses the axis argument only for the sign; the angle's
magnitude comes from the plane of the two vectors. `Vector2:Angle` treats a
truthy second argument as the signed form. `FuzzyEq`, `Lerp` and their
lower-case aliases follow the rules in the math specs; `Vector3:FuzzyEq`
compares with the receiver-scaled tolerance and is not symmetric, while
`Vector2:FuzzyEq` uses an absolute tolerance.

`Keypoints` builds a new one-based Lua array of keypoint userdata on every
read. Mutating that array does not change the sequence.

## Tostring formats

Floats print with Rust's shortest round-trip `f32` formatting, using `-0` for
negative zero and `NaN`/`inf`/`-inf` for non-finite values. Integer vector
components print through their `f32` value.

| Datatype | Format | Example |
|---|---|---|
| `Vector2` | `x, y` | `3, 4` |
| `Vector3` | `x, y, z` | `1, 2, 3` |
| `Vector2int16` | `x, y` | `1, -2` |
| `Vector3int16` | `x, y, z` | `1, -2, -32768` |
| `CFrame` | twelve components, same order as `GetComponents` | `0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1` |
| `Color3` | `r, g, b` | `1, 0.5019608, 0` |
| `BrickColor` | the palette name | `White` |
| `UDim` | `{scale, offset}` | `{0.5, 10}` |
| `UDim2` | `{xScale, xOffset}, {yScale, yOffset}` | `{0.5, 10}, {0.25, 20}` |
| `Rect` | `minX, minY, maxX, maxY` | `10, 20, 110, 70` |
| `Ray` | `{origin}, {direction}` | `{0, 0, 0}, {10, 0, 0}` |
| `Region3` | `{min}, {max}` | `{0, 0, 0}, {4, 2, 6}` |
| `Region3int16` | `{min}, {max}` | `{0, 0, -3}, {4, 4, 4}` |
| `NumberRange` | `min, max` | `1, 3` |
| `NumberSequence` | keypoints joined by `; `, each as `time value envelope` | `0 0 0; 1 1 0` |
| `NumberSequenceKeypoint` | `time, value, envelope` | `0.5, 2, 0.25` |
| `ColorSequence` | keypoints joined by `; `, each as `time r g b` | `0 1 0 0; 1 1 1 1` |
| `ColorSequenceKeypoint` | `time, r, g, b` | `0.5, 1, 0, 0` |
| `Faces` | enabled face names in the order Right, Top, Back, Left, Bottom, Front, joined by `, ` | `Top, Left` |
| `Axes` | enabled axis names in the order X, Y, Z, joined by `, ` | `X, Z` |
| `Font` | `family, weight, style` | `rbxasset://fonts/families/SourceSansPro.json, 700, Italic` |
| `PhysicalProperties` | `density, friction, elasticity, frictionWeight, elasticityWeight` | `0.7, 0.3, 0.5, 1, 1` |

The formats for the ranges, sequences, keypoints, `Faces`, `Axes`, `Font` and
`PhysicalProperties` are this project's choice; see open questions.

## Equality

`==` compares values, never identity. Both operands must be userdata of the
same datatype; the comparison returns `false` otherwise.

| Datatype | Equality |
|---|---|
| All four vector types | Exact per-component equality. |
| `CFrame` | All twelve stored values exactly equal. |
| `Color3` | Exact channel equality. |
| `BrickColor` | Equal palette code, including undocumented codes. |
| `UDim`, `UDim2`, `Rect` | Exact fields and corners. |
| `Ray`, `Region3`, `Region3int16` | Exact stored vectors. |
| `NumberRange` | Exact endpoints. |
| `NumberSequence`, `ColorSequence` | Same number of keypoints and all keypoint fields exactly equal, including order and duplicate times. |
| `NumberSequenceKeypoint`, `ColorSequenceKeypoint` | Exact fields. |
| `Faces`, `Axes` | All booleans equal. |
| `Font` | Family, weight, style and cached face id all equal. |
| `PhysicalProperties` | All five `f32` values equal. |

Because storage is `f32`, equality follows IEEE rules: `NaN` never equals
anything, and `-0.0` equals `+0.0`.

## Arithmetic

Unsupported operand combinations raise instead of returning `nil`. The error
message names the operation and the offending type, for example
`Vector3 arithmetic does not support a string operand`. Under `pcall` the
message is an error object whose `tostring` starts with `runtime error:` and
contains the message and a traceback. Tests match substrings.

| Left | Operator | Right | Result |
|---|---|---|---|
| `Vector3` | `+ - * /` | `Vector3` or number | Component-wise; a number applies to every component. |
| number | `+ - * /` | `Vector3` | Number combined with each component in that order. |
| `Vector3` | `//` | `Vector3` or number | Component-wise floor division. |
| `Vector3` | unary `-` | — | Component negation. |
| `Vector2` | `+ - * /` | `Vector2` or number | Component-wise. |
| number | `+ - * /` | `Vector2` | Number combined with each component. |
| `Vector2` | `//` | `Vector2` or number | Component-wise floor division (extension; see open questions). |
| `Vector2` | unary `-` | — | Component negation. |
| `Vector2int16`, `Vector3int16` | `+ -` | same type | Component-wise wrapping. |
| `Vector2int16`, `Vector3int16` | `*` | same type | Component-wise wrapping. |
| `Vector2int16`, `Vector3int16` | `*` | number, either side | Convert each component, multiply in `f32`, truncate toward zero, wrap. |
| `Vector2int16`, `Vector3int16` | `/` | same type | Component-wise floor division; a zero component raises. |
| `Vector2int16`, `Vector3int16` | `/` | number | Divide each component, truncate toward zero; zero raises. |
| `Color3` | `+ - * /` | `Color3` or number, either side | Component-wise channel arithmetic, no clamping. |
| `UDim`, `UDim2` | `+ -` | same type | Component-wise; scale in `f32`, offset in wrapping `i32`. |
| `CFrame` | `*` | `CFrame` | Frame composition. |
| `CFrame` | `*` | `Vector3` | Point transform (rotation and position). |
| `CFrame` | `+ -` | `Vector3` | World-space translation of the position. |

The int16 types have no unary minus, and no `+ - * /` mixing of the two
int16 vector widths. `Color3` has no unary minus. `UDim` and `UDim2` have no
scalar arithmetic. Other datatypes have no arithmetic metamethods, so Lua
raises its own "attempt to perform arithmetic" error.

## Variant conversion

`variant_to_lua` converts a property value into the value scripts see;
`lua_to_variant` converts script input back into the variant type a property
expects. Both are host-internal.

### To Lua

| Variant | Lua value |
|---|---|
| `Bool` | boolean |
| `Int32`, `Int64` | integer number |
| `Float32`, `Float64` | number; `f32` is widened exactly |
| `String`, `ProtectedString`, `ContentId`, `SharedString`, `BinaryString` | string (bytes preserved) |
| `Content.None` | `nil` |
| `Content.Uri` | string |
| `Content.Object` | unsupported; raises |
| `Enum` | integer number |
| `SecurityCapabilities` | integer number (the `u64` bit pattern) |
| `Color3uint8` | `Color3` userdata, channels divided by 255 |
| Every datatype in scope | userdata of the matching type |
| `OptionalCFrame.None`, `PhysicalProperties(None)`, `Ref(None)` | `nil` |
| `Ref(Some)` | unsupported; raises (the core owns instances) |
| `Tags`, `Attributes`, `UniqueId` | unsupported; raises |

### From Lua

| Expected variant | Accepted Lua value |
|---|---|
| `Bool` | boolean only |
| `Int32`, `Int64` | integer or number with Luau's saturating conversion: truncate toward zero, saturate at the target width (`Int32` at `i32`, `Int64` at `i64`), `NaN` becomes zero, infinities saturate. A property write never raises for a finite-width overflow (`ScreenGui.DisplayOrder = math.huge` asks for the largest int) |
| `Float32`, `Float64` | number or integer |
| `String`, `ProtectedString`, `ContentId` | UTF-8 string; invalid UTF-8 raises |
| `BinaryString`, `SharedString` | any string, bytes preserved |
| `Content` | `nil` for none, string for a URI |
| `Enum` | integer in `u32` range |
| `SecurityCapabilities` | integer reinterpreted as the `u64` bit pattern |
| `Color3uint8` | `Color3` userdata; channels clamp to `0..1`, multiply by 255, round half away from zero |
| `Color3`, `CFrame`, vectors, ranges, sequences, keypoints, geometry, `Faces`, `Axes`, `BrickColor`, `Font` | userdata of that exact datatype |
| `OptionalCFrame` | `nil` or `CFrame` userdata |
| `PhysicalProperties` | `nil` for material defaults, or `PhysicalProperties` userdata |
| `Ref` | `nil` only |
| `Tags`, `Attributes`, `UniqueId` | unsupported; raises |

A mismatch produces a `DatatypeError`; the Lua-facing wrappers turn it into a
runtime error. Primitive conversion never panics, including for huge floats,
NaN, infinities and invalid UTF-8. The saturating integer conversion is the
behaviour the virtual-cursor CoreScript depends on: it assigns `math.huge` to a
`ScreenGui.DisplayOrder` `Int32`, which must become the largest int rather than
raise (`docs/spec/corescripts-runtime.md` section 13.2).

## Test vectors

All comparisons use the stated tolerance or exact equality. The math specs
list the full arithmetic vectors; the table below spot-checks them through
the Lua boundary.

### Construction, fields and constants

| Expression | Expected |
|---|---|
| `Vector3.new(1, 2, 3)` | `X=1`, `Y=2`, `Z=3`, `Magnitude≈√14` |
| `Vector3.new()`, `Vector2.new()` | zero vectors |
| `Vector3.new(Vector3int16.new(1, 2, 3))` | zero vector (documented coercion) |
| `Vector3.one`, `Vector2.one` | all ones |
| `Vector3.FromNormalId("Front")` | `(0, 0, -1)` |
| `CFrame.new().GetComponents()` | `0,0,0, 1,0,0, 0,1,0, 0,0,1` |
| `CFrame.Angles(0, π/2, 0)` matrix | `0,0,1, 0,1,0, -1,0,0` row-major |
| `Color3.fromRGB(255, 128, 0)` | `(1, 128/255, 0)` |
| `BrickColor.new(1)` | `Number=1`, `Name="White"` |
| `UDim.new(0.5, 10.7)` | `Scale=0.5`, `Offset=10` |
| `UDim2.fromOffset(100, 40)` | `(0, 100)` per axis |
| `Rect.new(Vector2.new(110, 70), Vector2.new(10, 20))` | `Min=(10,20)`, `Max=(110,70)` |
| `Ray.new(Vector3.zero, Vector3.new(10, 0, 0)).Unit.Direction` | `(1, 0, 0)` |
| `Region3.new(Vector3.zero, Vector3.new(4, 2, 6)).Size` | `(4, 2, 6)` |
| `NumberRange.new(1, 3)` | `Min=1`, `Max=3` |
| `NumberSequence.new(3).Keypoints` | two keypoints, both value 3 |
| `ColorSequence.new(Color3.new(1, 0, 0)).Keypoints` | two red keypoints |
| `Faces.new("Top", "Left")` | Top and Left true, others false |
| `Axes.new("Top", "Right")` | X and Y true, Z false |
| `Font.new("x")` | weight 400, style `Normal` |
| `PhysicalProperties.new(0.7, 0.3, 0.5)` | weights 1 |

### Arithmetic and methods

| Expression | Expected |
|---|---|
| `Vector3.new(1,2,3):Dot(Vector3.one)` | `6` |
| `Vector3.new(1,2,3):Cross(Vector3.yAxis)` | `(-3, 0, 1)` |
| `Vector3.new(7,-1,5) // 2` | `(3, -1, 2)` |
| `Vector3.new(7,-1,5) // Vector3.new(2,2,2)` | `(3, -1, 2)` |
| `Vector2.new(1,2):Cross(Vector2.new(3,4))` | `-2` |
| `Vector2.new(0,1):Angle(Vector2.xAxis, true)` | `-π/2` |
| `Vector3.new(1,2,3):Lerp(Vector3.new(2,4,6), 0.5)` | `(1.5, 3, 4.5)` |
| `Vector3.new(20,0,0):FuzzyEq(Vector3.zero, 1)` | `true` |
| `Vector3.zero:FuzzyEq(Vector3.new(20,0,0), 1)` | `false` |
| `CFrame.Angles(0, π/2, 0) * Vector3.xAxis` | `(0, 0, -1)` |
| `(CFrame.new(1,2,3) + Vector3.yAxis).Position` | `(1, 3, 3)` |
| `CFrame.new(1,2,3):Inverse().Position` | `(-1, -2, -3)` |
| `CFrame.identity:AngleBetween(CFrame.Angles(0, π/2, 0))` | `π/2` |
| `Color3.new(1,1,1):Lerp(Color3.new(0,0,0), 0.5)` | `(0.5, 0.5, 0.5)` |
| `Color3.new(1,0,0) + Color3.new(0,1,0)` | `(1, 1, 0)` |
| `UDim.new(0.25, 40) + UDim.new(0.5, -10)` | `(0.75, 30)` |
| `UDim2.fromOffset(100, 50):Lerp(UDim2.fromScale(1, 1), 0.5)` | `(0.5, 50)`, `(0.5, 25)` |
| `Ray.new(Vector3.zero, Vector3.new(10,0,0)):ClosestPoint((4,3,0))` | `(4, 0, 0)` |
| `Region3.new((0,0,0),(4,2,6)):ExpandToGrid(4)` | `(0,0,0)`, `(4,4,8)` |
| `Vector3int16.new(32767,0,0) + Vector3int16.new(1,0,0)` | `(-32768, 0, 0)` |
| `Vector3int16.new(-7,0,0) / 2` | `(-3, 0, 0)` |

### Tostring and `typeof`

| Expression | Expected |
|---|---|
| `tostring(Vector3.new(1, 2, 3))` | `1, 2, 3` |
| `tostring(CFrame.new())` | `0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1` |
| `tostring(Color3.fromRGB(255, 128, 0))` | `1, 0.5019608, 0` |
| `tostring(UDim.new(0.5, 10))` | `{0.5, 10}` |
| `tostring(UDim2.new(0.5, 10, 0.25, 20))` | `{0.5, 10}, {0.25, 20}` |
| `tostring(Rect.new(10, 20, 110, 70))` | `10, 20, 110, 70` |
| `tostring(BrickColor.new(1))` | `White` |
| `tostring(Faces.new("Top", "Left"))` | `Top, Left` |
| `tostring(Axes.new("X", "Front"))` | `X, Z` |
| `tostring(NumberSequence.new(3))` | `0 3 0; 1 3 0` |
| `typeof(Vector3.new())` | `Vector3` |
| `typeof(PhysicalProperties.new(0.7, 0.3, 0.5))` | `PhysicalProperties` |

### Errors

| Call | Result |
|---|---|
| `pcall(NumberRange.new, 3, 1)` | failure |
| `pcall(NumberSequence.new, {})` | failure (`TooFewKeypoints`) |
| `pcall(ColorSequenceKeypoint.new, 0.5, Color3.new(1.5, 0, 0))` | failure (`ColorOutOfRange`) |
| `pcall(BrickColor.new, "No such colour")` | failure |
| `pcall(Color3.fromHex, "ggg")` | failure |
| `pcall(PhysicalProperties.new, 0, 0.3, 0.5)` | failure (density range) |
| `pcall(function() return Vector3.zero + "x" end)` | failure containing `Vector3` |
| `pcall(function() return CFrame.new() * 2 end)` | failure containing `CFrame` |
| `pcall(function() v.X = 5 end)` | failure (read-only field) |

## Open questions

1. **Exact engine `tostring` formats.** The engine's own formatting for
   sequences, keypoints, ranges, `Faces`, `Axes`, `Font` and
   `PhysicalProperties` is not documented. This project uses the table above.
   Numeric components use Rust's shortest round-trip `f32` formatting, which
   can differ from the engine in exponent style and digit count.
2. **Read-only constructor tables.** The engine's datatype tables may be
   frozen. This host installs writable tables; scripts can replace
   constructors. Should the host freeze them and raise on assignment?
3. **Enum arguments.** `Vector3.FromAxis`, `Vector3.FromNormalId`, `Faces.new`
   and `Axes.new` take strings here because `EnumItem` userdata is not wired
   in yet. Once reflection owns `Axis` and `NormalId`, they should accept
   enum items and probably reject strings.
4. **`Vector2` number-on-left arithmetic and `//`.** `math-vectors.md` records
   both as unverified extensions. This host supports them for symmetry with
   `Vector3`.
5. **Whole-vector constructor coercion.** `math-vectors.md` documents that
   `Vector3.new(int16Vector)` is the zero vector. This host applies the same
   zero coercion to every userdata argument of a numeric vector constructor
   and raises for strings and other non-numeric values. Whether the engine
   also coerces numeric strings or tables is not known.
6. **`Color3` arithmetic.** The `Color3` reference does not spell out the
   operator set. This host implements component-wise `+ - * /` with a
   `Color3` or a number on either side and does not clamp the result.
7. **`Color3:ToHex` out-of-range colours.** `math-color-udim.md` records that
   older engine builds raised for out-of-range colours while the current
   reference promises a parseable result. This host clamps before rounding.
8. **`Font.Style` representation.** The engine exposes an `Enum.FontStyle`.
   This host stores the style as the string `Normal` or `Italic` because enum
   userdata is not available; the constructor accepts either the string or
   the numeric enum value.
9. **`PhysicalProperties` validation.** The documented ranges are enforced
   here. The public reference may also allow defaults for missing arguments;
   this host requires density, friction and elasticity and defaults both
   weights to 1.
10. **Error value type.** Errors raised from Rust callbacks reach `pcall` as
    mlua error objects. `tostring` contains the message and a traceback, but
    the value's Lua type is not `string`. The engine usually raises strings;
    matching that would require raising Lua string errors from every method.
11. **`Font` equality and cached faces.** `Font` comparison includes the
    cached face asset id. Scripts cannot set that field, but a font loaded
    from a file could differ from an identical script-created font.
12. **Unsupported variants.** `Ref(Some)`, `Content.Object`, `UniqueId`,
    `Tags` and `Attributes` have no representation in this module. The core
    owns instances and must convert those paths itself.
13. **`SecurityCapabilities` conversion.** The bit pattern is exposed as a
    signed Lua integer; negative input to `lua_to_variant` is reinterpreted
    as the corresponding `u64` bits. A property path that requires a
    non-negative capability value would need its own check.
14. **`NumberSequence` and `ColorSequence` evaluation.** The datatype layer
    exposes construction, validation, equality and `Keypoints` only; sampling
    envelopes and values remains owned by the consumer, as recorded in
    `math-color-udim.md`.
