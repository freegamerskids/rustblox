# Instance tree and change signals

Behavioural specification for the `rbx-dom` instance tree. This document describes
observable behaviour only; it contains no implementation and no material derived
from the proprietary engine's code.

## 1. Scope

This spec covers:

- instance identity, `Name`, `ClassName`, `Parent`, children, ancestors and descendants;
- the rules for assigning `Parent`, including cycles, the lock applied by `Destroy`,
  and the special position of services and the `DataModel` root;
- `Destroy`, `ClearAllChildren`, `Clone`, `Archivable`, and `Instance.new`;
- the lookup family: `GetChildren`, `GetDescendants`, `FindFirstChild`,
  `FindFirstChildOfClass`, `FindFirstChildWhichIsA`, `FindFirstAncestor`,
  `FindFirstAncestorOfClass`, `FindFirstAncestorWhichIsA`, `IsA`,
  `IsAncestorOf`, `IsDescendantOf`, and `GetFullName`;
- attributes (value types, name rules, operations, signals);
- tags and `CollectionService` (set semantics, membership in the `DataModel`,
  query results, signals);
- the change signals `ChildAdded`, `ChildRemoved`, `DescendantAdded`,
  `DescendantRemoving`, `AncestryChanged`, `Changed`,
  `GetPropertyChangedSignal`, `AttributeChanged`,
  `GetAttributeChangedSignal`, and `Destroying`, including a canonical firing
  order and the difference between immediate and deferred signal behaviour.

Out of scope:

- class metadata and class inheritance tables (owned by `rbx-reflection`);
- rbxl/rbxm encodings of parents, attributes and tags (owned by `rbx-formats`);
- replication, streaming, network ownership and client/server conflict resolution;
- physics-driven property changes and `ValueBase`'s modified `Changed` event;
- garbage collection, memory ownership and thread-safety annotations;
- Studio-only editing behaviour, except where it defines an API rule
  (`Archivable` on Duplicate/Copy-Paste).

## 2. Sources

Public documentation:

| Key | Source |
|---|---|
| S1 | Roblox Creator Hub, `Instance` class reference: <https://create.roblox.com/docs/reference/engine/classes/Instance> |
| S2 | Roblox Creator Hub, `Object` class reference: <https://create.roblox.com/docs/reference/engine/classes/Object> |
| S3 | Roblox Creator Hub, `Instance` datatype constructor (`Instance.new`, `Instance.fromExisting`): <https://create.roblox.com/docs/reference/engine/datatypes/Instance> |
| S4 | Roblox Creator Hub, `DataModel` class reference: <https://create.roblox.com/docs/reference/engine/classes/DataModel> |
| S5 | Roblox Creator Hub, `ServiceProvider` class reference: <https://create.roblox.com/docs/reference/engine/classes/ServiceProvider> |
| S6 | Roblox Creator Hub, `CollectionService` class reference: <https://create.roblox.com/docs/reference/engine/classes/CollectionService> |
| S7 | Roblox Creator Hub, Properties window (instance tags and attributes): <https://create.roblox.com/docs/studio/properties> |
| S8 | Roblox Creator Hub, Properties and attributes scripting guide: <https://create.roblox.com/docs/scripting/attributes> |
| S9 | Roblox Creator Hub, Services guide: <https://create.roblox.com/docs/scripting/services> |
| S10 | Roblox Creator Hub, Events guide: <https://create.roblox.com/docs/scripting/events> |
| S11 | Roblox Creator Hub, Deferred engine events: <https://create.roblox.com/docs/scripting/events/deferred> |
| S12 | Roblox Creator Hub, `SignalBehavior` enum: <https://create.roblox.com/docs/reference/engine/enums/SignalBehavior> |
| S13 | Roblox Creator Hub release notes 653, "`Instance.Changed` ... will no longer be called when non-scriptable or inaccessible properties change": <https://create.roblox.com/docs/en-us/release-notes/release-notes-653> |
| S14 | Community API reference mirror for `Instance` (used only to confirm that no public `ParentLocked` member exists): <https://robloxapi.github.io/ref/class/Instance.html> |
| S15 | Luau language reference, string literals (strings are byte sequences): <https://luau.org/syntax#string-literals> |

Public community observations, used only where the official reference is silent
or explicitly says the order is unspecified. They are not treated as guarantees:

| Key | Source |
|---|---|
| C1 | Roblox staff reply that `GetDescendants` is preorder over child order, plus community measurements: <https://devforum.roblox.com/t/previously-documented-getdescendants-order-no-longer-documented/234418> |
| C2 | Community experiments on `GetChildren` order and the order in which `Parent` was set: <https://devforum.roblox.com/t/is-getchildren-deterministic/711619> |
| C3 | Community description of recursive `FindFirstChild` as level-aware ("children of the current instance before recursing") and `FindFirstDescendant` as BFS: <https://devforum.roblox.com/t/findfirstchild-vs-findfirstdescendant/1582830> |
| C4 | Community report that a clone of a destroyed instance may inherit the parent lock: <https://devforum.roblox.com/t/can-cloned-object-from-childremoved-destroy-instance-be-reused/272363> |
| C5 | Community error reports for the locked-parent error text: <https://devforum.roblox.com/t/parent-property-is-locked/437847> |
| C6 | Community report that a 100-character instance name is silently clipped in at least one engine path: <https://devforum.roblox.com/t/files-imported-via-promptimportfile-promptimportfiles-employ-the-100-character-instance-name-limit-leading-to-unexpected-cut-offs/3393658> |
| C7 | Community bug report on tags containing null characters: <https://devforum.roblox.com/t/tag-names-containing-null-characters-allow-duplicate-tags/1764175> |
| C8 | Community report that `GetInstanceAddedSignal` could fire twice when a tag was added during `DescendantAdded`: <https://devforum.roblox.com/t/double-firing-of-collectionservicegetinstanceaddedsignal-when-applying-tag-in-same-frame-that-object-is-added-to-datamodel/244235> |
| C9 | Community report of a locked parent while cloning a model: <https://devforum.roblox.com/t/while-cloning-the-parent-property-of-is-locked-current-parent-null-new-parent-workspace/1819682> |
| C10 | Community check that `ValueBase.Changed` does not fire when the value is assigned unchanged: <https://devforum.roblox.com/t/does-valuechanged-work-when-value-changes-to-same-value/1727256> |
| C11 | Community check that `GetAttributeChangedSignal` does not fire when an attribute is assigned an equal value: <https://devforum.roblox.com/t/how-to-use-getattributechangedsignal/2938659> |
| C12 | Community thread quoting the "would result in circular reference" error: <https://devforum.roblox.com/t/childadded-not-firing/2589588> |
| C13 | Community bug report and staff reply confirming that `Instance.Changed` is not an attribute-change signal: <https://devforum.roblox.com/t/changing-an-attribute-does-not-fire-instancechanged/3445784> |
| C14 | Community confirmation that `GetPropertyChangedSignal("Parent")` fires on reparenting: <https://devforum.roblox.com/t/getpropertychangedsignal-is-not-firing-at-all/3060727> |
| C15 | Community follow-up on the tag-signal double-fire report: <https://devforum.roblox.com/t/double-firing-of-collectionservicegetinstanceaddedsignal-when-applying-tag-in-same-frame-that-object-is-added-to-datamodel/244235> |
| C16 | Community observation that `ChildAdded` fires before the new child's `AncestryChanged`: <https://devforum.roblox.com/t/ancestrychanged-fires-when-instance-is-replicated-to-client-on-client/186784> |
| C17 | Roblox staff reply that a comma-separated `QueryDescendants` selector returns an instance once per matching selector: <https://devforum.roblox.com/t/querydescendants-selector-list-matches-an-instance-more-than-once/4281581> |

Where this document says **Decision**, the sources do not define the behaviour,
or define it only as "unspecified". The decision is the canonical rustblox
behaviour; the alternative observed in the original engine, if any, is listed in
section 10.

## 3. Behaviour

### 3.1 Identity

An instance is a unique object. Two `Instance` values compare equal only when they
are the same object; a clone and its source are distinct even when their class,
name and properties are equal. References to instances (in `Parent`, in the
children list, and in reference properties) point at identities, not names or
paths. [S1][S2]

- `ClassName` is fixed when the instance is created and cannot be written. [S2]
- `Name` is a mutable, non-unique label. [S1]
- A demolished or detached instance continues to exist while a script holds a
  reference; `Destroy` does not make reads of `Name` or other properties fail. [S1]
- The public `UniqueId` property is not readable or writable from ordinary
  scripts and is not part of this tree API. [S1]

An instance can be detached (`Parent == nil`) or can be the root of its own
detached tree. There is exactly one `DataModel` root in a running place, but the
tree model itself permits multiple detached roots. [S1][S4]

### 3.2 Name

`Name` is a string with these documented rules: [S1]

- names are not unique among siblings;
- an instance name cannot exceed 100 characters;
- a name is usable with Luau dot syntax only when it starts with a letter or
  underscore and otherwise contains only letters, digits and underscores;
- any other characters (spaces, punctuation, leading digits) are allowed in the
  stored name, but then dot indexing cannot be used; `FindFirstChild` still works;
- when dot indexing resolves a name, a property of that name takes precedence
  over a child of the same name. [S1]

**Decision:** an assignment to `Name` longer than 100 characters is clipped to
the first 100 characters, without an error, matching the community observation
that at least one engine path silently clips names [C6]. Whether the original
counts characters or UTF-8 bytes in every assignment path is listed as an open
question.

**Decision:** a write that leaves `Name` unchanged does not fire `Changed` or
`GetPropertyChangedSignal("Name")`. This follows the general rule in 8.6.

Name is independent of class identity. Renaming an instance does not change its
`ClassName`, does not reorder it among its siblings, and does not fire child
events on its parent; it fires the instance's property-change signals. [S1][S2]

### 3.3 Class identity and `IsA`

`ClassName` is a read-only string naming the concrete class of the object.
`IsA(className)` tests the class hierarchy: it returns true when the object's
class is exactly `className` or inherits from it, and false otherwise. The test is
case-sensitive, and `IsA("Object")` is true for every instance. [S2]

Examples, assuming the usual reflection metadata: `Part:IsA("Part")`,
`Part:IsA("BasePart")`, `Part:IsA("Instance")` and `Part:IsA("Object")` are true;
`Part:IsA("part")` and `Part:IsA("Folder")` are false. [S2]

`ClassName` equality ignores inheritance: `FindFirstChildOfClass("BasePart")`
does not match a `Part`, while `FindFirstChildWhichIsA("BasePart")` does. [S1]

**Decision:** `IsA` returns `false` for a well-formed class name that does not
exist in the reflection database. It does not throw. Passing a non-string is a
type error. The original's behaviour for an unknown class name is not stated in
the reference and is listed as an open question.

The class hierarchy itself is a reflection concern: this spec assumes
`rbx-reflection` supplies the concrete class, its base classes, and whether a
class is creatable or a service. [S2][S3]

### 3.4 Parent, children, ancestry

`Parent` is a reference property. Setting it to another instance makes the
instance a child of that instance; setting it to `nil` detaches it. [S1]

Terminology: [S1]

- **children** of `x` are the instances whose `Parent` is exactly `x`;
- **descendants** of `x` are its children plus the descendants of those children;
- **ancestors** of `x` are the instances reached by following `Parent` upward,
  starting at `x.Parent`.

Consequences:

- the parent relation is a forest: every instance has at most one parent;
- a child's parent is its immediate parent, not any higher ancestor;
- a subtree is moved as a unit by changing its root's `Parent`;
- `GetChildren` returns immediate children only; `GetDescendants` returns every
  node below the receiver, excluding the receiver itself. [S1]

Any instance can be the parent of any other instance, with the restrictions in
3.5 and 4.1. The parent's class does not have to "contain" the child's class:
a `Folder` can be parented to a `Part`, for example.

`Parent` is loadable from serialized places but is not itself saved as a property;
the tree structure carries the relation. [S1] The serialized child order is a
formats concern.

### 3.5 The `DataModel` root and services

The `DataModel` (the Luau global `game`) is the root of the main tree. It has
`Parent == nil`, is not creatable, and its direct children are services plus any
ordinary instances a script parents directly to it. [S4][S1][S9]

Services:

- services are singleton instances registered with a `ServiceProvider`; the
  `DataModel` is the primary service provider; [S5]
- a service is created lazily, the first time `GetService` asks for it, and lives
  for the lifetime of the `DataModel`; [S5]
- `GetService(className)` returns the existing service, creates it and parents it
  to the `DataModel` if it does not exist, and returns `nil` when `className`
  names an existing class that is not a service; [S5]
- `FindService(className)` returns only a service that already exists and does not
  create one; it returns `nil` for a known class that is not a service (the
  reference's `FindService("Part")` example) and raises an error when `className`
  is not a known class; [S5]
- `Instance.new` cannot create abstract classes or services; those classes are
  `NotCreatable`; [S3]
- a service's `Name` need not equal its `ClassName`; for example, the service
  with class name `RunService` is named `Run Service`. [S5]

Service creation is an ordinary tree insertion into the `DataModel`, so it fires
`ChildAdded` on `game` and `DescendantAdded` on `game`, as well as
`ServiceProvider.ServiceAdded`. The exact order among those three is not
documented; the canonical order is given in 8.2.

**Decision:** a service's `Parent` is fixed to the `DataModel`, and the
`DataModel`'s own `Parent` is fixed to `nil`. Attempting to change either raises
a script error. This is consistent with the singleton/service model and with
`GetService` treating a service found under another object as an error
("singleton service already exists" [S5]), but the public reference does not
state the assignment behaviour explicitly. It is listed as an open question.

Ordinary instances may be parented directly to `game`; the reference's
`IsDescendantOf` example does exactly that (`part.Parent = game`). [S1]

### 3.6 The parent lock

`Destroy` sets the `Parent` of the instance and of all its descendants to `nil`
and **locks** their `Parent` properties. A later assignment to the `Parent` of a
destroyed instance raises an error. [S1]

- The lock is per instance, not per tree: a child of a destroyed instance is
  itself destroyed and locked by the recursive destroy.
- Reading `Parent` after destruction yields `nil`; other properties, including
  `Name`, remain readable. [S1]
- The public API has no property named `ParentLocked`. The public member list of
  `Instance` contains `Parent`, but no parent-lock query flag [S1][S14]. The lock
  is therefore observable only through the failure of `Parent` writes (and,
  indirectly, through the destruction of the subtree). Any `ParentLocked` flag is
  an internal engine detail, not a compatible public property.
- The exact error text is not part of this spec. Community reports show variants
  such as "The Parent property of X is locked, current parent: NULL, new parent
  Y" [C5]; rustblox only needs to raise a script error, and tests should assert
  failure rather than message text.

**Decision:** after destruction, every assignment to the locked `Parent` raises,
including an assignment of `nil` or of the same `nil` value. This matches the
plain reading of "An error is raised when setting the Parent of a destroyed
object" [S1].

**Decision:** a destroyed instance may still receive children; the lock applies
to its own `Parent` write, not to its children list. The reference does not
discuss this case, so it is listed as an open question.

### 3.7 Canonical child order

The reference says that `GetChildren` and `GetDescendants` are not sorted in any
particular order and recommends sorting manually. [S1] Community experiments
report that the returned order follows the order in which each child's `Parent`
was set, subject to Studio/save reordering. [C2] A Roblox staff reply about
`GetDescendants` described it as preorder traversal over the engine's "child
order", while noting that child order is not the same thing as insertion order in
all cases. [C1]

**Decision (canonical for rustblox):**

- Each instance owns an ordered list of children.
- Attaching a child appends it to the new parent's list.
- Detaching removes it from the old list; the relative order of the remaining
  children is unchanged.
- Moving a child from one parent to another removes it from the old list and
  appends it to the new list.
- Assigning `Parent` to its current value is a no-op and does not reorder.
- `Clone` preserves the source child order.
- Loading a serialized tree preserves the child list stored by the format.

`GetChildren` returns this list in order. `GetDescendants` returns a preorder
depth-first traversal using this order. This is deterministic and testable, even
though the original engine does not promise it. [C1][C2]

## 4. Operations

### 4.1 Setting `Parent`

The assignment `x.Parent = p` is valid when all of these hold:

| Condition | Result |
|---|---|
| `p` is `nil` | allowed: detach `x`; if `x` was already detached, no-op |
| `p` is an `Instance` other than `x` | allowed, subject to the checks below |
| `p` is `x` | error: circular reference |
| `p` is a descendant of `x` | error: circular reference |
| `x` is parent-locked (destroyed) | error |
| `x` is the `DataModel` or a service | error (canonical; see 3.5) |
| `p` is a destroyed instance | allowed (canonical; see 3.6) |
| `p` is not an `Instance` and not `nil` | type error |
| `p` is already `x.Parent` | no-op, no signals, no reordering |

The circular case is reported to scripts as an error; a community report quotes
"Attempt to set parent of X to Y would result in circular reference". [C12]
The check is on the final tree, so parenting a node under one of its own children
is rejected just like parenting it under itself.

When the assignment is valid and actually changes the parent, the canonical
reparent algorithm is:

```
reparent(x, p_new):
    S = preorder(x)                       # x followed by all its descendants
    p_old = x.Parent

    if p_old is not nil:
        for n in S:                       # preorder
            for A in [p_old, p_old.Parent, ..., root]:   # nearest first
                emit A.DescendantRemoving(n)
        remove x from p_old's child list
        emit p_old.ChildRemoved(x)

    x.Parent = p_new
    if p_new is not nil:
        append x to p_new's child list
        emit p_new.ChildAdded(x)
        for n in S:                       # preorder
            for A in [p_new, p_new.Parent, ..., root]:   # nearest first
                emit A.DescendantAdded(n)

    for n in S:                           # preorder
        emit n.AncestryChanged(x, p_new)

    emit x.Changed("Parent")
    emit x.GetPropertyChangedSignal("Parent")
```

Notes on this algorithm:

- `DescendantRemoving` fires **before** the structural change, while the
  descendant's parent is still set. [S1]
- `ChildRemoved` fires **after** the child has been removed from the old parent. [S1]
- `ChildAdded` fires **after** the child has been attached to the new parent. [S1]
- `DescendantAdded` fires for the moved node and for each of its descendants,
  once for every ancestor that gains it as a descendant. [S1]
- `AncestryChanged` fires once per moved node; the `child` argument is always the
  moved root `x`, not the node receiving the signal, and the `parent` argument is
  the new parent (possibly `nil`). [S1]
- Only `x`'s own `Parent` property changed, so only `x` emits
  `Changed("Parent")` and `GetPropertyChangedSignal("Parent")`; descendants do
  not.
- A failed assignment (cycle, lock, type) emits no signals and leaves the tree
  untouched.
- A no-op assignment (`p_new == p_old`) emits no signals and leaves the child
  order untouched.

The relative order of the addition-phase events (`ChildAdded`,
`DescendantAdded`, `AncestryChanged`, `Changed`) is not defined by the reference.
The order above is the canonical one; see 8.2 and the open questions.

When `p_new` is `nil`, the algorithm reduces to the removal phase plus
`AncestryChanged(x, nil)` for the moved subtree and the property signals on `x`.

When `p_old` is `nil`, the algorithm reduces to the addition phase; when both are
`nil`, it is a no-op.

### 4.2 `Destroy`

`Destroy` is the supported disposal operation. Its documented effects are: set
`Parent` to `nil`, lock the `Parent` property, disconnect connections, and call
`Destroy` on every child. [S1]

Canonical recursive algorithm:

```
destroy(x):
    emit x.Destroying()

    if x.Parent is not nil:
        reparent(x, nil)          # removal events, AncestryChanged, Changed("Parent")

    lock x.Parent                 # nil is now read-only
    disconnect all connections attached to x's signals
    for c in snapshot(x.child_list):   # child order
        destroy(c)
```

Properties of this algorithm:

- `Destroying` fires for `x` before its parent changes; a connected handler that
  does not yield still sees the original parent and the original children. With
  immediate signals, if the handler yields, the engine proceeds with the
  destruction; when the handler resumes, `x.Parent` is `nil` and its children are
  gone. [S1]
- `Destroying` also fires for each descendant that is destroyed as part of the
  ancestor's destruction, because the event fires when an instance or one of its
  ancestors is destroyed. [S1] In the canonical order, a descendant's
  `Destroying` fires when the recursion reaches that descendant, not all at once
  at the beginning.
- The removal phase of the root fires `DescendantRemoving` for the root and all
  of its descendants on the old ancestors, before any structural change. This is
  the documented "descendant first, followed by its descendants" order. [S1]
- `x`'s own `AncestryChanged` and `Changed("Parent")` fire before its connections
  are disconnected, so handlers connected to `x` for those signals run. Once the
  connections are disconnected, later destruction of `x`'s children does not
  notify connections on `x`'s child events. Connections on a still-live child do
  run when that child is destroyed.
- After the call, every node in the destroyed subtree has `Parent == nil` and a
  locked `Parent`; other properties remain readable; the nodes are not reused and
  cannot be reattached. [S1]

**Decision:** `Destroy` on an already destroyed instance is a no-op: it emits no
signals and raises no error. The reference does not state this; it is listed as
an open question.

**Decision:** `Destroy` on the `DataModel` or on a service raises an error and
changes nothing. The reference does not state this; it is listed as an open
question.

### 4.3 `ClearAllChildren`

`ClearAllChildren` destroys all children and, through them, all descendants of
the receiver. It does **not** destroy or lock the receiver itself. [S1]

Canonical algorithm:

```
clear_all_children(x):
    for c in snapshot(x.child_list):   # child order
        destroy(c)
```

- Every removed child is destroyed, so it and its descendants end with
  `Parent == nil` and a locked `Parent`.
- The receiver remains parented where it was and remains usable.
- `ChildRemoved`/`DescendantRemoving` events are emitted on the receiver and its
  live ancestors during each child's destroy.
- The snapshot is taken at the start. A child added by a handler during the
  operation is not destroyed by that same call under the canonical rule; the
  original's behaviour is an open question.
- Calling it on an instance with no children is a no-op and emits nothing.

### 4.4 `Clone` and `Archivable`

`Archivable` determines whether an instance is included when a place is saved or
published, and whether it is included in a `Clone`. It is a boolean. [S1]

`Clone`:

- returns `nil` when the receiver's own `Archivable` is `false`; [S1]
- otherwise returns a deep copy of the receiver and its archivable descendants;
- the copy's `Parent` is `nil`; [S1]
- copies property values, including `Name`, class-specific properties and
  reference properties;
- remaps a reference property that pointed at a cloned descendant to the
  corresponding copy; a reference to an instance that was not cloned keeps
  pointing at the original; [S1]
- does not copy the receiver's parent or siblings;

**Decision:** non-archivable descendants are omitted together with their whole
subtrees, even if a descendant below them is archivable. The reference says
"ignoring all instances that are not Archivable" without saying whether an
archivable grandchild is promoted; omitting the subtree is the only behaviour
that preserves the tree shape without re-parenting. This is an open question.

**Decision:** attributes and tags are copied by `Clone`, because they are
serialized instance data [S7][S6] and a clone is a copy of the instance. The
reference does not state this explicitly; it is listed as an open question.

**Decision:** the clone's child order is the source's child order, restricted to
copied children.

`Clone` constructs a detached tree, so it fires no `ChildAdded`,
`DescendantAdded`, `AncestryChanged` or `Changed("Parent")` signals for the copy.
Parenting the clone afterwards follows 4.1.

Studio's Duplicate and Copy/Paste are different from `Clone`: they ignore the
source's own `Archivable` value and set the copy's `Archivable` to `true`. [S1]
They are not part of the runtime API.

`Instance.fromExisting(existing)` is a related constructor: it copies the same
class and property values but copies **no** descendants, and it returns a new
object even when the source's `Archivable` is `false`. [S3] It is useful as a
contrast in tests and is not a replacement for `Clone`.

**Decision:** the default value of `Archivable` is `true` for classes that expose
it. An instance with its flag cleared is excluded from saving and cloning, while
its live copy in memory is unaffected. [S1]

**Decision:** a clone produced from a destroyed (parent-locked) source is a
normal, unlocked copy, because the public `Clone` contract only mentions
`Archivable` and returns a detached copy. Community reports disagree about
historical behaviour [C4][C9]; this is listed as an open question.

### 4.5 `Instance.new`

`Instance.new(className, parent?)` creates a new instance of a creatable class.
Abstract classes and services cannot be created this way. [S3]

- With no parent argument, the result is detached (`Parent == nil`).
- With a parent argument, the new instance is fully constructed with its class
  defaults and then parented using the addition phase of 4.1. The constructor's
  second argument is documented as an alternative to setting `Parent` later, and
  is discouraged for performance because parenting starts replication and other
  subsystems. [S3]
- Parenting through the constructor fires the same `ChildAdded`,
  `DescendantAdded`, `AncestryChanged`, `Changed("Parent")` and
  `GetPropertyChangedSignal("Parent")` signals as a later `Parent` assignment.
- An invalid class name, an abstract class, or a service raises an error and
  creates nothing. [S3]
- The default `Name` and other defaults come from the class's reflection
  defaults; this spec does not define the table.

## 5. Queries

### 5.1 `GetChildren` and `GetDescendants`

`GetChildren()` returns a new array containing exactly the immediate children,
in the canonical child order of 3.7. The reference explicitly declines to
promise a sort order. [S1][C2]

`GetDescendants()` returns a new array containing every node below the receiver,
excluding the receiver, in preorder depth-first order over the child order. [C1]
The reference declines to promise a sort order. [S1]

- Both results are snapshots: mutating the returned table does not change the
  tree.
- Both include only live children; a destroyed/detached node is not in any
  parent's list.
- `GetDescendants` on a leaf returns an empty array.
- Iterating a result while mutating the tree may observe the snapshot, not the
  live tree; the snapshot contains references to the instances that were present
  at call time.

### 5.2 `FindFirstChild` family

All lookups are case-sensitive and compare exact names or exact class names. [S1][S2]

| Method | Search scope | Match rule | Order |
|---|---|---|---|
| `FindFirstChild(name)` | immediate children | `Name == name` | child order |
| `FindFirstChild(name, true)` | all descendants | `Name == name` | level order (BFS), canonical |
| `FindFirstChildOfClass(className)` | immediate children | `ClassName == className` | child order |
| `FindFirstChildWhichIsA(className)` | immediate children | `IsA(className)` | child order |
| `FindFirstChildWhichIsA(className, true)` | all descendants | `IsA(className)` | level order (BFS), canonical |

- None of these methods matches the receiver itself.
- `FindFirstChild(name, true)` and `FindFirstChildWhichIsA(className, true)` search
  descendants, including immediate children, and return the first match under the
  canonical traversal.
- The reference does not define the traversal order for the recursive forms. The
  canonical choice is breadth-first by level, children in child order, because
  community analysis describes the recursive search as checking the current
  level's children before recursing [C3]. `GetDescendants`, in contrast, is
  preorder; this difference is intentional in the canonical model.
- `FindFirstDescendant` is exposed and always raises
  `FindFirstDescendant is disabled and cannot be used`; it never searches. The
  reference says the method is disabled and recommends the recursive
  `FindFirstChild` instead. [S1]
- Duplicate sibling names are allowed. `FindFirstChild` returns the first sibling
  in child order; which one the engine returns is explicitly described as "not
  always the desired object" in the reference. [S1]
- A missing result is `nil`, not an error.

### 5.3 Ancestor queries

`FindFirstAncestor(name)`, `FindFirstAncestorOfClass(className)` and
`FindFirstAncestorWhichIsA(className)` walk upward from the receiver's immediate
parent to the root, nearest first, and return the first match or `nil`. [S1]

- They never match the receiver itself.
- `FindFirstAncestor` matches exact `Name`; `FindFirstAncestorOfClass` matches
  exact `ClassName` and ignores inheritance; `FindFirstAncestorWhichIsA` uses
  `IsA` and therefore respects inheritance. [S1]
- The walk ends at the topmost node whose `Parent` is `nil`.
- **Decision:** the `DataModel` itself is part of the walk, so
  `part:FindFirstAncestorOfClass("DataModel")` returns `game` for an attached
  part. The reference says the walk goes "up towards the DataModel" but does not
  spell out whether the root is included; this is an open question.

`IsAncestorOf(descendant)` and `IsDescendantOf(ancestor)` are strict inverse
queries: an instance is not its own ancestor or descendant. [S1]

- `x:IsDescendantOf(a)` walks `x.Parent`, then `x.Parent.Parent`, and so on,
  returning true only if it reaches `a`; if `a` is `nil`, the call raises a type
  error (it is not a way to test detachment). [S1]
- `a:IsAncestorOf(x)` is equivalent to `x:IsDescendantOf(a)`.
- A detached root is not a descendant of `game`. Parenting it under `game` makes
  it one; parenting it under `game` directly is allowed. [S1]
- `game:IsDescendantOf(game)` is false, as is `x:IsDescendantOf(x)`.

### 5.4 `GetFullName`

`GetFullName` concatenates the `Name` values from the topmost ancestor down to the
receiver, separated by `.`. The `DataModel` is not included in the string. [S1]

- For a `Part` named `Part` under `Workspace` under `game`, the result is
  `Workspace.Part`.
- For a detached tree `Model.Part.Fire` whose root is detached, the result is
  `Model.Part.Fire`; after the root is parented to `Workspace`, it becomes
  `Workspace.Model.Part.Fire`. [S1]
- Names are not escaped: a part named `Hello, world` produces
  `Workspace.Model.Hello, world.Fire`. [S1]
- The result is informational; it is not a path parser and can be ambiguous when
  names contain dots. [S1]

### 5.5 `QueryDescendants`

`Instance:QueryDescendants(selector)` returns the descendants of the receiver
that match a selector string, in depth-first tree order. The receiver itself is
never matched. [S1] The grammar is the subset of the `StyleRule` selector
language the `Instance` page documents:

| Form | Match |
|---|---|
| `ClassName` | `IsA(ClassName)`, so subclasses match |
| `.Tag` | the instance carries the `CollectionService` tag |
| `#Name` | `Name` is exactly `Name` |
| `[property = value]` | the property exists and equals a boolean, number or string |
| `[$attribute]` | the attribute is set |
| `[$attribute = value]` | the attribute is set and equals the literal |

- Simple selectors in one compound all apply to the same instance.
- `>` requires a direct child of the previous match; `>>` (the default, also
  the default before the first compound) requires a descendant. Whitespace
  between compounds means `>>` (**Decision**: the page shows no whitespace
  combinator, but does not reject it).
- `,` starts an independent selector. The results are concatenated in
  selector order, so an instance matching two selectors appears twice; the
  reference engine behaves the same way [C17].
- `:not(list)` excludes matches of the inner list; `:has(list)` requires a
  descendant matching the inner list; `:in-radius(studs, list)` requires a
  match of the inner list within `studs` of the instance's position. Positions
  come from `CFrame`, then `Position`, then `WorldPivot`; an instance without
  one never matches `:in-radius`.
- Comparing an enumeration-valued property is the published error
  `Property <name> of type Enum is not supported for comparison`; the grammar
  supports only boolean, number and string values.
- A syntactically invalid selector raises an error beginning
  `Unexpected trailing character: '<c>'`; no partial result is returned.
- No match is an empty array, not `nil`.
- Result order is unspecified in the reference; depth-first tree order is a
  **Decision** for determinism.

### 5.6 Deprecated aliases and `IsPropertyModified`

Each deprecated alias is documented as a variant of a canonical member [S1],
so the canonical implementation answers it:

| Alias | Canonical member |
|---|---|
| `children()`, `getChildren()` | `GetChildren` |
| `clone()` | `Clone` |
| `destroy()` | `Destroy` |
| `findFirstChild(name, recursive?)` | `FindFirstChild` |
| `isDescendantOf(ancestor)` | `IsDescendantOf` |
| `isA(className)` | `IsA` |
| `Remove()`, `remove()` | clears `Parent` (and with it the subtree); unlike `Destroy` it does not lock the instance |

`GetActor()` returns the receiver when it is an `Actor`, otherwise its nearest
`Actor` ancestor, otherwise `nil`. [S1]

`IsPropertyModified(property)` compares the stored value with the declared
default: a value equal to the default reads `false`, any other stored value
reads `true`. A newly created instance therefore reads `false`. The reference
also keeps a modification flag that survives writing a value equal to the
default; this revision does not store that flag (**Decision**). An unknown
property name raises the standard invalid-member error.

## 6. Attributes

Attributes are custom per-instance data: string-keyed variants stored on an
instance, editable in Studio or from scripts, saved with the place, and
replicated to clients. They are not class properties and do not appear in the
property metadata. [S7][S8]

Internally an instance has a map `name -> value`; absent keys read as `nil`.
Attributes are independent of the class and of other instances.

### 6.1 Allowed value types

The public documentation lists exactly these attribute value types: [S7]

| Kind | Examples / notes |
|---|---|
| `string` | ordinary Luau byte string |
| `boolean` | `true` / `false` |
| `number` | Luau double-precision number |
| `UDim` | |
| `UDim2` | |
| `BrickColor` | |
| `Color3` | |
| `Vector2` | |
| `Vector3` | |
| `CFrame` | |
| `NumberSequence` | |
| `ColorSequence` | |
| `NumberRange` | |
| `Rect` | |
| `Font` | |

`nil` is not a stored value: assigning `nil` removes the attribute. [S1]

Unsupported values raise an error on `SetAttribute` and leave the attribute map
unchanged; this includes `Instance` references, tables, functions, and enum items.
The document does not list `Enum` as an attribute type. [S1][S7]

Numbers in attributes are Luau numbers (f64). Implementations must not silently
store attribute numbers as f32 just because some engine value types use f32.

### 6.2 Attribute names

`SetAttribute` enforces the documented name rules: [S1]

- only alphanumeric characters, plus `.`, `-`, `/` and `_`;
- no spaces and no other punctuation;
- at most 100 characters;
- names beginning with `RBX` are reserved for core scripts and are rejected for
  ordinary callers.

**Decision (canonical):** the accepted grammar is
`[A-Za-z0-9._/-]{1,100}` with the additional rule that the name must not start
with the exact uppercase prefix `RBX`. The first character may be one of the
allowed punctuation characters; the public rules do not forbid a leading dot or
hyphen. An empty name is rejected. Case is significant. [S1]

Getters accept any string and return `nil`/empty results for names that do not
exist; validation is a `SetAttribute` concern. This is a canonical decision; the
reference only describes the setter.

**Decision:** attribute names are not property names. An attribute called
`Name` is independent of the instance's `Name` property and appears only through
the attribute APIs.

### 6.3 Attribute operations

- `SetAttribute(name, value)` creates or replaces the attribute. `value == nil`
  removes it. [S1]
- `GetAttribute(name)` returns the stored value or `nil`. [S1]
- `GetAttributes()` returns a new dictionary of name to non-`nil` value;
  mutating the returned table does not affect the instance. [S1]
- Removing an attribute that does not exist is a no-op and emits no signal.
  Whether the original treats an explicit `nil` write on an absent attribute as
  a change is listed as an open question.
- Assigning a value equal to the existing value is a no-op for signals: it does
  not fire `AttributeChanged` or the per-attribute signal. Community checks
  confirm this for attributes [C11] and for `ValueBase` values [C10].
- Attributes survive detachment and `Destroy`; they remain readable as long as a
  reference exists. This follows from `Destroy` only locking `Parent` [S1].
- Attributes are copied by `Clone` under the canonical decision in 4.4; the
  reference does not state it explicitly.

### 6.4 Attribute signals

`AttributeChanged(name)` fires on the instance whenever any attribute is added,
changed or removed, including removal by assigning `nil`. It passes the name. [S1]

`GetAttributeChangedSignal(name)` returns a signal that fires only for that
attribute and passes no arguments. Repeated calls with the same name return the
same signal object. [S1]

Canonical event order for one changed attribute: `AttributeChanged(name)` first,
then the signal returned by `GetAttributeChangedSignal(name)`. The reference
does not define the relative order; this is an open question.

`Changed` and `GetPropertyChangedSignal` do **not** fire for attribute changes.
`Changed` was historically observed to fire for attributes as a side effect of
attributes being stored as a hidden binary property, but release 653 made
`Changed` ignore non-scriptable properties, and Roblox staff confirmed that the
old behaviour was unintended. [S13][C13] The attributes guide's older example
that lists `Changed` among attribute reactions is obsolete. [S8]

`GetAttributes` has no defined iteration order; a BTreeMap or sorted output is a
valid deterministic choice.

## 7. Tags

Tags are named sets of strings attached to instances. They are managed by
`CollectionService` and are also exposed as `Instance:AddTag`, `Instance:RemoveTag`,
`Instance:HasTag` and `Instance:GetTags`. Tags are saved with places and replicate
from server to client. [S6]

### 7.1 Tag data model

- A tag is an arbitrary string, compared case-sensitively.
- An instance's tags form a set: adding an existing tag has no effect; a tag
  appears at most once in `GetTags`.
- Tags can exist on an instance that is not in the `DataModel`; such tags are
  stored but are not visible to the `DataModel`-scoped queries and signals until
  the instance enters the `DataModel`.
- Tags are not properties and do not participate in `Changed` or
  `GetPropertyChangedSignal`.
- Tags are independent of attributes, `Name` and `ClassName`.

The public documentation states no character restrictions for tags. Community
reports show that embedded null characters used to truncate tags and allow
duplicates; that report was later marked fixed. [C7]

**Decision (canonical):** tags are valid UTF-8 strings; an embedded NUL is
rejected with an error. Empty tags are accepted (no documented restriction), but
are not used in the test vectors. Whether the original accepts empty tags or
counts a length limit is an open question. Duplicate tags encountered while
loading a file are collapsed to one, although the community observed that some
deserialization paths preserved duplicates [C7].

### 7.2 Operations

`Instance:AddTag(tag)` / `CollectionService:AddTag(instance, tag)`:

- adds the tag if absent;
- adding an existing tag is a no-op and emits no signals;
- on an instance inside the `DataModel`, a successful add fires the tag's
  instance-added signal;
- on a detached instance, the add changes the stored set but does **not** fire
  the instance-added signal until the instance enters the `DataModel`. [S6]

`Instance:RemoveTag(tag)` / `CollectionService:RemoveTag(instance, tag)`:

- removes the tag if present;
- removing an absent tag does not error and emits nothing;
- on an instance inside the `DataModel`, a successful removal fires the tag's
  instance-removed signal. [S6]

`Instance:HasTag(tag)` / `CollectionService:HasTag(instance, tag)` returns a
boolean. [S1][S6]

`Instance:GetTags()` / `CollectionService:GetTags(instance)` returns an array of
the instance's tags. The order is not specified; tests should compare sets.
Canonical order is insertion order. [S1][S6]

`Instance:AddTag` and `CollectionService:AddTag` address the same underlying set;
the same is true for removal.

### 7.3 `CollectionService` queries

`CollectionService:GetTagged(tag)` returns an array of instances that:

- currently have the tag;
- are descendants of the `DataModel` (a detached instance with the tag is not
  returned). [S6]

The order is not specified. The result is a snapshot, not a live collection.
Tags on an instance that leaves the `DataModel` disappear from subsequent
`GetTagged` results. [S6]

`CollectionService:GetAllTags()` returns an array of every tag that currently has
at least one tagged instance inside the `DataModel`. A tag is included as soon as
a tagged instance enters the `DataModel`, and excluded once no tagged instance
remains inside it. The order is not specified. [S6]

### 7.4 Tag signals

**Per-instance, per-tag signals.** `GetInstanceAddedSignal(tag)` and
`GetInstanceRemovedSignal(tag)` return one signal object per tag; repeated calls
with the same tag return the same object. [S6]

`GetInstanceAddedSignal(tag)` fires when:

- `AddTag` successfully adds the tag to an instance inside the `DataModel`; or
- an instance that already has the tag enters the `DataModel` (for example,
  its `Parent` is set to a descendant of the `DataModel`). [S6]

It does not fire for a duplicate add, or for a tag added while the instance is
detached. If a detached instance already has several tags when it enters the
`DataModel`, each tag's added signal fires once for that instance.

`GetInstanceRemovedSignal(tag)` is the mirror image:

- `RemoveTag` successfully removes the tag from an instance inside the
  `DataModel`; or
- an instance that has the tag leaves the `DataModel` (parent set to `nil`,
  destroyed, or moved outside the `DataModel`). [S6]

It does not fire for removing an absent tag or for removing a tag while the
instance is detached.

The canonical double-fire report in C8/C15 describes a historical engine bug
where tagging during `DescendantAdded` could deliver the added signal twice. This
spec requires exactly one delivery per transition. The engine bug is not
reproduced.

**Tag lifetime signals.** `CollectionService.TagAdded(tag)` and
`CollectionService.TagRemoved(tag)` are different: they fire once per tag
lifetime, not once per instance. [S6]

- `TagAdded` fires when the first instance carrying the tag enters the
  `DataModel`, or when the tag is first added to an instance already inside it.
- `TagRemoved` fires when the last instance carrying the tag leaves the
  `DataModel` or loses the tag.
- Both are documented as asynchronous: they are deferred to the next resumption
  point, not delivered synchronously inside `AddTag`/`RemoveTag`. [S6]

Ordering between tag signals and the tree signals of the same operation is not
documented; the canonical order in 8.2 places tag membership signals after the
structural ancestry signals and before the instance's `Changed("Parent")`.

### 7.5 Replication and serialization notes

Tags replicate as a complete set per instance: when the server changes any tag,
all of that instance's tags are sent together. A client-side tag added locally is
therefore lost when the server next updates that instance's tags. [S6]

In streaming-enabled places, an instance that leaves the streamed area and later
re-enters has its properties and tags re-synchronized from the server, which can
overwrite local tag changes. [S6]

Tags are serialized with places. Attributes are serialized and replicated too. [S6][S7]
The file encodings themselves are outside this spec.

## 8. Change signals

### 8.1 Signal inventory

All tree-change signals are per-instance signals. Arguments are Luau values.

| Signal | Emitted on | Argument(s) | Timing |
|---|---|---|---|
| `ChildAdded(child)` | the new parent | the child | after attachment |
| `ChildRemoved(child)` | the old parent | the child | after detachment |
| `DescendantAdded(descendant)` | every ancestor of the new node, including the new parent | the added node | after attachment |
| `DescendantRemoving(descendant)` | every ancestor of the old node, including the old parent | the node being removed | before detachment |
| `AncestryChanged(child, parent)` | every node in the moved subtree | moved root, new parent (may be `nil`) | after the reparent |
| `Changed(property)` | the instance whose property changed | property name | after the property write |
| `GetPropertyChangedSignal(property)` | same instance | none | after the property write |
| `AttributeChanged(name)` | the instance | attribute name | after the attribute write |
| `GetAttributeChangedSignal(name)` | same instance | none | after that attribute's write |
| `Destroying()` | the instance being destroyed | none | before that instance's destruction |
| `TagAdded(tag)` / `TagRemoved(tag)` | `CollectionService` | tag name | deferred, once per tag lifetime |
| `GetInstanceAddedSignal(tag)` / `GetInstanceRemovedSignal(tag)` | `CollectionService` | the tagged instance | at the membership transition |

`ChildAdded`/`ChildRemoved` only cover immediate children. `DescendantAdded` and
`DescendantRemoving` cover the whole subtree; the added/removed node is delivered
once per ancestor that observes it. [S1]

`AncestryChanged` is the signal to watch for Studio deletion or for any ancestor
being reparented; `Destroying` is the signal for scripted `Destroy`. [S1]

`Changed` is not an attribute signal (6.4), does not fire for physics-driven
changes, and may not fire for every change to properties that change very
frequently. [S2] The canonical DOM behaviour is to emit it for every successful
property write that changes the value; a host that coalesces frequent updates must
document that separately.

One logical property assignment can emit several `Changed` names when the
assignment updates related properties. The reference's `BrickColor` example emits
`Changed("BrickColor")`, `Changed("Color3")` and `Changed("Color3uint16")` for a
single `BrickColor` write. [S2] Each is a separate invocation; the canonical order
follows the order in which the underlying properties are written.

`GetPropertyChangedSignal(property)` behaves exactly like `Changed` filtered to
one property, passes no arguments, and returns the same signal object for
repeated calls with the same property name. It does not fire for physics-driven
changes. [S2][C14]

`ValueBase` subclasses override the argument of `Changed`: it receives the new
value rather than the property name, and `GetPropertyChangedSignal` is the way to
detect changes to other properties. [S2] This exception belongs to the value
classes, not the generic Instance tree.

### 8.2 Canonical firing order for reparenting

For a valid reparent that actually changes the parent, the canonical order is:

1. removal notifications on the old tree, if any:
   1. `DescendantRemoving(n)` for each node `n` of the moved subtree in preorder,
      on each old ancestor from the old parent up to the root, nearest first;
   2. `ChildRemoved(x)` on the old parent;
2. addition notifications on the new tree, if any:
   1. `ChildAdded(x)` on the new parent;
   2. `DescendantAdded(n)` for each node `n` of the moved subtree in preorder, on
      each new ancestor from the new parent up to the root, nearest first;
3. `AncestryChanged(x, p_new)` for each node of the moved subtree in preorder;
4. `Changed("Parent")` on `x`;
5. `GetPropertyChangedSignal("Parent")` on `x`;
6. tag membership signals for tags on `x` and its subtree, if the `DataModel`
   membership changed;
7. service signals (`ServiceAdded`) when the moved node is a newly created
   service, after the tree signals.

The reference explicitly constrains only these parts:

- `DescendantRemoving` fires before the parent changes and before `ChildRemoved`
  for a direct child. [S1]
- For one observer, a removed node's `DescendantRemoving` fires before its
  descendants' events. [S1]
- `ChildRemoved` and `ChildAdded` fire after the corresponding structural change. [S1]
- `DescendantAdded` fires once for every added descendant. [S1]

The rest of the ordering (the relative position of `ChildAdded`,
`DescendantAdded`, `AncestryChanged` and `Changed`; the order among ancestors;
the placement of tag and service signals) is not documented. A community
observation supports `ChildAdded` before the new child's `AncestryChanged` [C16],
which matches the canonical order. The list above is pinned by test vector V1.
See section 10 for the open questions.

For a detach to `nil`, the same order applies with steps 2 omitted and `p_new`
equal to `nil` in step 3. For an attach from `nil`, steps 1 are omitted.

For a move inside the same parent (`p_new == p_old`), there is no event at all.

**Event scope details:**

- If the new parent is detached, only it and its (possibly none) ancestors observe
  `DescendantAdded`; the `DataModel` does not observe a detached tree.
- If the old parent is detached, only it and its ancestors observe
  `DescendantRemoving`.
- The receiver of `DescendantAdded`/`DescendantRemoving` is the ancestor, not the
  moved node. The moved node receives `AncestryChanged`.
- The moved node's own `ChildAdded`/`ChildRemoved` signals are not emitted,
  because its own children did not change.

### 8.3 Canonical firing order for `Destroy`

For `x:Destroy()` with immediate signals:

1. `x.Destroying()`;
2. if `x` has a parent, the removal phase of 8.2 for the whole subtree, ending
   with `AncestryChanged` and `Changed("Parent")` on the relevant nodes;
3. lock `x.Parent`;
4. disconnect connections attached to `x`'s signals;
5. for each child `c` of `x` in child order, recursively `destroy(c)`.

Therefore, for a destroyed subtree:

- `Destroying` fires for the root first, then each descendant when its own
  recursive destroy begins.
- `DescendantRemoving` for the entire subtree fires on the old ancestors before
  the old parent's `ChildRemoved`.
- `AncestryChanged` fires for every node when the root moves to `nil`, and again
  for each child when that child is detached from its (now detached) parent.
- `Changed("Parent")` fires for every node whose `Parent` changes, including the
  root and each recursively destroyed child.
- The root's own child-event connections are already disconnected when its
  children are destroyed, so handlers on `x.ChildRemoved` do not run for those
  children. Handlers on the still-live children's signals do run until those
  children are themselves disconnected.
- After the operation, the whole subtree is parentless and locked.

The reference does not define the relative order of `Destroying` versus the
removal events, nor whether `Destroying` fires for every descendant individually.
The canonical order above is pinned by test vector V6. See section 10.

### 8.4 Signal identity, connections and dispatch

- `GetPropertyChangedSignal(name)` returns the same signal object for repeated
  calls with the same name on the same instance. [S2]
- `GetAttributeChangedSignal(name)` returns the same signal object for repeated
  calls with the same name on the same instance. [S1]
- `GetInstanceAddedSignal(tag)` and `GetInstanceRemovedSignal(tag)` return the
  same signal object per tag. [S6]
- `Changed` and `AttributeChanged` are single per-instance signals.
- Different instances never share a tree signal.
- Handlers connected to one signal are invoked in connection order under the
  canonical model. The reference does not promise an order.
- Connections can be disconnected; `Once` and `Wait` are host/runtime features.
- `Destroy` disconnects connections attached to the destroyed instance's signals.
  [S1][S10] With deferred behaviour, a handler that is already queued still runs;
  `Disconnect` drops queued invocations, while `Destroy` does not. [S11]
- A handler that changes the tree can trigger nested signals. Under immediate
  behaviour the nested event runs before the outer handler resumes; the engine
  limits event re-entrancy to depth 10. [S11]
- **Decision:** a tree operation captures the affected subtree (preorder list)
  before emitting signals. Nodes added by a handler during the operation are not
  retroactively included in that operation's event list; nodes removed by a
  handler may make later planned deliveries refer to detached objects. The
  reference does not define this; it is an open question.
- **Decision:** a handler that changes the parent of the node currently being
  removed during `DescendantRemoving` fails, as the reference warns. [S1] The
  exact error/rollback interaction is an open question.

### 8.5 Immediate versus deferred signals

`Workspace.SignalBehavior` controls whether handlers run immediately inside the
operation or at a later resumption point. [S11][S12]

- `Immediate` (and `Default`, which is currently equivalent to `Immediate`) runs
  handlers synchronously when the event is emitted. [S11][S12]
- `Deferred` queues handler invocations; they run at the next resumption point
  (for example `RunService.PreRender`, `PreSimulation`, `PostSimulation`,
  `Heartbeat`, `task.wait`/`task.spawn`/`task.delay` resumption, input processing,
  `PreAnimation`, or `BindToClose`). [S11]
- The queue is FIFO; an event triggered by a queued handler is added to the back
  of the queue. [S11]
- Deferred handlers see the state after the triggering change. For example,
  `Destroying` fires after the instance has already been destroyed when signals
  are deferred. [S1][S11]
- The re-entrancy limit is depth 10. [S11]
- `Disconnect` removes pending deferred invocations; `Destroy` disconnects the
  signal immediately but still runs handlers whose invocations were already
  queued. [S11]

The DOM layer should emit ordered occurrence records and leave the choice of
immediate versus deferred dispatch to the host. The test vectors in section 9
assume immediate behaviour and assert the canonical order; a deferred host must
preserve the same relative sequence of occurrences, shifted to resumption points.

### 8.6 Same-value writes and failed operations

- Assigning a property a value equal to its current value fires neither `Changed`
  nor `GetPropertyChangedSignal`. `ValueBase` evidence is in C10; attributes are
  covered in C11. The same rule is adopted for `Name`, `Parent` and other
  DOM-managed properties.
- Setting an attribute to its current value fires neither `AttributeChanged` nor
  `GetAttributeChangedSignal`.
- Assigning the same parent is a no-op and emits no tree signals.
- A failed write (cycle, locked parent, invalid attribute name, unsupported
  attribute type, invalid class name) emits no signals and leaves all state
  unchanged.
- Assigning `Parent = nil` to a node that is already `nil` is a no-op.

## 9. Test vectors

All vectors assume immediate signals unless stated. "Events" lists the exact
canonical order. Instances are named in the diagrams; class names are illustrative
(Folder/Model/Part) and depend on the reflection metadata.

### V1. Reparent a subtree

Before:

```
W (detached)
├── A
│   └── B
└── R
```

Operation: `A.Parent = R`.

After:

```
W
└── R
    └── A
        └── B
```

Connect before the operation:

```
W.DescendantRemoving, W.ChildRemoved,
R.ChildAdded, R.DescendantAdded,
A.AncestryChanged, B.AncestryChanged,
A.Changed, A:GetPropertyChangedSignal("Parent")
```

Events, in order:

1. `W.DescendantRemoving(A)`
2. `W.DescendantRemoving(B)`
3. `W.ChildRemoved(A)`
4. `R.ChildAdded(A)`
5. `R.DescendantAdded(A)`
6. `R.DescendantAdded(B)`
7. `A.AncestryChanged(A, R)`
8. `B.AncestryChanged(A, R)`
9. `A.Changed("Parent")`
10. `A.GetPropertyChangedSignal("Parent")` handler

Assertions:

- `A.Parent == R`, `B.Parent == A`, `B:FindFirstAncestor("W") == nil`;
- `W:GetChildren() == [R]`, `R:GetChildren() == [A]`;
- `B:GetPropertyChangedSignal("Parent")` did not fire;
- `A.ChildAdded` did not fire (A's own children did not change);
- a second `A.Parent = R` emits nothing and does not reorder;
- as a separate follow-up operation, after `A.Parent = W`,
  `W:GetChildren() == [R, A]`: a moved child is appended at the end of its new
  parent's child list (the follow-up's own events are not listed above).

### V2. Detach to `nil`

Before: `W -> A -> B` (W detached).

Operation: `A.Parent = nil`.

After: `W` has no children; `A` is a detached root with child `B`.

Events:

1. `W.DescendantRemoving(A)`
2. `W.DescendantRemoving(B)`
3. `W.ChildRemoved(A)`
4. `A.AncestryChanged(A, nil)`
5. `B.AncestryChanged(A, nil)`
6. `A.Changed("Parent")`
7. `A:GetPropertyChangedSignal("Parent")`

No `ChildAdded` or `DescendantAdded` events occur.

### V3. No-op parent assignment

Before: `W -> A`.

Operation: `A.Parent = W`.

Expected: tree unchanged, child order unchanged, no events of any kind.

### V4. Cycle rejection

Before: `A -> B`; both detached.

Operations and expectations:

- `A.Parent = A` raises an error; tree unchanged; no events.
- `A.Parent = B` raises an error ("would result in circular reference" [C12]);
  `B.Parent == A` remains; no events.
- `B.Parent = A` is a no-op, because A is already B's parent.

### V5. Destroy a leaf

Before: `W -> A`; W detached. Connect `A.Destroying`,
`W.DescendantRemoving`, `W.ChildRemoved`, `A.AncestryChanged`, `A.Changed`,
`A:GetPropertyChangedSignal("Parent")`.

Operation: `A:Destroy()`.

Events:

1. `A.Destroying()`
2. `W.DescendantRemoving(A)`
3. `W.ChildRemoved(A)`
4. `A.AncestryChanged(A, nil)`
5. `A.Changed("Parent")`
6. `A.GetPropertyChangedSignal("Parent")` handler

After:

- `W:GetChildren() == []`;
- `A.Parent == nil`;
- `pcall(function() A.Parent = W end)` returns false;
- `A.Parent = nil` also raises;
- `A.Name` and `A:GetAttributes()` remain readable;
- `A:GetChildren() == []`.

During the `Destroying` handler, `A.Parent == W`; the instance is still attached
and any children are still visible (immediate behaviour). [S1]

Canonical edge: a new `B` may still be parented to the destroyed `A` (the lock
applies to A's own `Parent`, not to A's children list); `A.ChildAdded(B)` fires
on a connection made after the destroy, and `B` has no path to `game`.

### V6. Destroy a subtree

Before:

```
W
└── A
    ├── B
    │   └── D
    └── C
```

W is detached. Connect only to signals that remain live during the operation:

- `W.DescendantRemoving`, `W.ChildRemoved`
- `A.Destroying`, `A.AncestryChanged`, `A.Changed`, `A:GetPropertyChangedSignal("Parent")`
- `B.Destroying`, `B.AncestryChanged`, `B.Changed`, `B:GetPropertyChangedSignal("Parent")`
- `C.Destroying`, `C.AncestryChanged`, `C.Changed`, `C:GetPropertyChangedSignal("Parent")`
- `D.Destroying`, `D.AncestryChanged`, `D.Changed`, `D:GetPropertyChangedSignal("Parent")`

Do **not** connect to `A.ChildRemoved` or `A.DescendantRemoving` for this vector:
A's connections are disconnected before its children are destroyed.

Operation: `A:Destroy()`.

Events, in order:

1. `A.Destroying()`
2. `W.DescendantRemoving(A)`
3. `W.DescendantRemoving(B)`
4. `W.DescendantRemoving(C)`
5. `W.DescendantRemoving(D)`
6. `W.ChildRemoved(A)`
7. `A.AncestryChanged(A, nil)`
8. `B.AncestryChanged(A, nil)`
9. `C.AncestryChanged(A, nil)`
10. `D.AncestryChanged(A, nil)`
11. `A.Changed("Parent")`
12. `A.GetPropertyChangedSignal("Parent")` handler
13. `B.Destroying()`
14. `B.AncestryChanged(B, nil)`
15. `D.AncestryChanged(B, nil)`
16. `B.Changed("Parent")`
17. `B.GetPropertyChangedSignal("Parent")` handler
18. `D.Destroying()`
19. `D.AncestryChanged(D, nil)`
20. `D.Changed("Parent")`
21. `D.GetPropertyChangedSignal("Parent")` handler
22. `C.Destroying()`
23. `C.AncestryChanged(C, nil)`
24. `C.Changed("Parent")`
25. `C.GetPropertyChangedSignal("Parent")` handler

After:

- `W:GetChildren() == []`;
- `A`, `B`, `C`, `D` all have `Parent == nil` and locked `Parent`;
- `A:GetChildren() == []`, `B:GetChildren() == []`;
- assigning `A.Parent = W`, `B.Parent = A`, `C.Parent = A`, or `D.Parent = B`
  raises for each;
- `A.Name`, `B.Name`, `C.Name`, `D.Name` remain readable.

### V7. `ClearAllChildren`

Before:

```
F
├── A
│   └── B
└── C
```

F is detached. Connect `F.DescendantRemoving`, `F.ChildRemoved`,
`A.Destroying`, `B.Destroying`, `C.Destroying`, and each node's
`AncestryChanged`, `Changed`, `GetPropertyChangedSignal("Parent")`.

Operation: `F:ClearAllChildren()`.

Events:

1. `A.Destroying()`
2. `F.DescendantRemoving(A)`
3. `F.DescendantRemoving(B)`
4. `F.ChildRemoved(A)`
5. `A.AncestryChanged(A, nil)`
6. `B.AncestryChanged(A, nil)`
7. `A.Changed("Parent")`
8. `A.GetPropertyChangedSignal("Parent")` handler
9. `B.Destroying()`
10. `B.AncestryChanged(B, nil)`
11. `B.Changed("Parent")`
12. `B.GetPropertyChangedSignal("Parent")` handler
13. `C.Destroying()`
14. `F.DescendantRemoving(C)`
15. `F.ChildRemoved(C)`
16. `C.AncestryChanged(C, nil)`
17. `C.Changed("Parent")`
18. `C.GetPropertyChangedSignal("Parent")` handler

After:

- `F:GetChildren() == []`;
- `A`, `B`, `C` are parentless and locked;
- `A:GetChildren() == []`;
- `F.Parent` is unchanged (F is not destroyed or locked);
- `F` can still be parented or destroyed normally.

Note that no `F.DescendantRemoving(B)` occurs when B is destroyed inside A,
because A has already been detached from F and B is no longer a descendant of F.

### V8. `Clone` and `Archivable`

Before (M is detached):

```
M (Model, Archivable = true)
├── P (Part, Archivable = true)
│   └── V (ObjectValue, Value = P)
├── O (ObjectValue, Value = W)          -- W is outside M
├── Q (Part, Archivable = false)
│   └── Q2 (Folder, Archivable = true)
└── S (Script, Archivable = true)
```

Operation: `M2 = M:Clone()`.

Expected:

- `M2 ~= M`, `M2.ClassName == "Model"`, `M2.Parent == nil`;
- `M2:GetChildren()` has `[P2, O2, S]` in that order;
- `P2 ~= P`; `P2:FindFirstChildOfClass("ObjectValue")` is `V2`;
- `V2.Value == P2` (reference remapped to the copy);
- `O2.Value == W` (outside reference preserved);
- `M2:FindFirstChild("Q") == nil`; the whole Q subtree is omitted;
- the original M still has P, O, Q, S, Q2, V unchanged;
- cloning fires no tree signals;
- attributes and tags present on M and the copied descendants are copied
  (canonical decision, 4.4).

Additional checks:

- a fresh `Instance.new("Folder").Archivable == true` (canonical default);
- `M.Archivable = false; M:Clone() == nil`.
- `M.Archivable = true; Q:Clone() == nil`.
- `Instance.fromExisting(M)` returns a new object of the same class with **no**
  children, even when `M.Archivable == false`.

### V9. Child order and traversal

Creation order: B, then B1 under B, then Target under B1, then C under W, then
Target under C.

Tree:

```
W
├── B
│   └── B1
│       └── Target
└── C
    └── Target
```

Expected:

- `W:GetChildren()` = `[B, C]`;
- `W:GetDescendants()` = `[B, B1, Target_B1, C, Target_C]` (preorder);
- `W:FindFirstChild("Target") == nil`;
- `W:FindFirstChild("Target", true) == Target_C` (BFS level order, canonical);
- `W:FindFirstChildOfClass("Folder") == B`;
- `W:FindFirstChildWhichIsA("Folder") == B`;
- `W:FindFirstChildWhichIsA("Folder", true) == B`;
- `W:FindFirstChild("target") == nil` (case-sensitive);
- `Target_B1:GetFullName() == "W.B.B1.Target"`;
- after `B1.Name = "Renamed"`, `W:FindFirstChild("B1", true) == nil`,
  `W:FindFirstChild("Renamed", true) == B1`, and
  `Target_B1:GetFullName() == "W.B.Renamed.Target"`.

Duplicate names: add `A1` and `A2` under W, both named `A`, in that order. Then
`W:FindFirstChild("A") == A1` and both are present in `W:GetChildren()`.

Property precedence: add a child named `Name` under W. `W.Name` is W's own name
property; `W:FindFirstChild("Name")` is the child.

### V10. Ancestor, descendant and `IsA` matrix

Assume the reflection hierarchy `Part < BasePart < Instance < Object`, and
`Folder < Instance < Object`.

Tree: `game -> Workspace -> Model -> Part`.

Expected:

- `Part.ClassName == "Part"`;
- `Part:IsA("Part")`, `Part:IsA("BasePart")`, `Part:IsA("Instance")`,
  `Part:IsA("Object")` are true;
- `Part:IsA("part")`, `Part:IsA("Folder")`, `Part:IsA("NotAClass")` are false
  (the last is the canonical unknown-class decision);
- `Part:IsDescendantOf(Workspace)`, `Part:IsDescendantOf(Model)`,
  `Part:IsDescendantOf(game)` are true;
- `Part:IsDescendantOf(Part)` is false;
- `Workspace:IsAncestorOf(Part)` is true;
- `Part:IsAncestorOf(Workspace)` is false;
- `Workspace:FindFirstAncestor("Workspace") == nil`;
- `Part:FindFirstAncestor("Model") == Model`;
- `Part:FindFirstAncestorOfClass("Model") == Model`;
- `Part:FindFirstAncestorOfClass("Instance") == nil` (exact class only);
- `Part:FindFirstAncestorWhichIsA("Instance") == Model` (inheritance respected);
- `Part:FindFirstAncestorWhichIsA("BasePart") == nil` (nearest BasePart ancestor
  is none; Model is not a BasePart);
- `game:IsA("DataModel")` and `game:IsA("Instance")` are true;
- `game.Parent == nil`.

Detach check: after `Part.Parent = nil`, `Part:IsDescendantOf(game)` is false and
`Workspace:IsAncestorOf(Part)` is false. After `Part.Parent = game`,
`Part:IsDescendantOf(game)` is true.

### V11. Attributes

Instance `F` (Folder). Connect `F.AttributeChanged` and
`F:GetAttributeChangedSignal("Speed")`, and a `Changed` listener.

1. `F:GetAttribute("Speed") == nil`; `F:GetAttributes()` is empty.
2. `F:SetAttribute("Speed", 12.5)`:
   - `F:GetAttribute("Speed") == 12.5`;
   - `AttributeChanged("Speed")` then the Speed signal fire.
3. `F:SetAttribute("Speed", 12.5)` again: no new signals.
4. `F:SetAttribute("Speed", 13)`: both signals fire again.
5. Allowed values: set and read back
   `("Text", "hello")`, `("Flag", true)`, `("UDim", UDim.new(1, 2))`,
   `("UDim2", UDim2.new(1, 2, 3, 4))`,
   `("Brick", BrickColor.new("Really red"))`,
   `("Color", Color3.new(1, 0, 0))`, `("V2", Vector2.new(1, 2))`,
   `("V3", Vector3.new(1, 2, 3))`, `("CF", CFrame.new(1, 2, 3))`,
   `("NS", NumberSequence.new(0, 1))`,
   `("CS", ColorSequence.new(Color3.new(1, 0, 0)))`,
   `("NR", NumberRange.new(1, 5))`, `("Rect", Rect.new(0, 0, 10, 10))`,
   and a `Font` value. Each fires `AttributeChanged` with its name.
6. Unsupported values: an `Instance`, a table, a function, and an `Enum` item each
   make `SetAttribute` raise; no attribute is created and no signal fires.
7. Name validation on `SetAttribute`:
   - valid: `"Valid.Name-1_2/3"`, `"A"`, 100-character name;
   - invalid and raising: `"has space"`, `"@name"`, `"name!"`, 101-character name,
     `"RBXSecret"`, `""` (canonical).
8. `F:SetAttribute("Speed", nil)`:
   - `GetAttribute("Speed") == nil`;
   - `AttributeChanged("Speed")` then the Speed signal fire;
   - `GetAttributes()` no longer contains `"Speed"`.
9. `F:SetAttribute("Speed", nil)` again: no signal.
10. The `Changed` listener never fired for any attribute operation.
11. `F:GetAttributeChangedSignal("Speed")` called twice returns the same signal.
12. `F:Clone()` copies the attribute map (canonical); mutating the clone's
    attributes does not affect F.
13. After `F:Destroy()`, `F:GetAttribute("Text") == "hello"` still reads; the
    instance is detached and parent-locked, but attributes are not erased.

### V12. Tags and `CollectionService`

Fixture: `game` with a `Workspace` service, and a detached `F` (Folder).
Connect the instance-added and instance-removed signals for tags used below,
plus `CollectionService.TagAdded` and `TagRemoved` (remember these are deferred).

1. `F:AddTag("Enemy")` while F is detached:
   - `F:HasTag("Enemy") == true`;
   - `F:GetTags()` = `{"Enemy"}`;
   - `GetTagged("Enemy")` does not contain F;
   - `GetAllTags()` does not contain "Enemy";
   - `GetInstanceAddedSignal("Enemy")` does not fire yet;
   - `TagAdded("Enemy")` does not fire yet.
2. `F.Parent = workspace`:
   - the added signal for "Enemy" fires once with F;
   - `GetTagged("Enemy")` contains F;
   - `GetAllTags()` contains "Enemy";
   - `TagAdded("Enemy")` fires at the next resumption point, once.
3. `F:AddTag("Enemy")` again: tag set unchanged; no added signal.
4. `F:AddTag("Boss")`:
   - added signal for "Boss" fires;
   - `TagAdded("Boss")` fires deferred;
   - `GetTags()` contains both tags (compare as a set).
5. `F:RemoveTag("Boss")`:
   - removed signal for "Boss" fires;
   - `TagRemoved("Boss")` fires deferred;
   - `GetTags()` no longer contains "Boss".
6. `F:RemoveTag("Boss")` again: no signal.
7. `F:RemoveTag("Enemy")`:
   - removed signal for "Enemy" fires;
   - `TagRemoved("Enemy")` fires deferred;
   - `GetTagged("Enemy")` no longer contains F;
   - `GetAllTags()` no longer contains "Enemy".
8. `F:AddTag("Enemy")` while F is inside the DataModel: added signal fires again.
9. `CollectionService:AddTag(F, "Other")` is equivalent to `F:AddTag("Other")`;
   `CollectionService:HasTag(F, "Other")` and `CollectionService:GetTags(F)` agree.
10. `GetInstanceAddedSignal("Enemy")` and `GetInstanceRemovedSignal("Enemy")`
    each return the same object across repeated calls.
11. Case sensitivity: adding `"enemy"` is a distinct tag; it does not satisfy
    `HasTag("Enemy")`.
12. Clone: `F:Clone()` copies the tag set (canonical); the clone is detached, so
    no tag signals fire until it is parented into the `DataModel`.
13. `F:Destroy()`:
    - the removed signal for "Enemy" (and any other tag on F) fires;
    - `TagRemoved` fires deferred once for each tag that was last used by F;
    - `GetTagged` excludes F.
14. Tag name with an embedded NUL (`"A\0B"`) raises (canonical; the original's
    pre-fix behaviour truncated [C7]).

### V13. `Name`, `Parent`, `Changed` and property signals

`F` is a detached Folder with a child `C` named `"Name"`. Connect
`F.Changed`, `F:GetPropertyChangedSignal("Name")`, and
`F:GetPropertyChangedSignal("Parent")`.

1. `F.Name = "A"`:
   - `F.Changed("Name")` then the Name signal fire;
   - the tree and child order do not change.
2. `F.Name = "A"` again: no signal.
3. `F.Name = string.rep("a", 101)`:
   - `F.Name == string.rep("a", 100)` (canonical clipping);
   - `Changed("Name")` and the Name signal fire.
4. `F.ClassName = "Model"` raises; `F.ClassName` is unchanged; no signal.
5. Dot indexing `F.Name` still resolves the `Name` property, not the child: it
   returns the current name string, while `F:FindFirstChild("Name") == C`
   (property precedence is about dot indexing, not `FindFirstChild`).
6. `C.Name = "B"`:
   - `C.Changed("Name")` and `C:GetPropertyChangedSignal("Name")` fire;
   - `F.ChildAdded` does not fire.
7. `F.Parent = W`:
   - `W.ChildAdded(F)`, `W.DescendantAdded(F)`, `F.AncestryChanged(F, W)`,
     `F.Changed("Parent")`, and the Parent signal fire, in the canonical order of
     V1 (with no old parent);
   - `F.Parent == W`.
8. `F.Parent = W` again: no signal and no reorder.

### V14. `DataModel`, services and direct children

1. `game.ClassName == "DataModel"`; `game.Parent == nil`;
   `game:IsA("DataModel")` and `game:IsA("Instance")`.
2. `local ws = game:GetService("Workspace")`:
   - `ws.ClassName == "Workspace"`, `ws.Parent == game`;
   - `game:GetService("Workspace") == ws`;
   - `game:FindService("Workspace") == ws`.
3. `game:GetService("Folder") == nil` (existing class, not a service).
4. `game:FindService("NotAClass")` raises (not a known class).
5. `game:GetService("RunService").ClassName == "RunService"` and
   `.Name == "Run Service"`.
6. `Instance.new("Workspace")` raises; `Instance.new("DataModel")` raises;
   `Instance.new("Part")` succeeds with `Parent == nil`.
7. Parent a fresh Folder directly to `game`: `Folder.Parent = game` is allowed;
   `game:GetChildren()` contains it; `Folder:IsDescendantOf(game) == true`.
8. Service creation (when the service did not already exist) emits, in canonical
   order: `game.ChildAdded(service)`, `game.DescendantAdded(service)`,
   `ServiceAdded(service)`. The relative order of `ServiceAdded` is not
   documented; this is the canonical order.
9. `service.Parent = workspace` raises (canonical service lock).
10. `game:Destroy()` raises (canonical root lock).

### V15. `Instance.new` with a parent

`W` is detached. Connect `W.ChildAdded` and `W.DescendantAdded` before the
constructor runs. Own signals of the new instance cannot have listeners before
the instance exists; they are part of the constructor's contract, not observable
in this vector.

Operation: `local F = Instance.new("Folder", W)`.

Expected:

- `F.ClassName == "Folder"`, `F.Parent == W`;
- `W:GetChildren()` ends with `F`;
- `W` observes the addition phase of V1:
  `W.ChildAdded(F)`, then `W.DescendantAdded(F)`;
- conceptually the new instance also emits `F.AncestryChanged(F, W)`,
  `F.Changed("Parent")` and `F:GetPropertyChangedSignal("Parent")`, but no script
  can have connected to them before `F` existed;
- no removal events occur;
- constructors that fail (invalid class, service, abstract class) create nothing
  and fire nothing.

## 10. Open questions

These points are not settled by the public sources. Each is labelled with the
canonical decision so an implementation can proceed; if new public evidence
appears, the decision should be revisited.

### 10.1 Parent lock and destruction

1. **`ParentLocked` exposure.** No public `ParentLocked` property exists in the
   `Instance` reference [S1][S14]. Is the lock ever exposed to plugins or
   privileged scripts under a hidden property? Canonical: not exposed.
2. **Clone of a destroyed instance.** Does the clone inherit the lock?
   Community reports conflict [C4][C9]; canonical: the clone is unlocked and can
   be parented normally.
3. **Destroy idempotence.** Does `Destroy` on an already destroyed instance emit
   `Destroying` or raise? Canonical: silent no-op.
4. **Destroyed instances as parents.** Can a live instance be parented to a
   destroyed instance? Canonical: yes; the lock only affects the destroyed
   instance's own `Parent`.
5. **Destroy on `DataModel`/services.** Does it error, no-op, or tear down the
   tree? Canonical: error, no change.
6. **Destroying for descendants.** Does `Destroying` fire for every descendant
   individually, and in what order? Canonical: yes, depth-first, when each node's
   own destroy begins [S1].
7. **Connection disconnection timing.** Are descendant connections disconnected
   immediately at the start of the root's destroy, or only when each descendant
   is destroyed? Canonical: per node, when that node's destroy begins.
8. **`DescendantRemoving` reentrancy.** Exactly what happens when a handler
   assigns the descendant's `Parent` during `DescendantRemoving`? The reference
   warns it fails [S1]; the error and rollback details are unspecified.

### 10.2 Services and the root

9. **Service parenting.** Can a script move a service, and what error results?
   Canonical: service `Parent` is fixed to `game`.
10. **`DataModel` parenting and naming.** Is `game.Parent` writable? What are
    `game.Name` and `game:GetFullName()`? Canonical: `game.Parent` is locked;
    the root name comes from reflection defaults; `GetFullName` on ordinary
    descendants omits the `DataModel` itself.
11. **Direct children of `game`.** The `IsDescendantOf` example parents a Part
    directly to `game` [S1]; are there classes that forbid this? Canonical: any
    creatable instance may be a direct child.
12. **Order of service creation signals.** `ChildAdded`, `DescendantAdded` and
    `ServiceAdded` are all emitted, but their relative order is not documented.
    Canonical: tree signals first, then `ServiceAdded`.

### 10.3 Ordering and traversal

13. **`GetChildren` order.** The reference says "not sorted" [S1]; community
    reports parent-set order [C2], while a staff post notes that child order is
    not insertion order in all save/reorder cases [C1]. Canonical: runtime child
    list order, append on attach.
14. **`GetDescendants` order.** Current docs omit the historical preorder
    description; canonical: preorder DFS [C1].
15. **Recursive `FindFirstChild` order.** Reference only says "first" [S1];
    canonical: BFS level order [C3]. This differs from preorder `GetDescendants`.
16. **Order among ancestors.** When a subtree is attached or detached, are
    `DescendantAdded`/`DescendantRemoving` delivered to the nearest ancestor
    first or the root first? Canonical: nearest first, node-major preorder.
17. **Relative order of addition events.** `ChildAdded` vs `DescendantAdded` vs
    `AncestryChanged` vs `Changed("Parent")` is not documented; one community
    observation puts `ChildAdded` before `AncestryChanged` [C16]. Canonical
    order: V1/8.2.
18. **Relative order of `Destroying`.** Is `Destroying` before or after the
    removal notifications? Canonical: before.
19. **Duplicate sibling names.** The reference says indexing by name returns one
    of the duplicates "not always the desired object" [S1]; canonical:
    `FindFirstChild` returns the first in child order.
20. **`FindFirstAncestor` at the root.** Does the walk include the `DataModel`
    itself? Canonical: yes.

### 10.4 Names and strings

21. **Name length semantics.** Is the 100 limit characters or UTF-8 bytes, and
    does a direct `Name` assignment clip or error? The reference says the name
    "cannot exceed 100 characters" [S1]; community evidence shows clipping in a
    file-import path [C6]. Canonical: clip to 100 Unicode scalar values.
22. **Name character set.** Are empty names, NUL bytes, or invalid UTF-8
    permitted? The reference imposes no restriction beyond dot-access rules [S1].
    Canonical: any valid UTF-8, empty allowed, NUL allowed at the string layer;
    tests use non-empty ASCII.
23. **Luau byte strings vs Rust UTF-8.** Luau strings are byte sequences [S15];
    `Name`, attribute names and tags stored as Rust `String` cannot contain
    invalid UTF-8. Canonical: accept valid UTF-8 only; invalid UTF-8 is a
    compatibility gap.
24. **Unknown class names in the find methods.** Do
    `FindFirstChildOfClass`, `FindFirstChildWhichIsA`,
    `FindFirstAncestorOfClass` and `FindFirstAncestorWhichIsA` raise or return
    `nil` for a class name absent from reflection? Canonical: return `nil`, like
    an empty search. Only `IsA` itself is specified in 3.3.

### 10.5 Attributes

25. **Attribute name edge cases.** Are empty names, leading punctuation, Unicode
    letters, or case-insensitive `RBX` prefixes allowed? Canonical grammar in 6.2
    is ASCII `[A-Za-z0-9._/-]{1,100}` with exact-prefix `RBX` reserved.
26. **Getters and absent-attribute writes.** Do `GetAttribute`,
    `GetAttributes` or `GetAttributeChangedSignal` validate the name? Does
    `SetAttribute(name, nil)` on an absent attribute count as a change and emit
    `AttributeChanged`? Canonical: only `SetAttribute` validates, and an absent
    removal is a silent no-op.
27. **Attribute type list completeness.** Is the list in 6.1 exhaustive? The
    public docs list those types and omit `Enum`, `Instance`, tables and arrays;
    canonical: reject anything else.
28. **Attribute equality.** What counts as "the same value" for a `NumberSequence`,
    `CFrame`, `BrickColor` or `Font`? Canonical: structural/value equality; NaN
    handling is unspecified (NaN is not equal to itself, so it would always
    signal).
29. **Attribute signal order.** `AttributeChanged` vs the specific signal;
    canonical: general first.
30. **Attributes on `Clone`.** Reference does not say; canonical: copied.
31. **Does `Changed` ever fire for attributes today?** Release 653 and staff
    confirm no [S13][C13]; older documentation/examples conflict [S8]. Canonical:
    no.

### 10.6 Tags

32. **Tag name rules.** The docs impose none; canonical: valid UTF-8, no embedded
    NUL, empty allowed.
33. **Duplicate tags from deserialization.** The community observed duplicates
    surviving a load [C7]; canonical: set semantics, duplicates collapse.
34. **Tag signal exact timing.** Is the membership signal emitted before or after
    `AncestryChanged`/`Changed("Parent")`? Canonical: after the tree signals.
35. **Tag signals on detached tags.** The docs say membership signals are scoped
    to the `DataModel` [S6]; canonical: no signal until entry/exit.
36. **Tags on destroyed instances.** Are tags retained and readable after
    `Destroy`? Canonical: yes, the instance is detached and parent-locked, but
    the tag set remains.
37. **`TagAdded`/`TagRemoved` and resumption.** Both are documented as deferred
    [S6]; whether exactly one resumption point suffices, and how they interleave
    with other deferred events, is unspecified.
38. **Duplicate added signals.** The historical double-fire [C8][C15] is not
    reproduced; canonical: one signal per transition.

### 10.7 Clone and Archivable

39. **Non-archivable subtrees.** Are archivable descendants of a non-archivable
    node promoted or skipped? Canonical: the whole subtree is skipped.
40. **Clone attributes/tags.** Not stated in the reference; canonical: copied.
41. **Clone of a destroyed source.** See item 2; canonical: unlocked.
42. **Clone of services/DataModel.** Not documented; canonical: error/no copy.
43. **Reference properties to skipped nodes.** The reference says a reference to
    an instance that was not cloned keeps the same value [S1]; canonical: it
    points at the original, even if that original is a skipped descendant.
44. **`Archivable` inheritance.** Is the flag inherited by descendants? The
    reference treats each instance's own flag for cloning/saving [S1]; canonical:
    each node decides independently, with skipped subtrees handled per item 39.

### 10.8 Signals and deferred behaviour

45. **Handler order.** Are connections invoked in connection order? Canonical:
    yes; not documented.
46. **Mutation during event dispatch.** Which nodes are in the snapshot for a
    multi-node operation? Canonical: preorder snapshot at the start; later
    additions are not included.
47. **Re-entrancy beyond depth 10.** The engine limit is documented [S11]; the
    exact failure (error vs dropped event) is not. Canonical: raise a script
    error.
48. **Deferred coalescing.** Does deferred mode coalesce redundant property or
    ancestry events? Not documented; canonical: one occurrence per write, FIFO.
49. **Deferred `Destroying` and connections.** Pending invocations run, but the
    exact ordering relative to the destruction of the subtree is unspecified.
50. **`ClearAllChildren` and handlers.** Are children added during a
    `ChildRemoved`/`Destroying` handler destroyed by the same call? Canonical:
    no; the snapshot decides.

## 11. Non-goals and compatibility notes

- This spec does not define rbxl/rbxm layouts. It defines only the in-memory
  semantics that the format layer must preserve (parent links, child order,
  attributes, tags, `Archivable`).
- It does not define replication ordering; the reference explicitly warns that
  replication order is not guaranteed [S8].
- It does not define physics or `ValueBase`-specific event behaviour.
- Where the original engine is known to be nondeterministic or buggy, this spec
  chooses a deterministic canonical behaviour and records the divergence in
  section 10. Implementations should not reproduce the engine bugs listed there
  (double tag signals, NUL tag truncation, duplicate deserialized tags).

## 12. Implementation clarifications (`rbx-dom`)

This section resolves contradictions inside this document. It adds no
source-backed behaviour.

1. **Moved-subtree event traversal is level order.** Section 4.1 and the 8.2
   list call the moved-subtree traversal "preorder", but test vector V6 pins
   `A, B, C, D` for a tree whose preorder is `A, B, D, C`. The implementation
   follows the concrete vector: `DescendantRemoving`, `DescendantAdded` and
   `AncestryChanged` for a multi-node reparent visit the moved subtree in level
   order, children in child order. `GetDescendants` remains preorder as V9
   requires, and `Destroy` still recurses depth-first in child order as V6's
   later events require.
2. **V1's `B:FindFirstAncestor("W")` assertion is an erratum.** After
   `A.Parent = R` the tree is `W -> R -> A -> B`, so `W` is an ancestor of `B`.
   Section 5.3's ancestor walk returns `W`; the implementation and its V1 test
   assert `Some(W)`.
3. **Tag membership position.** Section 7.4 places membership signals after
   the ancestry signals and before `Changed("Parent")`; the numbered list in
   8.2 places them after the property signals. The implementation follows 7.4:
   the tag phase runs after `AncestryChanged` for the moved subtree and before
   `Changed("Parent")`/`GetPropertyChangedSignal("Parent")`. `ServiceAdded`
   remains last.
4. **Deferred tag-lifetime occurrences.** `TagAdded` and `TagRemoved` are
   recorded at the transition that causes them but carry `Timing::Deferred`, so
   a host delivers them at its next resumption point. All other occurrences are
   `Timing::Immediate`.
5. **Occurrences are not connections.** The tree records every occurrence and
   does not model handler connections or `Destroy`'s disconnection step.
   Consumers filter the stream to the signals they have connected. In
   particular, V6's instruction not to connect to `A.ChildRemoved` or
   `A.DescendantRemoving` means a consumer ignores those occurrences, not that
   they are absent from the raw stream.
6. **Attribute numbers are `Float64` only.** `SetAttribute` accepts
   `Variant::Float64` for the documented `number` type; integer and `Float32`
   variants are rejected as unsupported, because 6.1 requires Luau numbers.
7. **CollectionService is a signal namespace.** Tag signals are addressed to a
   `CollectionService` target in the tree's event API rather than requiring a
   live `CollectionService` instance, so tags can be observed on a bare
   `DataModel`. `Instance:AddTag`/`RemoveTag`/`HasTag`/`GetTags` and the
   `CollectionService` queries operate on the same per-instance set. Cloning
   the `DataModel` or a service raises instead of copying it (10.7 item 42).

## 13. Reflection-backed classes and properties (`rbx-dom`)

This section records the implementation choices for the bridge between the
instance tree and `docs/spec/reflection.md`. It adds no source-backed engine
behaviour; the class and default facts themselves are specified there.

### 13.1 `ReflectionClasses`

`ReflectionClasses` is the `ClassRegistry` implementation backed by the
compiled-in reflection database:

- `is_known(class)` is true exactly when the database has a descriptor for the
  class;
- `inherits(class, base)` is the database's `is_a` walk, so `Part` inherits
  `BasePart`, `PVInstance`, `Instance` and `Object` as in reflection vector
  C-3, and the walk remains case-sensitive (C-5);
- `is_creatable(class)` is the database rule: the class must descend from
  `Instance`, must not carry `NotCreatable`, and must not carry `Service`;
- `is_service(class)` is the database `Service` tag;
- `default_name(class)` is the database's `Name` default, which is the class
  name when no override is stored. Service name overrides remain the open
  question listed in reflection §6.3, so a `Workspace` service is named
  `Workspace`.

The default constructor uses the embedded database. A caller may pass another
`'static` database to `ReflectionClasses::new`; the tree never decodes or
stores one itself.

### 13.2 Opt-in property semantics

Property metadata is exposed through `ClassRegistry::property_registry`, which
returns `None` by default. `PermissiveClasses` keeps that default, so existing
hosts and tests keep the permissive rule: any property name may be written with
any value, and reads return whatever was stored. `Dom::new(ReflectionClasses)`
and the convenience constructor `Dom::with_reflection()` opt into the semantics
below.

### 13.3 Defaults at creation

Creating an instance with a reflection-backed registry materialises the
effective reflection default of every property applicable to the class. The
tree owns four properties and supplies them itself instead of taking a
type-zero fallback:

| Property | Creation value |
|---|---|
| `Name` | the registry's `default_name`, clipped to 100 scalar values |
| `Parent` | `nil` |
| `ClassName` | the instance's class |
| `Archivable` | `true` |

For every other property, the value is `PropertyRegistry::default_value`,
which is reflection's nearest-override-then-type-zero resolution (reflection
§4.5). Empirical consequences against the committed database:

- `Part.Anchored` is `false` through the `Bool` zero value;
- `Part.Shape` is `Enum(PartType.Block)` (numeric value 1) through the stored
  `Part` override;
- `Part.Name` is `"Part"`.

A property with no representable default, notably an enum property without a
stored override, is left unset and reads as `None`. Because the committed data
does not publish fixture-sourced defaults on non-creatable declaring classes,
`Part.Size` resolves to the `Vector3` zero value rather than the Studio
fixture's `(4, 1, 2)`. This is the D4 gap in reflection §4.9, not a new
decision.

The `DataModel` root created by `Dom::new` is initialised the same way; its
`Name` is still the registry's default name.

### 13.4 Writes

With property metadata present, a write that is not one of the tree's four
built-ins is checked against the class's effective property declaration.
Failures are typed `DomError` values and leave the stored properties and event
queue unchanged:

| Condition | Error |
|---|---|
| the class does not declare the property | `UnknownProperty { class, property }` |
| the property carries `ReadOnly` | `ReadOnlyProperty(property)` |
| the property carries `NotScriptable` | `NotScriptableProperty(property)` |
| the declared type has no `rbx_variant` mapping | `UnsupportedPropertyType { property, category, name }` |
| the value type cannot be coerced to the declared type | `PropertyTypeMismatch { property, expected, actual }` |
| an enum value is not a declared item | `InvalidEnumValue { property, enumeration, value }` |
| a class-typed reference names an instance of an incompatible class | `PropertyReferenceClass { property, expected, actual }` |
| a reference names no instance in this tree | `UnknownReferent(referent)` |

`WriteOnly` does not block a write; it blocks reads (13.5). The tree does not
enforce read or write security labels; that is the identity policy in
reflection §4.9 D6.

The accepted coercions are deliberately narrow and lossless where documented:

| Declared type | Accepted value and conversion |
|---|---|
| `Float32` | `Float32` unchanged; `Float64`, `Int32`, `Int64` converted with `as f32` |
| `Float64` | `Float64` unchanged; `Float32`, `Int32`, `Int64` converted with `as`/`From` |
| `Int64` | `Int64` unchanged; `Int32` widened with `From` |
| `Int32` | `Int32` unchanged; `Int64` accepted only when it fits `i32` |
| `Enum` | `Enum` only, and the numeric value must be an item of the property's enum |
| `Ref` | `Ref` only; `nil` is accepted |

No other conversion is performed: `Bool` is not an integer, floats do not
become integers, `Color3` is not accepted for a `Color3uint8` property, and a
different variant tag is always a `PropertyTypeMismatch`. For a reference
property whose declaration names a class, a non-`nil` referent must exist in
the same tree and its own class must inherit the declared class. A reference
property with no declared class (`InstanceRef`-shaped data) is only
type-checked.

### 13.5 Reads and the stored map

`get_property` still synthesizes `ClassName`, `Parent` and `Archivable`.
Against a reflected declaration it returns `None` for an unknown property and
for a property carrying `NotScriptable` or `WriteOnly`; `ReadOnly` properties
remain readable. Values coerced on write are stored in their converted form,
so a `Float64` written to a `Float32` property reads back as `Float32`.

`properties()` is the low-level stored map, not the script-visible view: in a
reflection-backed tree it includes the defaults materialised at creation and
the stored values of not-scriptable properties. Format writers that need
scriptability rules must consult reflection themselves.

### 13.6 Verification

`crates/rbx-dom/tests/reflection.rs` covers the acceptance facts against the
committed database: `Part` defaults (`Anchored == false`, `Shape ==
PartType.Block`), wrong-type rejection, unknown-property rejection,
non-creatable and service classes, `is_a("Part", "BasePart")`, the numeric and
enum coercions, read-only and not-scriptable refusal, dangling references, and
the unchanged `PermissiveClasses` behaviour.

## 14. Deserialization writes, clearing and tree identity (`rbx-dom`)

This section extends the implementation choices in section 13. It adds no
source-backed engine behaviour; it defines the host API used to restore
serialized state and to compare trees.

### 14.1 Loader writes

`Instance::set_property` keeps the script-facing checks from 13.4, so it
refuses `ReadOnly` and `NotScriptable` properties. Deserialization uses the
separate method `Instance::load_property(name, value)`:

- the property must still exist when the registry supplies reflection
  metadata (`UnknownProperty` otherwise);
- the value must still satisfy the reflected declaration: the same type and
  coercion rules, enum-item validity, reference class compatibility and
  referent existence as a script write;
- `ReadOnly` and `NotScriptable` do not refuse the write;
- `ClassName` remains immutable in both modes, because the class is fixed when
  the instance is created;
- change signals are recorded exactly as a script write records them. A host
  that loads into a detached, not-yet-exposed tree therefore has no connections
  to notify.

This is the path for serialized properties that scripts cannot touch. The
pinned database stores the following as `NotScriptable` on `Instance`, and all
four are accepted by load mode:

| Property | Reflected type |
|---|---|
| `AttributesSerialize` | `BinaryString` |
| `HistoryId` | `UniqueId` |
| `SerializedOverrides` | `BinaryString` |
| `Tags` | `SharedString` |

A registry without property metadata makes `load_property` behave exactly like
`set_property`, because there are no declarations to bypass.

### 14.2 Clearing stored values

`Instance::clear_property(name)` removes the stored entry and resolves the
creation value again:

1. With property metadata, a property whose effective default is representable
   (section 13.3 and reflection §4.5) has that default stored, so the property
   reads as its creation default. A property with no representable default
   becomes absent, and reads return `None`. Without metadata the entry is
   simply removed.
2. `Name` is reset to the registry's default name rather than removed.
3. `Parent` is detached (`nil`), which is its creation value.
4. `Archivable` removes the override, so the implicit `true` applies.
5. `ClassName` cannot be cleared; it returns `ReadOnlyProperty`.

`clear_property` is script-facing: when a registry supplies metadata it
refuses `ReadOnly` and `NotScriptable` properties with the same errors as
`set_property`. `Instance::clear_property_for_load` is the loader counterpart:
existence is checked, but those two tags do not refuse the clear. `ClassName`
stays un-clearable in both modes.

A clear that changes the script-visible value records `Changed` and
`GetPropertyChangedSignal` exactly like a write; clearing a value that is
already the effective default records nothing.

Examples against the pinned database:

- `Part.Shape` set to `Cylinder` and then cleared reads back as
  `PartType.Block` because the stored default is restored;
- `Part.BackSurface` has no stored default, so setting it and clearing it
  leaves the property absent;
- `Part.AssemblyMass` is `ReadOnly`; `clear_property` refuses it, while
  `clear_property_for_load` restores its `Float32` zero default;
- a `Part`'s inherited `SerializedOverrides` is `NotScriptable`; load-mode
  clearing restores its empty `BinaryString` default.

### 14.3 Tree identity

`Dom::identity` returns an opaque process-unique identity for a tree, and
`Instance::dom_identity` returns the same value for every instance that tree
created, including clones. `Instance::is_same_tree` compares two handles
directly. The values have no other meaning and must be compared for equality
only; they are not stable across processes or runs. Two instances with equal
`Ref` values in different trees have different tree identities.

### 14.4 Verification

`crates/rbx-dom/tests/loader_and_identity.rs` covers loader restoration of
`SerializedOverrides`, `HistoryId`, `AttributesSerialize` and `AssemblyMass`,
the existence and type checks that remain in load mode, default restoration and
absence after clearing, the tree-owned properties, script-mode refusal versus
load-mode clearing, permissive clearing, and tree identity across two `Dom`
values, a clone, and a foreign instance.

## 15. Synchronous emission hook and re-entrancy (`rbx-dom`)

This section records the additive hook that lets a host run immediate handlers
inside the tree operation that produced their occurrence. It does not change
the occurrence order of section 8; it makes the state at each emission point
observable.

### 15.1 The hook

`Dom::set_event_observer(Option<EventObserver>)` registers a callback. The tree
calls it synchronously for every occurrence, at that occurrence's emission
point, in the canonical order of section 8. The callbacks run before the
operation performs its next state change, so a handler can observe the state
the specification describes for that signal. The occurrence is appended to the
`drain_events` queue before the callback runs. `Dom::set_event_observer`
returns the previously registered observer, and `Dom::event_observer` reads
the current one.

`Dom::without_event_observer(f)` runs `f` with callbacks suppressed while still
recording occurrences. A host uses it when it replaces a tree-level occurrence
sequence with its own canonical sequence (for example the `Enabled`/`Disabled`
alias order in `script-host.md`), so the replacement is delivered once.

The queue remains usable without a hook and records the same sequence as
before. With a hook installed, occurrences produced by a handler are appended
at the point the handler runs, between the outer operation's own occurrences;
that is the live canonical order. A hook-driven host therefore does not drain
the queue for delivery.

### 15.2 Mid-operation state

The observable intermediate states are:

- `Destroying(x)` is emitted before the detach, so `x.Parent` is still the old
  parent and the subtree is still attached.
- For `x.Parent = p_new`, every `DescendantRemoving` occurrence sees the moved
  subtree still in the old tree. `ChildRemoved(x)` runs after `x` has left the
  old parent's child list but before the `Parent` link flips, so it still reads
  the old parent. `ChildAdded(x)` runs after the new parent's child list
  contains `x`, and `x.Parent` already reads `p_new`. `AncestryChanged`,
  `Changed("Parent")` and `GetPropertyChangedSignal("Parent")` see `p_new`.
- Property, attribute and tag occurrences see the new value or membership
  already in place.

### 15.3 Re-entrant mutation rules

A handler may re-enter the tree. The operation captures its affected nodes
before the first emission and re-reads the arena between steps; a handler can
never leave a stale write behind. The rules are:

1. **Reparent lock.** From the first removal occurrence through `ChildAdded`
   (or through `ChildRemoved` when detaching), a nested `Parent` write on the
   root being moved returns `ParentLocked`. Assigning the current parent is
   still the same-value no-op. Nested writes on other nodes, including
   descendants of the moved subtree, are allowed; later planned occurrences
   still fire for the captured references even if those nodes are detached.
   `Destroy`'s internal detach holds the same lock through its final property
   occurrences so a late handler cannot reattach the node between detach and
   lock.
2. **Destroy is per-node idempotent.** While a node's own destroy step is
   emitting `Destroying`, detaching or locking, a nested `Destroy` on that node
   is a silent no-op and does not emit a second `Destroying`; this takes
   precedence over the reparent lock for that node. A nested `Destroy` on a
   different node that is currently being reparented returns `ParentLocked`
   and emits nothing.
3. **Destroying may move the doomed node.** A `Destroying` handler may reparent
   or detach the node before its detach step; the operation re-reads `Parent`
   and detaches from wherever the node is then attached. It may also destroy
   other nodes; their own complete occurrence sequences run nested.
4. **Snapshot membership.** `Destroy` captures the subtree in preorder before
   the first `Destroying`. A child attached by a handler is not part of that
   destroy and survives under the destroyed parent (section 10.1 item 4). A
   descendant explicitly destroyed by a handler is skipped when the outer
   traversal reaches it. `ClearAllChildren` likewise snapshots its child list.
5. **Tag phase re-check.** Reparent recomputes tag membership from the arena
   when it reaches the tag phase, so a handler that moved or destroyed tagged
   nodes cannot leave `CollectionService` membership stale.

These rules are covered by
`crates/rbx-dom/tests/spec_vectors.rs` (`observer_*` tests) and by the script
host tests named `immediate_destroying_sees_parent_deferred_does_not`,
`destroying_handler_may_reparent_and_nested_destroy_is_a_noop`,
`reparent_during_descendant_removing_is_rejected` and
`child_added_during_destroying_is_not_destroyed`.

## 16. Loader creation (`rbx-dom`)

`Dom::create_for_load(class)` is the deserialization and replication
counterpart of `Dom::new_instance`. It creates a detached, unlocked instance
with the class's reflected defaults, exactly like normal creation, but it
accepts known classes that scripts may not construct. The script-facing
`Instance.new` path keeps the strict reflection rule from section 13 and is
unchanged.

The method rejects:

- an unknown class with `UnknownClass`;
- `DataModel` with `NotCreatable`, because the tree already owns its root;
- a class whose registry reports `is_loadable(class) == false` with
  `NotCreatable`.

`ClassRegistry::is_loadable` is the extension point. Its default is
`is_creatable`, so a permissive or custom registry keeps the script-facing
rule. `ReflectionClasses` uses the following rule:

1. a creatable class is loadable;
2. a class tagged `Service` is loadable, even though `Instance.new` refuses
   services;
3. a class tagged `NotBrowsable` is treated as abstract and is not loadable;
4. a class with a creatable or service subclass is treated as a structural
   base and is not loadable;
5. every other known class is loadable.

**Why the rule is approximate.** The reflection database's class tags do not
distinguish abstract classes from concrete engine-created classes:
`ClassTag` has `NotCreatable`, `Service`, `NotReplicated`, `NotBrowsable`,
`Deprecated`, `PlayerReplicated`, `Settings` and `UserSettings`, but no
`Abstract` tag. `NotCreatable` covers both abstract interfaces and concrete
classes such as `Terrain` and `PlayerGui`. The database therefore cannot
answer the question exactly.

Against the pinned database the rule accepts the concrete engine-created
classes `Terrain`, `PlayerGui` and `Player` (the dump does not tag `Player`
`NotCreatable`, so it is also creatable) and all services. It rejects
`BasePart`, `Instance` and `PVInstance` through `NotBrowsable`, `WorldRoot`
and `ServiceProvider` through their service subclasses, `BaseScript` through
its creatable `Script` descendants, and `DataModel` explicitly. Its residual
risk is documented as an open question: a browsable abstract base with no
creatable or service subclass can be accepted, and a concrete
`NotBrowsable` engine class can be refused.

A load-created service is not parent-locked. The loader owns the instance
until it parents it, and the service becomes an ordinary child of the tree at
that point rather than a `GetService` singleton. Replication uses this to
materialise player containers such as `PlayerGui` and, on the client, replica
services and `NotCreatable` classes.

Verification: `crates/rbx-dom/tests/load_creation.rs`.


