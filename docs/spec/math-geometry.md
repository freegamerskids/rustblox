# Geometry helpers and the brick-colour palette

## Scope

This spec covers the geometry value types in `rbx-math` that are not vectors or
frames, plus the named brick-colour palette:

- `Ray`, including `Unit`, `ClosestPoint` and `Distance`;
- `Region3`, including `CFrame`, `Size` and `ExpandToGrid`;
- `Region3int16`;
- `Faces` and `Axes`, with the local `NormalId` and `Axis` stand-in enums;
- `BrickColor`, including the full documented palette, lookup by code and by
  name, `Color`, palette index and the closest-colour constructor.

It does not cover vector arithmetic, `CFrame` construction, serialization of
these values, or the engine-side behaviour that consumes them (part physics,
terrain voxels, handles and so on).

Rust API names use `snake_case`. The relevant Luau names map as follows:

- `Ray.new(origin, direction)`, `Ray.Unit`, `Ray:ClosestPoint(p)` and
  `Ray:Distance(p)` become `Ray::new`, `Ray::unit`, `Ray::closest_point` and
  `Ray::distance`;
- `Region3.new(min, max)`, `Region3.CFrame`, `Region3.Size` and
  `Region3:ExpandToGrid(r)` become `Region3::new`, `Region3::cframe`,
  `Region3::size` and `Region3::expand_to_grid`;
- `Faces.new(...)` becomes `Faces::new` over an iterator of [`NormalId`];
- `Axes.new(...)` becomes `Axes::new` over an iterator of [`Axis`], and
  `Axes::from_normal_ids` covers the constructor form that accepts faces;
- `BrickColor.new(...)` becomes `BrickColor::from_number`,
  `BrickColor::from_name`, `BrickColor::from_rgb` and
  `BrickColor::closest_color`; the properties `Number`, `Name`, `Color` and
  the palette lookup become `number`, `name`, `color` and `palette`.

## Sources

Official documentation:

- Roblox Creator Documentation, `Ray` API reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/Ray>
- Roblox Creator Documentation, `Region3` API reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/Region3>
- Roblox Creator Documentation, `Region3int16` API reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/Region3int16>
- Roblox Creator Documentation, `Faces` API reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/Faces>
- Roblox Creator Documentation, `Axes` API reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/Axes>
- Roblox Creator Documentation, `NormalId` and `Axis` enums:
  <https://create.roblox.com/docs/reference/engine/enums/NormalId> and
  <https://create.roblox.com/docs/reference/engine/enums/Axis>
- Roblox Creator Documentation, `BrickColor` API reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/BrickColor>

### BrickColor palette attribution

The palette numbers, names and RGB triples are factual data taken from the
Roblox Creator Documentation page "BrickColor"
(<https://create.roblox.com/docs/reference/engine/datatypes/BrickColor>),
retrieved 2026-12-10. That documentation is © Roblox Corporation and is
licensed under Creative Commons Attribution 4.0 International (CC BY 4.0):
<https://creativecommons.org/licenses/by/4.0/>. The implementation rewrites
the factual palette rows as an original Rust data structure; no documentation
prose is copied. The palette is used only to reproduce observable engine data,
without implying endorsement by the licensor.

The page's table lists 208 colours. Exactly 128 of them carry a zero-based
Studio palette index, covering indices `0..=127`; the remaining rows are
colours that the engine accepts by number or name but does not place in the
Studio picker. The implementation rewrites those factual rows as an original
Rust data table; no documentation prose is reproduced.

## Behaviour

### Ray

A `Ray` stores an `origin` and a `direction` exactly as supplied; the
direction is not normalized at construction and may have any length.

**Unit.** `ray.unit()` returns the same origin and the direction divided by its
magnitude. The result has length one for a non-zero direction. A zero-length
direction has no unit vector, so every direction component becomes `NaN`; the
public datatype page does not state this case, but it follows the documented
`Vector3.Unit` behaviour.

**Closest point.** `ray.closest_point(point)` projects `point` onto the
infinite line through `origin` along `direction` and clamps the parameter to
the forward half-line:

```
offset = point - origin
t      = offset dot direction / (direction dot direction)
result = origin + direction * max(t, 0)
```

The public `Ray:ClosestPoint` page warns that the ray "must" be a unit ray,
but its own example constructs a ray with direction `(10,0,0)` and expects
`ClosestPoint(4,3,0) = (4,0,0)`, which requires the denominator above. This
spec therefore follows the observable example, not the warning: any non-zero
direction projects correctly, and a point behind the origin returns the
origin exactly. A zero direction leaves the result undefined.

**Distance.** `ray.distance(point)` is the length of
`point - ray.closest_point(point)`. For a point behind the origin this measures
from the origin rather than from the infinite line. A zero direction leaves
the result undefined.

### Region3

A `Region3` stores its two corners verbatim. The order of the corners matters:
swapping them negates every component of `Size`.

**CFrame.** `region.cframe()` is the identity-rotation frame at
`(min + max) / 2`. The rotation is always identity because the region is
axis-aligned. The midpoint formula works the same way for reversed bounds.

**Size.** `region.size()` is `max - min`. Components can be negative when
`min` exceeds `max`.

**ExpandToGrid.** `region.expand_to_grid(resolution)` rounds each minimum
component down and each maximum component up to the nearest multiple of
`resolution`:

```
min' = floor(min / resolution) * resolution
max' = ceil(max / resolution) * resolution
```

Rounding is toward negative infinity for the minimum and toward positive
infinity for the maximum, so the result contains the original region for any
finite positive `resolution`; it is never smaller. The documentation requires
`resolution` to be positive. Zero, negative and non-finite values are
undefined; this crate applies the formula directly rather than validating it.

### Region3int16

The public datatype page defines only the two `Vector3int16` bounds, the
constructor and the properties `Min` and `Max`. It explicitly states that the
datatype "features no functions or operations". This crate therefore adds no
`CFrame`, `Size` or `ExpandToGrid` methods to `Region3int16`; callers compute a
center or size by converting the bounds, exactly as the documentation's
example does.

### Faces and the local normal/axis enums

`Faces` is a set of six independent booleans:

| Field | Direction | Engine `NormalId` |
| --- | --- | --- |
| `right` | `+X` | `Right` |
| `top` | `+Y` | `Top` |
| `back` | `+Z` | `Back` |
| `left` | `-X` | `Left` |
| `bottom` | `-Y` | `Bottom` |
| `front` | `-Z` | `Front` |

`Faces::new(normal_ids)` enables exactly the listed faces and leaves every
other field `false`. An empty iterator produces the all-`false` set, matching
`Faces.new()` with no arguments. Duplicate identifiers are harmless. The
engine silently ignores values that are not a `NormalId`; the Rust constructor
takes the typed `NormalId` enum, so invalid values cannot be represented.

Because the reflection enum database is not wired into `rbx-math` yet, the
crate defines `NormalId` and `Axis` locally. Their variant names and
directions match the engine enums; their numeric discriminants are not part of
this contract.

### Axes

`Axes` stores three independent booleans `x`, `y` and `z`. `Axes::new` enables
the listed axes and leaves the rest `false`; an empty iterator produces the
all-`false` value. Each axis represents both faces whose normal lies on it:

| Axis | Faces |
| --- | --- |
| `X` | `Left` and `Right` |
| `Y` | `Bottom` and `Top` |
| `Z` | `Front` and `Back` |

`Axes::from_normal_ids` converts each face with `NormalId::axis` and then
enables that axis, so `Axes::from_normal_ids([Top, Right])` equals
`Axes { x: true, y: true, z: false }`. The engine's single constructor accepts
either enum in one argument list; Rust has no mixed-type tuple, so the two
input shapes are separate constructors here.

### BrickColor

**Storage and unknown codes.** `BrickColor` stores only its `u16` code. Codes
that the documentation does not list are preserved verbatim, so a value read
from a file can be written back unchanged. The documented constructor
substitutes "Medium stone grey" (code 194) for an unrecognised code; this
crate exposes that fallback as `BrickColor::DEFAULT` and applies it in the
display accessors rather than in `from_number`. `lookup(number)` returns
`None` for an undocumented code.

**Lookup by name.** `from_name(name)` compares names exactly and
case-sensitively and returns `None` when no row matches. The published table
contains four duplicated names: "Gold" appears as codes 127 and 333, "Rust" as
216 and 345, "Lilac" as 219 and 321, and "Deep orange" as 1005 and 1017.
Name lookup resolves each duplicate to the first row in the table, which is
the row with the lowest code.

**Color and name.** `color()` builds a `Color3` from the row's three stored
bytes, each divided by 255. `name()` returns the row's documented name. Both
accessors return the fallback row's values for an unknown code. `BrickColor`
equality and hashing compare only the code.

**Palette index.** `palette_index()` returns the zero-based Studio index when
the documentation lists one for the row, and `None` otherwise. `palette(index)`
performs the inverse lookup for `0..=127`. The engine raises an error for an
out-of-range index; the Rust API represents that as `None`.

**Closest colour.** `BrickColor::closest_color(color)` and
`BrickColor::from_rgb(r, g, b)` search every documented row, not only the 128
Studio palette entries. The distance is the sum of the absolute differences of
the three channels, as the documentation specifies for `BrickColor.new` with
RGB or `Color3` input. The first row with the smallest distance wins, so ties
resolve to the lowest code. A `NaN` channel never compares as a smaller
distance, so a non-finite input resolves to the first row, "White". Channels
are not clamped or rounded.

## Test vectors

Comparisons use an absolute tolerance of `1e-5` for computed floats. Colours
are compared as exact `f32` values produced by dividing the documented bytes by
255.

### Ray

Let `ray = Ray::new((0,0,0), (10,0,0))`.

| ID | Expression | Expected |
| --- | --- | --- |
| R1 | `ray.unit().direction` | `(1, 0, 0)` |
| R2 | `ray.unit().origin` | `(0, 0, 0)` |
| R3 | `ray.closest_point((4,3,0))` | `(4, 0, 0)` |
| R4 | `ray.closest_point((-5,2,0))` | `(0, 0, 0)` |
| R5 | `ray.distance((4,3,0))` | `3` |
| R6 | `ray.distance((4,0,0))` | `0` |
| R7 | `ray.distance((-5,2,0))` | `sqrt(29)`, approximately `5.3851647` |
| R8 | `Ray::new((1,2,3),(0,0,0)).unit().direction` | non-finite (`NaN`) |

### Region3

| ID | Expression | Expected |
| --- | --- | --- |
| G1 | `Region3::new((0,0,0),(4,2,6)).size()` | `(4, 2, 6)` |
| G2 | `Region3::new((0,0,0),(4,2,6)).cframe()` | position `(2,1,3)`, identity rotation |
| G3 | `Region3::new((4,2,6),(0,0,0)).size()` | `(-4, -2, -6)` |
| G4 | `Region3::new((4,2,6),(0,0,0)).cframe().position()` | `(2, 1, 3)` |
| G5 | `Region3::new((0,0,0),(4,2,6)).expand_to_grid(2.0)` | min `(0,0,0)`, max `(4,2,6)` |
| G6 | `Region3::new((0,0,0),(4,2,6)).expand_to_grid(4.0)` | min `(0,0,0)`, max `(4,4,8)` |
| G7 | `Region3::new((-1.5,2.2,-0.1),(3.1,4.0,5.5)).expand_to_grid(2.0)` | min `(-2,2,-2)`, max `(4,4,6)` |
| G8 | `Region3::default().size()` | `(0, 0, 0)` |

`Region3int16::new((0,0,-3),(4,4,4))` stores those exact bounds; the docs
define no operations, so no separate method vectors exist for it.
`Region3int16::default()` has both bounds at zero.

### Faces and Axes

| ID | Expression | Expected |
| --- | --- | --- |
| F1 | `Faces::new([Top, Left])` | `top` and `left` true; all other fields false |
| F2 | `Faces::new([])` | `Faces::default()`, all false |
| F3 | `Faces::new([Front, Front])` | equal to `Faces::new([Front])` |
| F4 | `NormalId::Front.axis()` | `Axis::Z` |
| F5 | `Axes::new([X, Z])` | `x` and `z` true, `y` false |
| F6 | `Axes::new([])` | `Axes::default()`, all false |
| F7 | `Axes::from_normal_ids([Top, Right])` | `x` and `y` true, `z` false |
| F8 | `NormalId::Right`, `Left`, `Top`, `Bottom`, `Back`, `Front` map to axes | `X`, `X`, `Y`, `Y`, `Z`, `Z` |

### BrickColor

Selected palette rows, showing the fields that the implementation table must
contain:

| Number | Name | RGB (0-255) | Palette index |
| --- | --- | --- | --- |
| 1 | White | 242, 243, 243 | 87 |
| 21 | Bright red | 196, 40, 28 | 68 |
| 127 | Gold | 220, 188, 129 | none |
| 194 | Medium stone grey | 163, 162, 165 | 123 |
| 333 | Gold | 239, 184, 56 | 70 |
| 1003 | Really black | 17, 17, 17 | 127 |
| 1005 | Deep orange | 255, 176, 0 | 57 |
| 1017 | Deep orange | 255, 175, 0 | none |

The full table has 208 rows with strictly increasing codes and 128 distinct
palette indices covering `0..=127`; the implementation tests assert both
properties directly against the static table.

| ID | Expression | Expected |
| --- | --- | --- |
| B1 | `BrickColor::from_number(1).name()` | `"White"` |
| B2 | `BrickColor::from_number(1).color()` | `Color3::from_rgb(242,243,243)` |
| B3 | `BrickColor::from_number(1).palette_index()` | `Some(87)` |
| B4 | `BrickColor::from_name("White")` | `Some(BrickColor::from_number(1))` |
| B5 | `BrickColor::lookup(1)` | `Some(BrickColor::from_number(1))` |
| B6 | `BrickColor::lookup(4)` | `None` |
| B7 | `BrickColor::from_name("white")` | `None` (case-sensitive) |
| B8 | `BrickColor::from_name("Gold")` | code 127 (first duplicate) |
| B9 | `BrickColor::from_name("Rust")`, `"Lilac"`, `"Deep orange"` | codes 216, 219, 1005 |
| B10 | `BrickColor::palette(0)` | code 141, "Earth green" |
| B11 | `BrickColor::palette(70)` | code 333, "Gold" |
| B12 | `BrickColor::palette(127)` | code 1003, "Really black" |
| B13 | `BrickColor::palette(128)`, `palette(255)` | `None` |
| B14 | `BrickColor::from_number(2).palette_index()` | `None` |
| B15 | `BrickColor::from_number(9999)` | field `number == 9999`, `name() == "Medium stone grey"`, `color() == from_rgb(163,162,165)`, `palette_index() == None`, `lookup(9999) == None` |
| B16 | `BrickColor::closest_color(Color3::new(1,0,0))` | code 1004, "Really red" |
| B17 | `BrickColor::closest_color(Color3::from_rgb(255,255,255))` | code 1001, "Institutional white" |
| B18 | `BrickColor::from_rgb(0.502, 0.734, 0.859)` | code 11, "Pastel Blue" |
| B19 | `BrickColor::from_rgb(0, 1, 0)` | code 1020, "Lime green" |
| B20 | `BrickColor::from_rgb(0, 0, 0)` | code 1003, "Really black" |
| B21 | `BrickColor::from_rgb(163/255, 162/255, 165/255)` | code 194, "Medium stone grey" |
| B22 | `BrickColor::closest_color(Color3::new(NaN, 0, 0))` | code 1 ("White"), the first row |

## Open questions

1. **Closest-colour ties.** The documentation defines the distance but not
   the tie-break. This crate keeps the first row in code order. The engine may
   scan its palette in a different order.
2. **Closest colour with non-finite channels.** The docs do not define `NaN`
   or infinity. This crate's strict-`<` scan leaves the first row selected.
3. **Duplicate palette names.** The published table has four names shared by
   two codes each. The docs do not say which one `BrickColor.new(name)`
   returns. This crate picks the lowest code.
4. **Invalid numeric codes.** The docs say `BrickColor.new(number)` returns
   "Medium stone grey" for an invalid code, but do not say whether the stored
   number is rewritten to 194. This crate preserves the raw number in
   `from_number` and applies the fallback only in display accessors, so
   serialization round trips are lossless.
5. **Colours outside the Studio palette.** The table leaves the palette index
   blank for those rows. This crate returns `None`; whether the engine has a
   hidden index for them is unknown.
6. **Out-of-range `BrickColor.palette`.** The docs say the engine throws an
   error. This crate returns `None` instead of modelling a script error.
7. **`Ray:ClosestPoint` unit warning.** The page says the ray must be unit,
   but its example uses a non-unit ray and expects the full projection. This
   crate uses the projection formula that matches the example.
8. **`Ray.Unit` with a zero direction.** The docs do not define it. This crate
   inherits `Vector3.Unit` and returns `NaN` components.
9. **`Ray:ClosestPoint` and `Distance` with a zero direction.** Undefined by
   the docs and by this crate; the arithmetic produces `NaN`.
10. **`Region3:ExpandToGrid` with a non-positive resolution.** The docs require
    a positive resolution but do not define other inputs. This crate applies
    the floor/ceil formula directly, which is undefined for zero and can move
    the bounds in unexpected directions for negative values.
11. **`Region3int16` operations.** The current page explicitly says the
    datatype has no functions or operations. Older community material describes
    center/size differently; this crate follows the current official page.
12. **Face and axis enum numbers.** The local stand-in enums copy the names and
    directions but not the engine's numeric enum values. Once `rbx-reflection`
    owns the real enums, the constructors should accept those types instead.
13. **Mixed `Axes.new` arguments.** The engine accepts `Axis` and `NormalId`
    values in one call. The Rust API splits this into `Axes::new` and
    `Axes::from_normal_ids` because a Rust iterator cannot mix two types
    without conversion.
14. **Palette drift.** The creator documentation is the required source for
    this wave. Community reports have claimed that the table's palette index
    assignments do not match the live Studio picker; no independent
    verification is attempted here.
