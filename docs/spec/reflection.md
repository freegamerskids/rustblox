# Reflection database

Status: draft for implementation. This file is the contract for the `rbx-reflection` crate.

## 1. Scope

This spec defines the class, property, enum, event, function and callback metadata that the
engine presents as its reflection database. It covers:

- the logical fields of the database and of each descriptor;
- how class inheritance, member shadowing, defaults and serialized names are resolved;
- which class tags, property tags and security labels exist and what each one changes;
- the rules that reject an inconsistent database at build time;
- how the metadata is obtained, licensed and attributed, with a recommendation for the
  project.

It does not define:

- how instances store property values (that is `rbx-dom`);
- how place/model files encode values (that is `rbx-formats`);
- how the Luau VM is bound to properties, events and callbacks (that is `rbx-script`);
- replication policy beyond the meaning of the `NotReplicated` tags (that is `rbx-net`);
- rendering, physics, audio or input behaviour.

The database is immutable after construction. It is compiled into the engine: no runtime file
parse, no network access, no environment-dependent loading, and no dependency on the host
filesystem. A process has one database for its lifetime.

## 2. Sources

The source identifiers below are used throughout the document. All sources are public. No
decompiler, disassembler or `RobloxPlayer` analysis was used for this spec, and the
executable was not opened or run. The public API-dump option was reviewed through its
documentation and its schema only; no dump data is included in the model.

- **[S1] Roblox Creator Documentation, engine API reference.**
  <https://create.roblox.com/docs/reference/engine>.
  The pages used for concrete examples are `Part`, `Object`, `Instance`, `BasePart`,
  `DataModel`, `Workspace`, `ServiceProvider`, `RunService`, `RemoteFunction`, `HttpService`,
  `Model`, `PVInstance`, `Studio`, `RenderSettings`, the `Instance`, `Enum` and `EnumItem`
  data types, and the `Material`, `PartType` and `FormFactor` enums. The repository version
  of the same reference is [S2].
- **[S2] `Roblox/creator-docs`, the source of the Creator Documentation.**
  <https://github.com/Roblox/creator-docs>. The repository README states that prose is
  CC BY 4.0 and code samples are MIT; the API reference `.yaml` files are supplied read-only
  and the README says they are provided so that readers can use them in their own projects.
  Licence: CC BY 4.0 (content),
  MIT (code). Snapshot consulted:
  `8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10).
  The generated API reference YAML is under
  <https://github.com/Roblox/creator-docs/tree/main/content/en-us/reference/engine>.
- **[S3] `Roblox/rbx-test-files`, small official model and place fixtures.**
  <https://github.com/Roblox/rbx-test-files>. Licence: MIT, Copyright (c) 2020 Roblox
  Corporation, see
  <https://github.com/Roblox/rbx-test-files/blob/master/LICENSE.txt>. Snapshot consulted:
  `91182f4016e67a8d162fc41176a9ae3275463fd1` (last updated 2023-01-30). Files used as
  evidence include `models/default-inserted-part/xml.rbxmx`,
  `models/default-inserted-folder/xml.rbxmx`,
  `models/default-inserted-modulescript/xml.rbxmx`,
  `places/baseplate-413/xml.rbxlx`, and the `three-*` value fixtures.
- **[S4] Roblox Creator Documentation, Studio command-line interface, "API dump".**
  <https://create.roblox.com/docs/studio/command-line-interface#api-dump>. Documents the
  `--api`, `--fullApi` and `--apiV2` export flags. It does not state a licence for the
  emitted dump file.
- **[S5] `MaximumADHD/Roblox-Client-Tracker`, a public API-dump mirror.**
  <https://github.com/MaximumADHD/Roblox-Client-Tracker>. The README explains that the
  dumps are extracted from Roblox Studio, that the full dump adds hidden engine internals
  and partial defaults, and that a second schema version exists. At the snapshot consulted,
  the repository displayed no licence.
- **[S6] "Technical issues with JSON API Dump v2", Roblox Developer Forum.**
  <https://devforum.roblox.com/t/technical-issues-with-json-api-dump-v2/4759892>.
  A public report of differences between the two dump schemas, including wrong class
  refinement in v2 signatures and inconsistent type objects.
- **[S7] `rojo-rbx/rbx-dom`, MIT-licensed external tooling and its reflection crate.**
  <https://github.com/rojo-rbx/rbx-dom>. Licence: MIT. The reflection types are documented
  at <https://docs.rs/rbx_reflection>; the database-generation rationale and alias examples
  used here are in
  <https://github.com/rojo-rbx/rbx-dom/blob/master/docs/patching-database.md> and
  <https://github.com/rojo-rbx/rbx-dom/blob/master/patches/parts.yml>. The generator that
  produces their bundled database is in
  <https://github.com/rojo-rbx/rbx-dom/blob/master/rbx_reflector/src/cli/generate.rs> and
  <https://github.com/rojo-rbx/rbx-dom/blob/master/rbx_reflector/src/defaults.rs>.
  Snapshot consulted: `3cc6d4bbd5adf27eb9d508741878248873bff2c7` (2026-11-18).
- **[S8] `RobloxAPI/spec`, a community format specification.**
  <https://github.com/RobloxAPI/spec>. Licence: CC BY-SA 4.0. Used only as an alternative
  cross-check for file-format facts, not as a data source.
- **[S9] Licence texts.**
  <https://creativecommons.org/licenses/by/4.0/> (CC BY 4.0),
  <https://creativecommons.org/licenses/by-sa/4.0/> (CC BY-SA 4.0),
  <https://opensource.org/license/mit> (MIT).

Two observations about the sources matter for the rest of the document:

1. The rendered API-reference pages `[S1]` and their Markdown form omit the structured
   `tags` list that the YAML form `[S2]` carries, and the rendered `access` field is not
   always accurate. For example, the rendered block for `Object.ClassName` says
   `"access": "ReadWrite"` while the YAML has the `ReadOnly` tag and the prose says the
   property is read-only. The YAML is the better source for tags and security.
2. Public class and member metadata does not systematically publish default values or the
   names used inside place/model files. Those two facts are obtained from the official
   fixtures `[S3]` where they exist, and otherwise remain open questions (Section 6).

## 3. Behaviour

### 3.1 Model overview

The database consists of classes and enums. A class owns four kinds of members: properties,
events, functions and callbacks. Members are declared on one class and inherited by its
descendants; enums are a separate namespace.

```
ReflectionDatabase
├── schema_version : u16
├── snapshot       : SnapshotInfo
├── classes        : name -> ClassDescriptor
└── enums          : name -> EnumDescriptor
```

`SnapshotInfo` records the provenance of the data, not the time at which the binary was
built. It contains at least:

- a `docs_revision` string (the pinned `[S2]` commit, or the date of an equivalent snapshot);
- a `fixtures_revision` string (the pinned `[S3]` commit);
- a licence/attribution note (for the distribution notice, see Section 4.5);
- an optional list of per-entry exceptions. The normal case is inherited from the
  database-level snapshot; entries based on a different source, or on a project decision,
  carry a `Provenance` value instead.

`Provenance` is a small tag plus an optional short note:

| Value | Meaning |
|---|---|
| `Docs` | Taken from the official API reference metadata `[S1]`, pinned through `[S2]`. |
| `Fixture` | Observed in an official MIT fixture `[S3]`. |
| `Community` | Taken from a public community format write-up, with the specific write-up named. Used only where the first two sources are silent. |
| `Project` | A deliberate engine rule chosen by this project, not a claim about the original engine. The reason must be recorded. |

A `Provenance` is not a runtime behaviour switch. It exists so that an implementer or
reviewer can see why a value is in the database, and so that licence notices can be
generated or checked.

All name maps iterate in ascending byte-wise order of their keys. The engine needs one
deterministic order for tests and for reproducible serialization; ascending names satisfy
that. Signature parameter order, return-value order and enum-item order are defined
separately below.

### 3.2 Names and identity

- A **class name** is a non-empty ASCII identifier: a letter or underscore, followed by
  letters, digits or underscores. It is case-sensitive and unique among classes.
- An **enum name** follows the same grammar and is unique among enums. Classes and enums
  are separate namespaces; a class and an enum may in principle share a spelling.
- An **enum item name** follows the same identifier grammar, is unique within its enum,
  and is case-sensitive.
- A **member name** is a non-empty UTF-8 string without a NUL byte, matched exactly and
  case-sensitively. It is unique among all members of the same class across all four
  member kinds. Most script-visible names are Luau identifiers, but the public reference
  also contains editor-only properties whose names contain spaces, quotes, parentheses or
  a trailing space (the `Pivot Offset` style). Those names are legal in the database. A
  member that is directly accessible from a game script must use identifier syntax,
  because property syntax cannot address anything else; a member that is not scriptable
  may use any non-empty name.
- A **parameter name** is a non-empty UTF-8 string without a NUL byte. Public signatures
  use identifiers, but the model does not require it.
- A **serialized name** is any non-empty UTF-8 string without a NUL byte. It is matched
  exactly and is case-sensitive. Serialized names do not have to be identifiers (the
  `xmlRead_MaxDistance_3` example is one).
- All lookups are exact. There is no case folding, no whitespace trimming, and no fuzzy or
  plural matching. `Part` and `part` are different keys; `BasePart` and `basepart` are
  different keys. Member names with trailing spaces keep the space as part of the key.
- A member is addressed by `(class, name)`; the descriptor records its kind. Member names
  are unique across kinds within a class, so there is no ambiguity about which kind a name
  refers to.

Names in the database are compile-time strings; they are never parsed from user input, so
the identifier validation above is a build-time invariant, not a runtime parser.

### 3.3 Classes

A class descriptor contains:

| Field | Type | Meaning |
|---|---|---|
| `name` | class name | Canonical class name. |
| `superclass` | class name or absent | Immediate superclass; absent only for the root. |
| `tags` | set of class tags | Behavioural flags for this class. Not inherited. |
| `properties` | map name -> property descriptor | Members declared on this class only. |
| `events` | map name -> event descriptor | Members declared on this class only. |
| `functions` | map name -> function descriptor | Members declared on this class only. |
| `callbacks` | map name -> callback descriptor | Members declared on this class only. |
| `defaults` | map property name -> default value | Default overrides that apply to this class and its descendants. |

A descriptor lists only the members **declared** on that class. The effective set of
members is obtained by walking the superclass chain, nearest first. The source API
reference uses the same split between own members and inherited members, which is why
`Part`'s reference page can be small while `Part` still has hundreds of inherited
properties.

Presentation-only class metadata from the reference, such as `memory_category`, is not
part of this model. Neither are member capabilities or thread-safety notes. They do not
change lookup, construction or serialization, and adding them later is an additive change.

All classes form a single inheritance tree rooted at `Object`. `Object` has no superclass;
every other class has one, and the chain must terminate at `Object` without a cycle.
`Object` and `Instance` themselves are not creatable. The public tree also contains
classes that inherit `Object` directly instead of inheriting through `Instance`; those
classes are never creatable through the instance constructor.

#### 3.3.1 Class tags

Class tags are a set. A class that is tagged `Service` is not thereby `NotCreatable`, and
tags are not inherited: `BasePart` is `NotCreatable`, but `Part` is creatable; `Workspace`
is a `Service`, but `Model` is not.

| Tag | Meaning in this engine | Consumers |
|---|---|---|
| `NotCreatable` | Scripts may not construct the class with `Instance.new`. The engine and file readers may still create it internally. | `rbx-script` / `rbx-dom` constructor. |
| `Service` | The class denotes a singleton service of the data model. `GetService` may create or return it; `FindService` only finds it; `Instance.new` must refuse it. At most one instance of the class exists in a data model. | `rbx-dom`, `rbx-script`. |
| `NotReplicated` | Instances of the class do not replicate across the network. This does not necessarily mean they are absent from saved files. | `rbx-net`. |
| `NotBrowsable` | Not listed in explorer/object-browser style tooling. No runtime effect. | Tooling only. |
| `Deprecated` | The class is deprecated for new work but remains usable. No runtime effect by itself. | Documentation/tooling. |
| `PlayerReplicated` | Historical replication marker. Stored, but no behaviour is specified yet (Section 6). | None yet. |
| `Settings` | Historical settings-service marker. Stored, no behaviour specified. | None yet. |
| `UserSettings` | Historical user-settings marker. Stored, no behaviour specified. | None yet. |

An unrecognised tag from a source is a build error. Silently dropping a tag would change
behaviour without a test failing.

Two derived predicates are part of the contract:

- `is_service(class)` is true exactly when the class has the `Service` tag.
- `is_creatable(class)` is true when the class exists, descends from `Instance`, does not
  have `NotCreatable`, and does not have `Service`.

The second predicate matches the documented constructor rule that abstract classes and
services cannot be created with `Instance.new` [S1: Instance data type]. A file reader is
not constrained by `is_creatable`: files can contain services and engine-created classes,
and loading them is not script construction.

Services have their own observable creation rules [S1: ServiceProvider]:

- `GetService(className)` returns the existing service, creating it if it does not exist.
  It returns `nil` when the argument names a valid class that is not a service.
- `FindService(className)` returns the service only if it already exists, otherwise `nil`;
  it raises an error when the argument is not a valid service name.
- A service is a singleton. If an instance of that service class exists under another
  parent, obtaining the service is an error rather than a second instance.
- Service instance names are not necessarily the class name: `RunService`'s documented
  instance name is `Run Service`. The database expresses this as a `Name` default override
  on the class, not as an extra lookup field.

#### 3.3.2 Inheritance and member shadowing

When a class declares a member with a name that also exists on an ancestor, the nearest
declaration wins. This is not hypothetical: the public class data contains subclasses that
redeclare inherited members (functions on `CollectionService`, value events on value-holder
classes, properties on internal debugger classes). The rules are:

1. A shadowing declaration must have the same member kind as the declaration it shadows.
   A property may not shadow a function, and a callback may not shadow an event.
2. The shadowing descriptor replaces the ancestor descriptor completely for that class and
   its descendants. Its value type, signature, security, tags and serialization are the
   ones that apply; nothing is merged from the ancestor's descriptor. In particular, a
   shadowing property must restate any non-default serialized form; the ancestor's alias
   form (for example `size`) is not inherited through the shadow.
3. A shadowing property must keep the same canonical value type as the declaration it
   shadows. Defaults are keyed by property name and are inherited across classes
   independently of the declaration, so allowing a property to change type in a subclass
   would make an inherited default ambiguous. A shadowing function, event or callback may
   change its signature; there are no inherited value defaults for those kinds.
4. Default values are not part of the member declaration. They are resolved per class
   through the `defaults` map (Section 3.4.2), so a class can change an inherited default
   without redeclaring the property.
5. Class tags are never inherited.

`IsA` ignores tags and shadows. `IsA(x, y)` is true when `x` is the same class as `y` or
`y` appears in `x`'s superclass chain. `ClassName` returns the exact own class name, so
`IsA("Part", "BasePart")` is true while `ClassName == "Part"`. This matches the documented
distinction between the two introspection operations [S1: Object].

### 3.4 Properties

A property descriptor contains:

| Field | Type | Meaning |
|---|---|---|
| `name` | member name | Canonical, script-visible property name. |
| `value_type` | value type | Canonical value type used by scripts and defaults. |
| `category` | optional string | Display grouping, for example `Data`, `Appearance` or `Transform`. Presentation metadata; it never affects lookup or serialization. |
| `read_security` | security level | Required level to read. |
| `write_security` | security level | Required level to write. |
| `tags` | set of property tags | Access and serialization flags listed below. |
| `scriptability` | derived access class | The property-level access class for an ordinary game script (Section 3.4.3). |
| `serialization` | serialization descriptor | Saved/loaded forms, including aliases and legacy migrations. |
| `provenance` | provenance | Present only when it differs from the database default. |

A property's canonical name is its script-visible identity. It is the key in the property
map, the name used by `Instance.new`-created instances and property access, the name used
for change signals, and the key for default values. Serialized aliases are not properties
(Section 3.4.4). The effective default is not stored as a field of the property descriptor;
it is resolved per class through the class `defaults` maps (Section 3.4.2).

Property tags:

| Tag | Meaning |
|---|---|
| `ReadOnly` | Scripts cannot assign the property through property syntax, even if the write security level would otherwise permit it. |
| `WriteOnly` | Scripts cannot read the property through property syntax. Present for completeness; current public data may not use it. |
| `NotScriptable` | Neither read nor write through property syntax. The property can still exist in the file and be used by the engine. |
| `NotReplicated` | The property is not replicated through the ordinary property-replication path. It can still be saved in a file. |
| `Deprecated` | Still functional; documentation marks it for replacement. |
| `Hidden` | Intended only for internal use in tooling. No effect on scripts. |
| `NotBrowsable` | Not listed in property browsers. No effect on scripts. |

Unknown tags are build errors.

#### 3.4.1 Value types

A canonical property type is one of:

- a primitive: `Bool`, `Int32`, `Int64`, `Float32`, `Float64`, `String`;
- a string-like engine type: `BinaryString`, `ProtectedString`, `Content`;
- a data type owned by the value-type layer (`Vector3`, `Color3`, `CFrame`, `UDim`,
  `UDim2`, `Rect`, `NumberSequence`, and so on);
- a class reference, meaning an instance of that class or a subclass (`ValueType::Class`);
- an enum reference (`ValueType::Enum`).

Properties may not use signature-only group types such as `Tuple`, `Array`, `Dictionary`,
`Map` or `Variant`, and may not be a bare `Function`. Those types appear only in event,
function and callback signatures.

A signature type may additionally be:

- `Optional(T)` for a value that may be nil;
- `Tuple` for a variable-length positional list;
- `Variant` for any Luau value;
- `Array(T)`, `Dictionary(T)` or `Map(K, V)` for containers;
- `Function` for a script function value.

Source spelling is normalised rather than trusted. The mapping is:

| Source spelling | Canonical |
|---|---|
| `bool`, `boolean` | `Bool` |
| `int` | `Int32` |
| `int64` | `Int64` |
| `float` | `Float32` |
| `double` | `Float64` |
| `string` | `String` |
| `BinaryString` | `BinaryString` |
| `ProtectedString` | `ProtectedString` |
| `Content`, `ContentId` | `Content` |
| `CoordinateFrame` | `CFrame` |
| `Instance` or a known class name | `Class(that class)` |
| a known enum name | `Enum(that enum)` |
| `Array`, `Dictionary`, `Map`, `Tuple`, `Variant`, `Function` | the corresponding group/function type |
| a trailing `?` or an `Optional...` prefix | `Optional(inner)` |

Classification is explicit in the source record (the dump has a category field, and the
reference YAML uses a type string that must be looked up). The database builder must not
guess whether `Foo` is a class, enum or data type by trying names in sequence: if a name is
ambiguous or unresolved, the build fails. This prevents a future class/enum name collision
from silently changing the meaning of existing properties.

A serialized form may name a **storage type**, such as `Color3uint8`, that is not legal as
a canonical property type. Storage types live only inside serialization forms and must be
paired with a conversion. The initial storage types are `Color3uint8` and every canonical
type used with an identity form.

The set of representable data types is owned by the value-type layer (`rbx-math` at the
time of writing). A class that references a data type the engine cannot represent cannot be
fully implemented. Section 6 records the decision needed for how to treat such classes
(omit them, or include a partially supported entry).

#### 3.4.2 Default values

Defaults are part of the reflection model because instance construction and property reads
before the first assignment need them, and because `IsPropertyModified` and
reset-to-default behaviour depend on the notion of a default ([S1: Instance]). They are
described as typed literal values, not as strings.

A default value is one of:

- a bool, a signed/unsigned integer of the declared width, a 32- or 64-bit float;
- a string, binary string or protected string;
- a content value;
- a data-type literal representable by the value-type layer (for example a `Vector3`);
- an enum item, identified by enum name plus item name (the numeric value is derived);
- a class/reference `nil`;
- no value at all for an optional value.

Property defaults are stored per class, not only on the declaring property. The resolution
order for `default(class, property)` is:

1. Walk from `class` up the superclass chain. The first class whose `defaults` map contains
   the property supplies the value.
2. If no class supplies a value and the property is `Instance.Name`, the default is the
   class name. This is the behaviour shown by the official default `Part` and `Folder`
   fixtures, and it is why service names that differ from their class name (for example
   `RunService` -> `Run Service`) are stored as an explicit override.
3. Otherwise use the type's zero value: `false`, numeric zero, empty string, zero-valued
   data type, or nil for class references and optionals.
4. If the type has no defined zero (notably an enum) and no class supplied a value, the
   database is invalid. A missing enum default is never repaired by picking the first item,
   because that would be an invented semantic.

Validation also checks that the default's type matches the canonical property type. A
default for a property that no class declares is a build error.

Defaults are engine defaults, not Studio document templates. The official
`default-inserted-modulescript` fixture contains a starter module body, while a module
script created directly by the engine is expected to have an empty source; therefore a
fixture is evidence for *some* default surface but is not automatically the engine
constructor default. Where the two differ, the engine default is the one the database
stores, and the difference is recorded. Which one is normative for this project is an open
decision (Section 4.5).

#### 3.4.3 Scriptability and security

Security is stored as two labels on a property because reading and writing are separately
gated. The labels are:

| Canonical label | Source spellings seen |
|---|---|
| `None` | `None` |
| `Plugin` | `PluginSecurity` |
| `LocalUser` | `LocalUserSecurity` |
| `RobloxScript` | `RobloxScriptSecurity` |
| `RobloxEngine` | `RobloxSecurity`, `RobloxEngineSecurity` |
| `NotAccessible` | `NotAccessibleSecurity` |
| `WritePlayer` | `WritePlayerSecurity` (historical) |

The public sources use slightly different spellings (`RobloxSecurity` in the dump,
`RobloxEngineSecurity` in newer reference pages). They are normalised in the database;
the original spelling and the source are recorded in provenance. An unknown security
label is a build error.

`Scriptability` is the access class for an ordinary game script, i.e. a script that can
only use `None`-security members. It is derived, not independent data:

1. If the property has `NotScriptable`, the result is `None`.
2. Otherwise `can_read` is true when `read_security` is `None` and the property is not
   `WriteOnly`; `can_write` is true when `write_security` is `None` and the property is
   not `ReadOnly`.
3. The result is `ReadWrite` when both are true, `Read` when only read is true, `Write`
   when only write is true, and `None` when neither is true. These four values are the
   complete engine-facing set.

This reproduces the observable cases in the public reference:

- `BasePart.Anchored` has `None`/`None` and no access tag -> `ReadWrite`.
- `Object.ClassName` has `None`/`None` but the `ReadOnly` tag -> `Read`.
- `HttpService.HttpEnabled` has read `None` and write `LocalUserSecurity` -> `Read` for a
  game script, while a permitted local-user context may also write it.
- `Instance.UniqueId` has read `RobloxScriptSecurity` and write `RobloxEngineSecurity`, so
  an ordinary game script can do neither -> `None`. Its only access tag is
  `NotReplicated`; the security pair alone produces the result.
- `Model.Scale` is `NotScriptable` and only usable through `ScaleTo`/`GetScale` from a
  script -> `None` for property syntax. The public reference explicitly says direct use
  from a script errors [S1: Model].

The database also exposes `can_read(identity)` and `can_write(identity)` so that a
higher-privilege consumer (plugin or command bar) can decide access. The mapping from
identity to security level is a project policy, not something the public reference
specifies as an ordered hierarchy. The recommended policy is a simple inclusion table:

| Identity | Levels it may satisfy |
|---|---|
| Game script | `None` |
| Plugin script | `None`, `Plugin` |
| Local user / command bar | `None`, `Plugin`, `LocalUser` |
| Engine-internal | all levels except `NotAccessible` |

This table is a deliberate engine rule (provenance `Project`) and needs owner confirmation.
The reflection crate stores and checks the labels; enforcement belongs to `rbx-script`.
`NotReplicated` has no effect on this predicate; it is a replication hint. `Deprecated`,
`Hidden` and `NotBrowsable` do not change access either.

There is deliberately no `Custom` scriptability value in the engine-facing model. The
external tooling project `rbx-dom` has such a value for its own Lua bridge, but the original
engine's script surface does not expose `Model.Scale` as an assignable property; it exposes
methods instead. If a future engine feature needs "readable only through a method", it is
modelled as a `NotScriptable` property plus the method, not as a fourth access class. This
keeps property access and member lookup disjoint.

Events, functions and callbacks have a single security level rather than a read/write pair.
The same identity policy applies.

#### 3.4.4 Canonical names and serialized aliases

There are two distinct namespaces for a property:

- **Canonical name**: the script-visible identity. It is unique among the class's members,
  participates in inheritance and shadowing, and is the key for defaults and change signals.
- **Serialized name**: a key that may appear inside place/model files. It is exact and
  case-sensitive. It is not script-visible and is not returned by property enumeration.
  A canonical property may have zero, one or several serialized forms.

They differ for historical reasons. The official `default-inserted-part` fixture [S3]
writes `BasePart.Size` as a vector named `size`, `BasePart.Color` as a packed
`Color3uint8` value named `Color3uint8`, `Part.Shape` as a numeric token named `shape`,
and `FormFactorPart.FormFactor` as a numeric token named `formFactorRaw`. The canonical
names in the reference are `Size`, `Color`, `Shape` and `FormFactor`
[S1]. The fixture therefore demonstrates both a name alias (`size` vs `Size`) and a
different stored representation (`Color3uint8` vs `Color3`). A serialized form therefore
has a name **and** a stored value type, plus a conversion to the canonical type.

The public reference's `serialization.can_load` and `can_save` fields describe the default
canonical form, not the final truth. For `Size` and `Color`, the reference says
`can_save: false`, because the canonical names are not what get written; the observed
aliases above are the save forms. The database records the effective forms and notes in
provenance where they override the reference's default flags. It never treats a
`can_save: false` as "this property is absent from files" when an alias exists.

Serialization descriptor:

```
Serialization
├── Structural                    // represented by tree structure, not a property row
├── Property
│   ├── save : Form?              // at most one form written by the engine
│   └── load : [Form]             // ordered by preference; may be empty
└── None                          // not represented in files at all

Form
├── name        : serialized name
├── value_type  : stored value type
├── conversion  : conversion to the target canonical property type
└── migrate_to  : property name?   // legacy form that loads into another property
```

Rules:

1. A normal property has one form whose serialized name is the canonical name, whose
   stored type equals the canonical type, and whose conversion is `Identity`. Both save
   and load use it.
2. A renamed property has a form with a different name (for example `size`) and a conversion
   of `Identity` because the stored type is still `Vector3`.
3. A differently represented property has a form whose stored type differs from the
   canonical type, plus a conversion (for example `Color3uint8` to `Color3`). The stored
   type is a wire/storage type, not a script-visible value type; it is allowed only in a
   `Form`.
4. `save` is either absent or a single form. If absent, the engine never writes the property
   as a property row. `load` is an ordered list; the first form that is present in a file
   wins if more than one is present. This handles a property that has both an old and a new
   serialized name.
5. A form with `migrate_to` is a **migration** form. Its stored value is converted and
   written to the named canonical property. Migrations are applied only after all ordinary
   forms have been loaded; if the target property already has a value from the file, the
   migration is skipped. Migrations never run on save, so a migration form may appear only
   in `load`, never in `save`. This matches the observable rule used by the external
   tooling for old-to-new property migrations and avoids the order in which file rows
   happen to appear deciding the result [S7: patching-database].
6. `Structural` is reserved for members represented by the instance tree rather than a
   property row. `Instance.Parent` is the canonical example: it is a property for scripts
   and defaults, but a file's parent/child structure encodes it, so it must not appear in
   the save or load indexes. No other member may use `Structural` without an explicit
   decision.
7. All serialized forms in the effective class view must have unique names. A collision is
   a build error, even if the forms would target the same property. This makes file
   decoding independent of property-map iteration order.
8. Alias names are never inserted into the canonical property map. `Part.size` is not a
   property; `Part.Size` is. Property enumeration, defaults, change signals and script
   property access see only canonical names. The serializer resolves canonical -> save form,
   and the deserializer resolves serialized name -> form -> target property.
9. A canonical property that happens to share its spelling with another property's
   serialized name is a build error. The two namespaces must not overlap in a way that
   makes a file row ambiguous.
10. A deprecated script-visible property (for example `Object.className` as a
    Camel Case variant of `Object.ClassName`) is a canonical member with the `Deprecated`
    tag, not a serialized alias. It can have its own serialization rules. Deprecation is a
    documentation fact; an alias is a file-format fact.

Examples of concrete forms:

| Canonical property | Save form | Stored type | Conversion | Evidence |
|---|---|---|---|---|
| `BasePart.Size` | `size` | `Vector3` | identity | `[S1]` canonical; `[S3]` fixture |
| `BasePart.Color` | `Color3uint8` | `Color3uint8` wire type | packed color to `Color3` | `[S1]` canonical; `[S3]` fixture |
| `Part.Shape` | `shape` | `PartType` (enum) | identity (enum token encoding) | `[S1]`; `[S3]` fixture |
| `FormFactorPart.FormFactor` | `formFactorRaw` | `FormFactor` (enum) | identity | `[S3]` fixture; `[S7]` patch table |
| `Sound.MaxDistance` | `xmlRead_MaxDistance_3` | `Float32` | identity | `[S7]` documented alias example |
| `BasePart.BrickColor` (deprecated) | none | — | — | load-time migration to `Color` is documented `[S7]`; deferred until the value relationship is specified (Section 6) |
| `Instance.Parent` | structural | — | — | tree encodes it |
| `Object.ClassName` | none | — | — | not serializable per `[S2]` |

Only conversions actually needed by implemented classes are allowed. The initial set is
`Identity` and packed `Color3uint8` -> `Color3`. The documented `BrickColor` -> `Color3`
migration is deliberately deferred: `BrickColor` is still a script-visible property, and
reflection alone does not say how its value is derived from `Color`; that relationship
belongs to the instance layer and needs a decision (Section 6). A conversion is a
declarative tag, not arbitrary code in the database; the file/instance layer implements the
named operation. Adding a conversion is a code change with tests, not a data-only change.

### 3.5 Enums

An enum descriptor contains:

| Field | Type | Meaning |
|---|---|---|
| `name` | enum name | Canonical name, used as `Enum.<name>` in scripts. |
| `tags` | set of enum tags | `Deprecated`, possibly none. |
| `items` | ordered list | Items in ascending value order. |

An enum item contains:

| Field | Type | Meaning |
|---|---|---|
| `name` | enum item name | Used as `Enum.<enum>.<item>` and by `Enum:FromName`. |
| `value` | `u32` | The serialized and `EnumItem.Value` numeric identity. |
| `tags` | set of item tags | `Deprecated`, `NotBrowsable`, possibly none. |

Rules:

1. Enum values are unsigned 32-bit integers. They are unique within an enum. They are not
   required to be contiguous or to start at zero. The public `Material` enum is a good
   example of sparse values: `Plastic` is 256, `SmoothPlastic` 272, `Neon` 288 [S1].
2. Item names are unique within the enum. Values and names are both lookup keys.
3. The numeric value is the serialized identity. Renaming an item changes its script name
   but not its value; reusing a retired value for a new meaning is a data-model error.
   Deprecate old items rather than renumbering.
4. The database stores items sorted by ascending value. This gives a deterministic
   `GetEnumItems` order. The public documentation does not state the ordering guarantee of
   `GetEnumItems`, so the sorted order is a project convention and is recorded as such.
5. Deprecated items remain resolvable and assignable; `NotBrowsable` items are hidden from
   browsing only. Neither tag removes the item from name/value lookup.
6. Enum defaults are stored on properties, not on enums. A default names an item; the
   builder resolves it and rejects a missing item.
7. Serialized enum values are numeric tokens: the fixture writes `Material` as the number
   256 and `Shape` as the number 1 [S3]. The script surface uses the item name and
   `EnumItem` object; files do not carry the name.
8. `Enum:FromName` and `Enum:FromValue` return `nil` for an unknown name/value
   [S1: Enum]. What a *file reader* does with an unknown numeric enum value is a file-format
   policy decision, because the reflection database cannot manufacture an item that is not
   declared. The default recommendation is to preserve the raw numeric value if the
   instance layer can, or fail the load; silently substituting an item is not acceptable.
9. Enum descriptors do not contain event/function/member data. Enums are values, not
   classes.

### 3.6 Events, functions and callbacks

These three member kinds share a signature shape but have different engine semantics.

A signature contains an ordered parameter list and an ordered return list. Each parameter
has a name, a value type, an optional flag, and an optional documented default literal.
A return has a value type. Parameter order matters; returns are ordered because Lua can
return multiple values.

| Member | Parameters | Returns | Script semantics |
|---|---|---|---|
| Event | Yes | No | Scripts connect/disconnect; the engine fires it. |
| Function | Yes | 0..n | Scripts call it as `object:Method(...)`. The receiver (`self`) is implicit and is not listed. |
| Callback | Yes | 0..n | Scripts assign one function; the engine calls it. The default is nil (unassigned). |

Event descriptor fields: `name`, `parameters`, `security`, `tags`.

Function descriptor fields: `name`, `parameters`, `returns`, `security`, `tags`, and a
derived `yields` value (`Yields`, `NoYield`, `CanYield`, or unspecified).

Callback descriptor fields: `name`, `parameters`, `returns`, `security`, `tags`, and the
same derived `yields` value where the source supplies a yield tag. The engine invokes a
callback, so the yield classification is advisory to the script host rather than a
property of a script-called method.

Rules:

1. Member names are unique across all four kinds within a class, so a class cannot have a
   property and a method with the same name. The public class data follows this rule.
2. Each member kind is inherited and shadowed by the same nearest-declaration rule as
   properties, with the same-kind restriction. A function override may change its
   parameter and return types; the nearest descriptor is the effective one.
3. The receiver of a function is implicit. A descriptor for `Instance:FindFirstChild`
   lists `name` and `recursive`, not `self`.
4. A parameter may be marked optional. It may also have a default literal if the public
   reference documents one; the literal is validated against the parameter type. An
   optional parameter without a literal means "the script layer's default for an omitted
   argument applies"; it is not a database default.
5. `Tuple` represents a variable-length positional argument/return list. `Variant`
   represents any Luau value. `Array`, `Dictionary` and `Map` are containers. A callback
   such as `RemoteFunction.OnServerInvoke(player: Player, arguments: Tuple): Tuple` is
   modelled with `player` plus a `Tuple` parameter and a `Tuple` return [S1: RemoteFunction].
6. A function that returns no values has an empty return list, not a return of `null`.
   A C-style `null` in a source schema is normalised to an empty list.
7. Security is a single level for these members. Access is checked with the same identity
   policy as properties.
8. Tags: `Deprecated`, `NotBrowsable`, and the yield tags `Yields`, `NoYield`, `CanYield`.
   `CustomLuaState` may be preserved as a non-behavioural metadata tag but must not change
   lookup or signatures. Unknown tags are build errors.
9. Events have no return list. A source that supplies one is a build error.
10. Callbacks are not properties and are not serialized as property rows. They are
    per-instance script state with a nil default. Whether any callback assignment state
    replicates is outside this spec. This keeps `RemoteFunction.OnServerInvoke` from being
    mistaken for a serializable property.

The public reference demonstrates the shapes:

- `BasePart.Touched(otherPart: BasePart)` is an event with one class-typed parameter and no
  return [S1: BasePart].
- `Instance:FindFirstChild(name: string, recursive?: boolean): Instance?` is a function
  with an optional parameter and an optional class return [S1: Instance].
- `RemoteFunction.OnServerInvoke(player: Player, arguments: Tuple): Tuple` is a callback
  [S1: RemoteFunction].
- `DataModel:GetService(className: string): Instance` is a function; `FindService` is
  documented to return `nil` when the service does not exist, so its descriptor should
  record an optional return even though the signature line prints `Instance`
  [S1: ServiceProvider].

### 3.7 Lookup and resolution

The reflection API is intentionally small. Implementations may cache indexes, but the
observable results must be:

| Operation | Result |
|---|---|
| `class(name)` | Descriptor or absent. |
| `enum(name)` | Descriptor or absent. |
| `ancestors(class)` | Ordered list: the class, then its superclass, ending at `Object`. |
| `is_a(class, other)` | `true` when `other` is in `ancestors(class)`. |
| `member(class, name)` | Nearest declaration across properties, events, functions and callbacks. |
| `property(class, name)` | The member if it is a property, otherwise absent. |
| `default(class, property)` | Effective default as described in 3.4.2. |
| `save_form(class, property)` | The canonical property's save form, if any. |
| `load_form(class, serialized_name)` | `(target property, stored type, conversion, migrate-to)`, if any. |
| `is_creatable(class)` | The derived predicate in 3.3.1. |
| `is_service(class)` | Whether the class has the `Service` tag. |

Resolution details:

- `member` checks the class's own map first, then walks the superclass chain. Because
  shadowing must use the same kind, the effective member's kind is unambiguous.
- The serialization index is built from the **effective** property set of the class, not
  only its own declarations. It includes save forms and every load form. If a subclass
  shadows a property, its descriptor's forms replace the ancestor's for that class.
- If a class has no class descriptor, every lookup returns absent. There is no synthetic
  fallback class and no partial descriptor.
- Serialization is class-sensitive: the same serialized name can mean different things on
  different classes. Lookups are always `(class, serialized name)`, never global.
- The index is directional. A load form is not automatically a valid save name, and a save
  form is not automatically a valid load name. Most forms are both, but the model does not
  assume symmetry.
- Missing classes/properties in scripts are errors at the boundary (`Instance.new`,
  property access, method call), not panics inside the reflection crate. The reflection
  crate returns `Option`/`Result`; the consumer chooses the user-facing error.
- The database never interprets objects, values, parents or replication state. It only
  answers metadata questions.

### 3.8 Build-time validation

A database is valid only if all of the following hold. Checks run in tests over the real
data and over the synthetic test databases; a failure is a build/test failure, not a
runtime panic.

1. `Object` exists, has no superclass, and is the only root. Every other class has a
   superclass that exists in the database; following superclass links terminates at
   `Object` without a cycle.
2. Class names are unique; enum names are unique; member names are unique across the four
   kinds within a class; enum item names are unique within an enum. A member accessible
   from a game script must have identifier syntax; a non-scriptable member may use any
   non-empty name, including spaces and a trailing space.
3. Every shadowing member has the same kind as the inherited member, and a shadowing
   property has the same canonical value type as the inherited property.
4. Every class reference exists in the database. Every enum reference exists in the
   database. Every data-type reference is known to the value-type layer.
5. Every property's canonical type is a legal property type (no group-only types).
6. Every serialized form has a non-empty name; all effective serialized names in a class
   (save and load, including legacy forms) are unique; a canonical member name may not
   collide with a serialized form name that targets a different property.
7. Every conversion is a known conversion, and its stored type and target type match the
   conversion's contract.
8. Every default matches its property type. Every enum-typed default names an existing
   item. A default may not be supplied for a property that does not exist on the class or
   an ancestor.
9. Enum values are `u32`, unique within the enum; item names are unique; every item name
   and value are resolvable; the item list is sorted by value.
10. All class tags, property tags, member tags and security labels are known. Unknown
    values are errors, not skipped.
11. `NotCreatable` classes may be created by internal code; only `is_creatable` classes may
    be created by `Instance.new`. A class that is creatable must descend from `Instance`.
    A class outside the `Instance` subtree must be `NotCreatable`.
12. `Service` and `NotCreatable` are independent tags; the builder must not infer one from
    the other. Some public service classes lack `NotCreatable`, and the constructor rule
    still forbids `Instance.new` on services.
13. Structural serialization is used only for `Instance.Parent`-style tree links.
14. A migration target exists and is a property; a migration form's stored type is
    convertible to the target's canonical type.
15. The root `Object` and the class `Instance` exist, and every class that is expected to
    participate in the data model eventually descends from `Object`.

The error categories should be stable enough to test by name, for example
`MissingSuperclass`, `InheritanceCycle`, `DuplicateClass`, `DuplicateEnum`,
`DuplicateMember`, `KindMismatch`, `PropertyTypeMismatch`, `UnknownType`, `UnknownEnum`,
`UnknownClass`, `DuplicateSerializedName`, `InvalidSerializedName`, `InvalidName`,
`UnknownConversion`, `UnknownMigrationTarget`, `DefaultTypeMismatch`,
`UnknownDefaultProperty`, `MissingEnumDefault`, `UnknownTag`, `UnknownSecurity`. Exact
message text is not part of the contract.

### 3.9 Versioning and provenance

- `schema_version` is a small integer for the shape of this model. It changes when a field
  is added, removed or reinterpreted, and the change is called out in the spec/crate
  changelog. It is not the Roblox release number.
- `SnapshotInfo` pins the documentation revision and fixture revision. Pinning a commit
  makes a database rebuild reproducible and makes source drift visible. The engine must not
  embed a build timestamp in the database, because that would make otherwise identical
  builds differ.
- Every entry whose provenance is not `Docs` carries a provenance marker. The fixture-based
  defaults and aliases and every project-chosen rule are therefore visible.
- The distribution must include the attribution required by CC BY 4.0 and the MIT notice
  required by the fixture and community sources that contributed. The exact placement is a
  project-level decision (Section 4.5); it is not optional if the data is shipped.
- Updating the snapshot is a deliberate action: refresh `SnapshotInfo`, re-run validation
  and the test vectors, and review any changed class/member/enum. There is no automatic
  network refresh.

### 3.10 Consumers and boundaries

| Crate | Uses the database for |
|---|---|
| `rbx-dom` | Class names, inheritance, effective properties, defaults, member metadata for instance construction and property storage. |
| `rbx-formats` | Class names, enum values, property canonical names, serialized forms and conversions, structural exceptions. |
| `rbx-script` | Canonical property names, member signatures, security labels, scriptability, enum items, class/service predicates. |
| `rbx-net` | `NotReplicated` class/property tags and class identity. |
| `player` | Wiring only; does not own metadata. |

The reflection crate depends on the value-type layer (`rbx-math`) but not on `rbx-dom`,
`rbx-formats`, `rbx-script` or `rbx-net`. The value-type layer must expose the data types
and literal constructors needed by `DefaultValue`; if the project instead places values in
a new crate below `rbx-reflection`, that is an integration change and must be agreed first
(Section 4.5).

## 4. Obtaining the class and enum database

No single public source contains everything this model needs. The table summarises the
realistic options; the subsections explain licence and provenance risk.

| Option | Explicit licence | Where the data comes from | Strengths | Main risks |
|---|---|---|---|---|
| Official API reference `[S1][S2]` plus official fixtures `[S3]` | CC BY 4.0 for reference content; MIT for fixtures | Roblox-published documentation and official test files | First-party, explicitly reusable, structured enough, no reverse engineering | No serialized names or defaults in the reference; manual effort; CC BY attribution |
| Studio API dump `[S4]`, locally generated | None stated for the dump | Studio's exporter from the proprietary engine | Complete, machine-readable, versioned, includes tags/security/member shapes | Engine-generated data; no licence for the file; full dump includes internal members; schema churn |
| Public dump mirror `[S5]` | None (repository shows no licence) | A datamining mirror of Studio output | Convenient, no Studio install needed, frequently updated | Same as above, plus unlicensed redistribution and mirror reliability |
| `rbx-dom` database `[S7]` | MIT (repository) | Generated from Studio's full dump plus a saved defaults place, then patched | Ready-made model with aliases, migrations and defaults | Data's provenance is engine-generated; tracks all classes, not our subset; large dependency; MIT on code does not independently license the underlying engine data |
| Community format spec `[S8]` | CC BY-SA 4.0 | Community reverse-engineering/write-ups | Fills format gaps | Share-alike obligations; community accuracy; not first-party |

### 4.1 Official documentation and official fixtures (recommended basis)

The Creator Documentation repository `[S2]` publishes the API reference as YAML with a
first-party licence: CC BY 4.0 for prose and MIT for code samples, and the YAML itself is
provided for readers to reuse. The licence claim here is taken from the repository, so the
licensed source of record is the repository form, not a scrape of the rendered site. Each
class YAML gives:

- `name`, `type`, immediate `inherits`, class `tags` and `memory_category`;
- per property: canonical name, type, tags, security, category, serialization flags and
  deprecation message;
- per method/event/callback: name, parameter types and optional markers, return types,
  tags, security and yield tags;
- per enum: name, class-level tags, items with names, values and tags.

That covers the structural half of the database, including the exact field vocabulary used
in Section 3. It does **not** cover:

- serialized property names (`size`, `Color3uint8`, `shape`, `formFactorRaw`);
- effective default values for most properties;
- a guarantee that the rendered `access` field is correct (it omits tags).

The official `rbx-test-files` repository `[S3]` fills the first two gaps where its fixtures
reach. It is first-party and MIT-licensed, and it is explicitly a corpus for implementations
of the model format. The default Part fixture pins, among other things, the default name,
size, colour, material, shape and serialized forms. The value fixtures pin the wire
encodings of numbers, strings, `Color3`, `BrickColor` and references. Using a fixture value
as an engine default still requires care: a fixture records a saved object, and the
`default-inserted-modulescript` case shows that editor templates can differ from constructor
defaults. Note that these are published test files rather than prose documentation; if the
project reads the narrow "public documentation only" rule as excluding test fixtures, then
this part of the recommendation needs an explicit owner exception (D1).

The remaining aliases (for example `Sound.MaxDistance` -> `xmlRead_MaxDistance_3`) come from
public community format documentation `[S7][S8]`. The external project's documentation is
MIT-licensed and shows the pattern; the facts are also visible in public place/model files.
Each such use must be recorded with its source, and only aliases needed by implemented
classes should be admitted.

**Licence risk:** manageable and explicit. Attribution and an indication of changes are
required for CC BY 4.0 content; the MIT notice is required for substantial portions of the
fixtures and for community code/data. The project must ship a NOTICE/attribution block.
**Provenance risk:** low. The sources are first-party publications with reuse intent; no
decompilation or binary analysis is involved.

### 4.2 Official or mirrored API dump

The Studio CLI documents `--api`, `--fullApi` and `--apiV2` exports `[S4]`. The public
mirror `[S5]` archives the resulting JSON and describes how it is produced. The dump is the
most complete machine-readable description of the class/member graph, and it has fields
the reference YAML does not: a property-level `Serialization` object with separate
`CanLoad`/`CanSave`, a `Security` pair, member `Tags`, `ThreadSafety`, and (in the v2
schema) flags such as `isSerialized`, `isScriptable`, `isReplicated`, and enum defaults.

Problems:

- **Licence:** the Studio documentation describes how to create the file but does not state
  a licence for the file or for its redistribution. The mirror repository shows no licence
  at all at the snapshot consulted. Being downloadable is not a licence.
- **Provenance:** the file is produced by the proprietary engine. It is not decompiled code,
  but it is a bulk data table exported from the binary. The clean-room policy explicitly
  treats bulk-copied data tables as off limits, so importing the dump would sit awkwardly
  with the project's stated posture even though the export is an official feature.
- **Completeness traps:** the full dump includes hidden/internal classes and members; the
  ordinary dump excludes internals but still contains members that are not useful to this
  implementation. Default values are sentinel strings in many cases
  (`__api_dump_class_not_creatable__`, `__api_dump_skipped_class__`), not a usable defaults
  source.
- **Schema churn:** the v1 and v2 schemas differ, and the v2 change has documented bugs in
  class refinement and type shape `[S6]`. A consumer must pin a schema and validate it.
- **No aliases:** the dump does not publish serialized property names, so the most
  error-prone part of the model would still need the fixtures/community docs.

The dump is best treated as a **development-time comparison oracle** for the hand-curated
subset, not as a source for committed data. Even that use should be an explicit owner
decision, because it reads engine-generated data and can blur the clean-room boundary.

### 4.3 Community database such as `rbx-dom`

`rbx-dom` is an MIT-licensed project with a well-tested reflection model. It is useful as a
reference for modelling concepts: canonical names, serialized aliases, migrations,
scriptability and defaults. Its hand-written patch files and documentation are a public
community format write-up and can be cited.

Its bundled `rbx_reflection_database` is not a public-documentation artefact. The project's
generator runs Roblox Studio to emit the full API dump and creates a defaults place in
Studio, then applies hand-written patches `[S7]`. The baked database therefore inherits the
engine-generated provenance of 4.2. The repository's MIT licence covers the project's code
and patches; it does not independently establish that the generated data is free of the
engine's terms. It also carries the entire live Roblox API, not the subset this engine
implements, and brings its own value-type definitions and release cadence.

For those reasons, depending on the crate, vendoring its database, or translating it into
our schema is not recommended. Its docs and patches may still be consulted for a specific
alias or migration that cannot be determined from the official fixtures, with a citation
and a provenance marker.

### 4.4 Community format specification

`RobloxAPI/spec` `[S8]` is a CC BY-SA 4.0 community description of the file formats. It can
clarify wire encodings and historical quirks. Share-alike adds obligations to derivative
works, and it is community-maintained rather than first-party. Use it only as a cross-check
for a specific fact, cited as such; do not make it the primary database source.

### 4.5 Recommendation

**Author a small, first-party, curated database in this project's schema, using the
official CC BY 4.0 API reference `[S1][S2]` as the normative source for classes, members,
tags, security, categories and enum values, and the official MIT fixtures `[S3]` as the
normative source for serialized names and observable defaults. Use public community format
write-ups only for a named alias or migration that those two sources do not cover, with a
per-entry citation. Do not vendor or generate from the API dump or from an external
reflection database.**

In the vocabulary of the brief, this is the hand-written-from-public-documentation option:
a hand-curated subset, whether the transcription is manual or assisted by a reviewed
one-off helper (D2). It is not "generate a database from the engine's own dump".

Why this option:

1. **Licence clarity.** Both primary sources have explicit, compatible licences and reuse
   intent. The dump and the mirror do not state a licence; the external database's data is
   engine-generated even though its code is MIT.
2. **Clean-room posture.** The project can point to Roblox's published documentation and
   official test corpus rather than to an export of the proprietary engine or a
   third-party generated database. This is defensible in review.
3. **Scope control.** This engine implements a subset of the API. Curating only the
   supported classes avoids shipping a database of thousands of classes and value types
   that do not exist here, and avoids implying support that is not implemented.
4. **Auditability.** Per-entry provenance, a pinned documentation revision and a pinned
   fixture revision make every non-obvious value reviewable. A generated dump gives a
   complete answer but a much weaker explanation of where each fact came from.
5. **No build fragility.** The database is compiled-in source, not a network fetch or a
   runtime parse. Builds stay deterministic and offline.

The cost is manual work and incompleteness: aliases and defaults must be collected from
fixtures and cited community write-ups, and some classes cannot be completed until their
value types exist. That cost is bounded by the supported subset and is visible as explicit
`Provenance`/open-question entries instead of hidden guesses.

Implementation rules that follow from the recommendation:

- Keep the curated data in the repository as reviewed source. Do not add a build script
  that downloads or regenerates it. Do not add the API dump or `rbx-dom` as a dependency.
- Pin the documentation and fixture revisions in `SnapshotInfo`; record per-entry
  `Fixture`/`Community`/`Project` provenance where it is not `Docs`.
- Include the CC BY 4.0 and MIT attribution notices in the distributed project. The exact
  file is an integration-owner decision because it is outside this spec's file; it must not
  be omitted.
- Do not copy documentation prose or tables. Encode the facts in the schema and write any
  explanation in our own words.
- If a one-off extraction helper is ever used to reduce transcription errors, it must be
  an explicitly reviewed developer tool with an allowlist of classes, no network at build
  or test time, and output that is reviewed like hand-written source. It does not change
  the licence analysis; it only changes the authoring workflow. This needs owner approval
  (D2).

### 4.6 Decisions needed from the project owner

- **D1 - Source and attribution policy.** Approve the official reference `[S2]` (CC BY 4.0)
  and official fixtures `[S3]` (MIT) as the primary sources, and decide where the required
  attribution/NOTICE lives. The fixtures are first-party published test files rather than
  documentation; if the narrow "public documentation only" rule excludes them, approve
  them as an explicit exception or accept that serialized names and most defaults will
  remain unsourced. A root `NOTICE` or a section in the repository README are the obvious
  attribution homes, but adding or changing a root file is an integration change.
- **D2 - Authoring workflow.** Decide whether the first database is transcribed entirely by
  hand, or whether an allowlisted, reviewable extraction tool may transform the official
  YAML into our schema. If a tool is allowed, decide whether its output is committed and
  how the documented revision is pinned. No build-time or test-time network access in
  either case.
- **D3 - API dump and external data.** Confirm the recommendation to keep the API dump
  `[S4][S5]` and the `rbx-dom` database `[S7]` out of the repository and out of CI. If any
  use is permitted, specify whether it is limited to a local, uncommitted drift check, and
  whether community patch knowledge may be consulted for aliases. How narrowly to read the
  clean-room policy here is the owner's call; this is the decision with the largest
  provenance impact.
- **D4 - Defaults policy.** Decide:
  - whether engine defaults follow `Instance.new` or Studio-insert defaults where they
    differ (the ModuleScript starter source is the concrete example);
  - whether a property with no documented or fixture-sourced default may fall back to its
    type zero (the model's current rule) or must always carry an explicit source record;
  - who owns per-class default data, since defaults are not present in the API reference.
    Enum-typed properties always require an explicit default item.
- **D5 - Value and default representation.** Decide where the runtime property-value type
  lives. `rbx-reflection` may depend only on `rbx-math`; if defaults need `Color3`, `CFrame`
  and other types, either `rbx-math` must own a variant-capable value type, or a new
  lower-level crate must be introduced. The latter is an integration change. Related:
  decide whether the reflection crate stores typed defaults or whether a separate defaults
  table is read by `rbx-dom`.
- **D6 - Script identity policy.** Confirm the identity table in 3.4.3 (Game, Plugin,
  LocalUser, Engine) and the mapping of `PluginSecurity`, `LocalUserSecurity`,
  `RobloxScriptSecurity` and `RobloxEngineSecurity`. The public sources give labels but no
  authoritative ordering or identity hierarchy. Enforcement lives in `rbx-script`; the
  reflection crate only stores and evaluates the labels.
- **D7 - Snapshot and update policy.** Decide how often the pinned documentation/fixture
  revisions are refreshed and whether a database change is reviewed like an API change.
  Also decide whether this spec's data snapshot is date-pinned in the crate metadata.
- **D8 - Partial classes and unsupported types.** Decide whether a class whose value types
  are not yet implemented is omitted from the database (recommended, so no silent gaps) or
  included in a marked "reference-only" form for file recognition. If the latter, define
  how scripts and serializers must refuse to use the unsupported members.

## 5. Test vectors

The vectors are split between model-level tests (small synthetic databases, no dependency
on the eventual class set) and sourced examples (facts from the public sources). Float
comparisons use an explicit tolerance; the tolerance is 1/255 for colour components and
1e-6 for ordinary floats. "Absent" means the lookup returns `None`/`Err`, not a panic.

### 5.1 Class model

Setup: a database with `Object` (root), `Instance` (inherits `Object`, tags
`NotCreatable`, `NotBrowsable`), `ServiceProvider` (inherits `Instance`, tags
`NotCreatable`, `NotBrowsable`), `PVInstance` (inherits `Instance`), `BasePart`
(inherits `PVInstance`, tags `NotCreatable`, `NotBrowsable`), `FormFactorPart`
(inherits `BasePart`), `Part` (inherits `FormFactorPart`, no tags), `WorldRoot`
(inherits `Model`), `Model` (inherits `PVInstance`), `Workspace` (inherits `WorldRoot`,
tags `NotCreatable`, `Service`), `DataModel` (inherits `ServiceProvider`, tags
`NotCreatable`), and `RunService` (inherits `Instance`, tags `NotCreatable`, `Service`,
`NotReplicated`). The hierarchy and tags are those shown in the public reference
[S1][S2].

| ID | Input | Expected |
|---|---|---|
| C-1 | `class("Part").superclass` | `FormFactorPart` |
| C-2 | `ancestors("Part")` | `Part, FormFactorPart, BasePart, PVInstance, Instance, Object` |
| C-3 | `is_a("Part", "BasePart")` | `true` |
| C-4 | `is_a("BasePart", "Part")` | `false` |
| C-5 | `is_a("Part", "part")` | `false` (case-sensitive) |
| C-6 | `is_a("Part", "Object")` | `true` |
| C-7 | `is_a("Part", "Workspace")` | `false` |
| C-8 | `is_creatable("Part")` | `true` |
| C-9 | `is_creatable("BasePart")` | `false` (`NotCreatable`) |
| C-10 | `is_creatable("Workspace")` | `false` (`Service`, `NotCreatable`) |
| C-11 | `is_creatable("RunService")` | `false` |
| C-12 | `is_service("Workspace")` | `true` |
| C-13 | `is_service("Part")` | `false` |
| C-14 | `class("Part").tags` contains `NotCreatable` | `false`; tags are not inherited |
| C-15 | `class("BasePart").tags` contains `NotCreatable` | `true` |
| C-16 | `class("NoSuchClass")` | absent |
| C-17 | `is_a("ServiceProvider", "Instance")` | `true` |
| C-18 | `is_a("ServiceProvider", "Object")` | `true` |

These vectors are run against the explicit setup, not against whatever the live API
happens to contain. A test that omits a class must expect an absent lookup rather than
borrowing facts from another fixture.

### 5.2 Properties, defaults and inheritance

Setup: the class model above plus a `Folder` class (inherits `Instance`), and
`BasePart.Size` (`Vector3`, category `Transform`, read/write
security `None`, tag `NotReplicated`, save/load form `size` with stored `Vector3`),
`BasePart.Color` (`Color3`, category `Appearance`, save/load form `Color3uint8` with stored
wire type `Color3uint8`), `BasePart.Anchored` (`Bool`, no tags), `BasePart.Transparency`
(`Float32`, no tags), `Part.Shape` (`Enum(PartType)`, tag `NotReplicated`, form `shape`),
`Instance.Name` (`String`, read/write `None`), `Instance.Parent` (`Class(Instance)`,
`Structural`), `Object.ClassName` (`String`, tags `ReadOnly`, `NotReplicated`, serialization
`None`), `Part` default overrides for `Shape`, `Material` and `Name`, `BasePart` default
overrides for `Size`, `Color`, `Anchored` and `Transparency`, a `RunService` `Name`
override of `Run Service`, and enum `PartType` with `Block = 1`. The default values below
come from the official default Part fixture [S3], the documented `Block` default
[S1: PartType], and the documented `RunService` name [S1: ServiceProvider].

| ID | Input | Expected |
|---|---|---|
| P-1 | `property("Part", "Size").value_type` | `Vector3` |
| P-2 | `property("Part", "Size").category` | `Transform` |
| P-3 | `property("Part", "size")` | absent (canonical-only) |
| P-3a | `load_form("Part", "Size")` | absent; only the declared `size` form is accepted |
| P-3b | property enumeration of `Part` | contains `Size` and `Color`, but not `size` or `Color3uint8` |
| P-4 | `load_form("Part", "size")` | target `BasePart.Size`, stored type `Vector3`, conversion identity |
| P-5 | `save_form("Part", "Size").name` | `size` |
| P-6 | `property("Part", "Size").scriptability` | `ReadWrite` |
| P-7 | `save_form("Part", "Color").name` | `Color3uint8`; stored `Color3uint8`; conversion packed colour |
| P-8 | `load_form("Part", "Color3uint8")` | target `BasePart.Color` |
| P-9 | `property("Part", "Shape").value_type` | `Enum(PartType)` |
| P-10 | `load_form("Part", "shape")` | target `Part.Shape`, stored `Enum(PartType)` |
| P-11 | `default("Part", "Shape")` | enum item `PartType.Block`, value 1 |
| P-12 | `default("Part", "Size")` | `Vector3(4, 1, 2)` within 1e-6 |
| P-13 | `default("Part", "Anchored")` | `false` |
| P-14 | `default("Part", "Color")` | `Color3(163/255, 162/255, 165/255)` within 1/255 |
| P-15 | `default("Part", "Transparency")` | `0.0` within 1e-6 |
| P-16 | `default("Part", "Name")` | `"Part"` |
| P-17 | `default("Folder", "Name")` | `"Folder"` |
| P-18 | `default("RunService", "Name")` | `"Run Service"` |
| P-19 | `property("Part", "Parent").serialization` | `Structural` |
| P-20 | `save_form("Part", "Parent")` and `load_form("Part", "Parent")` | both absent |
| P-21 | `property("Part", "ClassName").serialization` | `None` |
| P-22 | `property("Part", "ClassName").scriptability` | `Read` (the `ReadOnly` tag) |
| P-23 | `save_form("Part", "Size")` with a second form also named `size` on `Part` | build error `DuplicateSerializedName` |
| P-24 | `default("Part", "NoSuchProperty")` in the data | build error `UnknownDefaultProperty` |

Default-override resolution is tested with synthetic classes:

Setup: `Base` declares property `X` of `Float32`; `Sub` inherits `Base` and has a default
override `X = 2.5`; `Sibling` inherits `Base`; `Base` has an override `X = 1.5`; `Leaf`
inherits `Sub`.

| ID | Input | Expected |
|---|---|---|
| P-25 | `default("Base", "X")` | `1.5` |
| P-26 | `default("Sub", "X")` | `2.5` |
| P-27 | `default("Sibling", "X")` | `1.5` |
| P-28 | `default("Leaf", "X")` | `2.5` |

### 5.3 Enums

Setup: `Material` items `Plastic = 256`, `SmoothPlastic = 272`, `Neon = 288`;
`PartType` items `Ball = 0`, `Block = 1`, `Cylinder = 2`, `Wedge = 3`,
`CornerWedge = 4`; `FormFactor` items `Symmetric = 0`, `Brick = 1`, `Plate = 2`,
`Custom = 3` [S1].

| ID | Input | Expected |
|---|---|---|
| E-1 | `enum("Material").item("Plastic").value` | 256 |
| E-2 | `enum("Material").item_by_value(272).name` | `SmoothPlastic` |
| E-3 | `enum("Material").item_by_value(257)` | absent |
| E-4 | `enum("PartType").item("Block").value` | 1 |
| E-5 | `enum("FormFactor").item("Brick").value` | 1 |
| E-6 | `enum("Material").items` | sorted by value: 256, 272, 288, ... |
| E-7 | a database with two `Plastic` items or two 256 values | build error `DuplicateEnumItem` |
| E-8 | a property default `Enum(Material, "NoSuchItem")` | build error `MissingEnumDefault` |
| E-9 | an enum item tagged `Deprecated` | still resolves by name and value |
| E-10 | serialized `Part.Shape` value 1 | `Enum(PartType).Block` |

### 5.4 Events, functions and callbacks

Setup: `Instance` declares `FindFirstChild(name: String, recursive?: Bool) -> Optional(Class(Instance))`.
`BasePart` declares `Touched(otherPart: Class(BasePart))`. `Base` declares the event
`Changed(property: String)`; `Sub` inherits `Base` and redeclares the event
`Changed(value: Int32)`. `RemoteFunction` declares callback
`OnServerInvoke(player: Class(Player), arguments: Tuple) -> Tuple`. `DataModel` declares
`GetService(className: String) -> Class(Instance)` and
`FindService(className: String) -> Optional(Class(Instance))` (the prose says nil on
absence). The signatures follow the public reference [S1].

| ID | Input | Expected |
|---|---|---|
| M-1 | `function("Instance", "FindFirstChild").parameters` | `name: String` required, `recursive: Optional(Bool)` optional |
| M-2 | `function("Instance", "FindFirstChild").returns` | `[Optional(Class(Instance))]` |
| M-3 | `event("Part", "Touched").parameters` | `[otherPart: Class(BasePart)]` |
| M-4 | `event("Part", "Touched").returns` | empty |
| M-5 | `callback("RemoteFunction", "OnServerInvoke").parameters` | `[player: Class(Player), arguments: Tuple]` |
| M-6 | `callback("RemoteFunction", "OnServerInvoke").returns` | `[Tuple]` |
| M-7 | `function("DataModel", "GetService").returns` | `[Class(Instance)]` |
| M-8 | `function("DataModel", "FindService").returns` | `[Optional(Class(Instance))]` |
| M-9 | `event("Sub", "Changed").parameters` | `[value: Int32]` (nearest declaration) |
| M-10 | `event("Base", "Changed").parameters` | `[property: String]` |
| M-11 | a subclass declares a function `Changed` shadowing the base event | build error `KindMismatch` |
| M-12 | a function returning two `Float32` values | descriptor's return list has length 2, in order |
| M-13 | a function with a return type `null` | empty return list |
| M-14 | a parameter type `Class(NoSuchClass)` | build error `UnknownClass` |
| M-15 | a callback with a `Tuple` return | accepted; the callback's return list is `[Tuple]` |

### 5.5 Scriptability and security

Setup: properties with the following labels (the sourced examples are from the public
reference [S1][S2]), plus a synthetic `Widget` class carrying the synthetic `PluginOnly`
and `WriteOnlyThing` properties:

| Property | Read | Write | Tags | Scriptability (game) |
|---|---|---|---|---|
| `BasePart.Anchored` | `None` | `None` | — | `ReadWrite` |
| `Object.ClassName` | `None` | `None` | `ReadOnly`, `NotReplicated` | `Read` |
| `HttpService.HttpEnabled` | `None` | `LocalUser` | — | `Read` |
| `Instance.UniqueId` | `RobloxScript` | `RobloxEngine` | `NotReplicated` | `None` |
| `Model.Scale` | `None` | `None` | `NotScriptable`, `NotReplicated` | `None` |
| synthetic `PluginOnly` | `Plugin` | `Plugin` | — | `None` |
| synthetic `WriteOnlyThing` | `None` | `None` | `WriteOnly` | `Write` |

| ID | Input | Expected |
|---|---|---|
| S-1 | `property("Part", "Anchored").scriptability` | `ReadWrite` |
| S-2 | `property("Part", "ClassName").scriptability` | `Read` |
| S-3 | `can_read("Part", "ClassName", Identity::Game)` | `true` |
| S-4 | `can_write("Part", "ClassName", Identity::Game)` | `false` |
| S-5 | `can_read("HttpService", "HttpEnabled", Identity::Game)` | `true` |
| S-6 | `can_write("HttpService", "HttpEnabled", Identity::Game)` | `false` |
| S-7 | `can_write("HttpService", "HttpEnabled", Identity::LocalUser)` | `true` under the recommended policy |
| S-8 | `property("Instance", "UniqueId").scriptability` | `None` |
| S-9 | `property("Model", "Scale").scriptability` | `None`; direct assignment is refused |
| S-10 | `property("Widget", "PluginOnly").scriptability` | `None` for Game; allowed for Plugin under the recommended policy |
| S-11 | `scriptability` of a `WriteOnly` property with `None`/`None` | `Write` |
| S-12 | a security label not in the normalisation table | build error `UnknownSecurity` |

The identity-policy rows (`LocalUser`, `Plugin`) are project decisions, not claims about the
original engine; a test for them must be marked as policy, not as an observed fact.

### 5.6 Sources and fixture cross-checks

| ID | Input | Expected |
|---|---|---|
| F-1 | `default-inserted-part` fixture: `Name` string | `Part` |
| F-2 | same fixture: `size` vector | `(4, 1, 2)` |
| F-3 | same fixture: `Anchored` bool | `false` |
| F-4 | same fixture: `Color3uint8` integer 4288914085 | `Color3(163/255, 162/255, 165/255)` within 1/255 |
| F-5 | same fixture: `Material` token 256 | `Enum.Material.Plastic` |
| F-6 | same fixture: `shape` token 1 | `Enum.PartType.Block` |
| F-7 | `default-inserted-folder` fixture: `Name` | `Folder` |
| F-8 | `default-inserted-modulescript` fixture: `Name` | `ModuleScript` (the fixture's non-empty `Source` is a Studio template, not necessarily the engine constructor default; this is the D4 open point) |
| F-9 | `places/baseplate-413` fixture: `size` and `Color3uint8` names | the same aliases appear for parts in a saved place, confirming they are not a one-off model-file artefact |

### 5.7 Build validation

These vectors use small synthetic databases and expect construction/validation to fail.
They test the rejection paths rather than the happy-path lookups.

| ID | Input | Expected |
|---|---|---|
| V-1 | `A` inherits `Missing` | `MissingSuperclass` |
| V-2 | `A` inherits `B`, `B` inherits `A` | `InheritanceCycle` |
| V-3 | two class descriptors named `Part` | `DuplicateClass` |
| V-4 | one class with a property and a function both named `Size` | `DuplicateMember` |
| V-5 | a subclass property shadows a base function | `KindMismatch` |
| V-6 | a property type `Enum(NoSuchEnum)` | `UnknownEnum` |
| V-7 | a function parameter type `Class(NoSuchClass)` | `UnknownClass` |
| V-8 | a `Float32` property has the default `true` | `DefaultTypeMismatch` |
| V-9 | an enum-typed property has no default | `MissingEnumDefault` |
| V-10 | a member has the tag `Mystery` | `UnknownTag` |
| V-11 | a property has the security label `MysterySecurity` | `UnknownSecurity` |
| V-12 | a migration form names a property that does not exist | `UnknownMigrationTarget` |
| V-13 | a serialized form name is empty | `InvalidSerializedName` |
| V-14 | two save forms on one effective class use `size` | `DuplicateSerializedName` |
| V-15 | a class name contains a space, or an enum item name starts with a digit | `InvalidName` |
| V-16 | a subclass property shadows a base property with a different value type | `PropertyTypeMismatch` |
| V-17 | a `NotScriptable` property is named `Pivot Offset` | accepted; non-scriptable member names need not be identifiers |
| V-18 | a property with read/write security `None`, no tags, named `Pivot Offset` | `InvalidName`; directly scriptable members must be addressable |

## 6. Open questions and unresolved source gaps

These are explicitly unanswered by the public sources, or require a project decision. They
must not be filled by guessing.

1. **Class tag semantics without documentation.** The public reference displays
   `NotCreatable`, `Service`, `NotBrowsable`, `NotReplicated` and `Deprecated`, and the
   wider public metadata also uses historical tags such as `PlayerReplicated`, `Settings`
   and `UserSettings`, but there is no reference page that formally defines all of them.
   The meanings in 3.3.1 are inferred from usage and the constructor/service pages; the
   historical tags are stored but not implemented. If a behaviour is needed for them, it
   needs a decision.
2. **`NotReplicated` scope.** The tag is stored on both classes and properties. Whether the
   class tag suppresses file serialization, network replication, or both is not stated in
   one authoritative place. The model treats it as a network-replication hint only, which
   matches the name and the way the property tag is used; this should be confirmed against
   the replication spec.
3. **Service names.** The public reference gives `RunService` -> `Run Service` as an example
   of a service whose instance name differs from its class name, but does not publish a
   complete table. The database stores observed overrides; missing ones are open. A
   systematic source is needed if many services are implemented.
4. **Serialized names and aliases.** The API reference does not publish them. Official
   fixtures cover common classes but not the whole API. Every alias for an implemented
   class needs a fixture or a cited community write-up; otherwise it remains unknown.
5. **Default values.** The API reference does not publish property defaults. Fixtures cover
   a few default objects, and some defaults are stated in prose (for example `Part.Shape`
   defaulting to `Block`). The rest are open. The engine must not silently choose an
   arbitrary value to fill the gap.
6. **`Instance.new` vs Studio insertion defaults.** The ModuleScript fixture's non-empty
   source is the concrete case; constructor defaults and editor templates can differ.
   Which one the engine models is D4.
7. **Enum item ordering and unknown values.** The reference does not state the ordering
   guarantee of `GetEnumItems`, and a file can contain an enum value that is not in the
   current enum. Sorted-by-value storage is our deterministic choice; the file-reader
   policy for unknown numeric values is unresolved.
8. **Security label spelling and hierarchy.** The reference and the dump disagree on
   `RobloxSecurity` vs `RobloxEngineSecurity`; the identity order (Game < Plugin <
   LocalUser < internal) is a project policy, not a documented order. D6 covers it.
9. **Overrides with signature changes.** Public data shows overrides of functions, events
   and a few properties, but not enough to know whether arbitrary changes are legal. This
   spec permits same-kind function/event/callback overrides with changed signatures, while
   requiring a shadowing property to keep its value type. If the engine needs stricter
   compatibility, that is a change to this rule.
10. **Partial classes.** If a class references a data type the value-type layer does not
    implement, this spec prefers to omit the class. Whether to expose a partial,
    reference-only class is D8.
11. **One-to-many migrations.** The model supports a single migration target. Historical
    data contains one-to-many migrations (one old property becoming several new ones) in
    external tooling. Those are out of scope until a concrete class needs one; extending
    the model requires a decision and tests.
12. **Callback/return tuple shape.** `Tuple` is modelled as a group type, but the reflection
    database does not describe how many values a particular callback will receive or
    return. The script host owns the actual arity rules; this spec only stores the
    signature shape.
13. **Class/enum name collision policy.** Classes and enums are separate namespaces. If the
    engine ever needs a single type namespace, a collision check would have to be added;
    the public API does not currently require one.
14. **Unsupported conversion.** Only identity and packed-colour conversions are in the
    initial set. Any other alias/migration encountered for an implemented class needs a new
    conversion and tests.
15. **Deprecated script-visible properties computed from another property.** The BrickColor
    to Color relationship is the concrete case. The database can record a load-time
    migration, but the old property remains script-visible and its read/write behaviour is
    not derivable from reflection. The project must decide whether such a property is an
    independent stored value, a derived view, or omitted from the initial class data.
