# CFrame

## Scope

This spec covers the engine's `CFrame` value type as it is reimplemented by
`rbx-math`:

- storage, component order and value semantics;
- the constructors that build a frame from a position, a look target, a look
  direction (`lookAlong`), Euler angles in `XYZ` and `YXZ` order (`Angles`,
  `fromEulerAnglesXYZ`, `fromEulerAnglesYXZ`, `fromOrientation`), an axis and
  angle, a quaternion, rotation-matrix columns (`fromMatrix`), a pair of
  vectors (`fromRotationBetweenVectors`), and the twelve-number
  position-plus-matrix form;
- the `Position`, `Rotation`, `X`, `Y`, `Z`, `RightVector`, `UpVector` and
  `LookVector` properties;
- the operations `CFrame * CFrame`, `CFrame * Vector3`, `CFrame + Vector3` and
  `CFrame - Vector3`;
- the methods `Inverse`, `Lerp`, `ToWorldSpace`, `ToObjectSpace`,
  `PointToWorldSpace`, `PointToObjectSpace`, `VectorToWorldSpace`,
  `VectorToObjectSpace`, `GetComponents`, `ToEulerAnglesXYZ`,
  `ToEulerAnglesYXZ`, `ToOrientation`, `ToAxisAngle`, `AngleBetween`,
  `FuzzyEq` and `Orthonormalize`;
- the edge cases that the public documentation either defines or leaves open.

Out of scope, because this wave does not implement them:

- the deprecated lowercase aliases (`cframe:inverse()`, `cframe:lerp()`, and so
  on), which behave like their capitalized counterparts;
- conversion between Luau userdata and Rust values;
- the orthonormalization that `BasePart.CFrame` performs when a frame is
  assigned to a part property (this is engine policy outside the value type).

Rust API names use `snake_case`. The Luau overloads map as follows:

- `CFrame.new()` is `CFrame::IDENTITY` (also `CFrame::default()`);
- `CFrame.new(x, y, z)` becomes `CFrame::new(x, y, z)`;
- `CFrame.new(pos)` becomes `CFrame::from_position(pos)`;
- `CFrame.new(pos, lookAt)` becomes `CFrame::look_at(pos, look_at)`, which is
  also the default-up form of `CFrame.lookAt`;
- `CFrame.new(x, y, z, R00..R22)` becomes
  `CFrame::from_components(x, y, z, R00..R22)`;
- `CFrame.new(x, y, z, qX, qY, qZ, qW)` becomes
  `CFrame::from_quaternion(x, y, z, qx, qy, qz, qw)`;
- `CFrame.fromMatrix(pos, vX, vY)` and
  `CFrame.fromMatrix(pos, vX, vY, vZ)` become `CFrame::from_matrix` and
  `CFrame::from_matrix_with_back`;
- `CFrame.lookAt(at, lookAt, up?)` becomes `CFrame::look_at` and
  `CFrame::look_at_with_up`;
- `CFrame.lookAlong(at, direction, up?)` becomes `CFrame::look_along` and
  `CFrame::look_along_with_up`;
- `CFrame.fromRotationBetweenVectors(from, to)` becomes
  `CFrame::from_rotation_between_vectors`;
- `CFrame.fromAxisAngle(axis, angle)` becomes `CFrame::from_axis_angle`;
- `CFrame.fromEulerAnglesXYZ`, `CFrame.Angles`,
  `CFrame.fromEulerAnglesYXZ` and `CFrame.fromOrientation` become
  `CFrame::from_euler_angles_xyz`, `CFrame::angles`,
  `CFrame::from_euler_angles_yxz` and `CFrame::from_orientation`;
- `CFrame:AngleBetween(other)` becomes `angle_between(other)`;
- `CFrame:FuzzyEq(other, epsilon?)` becomes `fuzzy_eq(other)` and
  `fuzzy_eq_with(other, epsilon)`;
- methods and properties drop the leading capital and use `snake_case`, for
  example `CFrame:GetComponents()` is `get_components()` and
  `CFrame.LookVector` is `look_vector()`.

## Sources

Official documentation:

- Roblox Creator Documentation, `CFrame` API reference:
  <https://create.roblox.com/docs/reference/engine/datatypes/CFrame>
- Roblox Creator Documentation, "CFrames" guide:
  <https://create.roblox.com/docs/workspace/cframes>
- Roblox Creator Documentation, `RotationOrder` enum:
  <https://create.roblox.com/docs/reference/engine/enums/RotationOrder>
- Roblox Creator Documentation, `CFrame:FuzzyEq` and `CFrame:AngleBetween`
  reference pages:
  <https://create.roblox.com/docs/reference/engine/datatypes/CFrame/FuzzyEq>
  and
  <https://create.roblox.com/docs/reference/engine/datatypes/CFrame/AngleBetween>

Public community observations used only to corroborate the documentation
(no code or prose is copied from them):

- Developer Forum, "CFrame rotation matrix indices are transposed": shows that
  `GetComponents()` returns the matrix in row-major order and that the right,
  up and look vectors are its columns:
  <https://devforum.roblox.com/t/cframe-rotation-matrix-indices-are-transposed/1556496>
- Developer Forum, "CFrame components naming convention": confirms the
  `r` row/column notation:
  <https://devforum.roblox.com/t/cframe-components-naming-convention/158739>
- Developer Forum, "How does rotation on CFrames work exactly?": reports that
  a frame constructed to look straight up, then rotated by
  `CFrame.Angles(-pi/2, 0, 0)`, looks along world `-X`; this fixes the
  otherwise ambiguous straight-up frame:
  <https://devforum.roblox.com/t/how-does-rotation-on-cframes-work-exactly/807763>
- rbx-dom's MIT-licensed `CFrame`/`Matrix3` definitions, used as a cross-check
  for the column layout and the canonical straight-up/straight-down rotations
  found in the file format's basic-rotation table:
  <https://github.com/rojo-rbx/rbx-dom/blob/master/rbx_types/src/basic_types.rs>
- rbx-dom's public binary-format documentation, rotation-ID table, which lists
  axis-aligned rotations as Euler angles applied in `YXZ` order:
  <https://github.com/rojo-rbx/rbx-dom/blob/master/docs/attributes.md>

## Behaviour

### Storage and value semantics

A `CFrame` stores twelve `f32` values:

- a position, three values `x, y, z`;
- a 3x3 rotation matrix, nine values stored row-major in the order
  `R00, R01, R02, R10, R11, R12, R20, R21, R22`.

The matrix is a local-to-world transform whose **columns** are the frame's
local axes expressed in world space:

| Column 1 (right) | Column 2 (up) | Column 3 (back) |
| --- | --- | --- |
| `R00` | `R01` | `R02` |
| `R10` | `R11` | `R12` |
| `R20` | `R21` | `R22` |

Therefore:

- `RightVector = (R00, R10, R20)`;
- `UpVector = (R01, R11, R21)`;
- the third column `(R02, R12, R22)` points **backwards**;
- `LookVector = (-R02, -R12, -R22)`.

The identity frame has position `(0, 0, 0)` and identity rotation, so it looks
along `-Z`, has right `+X` and up `+Y`. Two frames are equal only when all
twelve values are equal. Frames are plain copyable values.

### Rotation conventions

All angles are in radians. Positive rotations follow the right-hand rule, as
documented for `CFrame.fromAxisAngle`: a positive angle turns
counter-clockwise when viewed from the tip of the axis looking toward the
origin. With this sense the three elementary rotations are:

```
Rx(a) = [ 1    0     0  ]   Ry(a) = [ cos a  0  sin a ]   Rz(a) = [ cos a  -sin a  0 ]
        [ 0  cos a -sin a ]           [   0    1    0   ]           [ sin a   cos a  0 ]
        [ 0  sin a  cos a ]           [-sin a  0  cos a ]           [   0       0    1 ]
```

The Euler constructors apply rotations in the order named:

- `fromEulerAnglesXYZ(rx, ry, rz)` and `Angles(rx, ry, rz)` produce
  `Rx(rx) * Ry(ry) * Rz(rz)`, i.e. the X rotation is applied to a point first.
  The API documentation gives exactly this product as the definition of the
  `XYZ` order.
- `fromEulerAnglesYXZ(rx, ry, rz)` and `fromOrientation(rx, ry, rz)` produce
  `Ry(ry) * Rx(rx) * Rz(rz)`, i.e. the Y rotation is applied first. The
  arguments remain the X, Y and Z angles; only the application order changes.
  The community binary-format rotation table lists axis-aligned rotations as
  `YXZ` Euler triples and agrees with this convention: its `0x1f` entry is
  `(90, 90, 0)` degrees, which is the straight-up frame below, and its `0x0d`
  entry is `(-90, -90, 0)` degrees, which is the straight-down frame.

Both constructors produce a frame with position `(0, 0, 0)`.

### Constructors

**Identity, position, components.**

- `CFrame.new()` has position `(0, 0, 0)` and identity rotation.
- `CFrame.new(x, y, z)` and `CFrame.new(pos)` have the given position and
  identity rotation.
- `CFrame.new(x, y, z, R00, R01, R02, R10, R11, R12, R20, R21, R22)` stores
  the nine rotation numbers verbatim in row-major order, with no
  normalization or orthonormalization. It is the inverse of
  `GetComponents`.

**Look at.**

`CFrame.lookAt(at, lookAt, up = Vector3.yAxis)` and the legacy
`CFrame.new(pos, lookAt)` place the frame at `at` and point its look vector at
`lookAt`. Writing `d = normalize(lookAt - at)`:

1. `RightVector = normalize(d cross up)`.
2. `BackVector = -d`.
3. `UpVector = BackVector cross RightVector`.

This makes `RightVector`, `UpVector` and `BackVector` an orthonormal
right-handed basis, and projects the requested `up` onto the plane
perpendicular to the look direction. The legacy two-argument constructor uses
world `+Y` as `up`.

The look direction can be parallel to `up`. The documentation for the legacy
constructor says that when looking directly up (pitch `+90` degrees), the
reference up direction switches to the world **X** axis. More generally, this
spec replaces a parallel reference up with world `X`, and uses world `Y` when
the look direction itself lies along world `X`, so the reference is never
parallel to the look direction. Applying that rule to the formula above:

- looking straight up, `d = (0, 1, 0)`: right `(0, 0, -1)`, up `(1, 0, 0)`,
  look `(0, 1, 0)`;
- looking straight down, `d = (0, -1, 0)`: right `(0, 0, 1)`, up `(1, 0, 0)`,
  look `(0, -1, 0)`.

The second case is the symmetric extension of the documented rule. Both bases
also appear as canonical basic rotations in the community file-format
implementation cited above, which supports the column layout and the fallback
choice; the API documentation still does not state the straight-down case, so
it remains an open question. `at == lookAt` leaves the direction undefined.

**Look along.**

`CFrame.lookAlong(at, direction, up = Vector3.yAxis)` is defined as
`CFrame.lookAt(at, at + direction, up)`. The frame sits at `at` and its look
vector is the unit vector along `direction`; the length of `direction` has no
effect. All of the look-at rules above, including the fallback when the look
direction is parallel to `up`, apply unchanged. A zero `direction` makes the
target equal `at`, so the result is undefined.

**Rotation matrix columns.**

`CFrame.fromMatrix(pos, vX, vY, vZ?)` stores `vX`, `vY` and `vZ` as the three
columns of the rotation. `vZ` is the negated look vector, not the look
vector. When `vZ` is omitted it is `normalize(vX cross vY)`; this is the
documented default. The supplied `vX` and `vY` are stored as given, so
callers that need an orthonormal frame must supply orthonormal columns or
call `Orthonormalize`.

**Axis-angle.**

`CFrame.fromAxisAngle(axis, angle)` normalizes `axis` and produces the
right-handed rotation by `angle` radians about it, with position
`(0, 0, 0)`. A zero axis is undefined. The standard Rodrigues form is used:
for a unit axis `u = (x, y, z)`, cosine `c` and sine `s` of the angle, and
`t = 1 - c`:

```
R = [ t x^2 + c    t x y - s z   t x z + s y ]
    [ t x y + s z  t y^2 + c     t y z - s x ]
    [ t x z - s y  t y z + s x   t z^2 + c   ]
```

**Quaternion.**

`CFrame.new(x, y, z, qX, qY, qZ, qW)` stores the position `(x, y, z)` and
builds the rotation from the quaternion `(qX, qY, qZ, qW)`. The documentation
expects a unit quaternion but normalizes it when it is not, so `q` and any
non-zero scalar multiple of `q` describe the same rotation. For a unit
quaternion `(x, y, z, w)` the matrix is:

```
R = [ 1 - 2(y^2 + z^2)   2(x y - w z)       2(x z + w y)     ]
    [ 2(x y + w z)       1 - 2(x^2 + z^2)   2(y z - w x)     ]
    [ 2(x z - w y)       2(y z + w x)       1 - 2(x^2 + y^2) ]
```

The zero quaternion cannot be normalized; its rotation is undefined.

**Rotation between vectors.**

`CFrame.fromRotationBetweenVectors(from, to)` builds a frame with position
`(0, 0, 0)` and the shortest-arc rotation that turns `from` toward `to`.
Both inputs are normalized first, so their lengths do not matter. Writing
`c = clamp(normalize(from) dot normalize(to), -1, 1)`:

- when `c == 1`, the vectors are aligned and the result is the identity;
- when `c == -1`, the vectors are opposite and every half-turn about an axis
  perpendicular to `from` is a valid answer. This implementation uses the
  world axis least aligned with `from`, projected into `from`'s perpendicular
  plane and normalized, then rotates by `pi` about it;
- otherwise the axis is `from cross to` and the angle is `acos(c)`, following
  the right-hand rule.

A zero input has no direction and leaves the result undefined.

### Properties and direction vectors

- `Position` is the stored position; `X`, `Y`, `Z` are its components.
- `Rotation` is a copy of the frame with position `(0, 0, 0)` and the same
  rotation matrix.
- `RightVector` is the first matrix column, `UpVector` the second, and
  `LookVector` the negated third. For example, identity has right `(1,0,0)`,
  up `(0,1,0)` and look `(0,0,-1)`.

### Composition and transforms

Let `A` have rotation `RA` and position `pA`, and `B` have rotation `RB` and
position `pB`. Then:

- `A * B` has rotation `RA * RB` and position `pA + RA * pB`. Equivalently,
  `B` is applied first, in `A`'s object space.
- `A * v` for a vector is `RA * v + pA`, a point transform from object space
  to world space.
- `A + v` keeps `RA` and sets the position to `pA + v`, a world-space
  translation.
- `A - v` keeps `RA` and sets the position to `pA - v`.

Composition is associative and not commutative, and `cf * cf:Inverse()` is
the identity.

### Inverse

`cf.inverse()` transposes the rotation matrix and sets the position to
`-(R^T * p)`. The transposed matrix is the inverse rotation only when the
rotation is orthonormal; this is the documented behavior for frames produced
by the constructors.

### Interpolation

`cf.lerp(goal, alpha)` interpolates the position linearly:

```
p = p_cf + (p_goal - p_cf) * alpha
```

and the rotation with spherical linear interpolation along the shortest arc.
The two rotations are treated as unit quaternions; if their dot product is
negative, one quaternion is negated before interpolation so that the shorter
of the two arcs is taken. For exactly coincident rotations a normalized
linear interpolation is used to avoid a division by zero.

`alpha == 0` returns `cf` exactly and `alpha == 1` returns `goal` exactly.
Values outside `[0, 1]` extrapolate along the same path in this
implementation; the public documentation does not say whether the engine
clamps them (see open questions). Interpolation assumes orthonormal
rotations.

### World-space and object-space helpers

- `cf.to_world_space(other)` is `cf * other`.
- `cf.to_object_space(other)` is `cf.inverse() * other`.
- `cf.point_to_world_space(p)` is `cf * p` (translation included).
- `cf.point_to_object_space(p)` is `cf.inverse() * p`.
- `cf.vector_to_world_space(v)` applies only the rotation: `R * v`.
- `cf.vector_to_object_space(v)` applies only the inverse rotation:
  `R^T * v`.

The `ToWorldSpace` and `ToObjectSpace` methods transform whole frames; the
point and vector variants transform a single `Vector3`. Direction vectors
ignore the frame's position.

### Euler decomposition

`to_euler_angles_xyz()` returns a triple `(rx, ry, rz)` that rebuilds the
rotation with `from_euler_angles_xyz`. With the matrix entries named as in
the storage section:

- `ry = asin(R02)`, in `[-pi/2, pi/2]`;
- when `cos(ry)` is non-zero:
  `rx = atan2(-R12, R22)` and `rz = atan2(-R01, R00)`;
- at gimbal lock (`R02 = ±1`), `rz = 0` and
  `rx = atan2(R21, -sign(R02) * R20)`.

`to_euler_angles_yxz()` returns a triple for `from_euler_angles_yxz`:

- `rx = asin(-R12)`, in `[-pi/2, pi/2]`;
- when `cos(rx)` is non-zero:
  `ry = atan2(R02, R22)` and `rz = atan2(R10, R11)`;
- at gimbal lock (`R12 = ±1`), `rz = 0` and
  `ry = atan2(-R12 * R01, R00)`.

`to_orientation()` is an alias for `to_euler_angles_yxz()`. The documentation
calls the result "approximate": the decomposition is not unique near gimbal
lock, and `(rx, ry, rz)` may differ from the triple originally used to build
the frame while still producing the same rotation. For example, a `180`
degree rotation about `Y` can be described as `(pi, 0, pi)` or `(0, pi, 0)`;
the first is the representative this decomposition returns because
`asin(0) = 0`.

### Axis-angle decomposition

`to_axis_angle()` returns `(axis, angle)` with a unit axis and an angle in
`[0, pi]` such that `from_axis_angle(axis, angle)` rebuilds the rotation. A
positive angle follows the right-hand rule around the axis. If the rotation
is the identity, the angle is `0` and the axis is `(0, 0, 1)`. If the angle
is `pi`, the axis and its negation describe the same rotation, so the sign is
not fixed.

### Orientation comparison

`angle_between(other)` ignores both positions. With the rotation matrices
`RA` and `RB`, it forms the relative rotation `R = RA * RB^T` and returns

```
acos(clamp((trace(R) - 1) / 2, -1, 1))
```

which lies in `[0, pi]`. For orthonormal rotations this is the shortest
rotation angle that takes one orientation to the other. The trace formula is
still total for non-orthonormal finite matrices, but it no longer has that
geometric meaning.

`fuzzy_eq(other)` compares with the default tolerance
`CFrame::FUZZY_EPSILON = 1e-5`; `fuzzy_eq_with(other, epsilon)` takes an
explicit tolerance. Position passes when every component satisfies
`|a - b| <= epsilon`. Rotation passes when [`angle_between`](#orientation-comparison)
is at most `epsilon`. The public documentation describes the rotation test as
a "fast approximation of the angle difference" but does not pin the formula;
this spec uses the relative angle directly. A negative or `NaN` `epsilon`
makes every comparison fail.

### GetComponents

`get_components()` returns the twelve stored values in the order
`x, y, z, R00, R01, R02, R10, R11, R12, R20, R21, R22`. It is the inverse of
the twelve-argument constructor, so values read from a frame and passed back
reproduce it exactly.

### Orthonormalize

`orthonormalize()` keeps the position and returns an orthonormal rotation:

1. Normalize the right column (first matrix column).
2. Remove the right column's component from the up column (second column)
   and normalize the result.
3. Set the back column to `right cross up`.
4. Rebuild the matrix from those three columns.

If the right column cannot be normalized (for example, a zero or non-finite
column), it is replaced by world `+X`. If the up column becomes degenerate
after removing the right component, a world axis least aligned with `right`
is projected onto `right`'s perpendicular plane and normalized instead. The
result is always a valid orthonormal rotation with the original position.
The public documentation does not say which columns the engine preserves or
what it does for degenerate input, so those choices are recorded as open
questions.

### Edge cases

| Situation | Behaviour |
| --- | --- |
| Looking straight up along world `+Y` | Reference up becomes world `X`. Result: right `(0,0,-1)`, up `(1,0,0)`, look `(0,1,0)`. |
| Looking straight down along world `-Y` | Symmetric extension: reference up becomes world `X`. Result: right `(0,0,1)`, up `(1,0,0)`, look `(0,-1,0)`. |
| Look direction parallel to a caller-supplied `up` | Reference up becomes world `X`, or world `Y` if the look direction is along world `X`. |
| `lookAt == at` | Undefined; the look direction cannot be normalized. |
| `fromMatrix` with parallel or zero `vX`, `vY` | The default back column is `cross(vX, vY)` divided by zero length, so it is non-finite. Supplying `vZ` explicitly avoids this. |
| Zero axis in `fromAxisAngle` | Undefined; the axis cannot be normalized. |
| Zero direction in `lookAlong` | Equivalent to `lookAt(at, at)`; the look direction is undefined. |
| Zero quaternion in the seven-argument constructor | Normalization divides by zero, so the rotation components are non-finite. |
| Zero input to `fromRotationBetweenVectors` | Undefined; the vector has no direction. |
| Exactly opposite inputs to `fromRotationBetweenVectors` | A half-turn about an arbitrary perpendicular axis; the axis sign is not unique. |
| `AngleBetween` on a non-orthonormal frame | The trace formula still returns a value in `[0, pi]`, but it is not a geometric angle. |
| `FuzzyEq` with the default tolerance | Position components and the relative rotation angle must both be within `1e-5`. |
| Euler gimbal lock (`ry = ±pi/2` for XYZ, `rx = ±pi/2` for YXZ) | Decomposition sets the third angle to `0` and folds it into the first; many equivalent triples exist. |
| Identity `ToAxisAngle` | Axis `(0,0,1)`, angle `0`. |
| `ToAxisAngle` with angle `pi` | Axis sign is arbitrary; `(axis, pi)` and `(-axis, pi)` describe the same rotation. |
| `Orthonormalize` on a zero or degenerate rotation | Falls back to reference world axes as described above; the result is always finite for finite input. |
| Non-orthonormal frame passed to `Lerp` or `Inverse` | Results follow the matrix formulas; `Lerp` first treats the rotation as a quaternion, which assumes orthonormality. |
| `Lerp` with `alpha` outside `[0,1]` | Extrapolates in this implementation; the engine's clamping behaviour is undocumented. |

### Open questions

1. **`Lerp` and out-of-range alpha.** The public documentation only defines
   `alpha = 0` and `alpha = 1`. It does not state whether values outside
   `[0, 1]` are clamped. This implementation does not clamp; it continues the
   same linear/slerp path.
2. **Straight-down look-at.** The documentation only says that the reference
   up switches to the `X` axis when the target is directly *above* the
   position. This spec applies the same fallback when the target is directly
   below, which is the natural symmetric rule. For a caller-supplied `up`
   that is parallel to the look direction, the docs are also silent; this
   spec falls back to `X` and then `Y`. The resulting straight-down basis
   matches a canonical basic rotation in the file format, which strongly
   suggests the engine behaves the same way, but the API documentation does
   not state it. Whether the engine keeps a caller-supplied parallel reference
   and produces a degenerate/NaN frame has not been publicly documented.
3. **Zero-length look direction.** The documentation does not define
   `CFrame.lookAt(p, p)`. This spec treats it as undefined.
4. **Normalization in `fromMatrix`.** The reference documents normalization
   only for the computed default `vZ = vX:Cross(vY).Unit`. It does not say
   whether supplied `vX` and `vY` are normalized. This spec stores them
   verbatim.
5. **`Orthonormalize` details.** The docs do not state which column is
   preserved, how a non-orthogonal column is repaired, or what happens for a
   degenerate matrix. This spec defines the right column as the anchor, the
   up column as the repaired second axis, and the back column as their cross
   product, with world-axis fallbacks for unusable columns.
6. **Euler representatives.** At gimbal lock and at rotations near `180`
   degrees, the returned triple is one of several equivalent choices. The
   docs call the result approximate but do not pin the representative. This
   spec pins `rz = 0` at gimbal lock and principal-range `asin` values.
7. **`ToAxisAngle` degenerate cases.** The docs promise a unit axis and an
   angle, but do not state the axis for zero rotation or the sign convention
   at `pi`. This spec returns `(0,0,1)` for zero rotation and accepts either
   sign at `pi`.
8. **Twelve-number constructor and orthonormalization.** The docs note that
   `BasePart.CFrame` orthonormalizes on assignment but other APIs do not.
   This spec stores the nine numbers verbatim in the constructor.
9. **Finite-precision agreement.** The original engine computes in `f32` but
   may use different operation orders; exact bit equality is not expected.
   Tests compare with a tolerance. The legacy two-argument constructor's
   documentation also warns of numerical instability around `82` degrees
   pitch; this spec uses the mathematically stable cross-product form and
   does not attempt to reproduce any specific error pattern, so exact
   agreement in that range is unverified.
10. **`FuzzyEq` rotation formula.** The reference says the rotation test is a
    "fast approximation of the angle difference" but does not give the
    approximation. This spec computes the relative rotation angle from the
    matrix trace and compares it with `epsilon` directly. It also treats the
    position check as an absolute per-component tolerance rather than the
    magnitude-scaled tolerance that `Vector3:FuzzyEq` uses. Both choices need
    corroboration against the engine.
11. **`FuzzyEq` tolerance domain.** The reference asks for a small positive
    `epsilon` but does not define other values. This crate does not validate
    it: negative and `NaN` tolerances make the comparison fail.
12. **Opposite vectors in `fromRotationBetweenVectors`.** The shortest arc is
    not unique for antiparallel inputs. The reference does not state which
    perpendicular axis the engine chooses; this spec uses a stable world-axis
    fallback, and only the resulting half-turn is pinned by tests, not the
    axis sign.
13. **Zero quaternion.** The reference says the quaternion is normalized but
    does not define the zero quaternion. This crate performs the division and
    yields non-finite rotation components.
14. **Zero direction in `lookAlong`.** The reference defines the constructor
    as `lookAt(at, at + direction)` but does not discuss a zero direction.
    This spec treats it as undefined, like `lookAt(at, at)`.

## Test vectors

All angles are radians. Comparisons use an absolute tolerance of `1e-4`,
which is generous enough for `f32` trigonometric round trips.

### V1: identity

| Expression | Expected |
| --- | --- |
| `CFrame.new()` position | `(0, 0, 0)` |
| `GetComponents()` | `0,0,0, 1,0,0, 0,1,0, 0,0,1` |
| `RightVector` | `(1, 0, 0)` |
| `UpVector` | `(0, 1, 0)` |
| `LookVector` | `(0, 0, -1)` |

### V2: `Angles(0, pi/2, 0)` (acceptance vector)

Matrix:

```
[ 0  0  1 ]
[ 0  1  0 ]
[-1  0  0 ]
```

| Expression | Expected |
| --- | --- |
| `GetComponents()` | `0,0,0, 0,0,1, 0,1,0, -1,0,0` |
| `cf * Vector3::X_AXIS` | `(0, 0, -1)` |
| `cf * Vector3::Z_AXIS` | `(1, 0, 0)` |
| `RightVector` | `(0, 0, -1)` |
| `UpVector` | `(0, 1, 0)` |
| `LookVector` | `(-1, 0, 0)` |

### V3: single-axis quarter turns

`Angles(pi/2, 0, 0)` (matrix `[1,0,0; 0,0,-1; 0,1,0]`):

| Expression | Expected |
| --- | --- |
| `RightVector` | `(1, 0, 0)` |
| `UpVector` | `(0, 0, 1)` |
| `LookVector` | `(0, 1, 0)` |

`Angles(0, 0, pi/2)` (matrix `[0,-1,0; 1,0,0; 0,0,1]`):

| Expression | Expected |
| --- | --- |
| `RightVector` | `(0, 1, 0)` |
| `UpVector` | `(-1, 0, 0)` |
| `LookVector` | `(0, 0, -1)` |

### V4: Euler angles `XYZ = (30, 45, 60)` degrees

`rx = 0.5235988`, `ry = 0.7853982`, `rz = 1.0471976`.

Matrix entries:

| `R00` | `R01` | `R02` | `R10` | `R11` | `R12` | `R20` | `R21` | `R22` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `0.3535534` | `-0.6123724` | `0.7071068` | `0.9267767` | `0.1268265` | `-0.3535534` | `0.1268265` | `0.7803301` | `0.6123725` |

`ToEulerAnglesXYZ()` returns `(0.5235988, 0.7853982, 1.0471976)` within
tolerance.

### V5: Euler angles `YXZ = (30, 45, 60)` degrees

Same input angles, `fromOrientation`/`fromEulerAnglesYXZ`.

Matrix entries:

| `R00` | `R01` | `R02` | `R10` | `R11` | `R12` | `R20` | `R21` | `R22` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `0.6597396` | `-0.4355957` | `0.6123724` | `0.75` | `0.4330127` | `-0.5` | `-0.0473672` | `0.7891491` | `0.6123725` |

`ToEulerAnglesYXZ()` returns the same three angles within tolerance.

### V6: Euler round trips and gimbal lock

| Input constructor | Input angles | Decomposition | Expected angles |
| --- | --- | --- | --- |
| `fromEulerAnglesXYZ` | `(0.3, -0.7, 1.1)` | `ToEulerAnglesXYZ` | `(0.3, -0.7, 1.1)` |
| `fromEulerAnglesYXZ` | `(-0.4, 0.9, 2.1)` | `ToEulerAnglesYXZ` | `(-0.4, 0.9, 2.1)` |
| `fromEulerAnglesXYZ` | `(0.3, pi/2, 0.4)` | `ToEulerAnglesXYZ` | `(0.7, pi/2, 0)` |
| `fromEulerAnglesXYZ` | `(0.3, -pi/2, 0.4)` | `ToEulerAnglesXYZ` | `(-0.1, -pi/2, 0)` |
| `fromEulerAnglesYXZ` | `(pi/2, 0.3, 0.4)` | `ToEulerAnglesYXZ` | `(pi/2, -0.1, 0)` |
| `fromEulerAnglesYXZ` | `(-pi/2, 0.3, 0.4)` | `ToEulerAnglesYXZ` | `(-pi/2, 0.7, 0)` |

For every row, rebuilding the frame from the decomposition must reproduce
the input rotation within tolerance. For angles outside the principal
ranges, only the rebuilt rotation is compared, not the raw angles.

Cross-check against the public format rotation table:

| Expression | Expected rotation |
| --- | --- |
| `fromOrientation(pi/2, pi/2, 0)` | the straight-up look-at frame from V8 |
| `fromOrientation(-pi/2, -pi/2, 0)` | the straight-down look-at frame from V8 |

### V7: axis-angle

| Expression | Expected |
| --- | --- |
| `fromAxisAngle((0,1,0), pi/2).GetComponents()` | `0,0,0, 0,0,1, 0,1,0, -1,0,0` |
| `fromAxisAngle((0,2,0), pi/2)` rotation | same as above |
| `fromAxisAngle((1,2,3), 0.7).ToAxisAngle()` | axis `(1,2,3)/sqrt(14)`, angle `0.7` |
| `CFrame.identity:ToAxisAngle()` | axis `(0,0,1)`, angle `0` |
| `Angles(0,-pi/2,0):ToAxisAngle()` | axis `(0,-1,0)`, angle `pi/2` |
| `fromAxisAngle((1,0,0), pi):ToAxisAngle()` | axis `(±1,0,0)`, angle `pi` |
| `fromAxisAngle((1,1,1)/sqrt(3), pi):ToAxisAngle()` | axis `±(1,1,1)/sqrt(3)`, angle `pi` |

In every case `fromAxisAngle(axis, angle)` must rebuild the original rotation
within tolerance.

### V8: look-at

| Call | Position | Right | Up | Look |
| --- | --- | --- | --- | --- |
| `lookAt((0,0,0), (0,0,-1))` | `(0,0,0)` | `(1,0,0)` | `(0,1,0)` | `(0,0,-1)` |
| `lookAt((0,0,0), (1,0,0))` | `(0,0,0)` | `(0,0,1)` | `(0,1,0)` | `(1,0,0)` |
| `lookAt((0,0,0), (0,1,0))` | `(0,0,0)` | `(0,0,-1)` | `(1,0,0)` | `(0,1,0)` |
| `lookAt((0,0,0), (0,-1,0))` | `(0,0,0)` | `(0,0,1)` | `(1,0,0)` | `(0,-1,0)` |
| `lookAt((5,10,0), (5,10,-1))` | `(5,10,0)` | `(1,0,0)` | `(0,1,0)` | `(0,0,-1)` |

The straight-up frame's matrix is:

```
[ 0  1  0 ]
[ 0  0 -1 ]
[-1  0  0 ]
```

Corroborating observation: multiplying that frame by
`Angles(-pi/2, 0, 0)` yields a look vector of `(-1, 0, 0)`.

The straight-down frame's matrix is:

```
[ 0  1  0 ]
[ 0  0  1 ]
[ 1  0  0 ]
```

### V9: fromMatrix and the twelve-number form

| Expression | Expected |
| --- | --- |
| `fromMatrix((0,5,0), (1,0,0), (0,1,0))` | position `(0,5,0)`, identity rotation |
| default `vZ` of the call above | `(0,0,1)` |
| `fromMatrix((0,0,0), (0,0,-1), (1,0,0))` | the straight-up look-at frame from V8 |
| `fromComponents(0,0,0, 0,1,0, 0,0,-1, -1,0,0)` | the straight-up look-at frame from V8 |
| `fromComponents(1.5,-2.5,3.5, 0.1,0.2,0.3, 0.4,0.5,0.6, 0.7,0.8,0.9).GetComponents()` | the same twelve values, exactly |

### V10: composition and vector arithmetic

Let `A = new(1,2,3) * Angles(0, pi/2, 0)` and `B = new(4,5,6)`.

| Expression | Expected |
| --- | --- |
| `(A * B).Position` | `(7, 7, -1)` |
| `(A * B).Rotation` | `A.Rotation` |
| `A * Vector3::X_AXIS` | `(1, 2, 2)` |
| `(A + (0,1,0)).Position` | `(1, 3, 3)` |
| `(A - (0,1,0)).Position` | `(1, 1, 3)` |

### V11: inverse

For the same `A`:

| Expression | Expected |
| --- | --- |
| `A:Inverse().Position` | `(3, -2, -1)` |
| `A:Inverse().Rotation` | `Angles(0, -pi/2, 0)` |
| `A * A:Inverse()` | identity |
| `A:Inverse() * A` | identity |

### V12: interpolation

| Expression | Expected |
| --- | --- |
| `identity:lerp(goal, 0)` | `identity` |
| `identity:lerp(goal, 1)` | `goal` |
| `identity:lerp(goal, 0.5)` with `goal = new(10,20,30) * Angles(0, pi/2, 0)` | position `(5,10,15)`, rotation `Angles(0, pi/4, 0)` |
| `identity:lerp(Angles(0, 3*pi/2, 0), 0.5)` | rotation `Angles(0, -pi/4, 0)` (shortest arc) |

`Angles(0, pi/4, 0)` has matrix entries
`0.7071068, 0, 0.7071068, 0, 1, 0, -0.7071068, 0, 0.7071068`.

### V13: world-space and object-space helpers

For `cf = new(5,10,0)` (identity rotation):

| Expression | Expected |
| --- | --- |
| `cf:ToWorldSpace(new(0,2,0))` | `new(5,12,0)` |
| `cf:PointToWorldSpace((0,4,0))` | `(5,14,0)` |
| `cf:VectorToWorldSpace((0,4,0))` | `(0,4,0)` |

For a rotated frame, the following round trips hold within tolerance:

- `cf:ToObjectSpace(cf:ToWorldSpace(other)) == other`;
- `cf:PointToObjectSpace(cf:PointToWorldSpace(p)) == p`;
- `cf:VectorToObjectSpace(cf:VectorToWorldSpace(v)) == v`;
- `cf:VectorToWorldSpace(v) == cf.Rotation * v`, so the position is ignored.

### V14: orthonormalize

| Input rotation columns | Expected rotation |
| --- | --- |
| right `(2,0,0)`, up `(2,3,0)`, back `(0,0,4)` | identity |
| all nine rotation values zero | identity |

The position is preserved in both cases. For example,
`fromComponents(1,2,3, 2,2,0, 0,3,0, 0,0,4).Orthonormalize()` equals
`new(1,2,3)`.

An already orthonormal rotation is unchanged within tolerance by
`Orthonormalize`.

### V15: lookAlong

| Expression | Expected |
| --- | --- |
| `lookAlong((1,2,3), (0,-2,0))` | equal to `lookAt((1,2,3), (1,0,3))`; position `(1,2,3)`, look `(0,-1,0)` |
| `lookAlong((1,2,3), (0,0,5), up = (1,0,0))` | look `(0,0,1)`, up `(1,0,0)` |
| `lookAlong(at, (0,0,0))` | undefined; equivalent to `lookAt(at, at)` |

### V16: quaternion constructor

| Expression | Expected |
| --- | --- |
| `new(1,2,3)` with quaternion `(0,0,0,1)` | `new(1,2,3)` |
| quaternion `(0, sin(pi/4), 0, cos(pi/4))` at the origin | `Angles(0, pi/2, 0)` |
| quaternion `(0,2,0,2)`, not unit length | the same rotation as the row above |
| quaternion `(0,0,0,-1)` | identity rotation |
| quaternion `(0,0,0,0)` | undefined; the rotation components are non-finite |

### V17: fromRotationBetweenVectors

| Expression | Expected |
| --- | --- |
| `fromRotationBetweenVectors((0,2,0), (3,0,0))` | position `(0,0,0)`, `(0,1,0)` maps to `(1,0,0)`, rotation equals `fromAxisAngle((0,0,-1), pi/2)` |
| `fromRotationBetweenVectors((5,0,0), (2,0,0))` | identity rotation |
| `fromRotationBetweenVectors((0,1,0), (0,-3,0))` | `(0,1,0)` maps to `(0,-1,0)`, rotation equals `fromAxisAngle((1,0,0), pi)` |
| `fromRotationBetweenVectors((1,1,0), (1,-1,0))` | normalized `(1,1,0)` maps to normalized `(1,-1,0)` |
| either input `(0,0,0)` | undefined |

### V18: AngleBetween

| Expression | Expected |
| --- | --- |
| `identity:AngleBetween(Angles(0, pi/2, 0))` | `pi/2` |
| `Angles(0, pi/2, 0):AngleBetween(identity)` | `pi/2` |
| `identity:AngleBetween(Angles(0, 3*pi/2, 0))` | `pi/2` (shortest orientation difference) |
| `new(5,6,7):AngleBetween(new(-1,-2,-3))` | `0` (position is ignored) |
| `Angles(0, pi/2, 0):AngleBetween(Angles(0, -pi/2, 0))` | `pi` |
| `a:AngleBetween(b)` versus `b:AngleBetween(a)` | equal, and both in `[0, pi]` |

### V19: FuzzyEq

Let `frame = new(10,20,30) * Angles(0, pi/2, 0)`.

| Expression | Expected |
| --- | --- |
| `frame:FuzzyEq(frame)` | `true` |
| `frame:FuzzyEq(frame + (1e-6, -1e-6, 1e-6))` | `true` at the default tolerance |
| `frame:FuzzyEq(frame + (1e-4, 0, 0))` | `false` at the default tolerance |
| `frame:FuzzyEq(frame + (0.02, 0, 0), 0.01)` | `false` |
| `frame:FuzzyEq(frame * Angles(0.005, 0, 0), 0.01)` | `true` |
| `frame:FuzzyEq(frame * Angles(0.02, 0, 0), 0.01)` | `false` |
| `frame:FuzzyEq(frame + (1e-6, 0, 0), 0)` | `false` |
| any comparison with a negative or `NaN` tolerance | `false` |
