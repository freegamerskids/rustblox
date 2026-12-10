# Color, UI values, ranges and sequences

## Scope

This spec covers the engine data types built from plain numbers:

- `Color3`
- `UDim` and `UDim2`
- `Rect` (with `Vector2` corners)
- `NumberRange`
- `NumberSequence` with `NumberSequenceKeypoint`
- `ColorSequence` with `ColorSequenceKeypoint`

It describes storage precision, constructors, interpolation, validation rules
and the observable error cases. It does not cover `BrickColor` (whose palette is
engine data and needs its own sourcing decision), color luminance/contrast
helpers, binary or XML serialization layouts, or the random-number generator used
to sample sequence envelopes.

Values in this crate are stored as 32-bit floats unless a section says
otherwise. Luau exposes numbers as 64-bit floats; conversion at the language
boundary is outside this spec. Comparisons here use exact equality for stored
fields, and the test vectors state an explicit tolerance for computed floats.

## Sources

- Roblox Creator Hub, `Color3` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/Color3>
- Roblox Creator Hub, `UDim` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/UDim>
- Roblox Creator Hub, `UDim2` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/UDim2>
- Roblox Creator Hub, `Rect` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/Rect>
- Roblox Creator Hub, `NumberRange` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/NumberRange>
- Roblox Creator Hub, `NumberSequence` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/NumberSequence>
- Roblox Creator Hub, `NumberSequenceKeypoint` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/NumberSequenceKeypoint>
- Roblox Creator Hub, `ColorSequence` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/ColorSequence>
- Roblox Creator Hub, `ColorSequenceKeypoint` reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/ColorSequenceKeypoint>
- Roblox Wiki community page for `Color3`, which describes channels as
  nominally `0..1` but "not limited to this range":
  <https://roblox.fandom.com/wiki/Color3>
- Developer Forum report that `Color3:ToHex()` errors for an out-of-range color
  produced by `Color3.fromRGB(500, 100, -10)`, and the reply noting that
  `Color3:ToHSV()` does not error on the same input:
  <https://devforum.roblox.com/t/color3tohex-can-error/2062701>
- Developer Forum report of a `ColorSequence` color being rejected as out of
  range after HSV conversion produced values slightly outside `0..1`:
  <https://devforum.roblox.com/t/color-value-out-of-range-when-using-hsv-calculations-with-colorsequence-on-android/2532728>

Where these sources are silent or contradictory, the open question is recorded
at the end rather than guessed at silently. The behavior below is the chosen
contract for this project.

## Color3

### Storage and range

`Color3` holds three `f32` channels: red, green and blue. The reference
documentation describes the conventional range as `0..1`, but does not say the
constructors clamp. Community documentation and the `ToHex` bug report show that
out-of-range values survive construction: `Color3.fromRGB(500, 100, -10)`
produces a color whose channels are approximately `(1.9608, 0.3922, -0.0392)`.
The 2026 documentation for luminance helpers likewise refers to out-of-range
"HDR" colors and clamps only inside that helper.

This crate therefore stores channels exactly as given, with no clamping and no
rounding, and leaves gamut handling to consumers such as `ColorSequence` and
`ToHex`.

### Constructors

- `Color3.new(r, g, b)` stores the three channels. Missing Lua arguments default
  to zero, so `Color3.new(1)` is red.
- `Color3.fromRGB(r, g, b)` treats its inputs as byte-scale values and stores
  `r / 255`, `g / 255`, `b / 255`. No rounding or clamping is applied; fractional
  byte inputs are scaled as given.
- `Color3.fromHSV(h, s, v)` builds a color from hue, saturation and value. Hue is
  in turns (not degrees) and wraps modulo one, so `0`, `1` and `-0.25` mean red,
  red and `0.75` respectively. Saturation and value are conventionally `0..1`
  and are used directly.
- `Color3.fromHex(hex)` parses a web-style hex string. An optional single `#` is
  allowed, then exactly three or six ASCII hexadecimal digits, case insensitive.
  Three-digit input doubles each nibble: `f80` is `ff8800`. Anything else is
  rejected. See the error enum below.

### HSV conversion

`fromHSV` uses the standard six-sector formulation. With wrapped hue `h`, let
`sector = floor(6h)` and `f = 6h - sector`; with `p = v(1-s)`,
`q = v(1-sf)` and `t = v(1-s(1-f))`, the channels by sector are:

| Sector | Red | Green | Blue |
|---|---|---|---|
| 0 | `v` | `t` | `p` |
| 1 | `q` | `v` | `p` |
| 2 | `p` | `v` | `t` |
| 3 | `p` | `q` | `v` |
| 4 | `t` | `p` | `v` |
| 5 | `v` | `p` | `q` |

`ToHSV` is the inverse. It computes `max` and `min` across the channels, sets
value to `max`, and sets saturation to `0` when `max` is zero and otherwise to
`(max - min) / max`. When all channels are equal the hue is `0`; otherwise the
hue is derived from which channel is the maximum, expressed in turns and wrapped
into `0..1` for in-range colors. Grey colors therefore report saturation zero and
hue zero; black reports `(0, 0, 0)`.

### Hex formatting

`ToHex` produces exactly six lowercase digits, no `#`. Each channel is clamped
to `0..1`, multiplied by 255, rounded half away from zero, and written as two
hex digits. Rounding to nearest is required for byte colors to round-trip:
`Color3.fromRGB(128, 0, 0):ToHex()` is `800000`, and parsing that string
reproduces the original color. Out-of-range channels are clamped to `00` or `ff`
by this formatting operation.

The 2022 bug report shows the engine erroring with "Unable to convert color to
valid hex code" instead. The current reference page does not document an error
and promises that the result can be parsed back, so this project chooses a total
clamping formatter and records the discrepancy as an open question.

### Interpolation

`Lerp` computes `self + (goal - self) * alpha` per channel. `alpha = 0` returns
the original color and `alpha = 1` returns the goal; the function does not clamp
`alpha`, so values outside `0..1` extrapolate.

### Errors

Parsing rejects malformed input with a small error value:

- `InvalidLength`: after removing an optional leading `#`, the string is not
  exactly three or six digits.
- `InvalidDigit`: a character is not an ASCII hex digit.

`##fff` is `InvalidLength` because only one `#` is stripped; `ff#000` is
`InvalidDigit`.

## UDim

A `UDim` is a relative scale (`f32`) plus an absolute offset in logical pixels
(`i32`). The reference documentation explicitly stores the offset as an integer
and shows `UDim.new(0, 10.7).Offset == 10`.

### Construction

The numeric constructor takes both components as numbers. The scale is stored
as an `f32`. The offset is converted to `i32` by truncating toward zero; values
outside the `i32` range saturate at the bound, and NaN becomes zero. Negative
fractional offsets truncate toward zero (`-10.7` becomes `-10`).

### Arithmetic

`UDim + UDim` and `UDim - UDim` operate componentwise: scales add or subtract as
floats, offsets add or subtract as integers. Integer offset overflow wraps
(two's complement). The reference page only states that the operations produce
the sum or difference; overflow behavior is not documented.

### Interpolation

`UDim` has no documented `Lerp` method; this project provides one with the same
per-axis rule used by `UDim2:Lerp`: interpolate the scale as a float and
interpolate the offset as a float, then truncate the result toward zero into the
stored integer offset. `alpha` is not clamped.

## UDim2

A `UDim2` is two `UDim` axes. `x` is the horizontal axis (also called `Width`)
and `y` is the vertical axis (also called `Height`).

### Constructors

- Four-number form: `(xScale, xOffset, yScale, yOffset)`. Offsets follow the same
  truncation rule as `UDim`.
- Two-`UDim` form: the first becomes the X axis and the second the Y axis.
- `fromScale(x, y)` is the four-number form with both offsets zero.
- `fromOffset(x, y)` is the four-number form with both scales zero.

All components default to zero when omitted in Luau, so the zero-argument
construction is the all-zero value.

### Arithmetic

Addition and subtraction are componentwise across both axes. As with `UDim`,
offset overflow wraps.

### Interpolation

`Lerp` blends each axis independently. Scale and offset are both interpolated;
halfway between `UDim2.fromOffset(100, 50)` and `UDim2.fromScale(1, 1)` is
`{0.5, 50}, {0.5, 25}`. Offset results pass through the integer truncation rule.
`alpha` is not clamped.

## Rect

A rectangle is an axis-aligned pair of `Vector2` corners. The engine exposes the
top-left corner as `Min` and the bottom-right corner as `Max`.

### Construction and normalization

`Rect.new(min, max)` and the four-number form compute the component-wise minimum
and maximum of the inputs. The stored corners are always ordered per axis, so
passing the corners in the opposite order yields an equal rectangle, and
partially reversed axes normalize independently. The zero-argument constructor
is the rectangle from `(0, 0)` to `(0, 0)`.

### Properties

`Width` is `Max.X - Min.X` and `Height` is `Max.Y - Min.Y`. Because construction
normalizes, both are non-negative for finite inputs.

NaN corners are not covered by the documentation; the chosen behavior follows
Rust's `f32::min`/`f32::max`, which ignore a NaN operand when the other operand is
a number. This is recorded as an open question.

Equality compares both stored corners exactly.

## NumberRange

A `NumberRange` stores a minimum and a maximum as `f32`. The reference page
states that both are 32-bit floats and that the minimum is always less than or
equal to the maximum.

- The one-number constructor sets both endpoints to that number. It cannot fail;
  NaN input produces a NaN range.
- The two-number constructor's inputs are called minimum then maximum. It
  rejects a minimum greater than the maximum and rejects NaN endpoints, since
  neither describes an ordered range.

The error is `InvalidOrder`. Equality compares both endpoints exactly; a NaN
range compares unequal to itself, following normal float equality.

## Number sequences

### NumberSequenceKeypoint

A keypoint has `time`, `value` and `envelope`, all `f32`.

- `time` is the position in the parent sequence, nominally `0..1`.
- `value` may be any number.
- `envelope` is the amount of random variation around the value; the sampled
  value lies in `value - envelope .. value + envelope`.

The two-number constructor sets envelope to zero. The three-number constructor
requires a non-negative envelope; negative values and NaN are rejected with
`InvalidEnvelope`. Positive infinity is accepted because it is non-negative,
even though it makes the random variation unbounded. The time is stored without
validation at the keypoint level: the documentation says a standalone
keypoint's time "should" be in `0..1`, while the sequence constructor enforces
the endpoint and ordering rules.

### NumberSequence

A sequence is a vector of keypoints. The reference documentation defines these
rules for construction from an array:

1. At least two and at most twenty keypoints.
2. Times are non-descending.
3. The first keypoint's time is exactly `0`.
4. The last keypoint's time is exactly `1`.

The supplied order is preserved; keypoints are never sorted, merged or rewritten.
Equal adjacent times are accepted because the reference says "non-descending"
(one property page says "ascending", a contradiction recorded below). A NaN time
anywhere is rejected because it cannot satisfy the ordering rule.

Constructors that take a constant value or two endpoint values are conveniences
that create keypoints at times zero and one with zero envelope.

### Evaluation

The sequence type has no built-in sampling method. The reference documentation
describes how to evaluate one when all envelopes are zero:

- At time exactly `0`, return the first keypoint's value.
- At time exactly `1`, return the last keypoint's value.
- Otherwise find the consecutive pair with
  `current.time <= t < next.time`, compute
  `alpha = (t - current.time) / (next.time - current.time)`, and linearly
  interpolate the values.

The keypoint reference adds that the engine also interpolates envelopes linearly
between consecutive keypoints. Random sampling inside the interpolated envelope
is not part of this crate yet. Behavior for times outside `0..1`, or exactly at a
repeated time, is not documented and is left as an open question.

### Equality

Two sequences are equal only when their keypoint lists are equal element by
element: same count, same times, same values and same envelopes. A graph that
looks the same because of duplicate keypoints or coincident values is not equal
unless the keypoint fields match exactly. This follows the reference note that
equality compares keypoint values rather than the resulting curve.

## Color sequences

### ColorSequenceKeypoint

A color keypoint has a `time` (`f32`) and a `Color3` value. Every channel of the
color must be in `0..1`, including the endpoints; NaN is out of range. A
constructor that receives an out-of-gamut color (for example one produced by
HDR math or by an HSV conversion that rounded slightly past one) fails with
`ColorOutOfRange`. This strictness matches the reference statement that channels
"must" be in range and the developer-forum report of floating-point HSV results
being rejected by the engine.

Time is stored unvalidated at the keypoint level, for the same reason as number
keypoints.

### ColorSequence

The same four array rules apply: 2 to 20 keypoints, non-descending times, first
time `0`, last time `1`. Colors are already guaranteed to be in gamut by the
keypoint type. The constant and two-color constructors create keypoints at times
zero and one and fail if any supplied color is out of gamut.

Evaluation interpolates the three color channels linearly in RGB space between
consecutive keypoints, using the same segment rule as number sequences. There is
no gamma correction or hue interpolation. Equality is element-wise over
keypoints, including exact color channels.

## Error precedence

The reference pages state the sequence constraints but not the order in which
they are checked. This project checks them in this order, and tests pin that
choice:

1. Too few keypoints.
2. Too many keypoints.
3. First time is not zero.
4. Last time is not one.
5. Times are not non-descending (or contain NaN).

Keypoint-level validation happens before sequence-level validation because a
keypoint object cannot be built without passing it: an invalid envelope or color
fails first.

## Test vectors

Float comparisons use an absolute tolerance of `1e-6` unless the expected value
is an exact representable value. Names below use the crate API; the engine name
is the same with dots and capitalized constructor names (`Color3::from_rgb` is
`Color3.fromRGB`).

### Color3 construction and conversion

| ID | Call | Expected |
|---|---|---|
| C1 | `Color3::new(1.0, 0.5, 0.0)` | channels `(1, 0.5, 0)` |
| C2 | `Color3::from_rgb(255, 128, 0)` | `(1, 128/255, 0)`, red `1`, green `0.5019608` |
| C3 | `Color3::from_rgb(0, 0, 255)` | `(0, 0, 1)` |
| C4 | `Color3::from_rgb(500, 100, -10)` | `(1.9607843, 0.39215687, -0.039215688)`, not clamped |
| C5 | `Color3::from_hsv(0, 1, 1)` | `(1, 0, 0)` |
| C6 | `Color3::from_hsv(1/3, 1, 1)` | `(0, 1, 0)` |
| C7 | `Color3::from_hsv(2/3, 1, 1)` | `(0, 0, 1)` |
| C8 | `Color3::from_hsv(0, 0, 1)` | `(1, 1, 1)` |
| C9 | `Color3::from_hsv(0, 1, 0.5)` | `(0.5, 0, 0)` |
| C10 | `Color3::from_hsv(1, 1, 1)` | `(1, 0, 0)`, hue wraps |
| C11 | `Color3::from_hsv(-0.25, 1, 1)` | `(0.5, 0, 1)`, negative hue wraps |
| C12 | `Color3::from_hsv(0, 0, 2)` | `(2, 2, 2)`, out-of-range value is evaluated |
| C13 | `Color3::from_hsv(0, 1, 2)` | `(2, 0, 0)`, out-of-range value is evaluated |
| C14 | `Color3::from_rgb(255, 128, 0).to_hsv()` | `(0.08366013, 1, 1)` |
| C15 | `Color3::from_hsv(0.08366013, 1, 0.5).to_hex()` | `"804000"` |
| C16 | `Color3::new(0, 1, 0).to_hsv()` | `(1/3, 1, 1)` |
| C17 | `Color3::new(0, 0, 1).to_hsv()` | `(2/3, 1, 1)` |
| C18 | `Color3::new(1, 1, 1).to_hsv()` | `(0, 0, 1)` |
| C19 | `Color3::new(0, 0, 0).to_hsv()` | `(0, 0, 0)` |

### Color3 hex

| ID | Call | Expected |
|---|---|---|
| H1 | `Color3::from_hex("#FF8000")` | equal to C2 |
| H2 | `Color3::from_hex("FF8000")` | equal to C2 |
| H3 | `Color3::from_hex("0f0")` | `(0, 1, 0)` |
| H4 | `Color3::from_hex("#FFF")` | `(1, 1, 1)` |
| H5 | `Color3::from_hex("abc")` | `(170/255, 187/255, 204/255)` |
| H6 | `Color3::from_hex("ec008c")` | equal to `from_rgb(236, 0, 140)` |
| H7 | `Color3::from_hex("")`, `"#"`, `"#12345"`, `"1234567"`, `"##fff"` | `InvalidLength` |
| H8 | `Color3::from_hex("ggg")`, `"ff#000"`, `"0x00ff"` | `InvalidDigit` |
| H9 | `Color3::from_rgb(0, 128, 128).to_hex()` | `"008080"` |
| H10 | `Color3::from_rgb(255, 0, 0).to_hex()` | `"ff0000"` |
| H11 | `Color3::from_rgb(236, 0, 140).to_hex()` | `"ec008c"` |
| H12 | `Color3::from_rgb(255, 128, 0).to_hex()` | `"ff8000"` |
| H13 | `Color3::new(2, 0.5, -1).to_hex()` | `"ff8000"`, clamped |
| H14 | round trip of byte colors `(0,128,128)`, `(255,255,255)`, `(18,52,86)` | `from_hex(to_hex(color)) == color` |
| H15 | `Color3::new(1,1,1).lerp(Color3::new(0,0,0), 0.5)` | `(0.5, 0.5, 0.5)` |
| H16 | same lerp with `alpha` 0, 1, 2 | white, black, `(-1, -1, -1)` |

### UDim and UDim2

| ID | Call | Expected |
|---|---|---|
| U1 | `UDim::new(0.5, 10)` | scale `0.5`, offset `10` |
| U2 | `UDim::new(0, 10.7)`, `UDim::new(0, -10.7)` | offsets `10`, `-10` |
| U3 | `UDim::new(0.25, 40) + UDim::new(0.5, -10)` | `(0.75, 30)` |
| U4 | `UDim::new(0.25, 40) - UDim::new(0.5, -10)` | `(-0.25, 50)` |
| U5 | `UDim::new(0.5, 10).lerp(UDim::new(1, 20), 0.5)` | `(0.75, 15)` |
| U6 | `UDim::new(0, 0).lerp(UDim::new(0, 3), 0.5)` | offset `1` after truncation |
| U7 | `UDim2::default()` | all four components zero |
| U8 | `UDim2::new(0.5, 10, 0.25, 20)` | X `(0.5, 10)`, Y `(0.25, 20)`; width equals X, height equals Y |
| U9 | `UDim2::from_udims(UDim::new(0.5, 10), UDim::new(1, 0))` | equal to `UDim2::new(0.5, 10, 1, 0)` |
| U10 | `UDim2::from_scale(0.5, 1)` | equal to `UDim2::new(0.5, 0, 1, 0)` |
| U11 | `UDim2::from_offset(100, 40)` | equal to `UDim2::new(0, 100, 0, 40)` |
| U12 | `UDim2::from_offset(100, 50).lerp(UDim2::from_scale(1, 1), 0.5)` | `{0.5, 50}, {0.5, 25}` |
| U13 | `UDim2::new(0.5, 10, 0.25, 20) + UDim2::new(0.25, -4, 1, 5)` | `(0.75, 6)`, `(1.25, 25)` |
| U14 | `UDim2::new(0.5, 10, 0.25, 20) - UDim2::new(0.25, -4, 1, 5)` | `(0.25, 14)`, `(-0.75, 15)` |

### Rect

| ID | Call | Expected |
|---|---|---|
| R1 | `Rect::default()` | min `(0,0)`, max `(0,0)`, width `0`, height `0` |
| R2 | `Rect::new(Vector2::new(10, 20), Vector2::new(110, 70))` | min `(10,20)`, max `(110,70)`, width `100`, height `50` |
| R3 | `Rect::new(Vector2::new(110, 70), Vector2::new(10, 20))` | equal to R2 |
| R4 | `Rect::from_corners(10, 20, 110, 70)` | equal to R2 |
| R5 | `Rect::from_corners(110, 70, 10, 20)` | equal to R2 |
| R6 | `Rect::new(Vector2::new(110, 20), Vector2::new(10, 70))` | min `(10,20)`, max `(110,70)` |

### NumberRange

| ID | Call | Expected |
|---|---|---|
| N1 | `NumberRange::new(5)` | min `5`, max `5` |
| N2 | `NumberRange::try_new(1, 3)` | min `1`, max `3` |
| N3 | `NumberRange::try_new(2, 2)` | valid, endpoints equal |
| N4 | `NumberRange::try_new(3, 1)` | `InvalidOrder` |
| N5 | `NumberRange::try_new(NaN, 1)` and `try_new(1, NaN)` | `InvalidOrder` |

### Number sequence

| ID | Call | Expected |
|---|---|---|
| S1 | `NumberSequenceKeypoint::new(0.5, 2)` | time `0.5`, value `2`, envelope `0` |
| S2 | `NumberSequenceKeypoint::new_with_envelope(0.5, 2, 0.25)` | envelope `0.25` |
| S3 | `new_with_envelope(0.5, 2, -0.1)` and envelope NaN | `InvalidEnvelope` |
| S3b | `new_with_envelope(0.5, 2, infinity)` | accepted, envelope infinity |
| S4 | `NumberSequence::constant(3)` | keypoints `(0, 3, 0)` and `(1, 3, 0)` |
| S5 | `NumberSequence::linear(0, 1)` | keypoints `(0, 0, 0)` and `(1, 1, 0)` |
| S6 | three keypoints `(0, 0, 0)`, `(0.5, 0.5, 0.25)`, `(1, 1, 0)` | stored exactly in that order |
| S7 | keypoints at times `0, 0.5, 0.5, 1` | accepted |
| S8 | empty list and one-keypoint list | `TooFewKeypoints` |
| S9 | 21 keypoints including times 0 and 1 | `TooManyKeypoints` |
| S10 | 20 keypoints with times 0 and 1 | accepted |
| S11 | first time `0.1` | `FirstTimeNotZero` |
| S12 | last time `0.9` | `LastTimeNotOne` |
| S13 | times `0, 0.6, 0.5, 1` | `TimesNotNonDescending` |
| S14 | times `0, NaN, 1` | `TimesNotNonDescending` |
| S15 | `linear(0,1)` versus keypoints `(0,0,0.25)`, `(1,1,0)` | unequal |

### Color sequence

| ID | Call | Expected |
|---|---|---|
| K1 | `ColorSequenceKeypoint::new(0.5, Color3::new(1, 0, 0))` | time `0.5`, value red |
| K2 | color channel `1.5`, `-0.1` or NaN | `ColorOutOfRange` |
| K3 | `ColorSequence::constant(Color3::new(0, 0.75, 0.75))` | keypoints `(0, cyan)` and `(1, cyan)` |
| K4 | `ColorSequence::linear(black, white)` | keypoints black at 0, white at 1 |
| K5 | `ColorSequence::constant(HDR red)` and `linear(red, HDR red)` | `ColorOutOfRange` |
| K6 | three valid keypoints | stored exactly in that order |
| K7 | one keypoint | `TooFewKeypoints` |
| K8 | first time `0.2` | `FirstTimeNotZero` |
| K9 | last time `0.9` | `LastTimeNotOne` |
| K10 | times `0, 0.75, 0.5, 1` | `TimesNotNonDescending` |

## Open questions

1. Do the current engine's `Color3.new` and `Color3.fromRGB` clamp channels? The
   reference page says values "should" be in range, the community wiki says the
   type is not limited to that range, and the 2022 `ToHex` report shows
   out-of-range storage. This crate stores without clamping.
2. Does `Color3:ToHex` still raise "Unable to convert color to valid hex code"
   for out-of-range colors? The current reference promises a parseable result but
   does not document the error. This crate clamps and always succeeds.
3. What are the exact `fromHSV` results for saturation or value outside `0..1`,
   and does hue wrapping apply to negative hues? The reference only demonstrates
   `hue = 1`. This crate wraps with a modulo and evaluates the sector formula
   without clamping.
4. Does `Color3.fromRGB` round fractional byte inputs before scaling? This crate
   divides the given number by 255 without rounding.
5. Which rounding rule does `ToHex` use at exact half-byte boundaries, and does
   it round the scaled float or truncate? This crate rounds scaled values half
   away from zero after clamping.
6. How does the engine convert negative or overflowing numeric `UDim` offsets
   to integers, and does `UDim2:Lerp` round or truncate offset results? This
   crate truncates toward zero, saturates at the `i32` bounds, maps NaN to zero,
   and wraps on integer overflow.
7. Is `UDim2:Lerp`'s offset interpolation performed in 32-bit or 64-bit floats?
   This crate uses `f32` storage precision.
8. How are NaN corners handled by `Rect`? This crate inherits Rust's `f32::min`
   and `f32::max`, which ignore a NaN when paired with a number.
9. Should the two-endpoint `NumberRange` constructor reject NaN, or store it?
   The reference says only that the minimum must be less than or equal to the
   maximum and does not discuss NaN; this crate rejects it.
10. Do equal adjacent keypoint times count as "non-descending" (allowed) or does
    the engine require strictly ascending times? The array-constructor page says
    non-descending while the keypoint property page says ascending. This crate
    allows equal times.
11. Does `NumberSequenceKeypoint.new` or `ColorSequenceKeypoint.new` validate the
    time immediately, or only when a sequence is built? The reference uses
    "should" for the `0..1` time range and "must" for envelope and color range;
    this crate validates envelope and color at the keypoint, and times only at
    sequence construction.
12. In what order does the engine report simultaneous sequence errors, and does
    it check count, endpoints or ordering first? This crate checks count, then
    first endpoint, then last endpoint, then ordering.
13. Is the 20-keypoint limit enforced on deserialization as well as construction?
    Serialization formats are out of scope here; construction enforces it.
14. How does the engine evaluate a sequence at a time outside `0..1` or exactly
    at a duplicated keypoint time? The documented recipes only cover `0 <= t <= 1`
    and `current <= t < next`; this crate does not expose sampling yet.
15. Should sampled envelopes be uniformly distributed in
    `[value - envelope, value + envelope]`, and does the engine clamp the sampled
    value? Envelope random sampling is out of scope for this crate.
16. Do `ColorSequence.new(color)` and `ColorSequence.new(c0, c1)` reject an
    out-of-gamut color, clamp it, or accept it? The keypoint reference says
    channels "must" be in range, and the developer-forum report shows rejection
    through HSV-derived keypoints, but the sequence-constructor pages do not
    state a failure. This crate rejects with `ColorOutOfRange`.
17. What does the engine do for malformed `Color3.fromHex` input: raise an error,
    return black, or something else? The reference does not say. This crate
    returns a typed error.
18. Does the engine accept `math.huge` (positive infinity) as a keypoint
    envelope? The documentation only says non-negative, which includes infinity;
    this crate accepts it.
