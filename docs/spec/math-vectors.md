# Math value types: Vector3, Vector2, Vector2int16 and Vector3int16

## Scope

This spec describes the four vector datatypes exposed to Luau by the engine and
the matching Rust value types in `crates/rbx-math`:

* `Vector3` — three single-precision components.
* `Vector2` — two single-precision components.
* `Vector2int16` and `Vector3int16` — two and three signed 16-bit integer
  components.

It covers construction, constants, readable properties, methods, operators,
conversions between the int16 and floating-point families, and the edge cases
that a reimplementation must reproduce: normalising a zero vector, NaN flow,
integer overflow, and the fuzzy-equality tolerance.

It does not cover `CFrame`, `Color3`, `UDim2`, `Region3int16`, or the
enum-based constructors `Vector3.FromAxis` / `Vector3.FromNormalId`, which
require the engine enums owned by `rbx-reflection`. Their documented mappings
are recorded below so a later host layer can implement them without another
spec.

## Sources

Public documentation:

* Roblox Creator Hub, `Vector3` datatype reference —
  <https://create.roblox.com/docs/reference/engine/datatypes/Vector3>
* Roblox Creator Hub, `Vector2` datatype reference —
  <https://create.roblox.com/docs/reference/engine/datatypes/Vector2>
* Roblox Creator Hub, `Vector2int16` datatype reference —
  <https://create.roblox.com/docs/reference/engine/datatypes/Vector2int16>
* Roblox Creator Hub, `Vector3int16` datatype reference —
  <https://create.roblox.com/docs/reference/engine/datatypes/Vector3int16>
* Roblox Creator Hub, `vector` library, mentioned by the `Vector3` reference as
  an alternative API —
  <https://create.roblox.com/docs/reference/engine/globals/vector>

Public black-box observations of `Vector3:FuzzyEq` (used only for the
tolerance formula, which the reference describes qualitatively but does not
state):

* <https://devforum.roblox.com/t/vector3fuzzyeq-and-its-alias-isclose-return-incorrect-results/726222>
* <https://devforum.roblox.com/t/fuzzyeq-documentation-poorly-describes-implemented-behavior/3304046>
* <https://devforum.roblox.com/t/vector3fuzzyeqvector3-10-sometimes-returns-incorrect-results/3340361>

No Roblox binary was opened, run, disassembled or decompiled for this spec.

## Shared conventions

* Engine vectors are immutable values. Every method returns a new vector; no
  operation mutates either operand.
* The floating-point types store components as IEEE-754 `f32`. Luau numbers are
  `f64`, so a number written by a script is rounded to the nearest `f32` when
  it enters a vector and widened back when it is read. `rbx-math` therefore
  takes and returns `f32`; the widening/narrowing at the scripting boundary is
  the host's job.
* The int16 types store components as two's-complement `i16`, range
  `[-32768, 32767]`.
* Equality is exact component equality. `NaN` is never equal to anything,
  including itself, and `-0.0` compares equal to `+0.0`. This is ordinary
  IEEE/Luau behaviour, not a special rule in the vector types.
* Angles are in radians. The cross product is right-handed: `xAxis:Cross(yAxis)`
  is `zAxis`.
* Constructor components that a script omits default to `0`. In `rbx-math`,
  constructors always take explicit components and `Default` builds the
  all-zero vector; argument omission belongs to the Luau binding.
* Floating-point comparisons in tests use an explicit tolerance. The test
  vectors below use `1e-6` absolute error for values of order one and the
  documented `1e-5` default only for fuzzy equality.

## Vector3

### Constants

| Name | Value |
| --- | --- |
| `Vector3.zero` | `(0, 0, 0)` |
| `Vector3.one` | `(1, 1, 1)` |
| `Vector3.xAxis` | `(1, 0, 0)` |
| `Vector3.yAxis` | `(0, 1, 0)` |
| `Vector3.zAxis` | `(0, 0, 1)` |

`rbx-math` names these `Vector3::ZERO`, `ONE`, `X_AXIS`, `Y_AXIS`, `Z_AXIS`.

### Construction

`Vector3.new(x?, y?, z?)` builds a vector from three numbers. Omitted
arguments are zero, so `Vector3.new()` is `(0, 0, 0)` and `Vector3.new(5)` is
`(5, 0, 0)`; the `Vector3` reference states both results explicitly.

Rust: `Vector3::new(x, y, z)` and `Vector3::default()` (zero).

### Properties

| Lua property | Meaning | Rust |
| --- | --- | --- |
| `X`, `Y`, `Z` | Component, read-only | public fields `x`, `y`, `z` |
| `Magnitude` | `sqrt(X^2 + Y^2 + Z^2)` | `magnitude()` |
| `Unit` | Normalised copy, magnitude 1 | `unit()` |

The lower-case aliases `x`, `y`, `z`, `magnitude` and `unit` are the same
values in Luau.

`Magnitude` uses the plain Euclidean formula. It can overflow to infinity for
components near `f32::MAX`; the reference does not discuss that case.

`Unit` divides each component by `Magnitude`. For `Vector3.zero` the divisor
is zero, so the reference documents that every component of the result is
`NaN`. No special case turns the zero vector into zero.

### Methods

| Method | Behaviour |
| --- | --- |
| `Abs()` | Absolute value of each component. |
| `Ceil()` | Round each component toward positive infinity. |
| `Floor()` | Round each component toward negative infinity. |
| `Sign()` | Replace each component with `-1`, `0` or `1` according to its sign. |
| `Dot(other)` | `X*other.X + Y*other.Y + Z*other.Z`. |
| `Cross(other)` | Right-handed cross product; zero when the inputs are parallel. |
| `Angle(other, axis?)` | Radians between the vectors. Without `axis`, unsigned in `[0, pi]`; with an axis, signed in `[-pi, pi]`. |
| `FuzzyEq(other, epsilon?)` | Per-component approximate equality; default `epsilon` is `1e-5`. Also exposed as `isClose`. |
| `Lerp(goal, alpha)` | `self + (goal - self) * alpha`; `alpha` is not clamped. Also exposed as `lerp`. |
| `Max(others...)` | Component-wise maximum over the receiver and one or more vectors. |
| `Min(others...)` | Component-wise minimum over the receiver and one or more vectors. |
| `//` operator | Component-wise floor division; see below. |

The reference also lists static `Vector3.max(...)` and `Vector3.min(...)`
functions with the same component-wise semantics as the methods, and
lower-case aliases for `lerp`, `fromAxis` and `fromNormalId`.

#### Angle

`Angle` first computes the unsigned angle with the cosine rule:

```
cos(theta) = Dot(other) / (self.Magnitude * other.Magnitude)
theta = acos(cos(theta))
```

The inputs need not be unit vectors. The reference states that the unsigned
result is in `[0, pi]`. If `axis` is supplied, only the sign changes: the
result is negative when the rotation from `self` to `other` goes against the
right-hand rule about `axis`, that is when
`self:Cross(other):Dot(axis) < 0`. The magnitude still comes from the plane
spanned by `self` and `other`; `axis` does not have to be normalised and does
not replace that plane.

The reference does not state how the cosine is computed near the endpoints.
`rbx-math` clamps it to `[-1, 1]` before `acos` so rounding cannot produce
`NaN` for nearly parallel or nearly opposite vectors. A zero-length input
gives a zero denominator and therefore `NaN`.

#### Fuzzy equality

The `Vector3` reference describes the comparison as per-component with a
"hybrid epsilon" that scales with component magnitude, but does not give the
formula, and notes that the default `epsilon` is `1e-5`.

Public black-box reports agree on this per-component rule:

```
component_close(a, b, epsilon) =
    a == b  or  |a - b| <= (|a| + 1) * epsilon
vector_close(self, other, epsilon) =
    all three component pairs are close
```

`a` is the receiver's component and `b` is the argument's component. Two
consequences matter:

* The tolerance grows with the receiver's magnitude. For example
  `Vector3.new(100, 100, 100):FuzzyEq(Vector3.new(1000, 1000, 1000), 10)` is
  reported `true`, because `900 <= 101 * 10`.
* The test is not symmetric. The reported rule makes
  `Vector3.new(20, 0, 0):FuzzyEq(Vector3.zero, 1)` true (the x test is
  `20 <= 21`), while the reverse direction is false (`20 <= 1`). This
  asymmetry is a direct property of the reported formula; it has not been
  independently observed in a separate experiment.

`rbx-math` implements exactly the reported rule in `fuzzy_eq_with` and uses
`1e-5` in `fuzzy_eq`. Equal floats short-circuit to true, so equal infinities
are close; a `NaN` component is never close, even to another `NaN`. The
tolerance is not validated or clamped; the reference asks for a small positive
value and says nothing about other values.

`Vector2` uses a different, absolute rule; see its section. The two datatypes
are not interchangeable for fuzzy comparison.

#### Lerp

The formula is the plain affine blend
`self + (goal - self) * alpha`. Values of `alpha` outside `[0, 1]` extrapolate
and are not clamped; the reference gives `alpha = 2` as an extrapolation
example. `alpha = 0` returns `self` and `alpha = 1` returns `goal` exactly for
finite inputs.

#### Max and Min

Each output component is the largest (respectively smallest) of that component
across the receiver and every argument. The reference's variadic form is
equivalent to folding the two-operand operation. `rbx-math` exposes the
two-operand form and callers chain it for more vectors.

NaN has no ordering. The Rust implementation uses `f32::min`/`f32::max`,
which return the non-NaN operand when exactly one side is NaN; the reference
does not define the result.

#### Floor division

The `Vector3` reference lists `//` for vector/vector and vector/number; the
result is each component's floor of the quotient. `rbx-math` provides this as
`floor_div` and `floor_div_scalar` because Rust has no `//` operator for
floats. Division by a zero component follows IEEE floating-point rules
(infinities and `NaN`) and is not special-cased.

### Operators

| Left | Operator | Right | Result |
| --- | --- | --- | --- |
| `Vector3` | `+ - * /` | `Vector3` | Component-wise. |
| `Vector3` | `* /` | number | Every component scaled/divided by the number. |
| number | `+ - * /` | `Vector3` | The number combined with every component, in that order. |
| `Vector3` | `//` | `Vector3` or number | Component-wise floor division. |
| `Vector3` | unary `-` | — | Each component negated. |

The `Vector3` reference's description says arithmetic can be applied with the
number on either side; the operation table itself spells out the
`Vector3`-on-the-left forms. `rbx-math` implements both sides for all four
basic operators.

### Enum constructors (deferred)

The reference documents these static constructors and their lower-case aliases:

| Call | Result |
| --- | --- |
| `Vector3.FromAxis(Enum.Axis.X)` | `(1, 0, 0)` |
| `Vector3.FromAxis(Enum.Axis.Y)` | `(0, 1, 0)` |
| `Vector3.FromAxis(Enum.Axis.Z)` | `(0, 0, 1)` |
| `Vector3.FromNormalId(Enum.NormalId.Top)` | `(0, 1, 0)` |
| `Vector3.FromNormalId(Enum.NormalId.Bottom)` | `(0, -1, 0)` |
| `Vector3.FromNormalId(Enum.NormalId.Right)` | `(1, 0, 0)` |
| `Vector3.FromNormalId(Enum.NormalId.Left)` | `(-1, 0, 0)` |
| `Vector3.FromNormalId(Enum.NormalId.Front)` | `(0, 0, -1)` |

`rbx-math` deliberately does not define the engine enums. A host layer should
implement these constructors once `rbx-reflection` owns `Axis` and `NormalId`.

## Vector2

`Vector2` is the two-component sibling of `Vector3`. It uses the same storage,
immutability, equality and angle conventions.

### Constants

| Name | Value |
| --- | --- |
| `Vector2.zero` | `(0, 0)` |
| `Vector2.one` | `(1, 1)` |
| `Vector2.xAxis` | `(1, 0)` |
| `Vector2.yAxis` | `(0, 1)` |

`rbx-math` names these `Vector2::ZERO`, `ONE`, `X_AXIS`, `Y_AXIS`.

### Construction and properties

`Vector2.new(x?, y?)` defaults omitted components to zero, so `Vector2.new()`
is `(0, 0)` and `Vector2.new(5)` is `(5, 0)`. The reference states both.

| Lua property | Meaning | Rust |
| --- | --- | --- |
| `X`, `Y` | Component, read-only | public fields `x`, `y` |
| `Magnitude` | `sqrt(X^2 + Y^2)` | `magnitude()` |
| `Unit` | Normalised copy, magnitude 1 | `unit()` |

Lower-case aliases `x`, `y`, `magnitude`, `unit` are the same values. Like
`Vector3`, `Unit` on `Vector2.zero` is documented to contain `NaN` components
because the magnitude divisor is zero.

### Methods

| Method | Behaviour |
| --- | --- |
| `Abs()` | Absolute value of each component. |
| `Ceil()` | Round each component toward positive infinity. |
| `Floor()` | Round each component toward negative infinity. |
| `Sign()` | `-1`, `0` or `1` per component. |
| `Dot(other)` | `X*other.X + Y*other.Y`. |
| `Cross(other)` | Scalar `X*other.Y - Y*other.X`. |
| `Angle(other, isSigned?)` | Radians between the vectors; unsigned `[0, pi]` by default, signed `[-pi, pi]` when `isSigned` is true. |
| `FuzzyEq(other, epsilon?)` | Per-component absolute comparison; default `epsilon` is `1e-5`. |
| `Lerp(goal, alpha)` | `self + (goal - self) * alpha`; not clamped. Also exposed as `lerp`. |
| `Max(others...)` | Component-wise maximum. |
| `Min(others...)` | Component-wise minimum. |

Static `Vector2.max(...)` / `Vector2.min(...)` mirror the methods. The
reference does not list `isClose` for `Vector2`.

#### Cross and angle

`Vector2:Cross` returns a number, not a vector: the signed Z magnitude of the
3D cross product obtained by treating both inputs as having `Z = 0`. It is
positive when the argument lies counter-clockwise from the receiver, zero for
parallel vectors and negative for clockwise.

`Vector2:Angle` uses the same cosine rule as `Vector3:Angle` for the unsigned
magnitude. The optional `isSigned` flag is the 2D analogue of the `Vector3`
axis argument: when true, the sign follows `Cross`, so a clockwise turn is
negative. `rbx-math` expresses the flag as two methods, `angle` and
`angle_signed(other)`, and clamps the cosine before `acos` for stability.

#### Fuzzy equality

The `Vector2` reference states the comparison explicitly, unlike `Vector3`:
both `|self.X - other.X| <= epsilon` and `|self.Y - other.Y| <= epsilon` must
hold. The default is `1e-5`. The reference says `epsilon` must be positive and
at most `0.1`; it does not say what happens outside that domain, and
`rbx-math` does not validate it.

This is an absolute tolerance and does not scale with magnitude. For example,
`Vector2.new(20, 0):FuzzyEq(Vector2.zero, 1)` is false under the documented
rule, whereas the analogous `Vector3` comparison is true because `Vector3`
scales its tolerance. Equal infinities are not close under a literal
`|a - b| <= epsilon` reading, because the difference is `NaN`; the reference is
silent on this case.

### Operators

| Left | Operator | Right | Result |
| --- | --- | --- | --- |
| `Vector2` | `+ - * /` | `Vector2` | Component-wise. |
| `Vector2` | `* /` | number | Every component scaled/divided by the number. |
| number | `+ - * /` | `Vector2` | Rust-level extension: the number combined with every component. |
| `Vector2` | unary `-` | — | Rust-level extension: each component negated. |

The `Vector2` operation table lists only forms with the vector on the left
and, for the two scalar cases, the number on the right. It does not say
whether a number may appear on the left as it may for `Vector3`.
`rbx-math` implements the number-on-the-left forms anyway, for consistency
with `Vector3`; whether the engine accepts them is an open question below.

The table also does not list `//`; `rbx-math` therefore has no
floor-division helper for this type. Whether the engine accepts `//` on
`Vector2` is likewise an open question.

## Vector2int16 and Vector3int16

Both integer types use signed 16-bit components with bounds `-32768` to
`32767`. The reference describes them as having the same arithmetic operators
as their float counterparts but none of the vector functions (no `Dot`,
`Cross`, `Magnitude`, `Unit`, `Lerp`, `Angle`, `FuzzyEq` or constants).

### Construction

`Vector2int16.new(x?, y?)` and `Vector3int16.new(x?, y?, z?)` take numbers and
default omitted components to zero. The reference gives `Vector2int16.new(5)`
as `(5, 0)` and `Vector3int16.new(5, 6)` as `(5, 6, 0)`.

Conversion to the integer range is documented as follows:

* A non-integer component is rounded down, toward negative infinity.
* The valid range is `[-2^15, 2^15)`. A value outside it wraps in
  two's-complement, so the documented example `32768` becomes `-32768`.

`rbx-math` models the number constructor as `from_f32`, with the same
floor-then-wrap rule. Integers can also be supplied directly to
`Vector2int16::new` / `Vector3int16::new`. Because a Rust caller has to choose
the conversion explicitly, the silent Lua coercion below cannot happen by
accident.

### Properties and conversion to floating point

| Lua property | Meaning | Rust |
| --- | --- | --- |
| `X`, `Y` (`x`, `y`) | Integer x/y component | public `x`, `y` fields of type `i16` |
| `Z` (`z`, `Vector3int16` only) | Integer z component | public `z` field of type `i16` |

The reference documents float conversion by passing each component to the
float constructor, for example
`Vector2.new(v.X, v.Y)` or `Vector3.new(v.X, v.Y, v.Z)`. It also warns that
passing the whole int16 vector to a float constructor is accepted silently as
`0`, so `Vector3.new(v)` produces `(0, 0, 0)` rather than a conversion. That
is a property of the Lua constructor's argument coercion, not a conversion
the vector types perform.

`rbx-math` provides explicit, total conversions:

* `Vector2int16::to_vector2()` and `Vector3int16::to_vector3()` widen each
  component exactly (`i16` is representable in `f32`).
* `Vector2int16::from_vector2(v)` and `Vector3int16::from_vector3(v)` narrow
  with the number-constructor rule (floor, then wrap).

### Operators

| Left | Operator | Right | Result |
| --- | --- | --- | --- |
| int16 vector | `+ - *` | int16 vector | Component-wise; arithmetic wraps modulo 2^16. |
| int16 vector | `/` | int16 vector | Component-wise quotient rounded toward negative infinity. |
| int16 vector | `*` | number | Component-wise product; commutative. |
| number | `*` | int16 vector | Same as the previous row. |
| int16 vector | `/` | number | Component-wise quotient rounded toward zero. |

The reference explicitly distinguishes the two division roundings: vector
division is "rounded down", while division by a number is "rounded toward
zero". They differ for negative operands, so an implementation must not use
one rule for both.

The reference does not state rounding for scalar multiplication; `rbx-math`
truncates the product toward zero before wrapping, matching the documented
scalar-division rule. Nor does it state arithmetic overflow behaviour; the
constructor's documented wrap example is the only evidence, and `rbx-math`
uses wrapping arithmetic throughout as the consistent choice.

Division by zero is not described by the reference. The Rust `/` operators
panic on a zero divisor, including a scalar `0.0`, rather than inventing a
value. This is a deliberate API-level choice recorded as an open question.

The int16 types have no unary minus, no `Neg` implementation and no constants
in `rbx-math`, because the reference documents none.

## Rust API summary

| Engine surface | `rbx-math` |
| --- | --- |
| `Vector3.new` / `Vector2.new` | `Vector3::new`, `Vector2::new`, `Default` for all-zero |
| `zero`, `one`, `xAxis`, `yAxis`, `zAxis` | `ZERO`, `ONE`, `X_AXIS`, `Y_AXIS`, `Z_AXIS` associated constants |
| `X`, `Y`, `Z`, `x`, `y`, `z` | public fields `x`, `y`, `z` |
| `Magnitude` / `magnitude` | `magnitude()` |
| `Unit` / `unit` | `unit()` |
| `Abs`, `Ceil`, `Floor`, `Sign` | same names, lower case |
| `Dot`, `Cross` | `dot`, `cross` |
| `Angle(other, axis?)` | `angle(other)` (unsigned), `angle_signed(other, axis)` |
| `Angle(other, isSigned)` on `Vector2` | `angle(other)`, `angle_signed(other)` |
| `FuzzyEq` / `isClose` | `fuzzy_eq(other)` and `fuzzy_eq_with(other, epsilon)` |
| `Lerp` / `lerp` | `lerp(goal, alpha)` |
| `Max(others...)` / `Min(others...)` | two-operand `max(other)` / `min(other)` |
| `//` on `Vector3` | `floor_div(rhs)` / `floor_div_scalar(rhs)` |
| `Vector3.FromAxis` / `FromNormalId` | deferred to the enum owner; mappings above |
| `Vector2int16.new` / `Vector3int16.new` | `new(i16, ...)` and `from_f32` |
| int16 to float conversion | `to_vector2()` / `to_vector3()` |
| float to int16 conversion | `from_vector2(Vector2)` / `from_vector3(Vector3)` |
| int16 `+ - * /` and number `*`, `/` | `Add`, `Sub`, `Mul`, `Div` implementations |

The Rust API uses one canonical name per method; the Luau aliases are not
duplicated. `fuzzy_eq_with` takes the tolerance explicitly because Rust has no
optional arguments, and `Vector3::FUZZY_EPSILON` / `Vector2::FUZZY_EPSILON`
hold the documented default.

## Test vectors

All floating-point comparisons use an absolute tolerance of `1e-6` unless the
row is about fuzzy equality. Integer rows are exact.

Rows whose only behaviour is an omitted scripting argument (such as
`Vector3.new(5)` or `Vector3int16.new(5, 6)`) are host-level: the Rust
constructors take every component, and the omission rule is recorded in the
construction sections instead of the tables below.

### Vector3

| Expression | Expected |
| --- | --- |
| `Vector3.new(1, 2, 3)` | `(1, 2, 3)` |
| `Vector3.new()` / `Default` | `(0, 0, 0)` |
| `zero`, `one`, `xAxis`, `yAxis`, `zAxis` | `(0,0,0)`, `(1,1,1)`, `(1,0,0)`, `(0,1,0)`, `(0,0,1)` |
| `(1,2,3):Dot((4,5,6))` | `32` |
| `xAxis:Cross(yAxis)` | `(0, 0, 1)` |
| `yAxis:Cross(xAxis)` | `(0, 0, -1)` |
| `xAxis:Cross(xAxis)` | `(0, 0, 0)` |
| `xAxis:Cross((2,0,0))` | `(0, 0, 0)` |
| `(2,3,6).Magnitude` | `7` |
| `(3,4,0).Magnitude` | `5` |
| `zero.Magnitude` | `0` |
| `(0,0,10).Unit` | `(0, 0, 1)` |
| `(3,4,0).Unit` | `(0.6, 0.8, 0)` |
| `zero.Unit` | `(NaN, NaN, NaN)` |
| `(-1.5, 2.25, 0):Abs()` | `(1.5, 2.25, 0)` |
| `(-1.5, 2.25, 0):Ceil()` | `(-1, 3, 0)` |
| `(-1.5, 2.25, 0):Floor()` | `(-2, 2, 0)` |
| `(-1.5, 2.25, 0):Sign()` | `(-1, 1, 0)` |
| `(0, -3, 8):Sign()` | `(0, -1, 1)` |
| `xAxis:Angle(yAxis)` | `pi/2` |
| `xAxis:Angle(xAxis)` | `0` |
| `xAxis:Angle(-xAxis)` | `pi` |
| `(1,1,0):Angle(xAxis)` | `pi/4` |
| `xAxis:Angle(yAxis, zAxis)` | `pi/2` |
| `yAxis:Angle(xAxis, zAxis)` | `-pi/2` |
| `xAxis:Angle(yAxis, -zAxis)` | `-pi/2` |
| `zero:Lerp((10,20,30), 0.5)` | `(5, 10, 15)` |
| `zero:Lerp((10,20,30), 0)` | `(0, 0, 0)` |
| `zero:Lerp((10,20,30), 1)` | `(10, 20, 30)` |
| `zero:Lerp((10,20,30), 2)` | `(20, 40, 60)` |
| `(-1.5, 2.25, 0):Max((0, 5, -1))` | `(0, 5, 0)` |
| `(-1.5, 2.25, 0):Min((0, 5, -1))` | `(-1.5, 2.25, -1)` |
| `(0, 5, 0):Max((3, 0, 0))` | `(3, 5, 0)` |
| `(-1.5, 2.25, -1):Min((-3, 0, 0))` | `(-3, 0, -1)` |
| `(1.001, 2, 3):FuzzyEq((1, 2, 3), 0.01)` | `true` |
| `(1.001, 2, 3):FuzzyEq((1, 2, 3), 0.0001)` | `false` |
| `(1.000001, 2, 3):FuzzyEq((1, 2, 3))` | `true` |
| `(1.000001, 2, 3):FuzzyEq((1, 2, 3), 1e-8)` | `false` |
| `(1, 2, 1):FuzzyEq((1, 1, 1), 0.5)` | `true` (reported observation) |
| `(100, 100, 100):FuzzyEq((1000, 1000, 1000), 10)` | `true` (reported observation) |
| `(20, 0, 0):FuzzyEq(zero, 1)` | `true` (formula consequence) |
| `zero:FuzzyEq((20, 0, 0), 1)` | `false` (formula consequence) |
| `(NaN, 0, 0):FuzzyEq(same)` | `false` |
| `(7, -7, 5) // (2, 2, 2)` | `(3, -4, 2)` |
| `(7, -7, 5) // 2` | `(3, -4, 2)` |
| `(-1, 1, -1) // -2` | `(0, -1, 0)` |
| `(1,2,3) + (4,5,6)` | `(5, 7, 9)` |
| `(4,5,6) - (1,2,3)` | `(3, 3, 3)` |
| `(1,2,3) * (4,5,6)` | `(4, 10, 18)` |
| `(4,5,6) / (1,2,3)` | `(4, 2.5, 2)` |
| `2 * (1,2,3)` | `(2, 4, 6)` |
| `2 + (1,2,3)` | `(3, 4, 5)` |
| `2 - (1,2,3)` | `(1, 0, -1)` |
| `2 / (1,2,4)` | `(2, 1, 0.5)` |
| `-(1,2,3)` | `(-1, -2, -3)` |

### Vector2

| Expression | Expected |
| --- | --- |
| `Vector2.new(3, 4)` | `(3, 4)` |
| `Vector2.new()` / `Default` | `(0, 0)` |
| `zero`, `one`, `xAxis`, `yAxis` | `(0,0)`, `(1,1)`, `(1,0)`, `(0,1)` |
| `(3,4):Dot((3,4))` | `25` |
| `(3,4).Magnitude` | `5` |
| `zero.Magnitude` | `0` |
| `(3,4).Unit` | `(0.6, 0.8)` |
| `(0,4).Unit` | `(0, 1)` |
| `zero.Unit` | `(NaN, NaN)` |
| `xAxis:Cross(yAxis)` | `1` |
| `yAxis:Cross(xAxis)` | `-1` |
| `xAxis:Cross((2,0))` | `0` |
| `(-1.5, 2.25):Abs()` | `(1.5, 2.25)` |
| `(-1.5, 2.25):Ceil()` | `(-1, 3)` |
| `(-1.5, 2.25):Floor()` | `(-2, 2)` |
| `(-1.5, 2.25):Sign()` | `(-1, 1)` |
| `(0, -3):Sign()` | `(0, -1)` |
| `xAxis:Angle(yAxis)` | `pi/2` |
| `yAxis:Angle(xAxis)` | `pi/2` |
| `xAxis:Angle(xAxis)` | `0` |
| `xAxis:Angle(-xAxis)` | `pi` |
| `xAxis:Angle(yAxis, true)` | `pi/2` |
| `yAxis:Angle(xAxis, true)` | `-pi/2` |
| `zero:Lerp((10,20), 0.25)` | `(2.5, 5)` |
| `zero:Lerp((10,20), 2)` | `(20, 40)` |
| `(-1.5, 2.25):Max((0, 5))` | `(0, 5)` |
| `(-1.5, 2.25):Min((0, 5))` | `(-1.5, 2.25)` |
| `(0, 5):Max((3, 0))` | `(3, 5)` |
| `(-3, 0):Min((0, 5))` | `(-3, 0)` |
| `(1.001, 2):FuzzyEq((1, 2), 0.01)` | `true` |
| `(1.001, 2):FuzzyEq((1, 2), 0.0001)` | `false` |
| `(1.000009, 2.000009):FuzzyEq((1, 2))` | `true` |
| `(1.001, 2):FuzzyEq((1, 2))` | `false` |
| `(20, 0):FuzzyEq(zero, 1)` | `false` (no magnitude scaling) |
| `(1,2) + (4,5)` | `(5, 7)` |
| `(4,5) - (1,2)` | `(3, 3)` |
| `(1,2) * (4,5)` | `(4, 10)` |
| `(4,5) / (1,2)` | `(4, 2.5)` |
| `2 * (1,2)` | `(2, 4)` |
| `2 + (1,2)` | `(3, 4)` |
| `2 - (1,2)` | `(1, 0)` |
| `2 / (1,4)` | `(2, 0.5)` |
| `-(1,2)` | `(-1, -2)` |

### Vector2int16

| Expression | Expected |
| --- | --- |
| `Vector2int16.new(3, 4)` | `(3, 4)` |
| `Vector2int16.new()` / `Default` | `(0, 0)` |
| `from_f32(1.9, -1.1)` | `(1, -2)` |
| `from_f32(32768, -32769)` | `(-32768, 32767)` |
| `from_f32(65535, 70000)` | `(-1, 4464)` |
| `from_f32(NaN, +inf)` | `(0, 0)` (implementation choice) |
| `(1, 2):to_vector2()` | `(1, 2)` |
| `from_vector2((-1.5, 2.5))` | `(-2, 2)` |
| `(32767, -32768) + (1, -1)` | `(-32768, 32767)` |
| `(-32768, 1) - (1, 2)` | `(32767, -1)` |
| `(200, -200) * (200, 200)` | `(-25536, 25536)` |
| `(7, -7) / (2, 2)` | `(3, -4)` |
| `(7, -7) / (-2, -2)` | `(-4, 3)` |
| `(-32768, 1) / (-1, 1)` | `(-32768, 1)` |
| `(7, -7) / 2` | `(3, -3)` |
| `(7, -7) / -2` | `(-3, 3)` |
| `(32767, 0) / 0.5` | `(-2, 0)` |
| `(3, -3) * 2.5` | `(7, -7)` |
| `2.5 * (3, -3)` | `(7, -7)` |
| `(32767, 0) * 2` | `(-2, 0)` |

### Vector3int16

| Expression | Expected |
| --- | --- |
| `Vector3int16.new(1, 2, 3)` | `(1, 2, 3)` |
| `Vector3int16.new()` / `Default` | `(0, 0, 0)` |
| `from_f32(1.9, -1.1, 32768)` | `(1, -2, -32768)` |
| `(1, 2, 3):to_vector3()` | `(1, 2, 3)` |
| `from_vector3((-1.5, 2.5, 3))` | `(-2, 2, 3)` |
| `(32767, -32768, 1) + (1, -1, 1)` | `(-32768, 32767, 2)` |
| `(-32768, 1, 2) - (1, 2, 3)` | `(32767, -1, -1)` |
| `(200, -200, 2) * (200, 200, 3)` | `(-25536, 25536, 6)` |
| `(7, -7, 5) / (2, 2, 2)` | `(3, -4, 2)` |
| `(7, -7, 5) / 2` | `(3, -3, 2)` |
| `(3, -3, 4) * 2.5` | `(7, -7, 10)` |
| `2.5 * (3, -3, 4)` | `(7, -7, 10)` |

Multi-argument max/min rows in the earlier tables are chains of the
two-operand Rust methods; the values shown are the documented outcomes after
the first and second fold steps.

## Open questions

1. **Vector3 fuzzy scaling exactly.** The public reference describes a
   magnitude-scaled tolerance but omits the formula. The community-reported
   formula `|a-b| <= (|a|+1)*epsilon`, with the receiver as `a`, is used here.
   The asymmetry's direction has not been independently observed; only the
   reported formula implies it.
2. **Vector3 fuzzy epsilon validation.** The reference asks for a small
   positive epsilon but gives no error semantics. `rbx-math` does not validate
   or clamp the value.
3. **Vector2 fuzzy epsilon domain.** The reference requires `0 < epsilon <=
   0.1` but does not say what happens outside that range. `rbx-math` treats
   the value literally.
4. **Angle of zero-length or NaN vectors.** The reference does not define it.
   `rbx-math` returns `NaN` through the zero denominator and clamps the cosine
   for near-parallel inputs. Whether the engine clamps (and therefore what it
   returns at the exact endpoints) is not publicly stated.
5. **Signed angle when the cross product is perpendicular to the axis or
   zero.** The sign is undefined when `self:Cross(other):Dot(axis) == 0`; the
   reference only defines the right-hand-rule cases. `rbx-math` takes the
   positive sign. This also covers antiparallel vectors.
6. **Min/Max with NaN.** The reference does not define it. The Rust code uses
   `f32::min`/`f32::max`, which prefer the non-NaN operand.
7. **Sign of NaN and negative zero.** The reference states only `-1`, `0`,
   `1`. `rbx-math` returns `0` for `NaN` and for both zeros.
8. **Floor division by zero or with infinities.** The reference lists `//` but
   not these results. The Rust helpers follow IEEE floating-point arithmetic.
9. **Vector2 `//`.** The `Vector2` operation table omits floor division even
   though the types share most operators. Whether the engine accepts it is
   unknown; `rbx-math` does not provide it.
10. **Number-on-the-left arithmetic for `Vector2`.** The `Vector2` table lists
    only vector-left forms, unlike the `Vector3` prose that allows either
    side. `rbx-math` implements number-left `+ - * /` for `Vector2` for
    symmetry; the engine's actual support and operand order are not documented.
11. **Unary minus on the float vectors.** The reference's operation tables list
    only binary forms. `rbx-math` implements `Neg` on both float vector types;
    the engine's documented surface does not mention it.
12. **int16 arithmetic overflow.** Only the constructor's wrap example
    (`32768` to `-32768`) is documented. The operators' overflow behaviour is
    not; `rbx-math` uses two's-complement wrapping for `+`, `-` and `*`.
13. **int16 scalar multiplication rounding.** The reference says nothing about
    non-integer products. `rbx-math` truncates toward zero (the documented
    scalar-division rule) and then wraps.
14. **int16 non-finite inputs.** The reference does not define them.
    `rbx-math` maps `NaN` and infinities to `0` in the number constructor and
    in scalar operators.
15. **int16 division by zero.** The reference does not define it. The Rust
    `/` implementations panic; the engine's script-level error is not
    documented here.
16. **Storage precision at the script boundary.** The public datatype pages
    describe components as numbers without stating storage width. This
    project's contract is `f32` for the float vectors; the exact rounding of
    the engine's scripting boundary is outside this spec.
