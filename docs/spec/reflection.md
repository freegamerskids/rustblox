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

### 2.1 Owner decision and provenance

The owner has decided that the reflection database is **generated from a pinned
`Full-API-Dump.json`** published by the `MaximumADHD/Roblox-Client-Tracker` mirror, and
committed in this project's own format. `AGENTS.md` records this as a narrow exception to
the clean-room policy. The raw dump stays uncommitted; the committed database holds
functional facts only (names, types, tags, security, serialization flags, enum values and
defaults) and never description text.

The pinned source is:

| Field | Value |
|---|---|
| Repository | `MaximumADHD/Roblox-Client-Tracker` `[S5]` |
| File | `Full-API-Dump.json` |
| Tracker commit | `4b5c98b994505976bace94f57b458306d223e7f2` (2026-12-08) |
| Client version | `0.750.0.7502041` (the tracker commit message) |
| Dump schema | `Version: 1` |
| SHA-256 | `4ba1d54b7202feecee68ccdaefea31ee2bb3bc7a24b02f94b7e6e6b937a6f2d1` |
| File size | 8,879,055 bytes |

The generator embeds the commit, version and digest; it refuses any other bytes. Section 4
defines the generator, format and regeneration procedure.

### 2.2 Source identifiers

- **[S1] Roblox Creator Documentation, engine API reference.**
  <https://create.roblox.com/docs/reference/engine>.
  Used to cross-check semantics and to write the test vectors, not as generator input. The
  pages used for concrete examples are `Part`, `Object`, `Instance`, `BasePart`,
  `DataModel`, `Workspace`, `ServiceProvider`, `RunService`, `RemoteFunction`, `HttpService`,
  `Model`, `PVInstance`, `Studio`, `RenderSettings`, the `Instance`, `Enum` and `EnumItem`
  data types, and the `Material`, `PartType` and `FormFactor` enums.
- **[S2] `Roblox/creator-docs`, the source of the Creator Documentation.**
  <https://github.com/Roblox/creator-docs>. Prose is CC BY 4.0 and code samples are MIT;
  the API reference YAML is supplied read-only for reuse in other projects. Snapshot
  consulted: `8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa` (2026-12-10). Used as a semantic
  cross-check for tags, security labels and scriptability; not generator input.
- **[S3] `Roblox/rbx-test-files`, small official model and place fixtures.**
  <https://github.com/Roblox/rbx-test-files>. Licence: MIT, Copyright (c) 2020 Roblox
  Corporation, see <https://github.com/Roblox/rbx-test-files/blob/master/LICENSE.txt>.
  Snapshot consulted: `91182f4016e67a8d162fc41176a9ae3275463fd1`. Used as a cross-check for
  serialized names and default values in Section 5; not generator input.
- **[S4] Roblox Creator Documentation, Studio command-line interface, "API dump".**
  <https://create.roblox.com/docs/studio/command-line-interface#api-dump>. Documents the
  `--api`, `--fullApi` and `--apiV2` export flags. It does not state a licence for the
  emitted dump file.
- **[S5] `MaximumADHD/Roblox-Client-Tracker`, a public API-dump mirror.**
  <https://github.com/MaximumADHD/Roblox-Client-Tracker>. The README explains that the
  dumps are extracted from Roblox Studio, that the full dump adds hidden engine internals
  and partial defaults, and that a second schema version exists. The repository displayed
  no licence at the snapshot consulted. The pinned revision used for generation is listed
  in 2.1.
- **[S6] "Technical issues with JSON API Dump v2", Roblox Developer Forum.**
  <https://devforum.roblox.com/t/technical-issues-with-json-api-dump-v2/4759892>.
  A public report of differences between the two dump schemas. It is why the pin uses
  schema version 1, whose shape the generator's parser is written against.
- **[S7] `rojo-rbx/rbx-dom`, MIT-licensed external tooling.**
  <https://github.com/rojo-rbx/rbx-dom>. Consulted only as a conceptual cross-check for
  alias and migration concepts; its bundled database and patch files are not read by the
  generator. Snapshot consulted: `3cc6d4bbd5adf27eb9d508741878248873bff2c7`.
- **[S8] `RobloxAPI/spec`, a community format specification.**
  <https://github.com/RobloxAPI/spec>. Licence: CC BY-SA 4.0. Used only as an alternative
  cross-check for file-format facts, not as a data source.
- **[S9] Licence texts.**
  <https://creativecommons.org/licenses/by/4.0/> (CC BY 4.0),
  <https://creativecommons.org/licenses/by-sa/4.0/> (CC BY-SA 4.0),
  <https://opensource.org/license/mit> (MIT).

### 2.3 What is and is not used

- Used from the tracker: only `Full-API-Dump.json` at the pinned commit. No shaders,
  scripts, Lua or plugin packages, textures, avatar data, translations or other tracker
  directories are read.
- Not used: `RobloxPlayer`, decompilers or disassemblers, `ReflectionMetadata.xml`, and
  `rbx-dom`'s generated database. No description or prose field from any source is stored
  in our database.
- The public reference `[S1][S2]` and the official fixtures `[S3]` supply semantics, test
  expectations and individually cited curated defaults (Section 4.5). They are not
  bulk-copied into the database: a fact enters only through a reviewed entry that names
  its page or fixture, and anything else remains a documented gap rather than a silent
  addition.

## 3. Behaviour

### 3.1 Model overview

The database consists of classes and enums. A class owns four kinds of members: properties,
events, functions and callbacks. Members are declared on one class and inherited by its
descendants; enums are a separate namespace.

```
ReflectionDatabase
├── provenance     : Provenance
├── classes        : Vec<ClassDescriptor>, sorted by name
└── enums          : Vec<EnumDescriptor>, sorted by name
```

`Provenance` records where the generated data came from, not the time at which the binary
was built. It contains:

- `format_version` (`u16`), the on-disk shape of the committed database;
- `tracker_commit`, the pinned `Roblox-Client-Tracker` commit;
- `client_version`, the Roblox client version that commit corresponds to.

The generated database has exactly one structural provenance: every class, member and
enumeration comes from the same pinned dump, and the transformation rules are project
rules documented in Section 4. Defaults are the exception: every explicit default override
also carries a `DefaultSource`, either `Dump`, `CreatorDocs { page, revision }` or
`Fixture { path, revision }`, so a curated value can name its public source (Section 4.5).
The earlier draft's per-entry `Docs`/`Fixture`/`Community`/`Project` markers for arbitrary
members are not part of the committed database; a fact the dump does not publish is absent
rather than borrowed from another source unless the curated defaults file adds it with a
citation.

All name sequences iterate in ascending byte-wise order of their keys. The engine needs one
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

Property defaults are stored per class, not only on the declaring property. Every stored
override also records a `DefaultSource`: the pinned dump, a Creator Documentation property
page, or an official fixture, together with the pinned revision. The file layout and the
precedence rules are described in Sections 4.3 and 4.5. `default_kind(class, property)`
reports how the result is resolved: `Dump`, `Curated`, `ZeroFallback` or `Name`. The
resolution order for `default(class, property)` is:

1. Walk from `class` up the superclass chain. The first class whose `defaults` list contains
   the property supplies the value.
2. If no class supplies a value and the property is `Instance.Name`, the default is the
   class name. This is the behaviour shown by the official default `Part` and `Folder`
   fixtures, and it is why service names that differ from their class name (for example
   `RunService` -> `Run Service`) are stored as an explicit override.
3. Otherwise use the type's zero value: `false`, numeric zero, empty string, zero-valued
   data type, or nil for class references and optionals.
4. If the type has no defined zero (notably an enum) and no class supplied a value, the
   lookup returns `None`. A missing enum default is never repaired by picking the first
   item, because that would be an invented semantic.

Validation also checks that the default's type matches the canonical property type. A
default for a property that no class declares is a build error.

Defaults are engine defaults, not Studio document templates. The official
`default-inserted-modulescript` fixture contains a starter module body, while a module
script created directly by the engine is expected to have an empty source; therefore a
fixture is evidence for *some* default surface but is not automatically the engine
constructor default. Curated entries use constructor defaults where the two can be told
apart; the remaining policy question is D4 in Section 4.9.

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

- `format_version` is a small integer for the shape of the committed database. It changes
  when a wire field or enum variant is added, removed or reinterpreted. It is not the
  Roblox release number.
- The database pins the tracker commit and the client version. Pinning a commit makes a
  rebuild reproducible and makes source drift visible. The database must not embed a build
  timestamp, because that would make otherwise identical builds differ.
- Structural entries have no per-entry provenance marker: the whole database shares one
  dumped source and one set of conversion rules (Section 4). Explicit default overrides
  additionally carry a per-default source, because the curated layer in Section 4.5 draws
  from creator-docs pages and official fixtures. Gaps, such as unpublished defaults or
  ambiguous aliases, are documented rather than filled without a citation.
- The tracker repository states no licence. The owner-approved `AGENTS.md` exception covers
  the generated functional database. The raw dump may not be committed or redistributed,
  and it must not be described as MIT or CC-licensed. A distribution NOTICE naming the
  tracker repository, the pinned commit and the client version is required; its placement
  is an integration-owner decision (Sections 4.7 and 4.9).
- Updating the pin is a deliberate action: change the generator constants, regenerate, run
  validation and the test vectors, review any changed class/member/enum, and update this
  spec. There is no automatic network refresh.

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
(D5 in Section 4.9).

## 4. Obtaining the class and enum database

### 4.1 Owner decision

The project owner approved generating the reflection database from a pinned
`Full-API-Dump.json` instead of hand-curating an API subset. The decision has four parts:

1. The source is a pinned commit of the public `Roblox-Client-Tracker` mirror, using only
   its `Full-API-Dump.json`.
2. The generated database is committed in this project's own compact format; the raw dump
   is downloaded into the ignored `target/reflection-dump/` directory and is never
   committed.
3. The database stores functional facts only: classes, superclasses, tags, properties,
   events, functions, callbacks and their signatures, security, serialization flags,
   defaults and enum values. It stores no description text.
4. The database records the tracker commit and the client version it was generated from.

`AGENTS.md` records this as the project's narrow exception to the clean-room policy. No
other tracker directory is read, and neither the proprietary executable nor binary-analysis
tools are involved.

### 4.2 The pinned dump

The pinned revision is listed in Section 2.1. The generator checks the complete file's
SHA-256, so a dump from a different commit or a locally edited copy is rejected before any
data is converted. The dump is a single JSON object with `Version`, `Classes` and `Enums`;
this pin uses schema `Version: 1` because the v2 schema has documented shape problems
`[S6]`.

The pinned dump contains 975 classes, 670 enumerations, 4,391 property declarations,
3,753 functions, 1,148 events and 21 callbacks. The tracker commit message is the client
version (`0.750.0.7502041`); the dump file itself does not contain a client version, which
is why the generator takes the version as a separate recorded constant.

### 4.3 Generator

`crates/rbx-reflection-gen` is a developer binary, not a build script. Its steps are:

1. Read the input dump (default `target/reflection-dump/Full-API-Dump.json`, override with
   `--input`).
2. Verify its SHA-256 against the pin.
3. Parse the v1 schema and convert each entry into the project's descriptor types.
4. Read the committed curated defaults
   (`crates/rbx-reflection/data/default_overrides.json`, override with `--defaults`),
   reject the `Dump` source, empty source references, duplicate class/property entries and
   entries that do not resolve to an existing property, then replace or add those
   overrides. A curated entry wins over a dump default for the same class and property.
5. Build a `ReflectionDatabase` with `from_parts`, which sorts every collection, validates
   the hierarchy and rejects duplicate names, missing superclasses, cycles, duplicate
   serialized forms, unresolved defaults, defaults whose value type does not match the
   property and duplicate enum values.
6. Encode the database with Postcard and write
   `crates/rbx-reflection/data/reflection.bin` (override with `--output`).

The conversion is deliberately strict: an unknown class tag, property tag, member tag,
security label or member type fails generation rather than being dropped. Three
exceptions are intentional:

- Tag lists in the dump mix strings with descriptive objects. The descriptive objects are
  ignored because they carry tooling hints (preferred descriptor names, thread safety), not
  functional facts this crate models.
- A property type category or name the generator does not map is preserved as
  `PropertyValueType::Unsupported`, not guessed or discarded.
- A default value of `__api_dump_class_not_creatable__`, `__api_dump_skipped_class__`,
  `__api_dump_no_string_value__` or another `__api_dump_*` sentinel means "no published
  default" and is not a value.

Property type mapping:

| Dump spelling | Database value type |
|---|---|
| `Primitive`: `bool`, `int`, `int64`, `float`, `double`, `string` | `VariantType::{Bool, Int32, Int64, Float32, Float64, String}` |
| `DataType`: `AssetContentMap`, `Axes`, `BinaryString`, `BrickColor`, `CFrame`, `Color3`, `Color3uint8`, `ColorSequence`, `Content`, `ContentId`, `Faces`, `Font`, `NetAssetRef`, `NumberRange`, `NumberSequence`, `OptionalCoordinateFrame`, `PhysicalProperties`, `ProtectedString`, `Ray`, `Rect`, `Region3int16`, `SecurityCapabilities`, `SharedString`, `UDim`, `UDim2`, `UniqueId`, `Vector2`, `Vector3`, `Vector3int16`, `InstanceRef` | the same-named `VariantType`, with `InstanceRef` becoming `Ref` |
| `Enum` | `VariantType::Enum`, with the enum name kept separately |
| `Class` | `VariantType::Ref`, with the class name kept separately |
| any other category or name | `PropertyValueType::Unsupported { category, name }` |

Security labels are normalised: `PluginSecurity` becomes `Plugin`,
`LocalUserSecurity` becomes `LocalUser`, `RobloxScriptSecurity` becomes `RobloxScript`,
`RobloxSecurity`/`RobloxEngineSecurity` becomes `RobloxEngine`, and
`NotAccessibleSecurity` becomes `NotAccessible`. Everything else, including a new label,
fails generation.

Signatures keep the source category and name for each parameter and return value. A
parameter is optional when the dump gives it a `Default`. A return type object is one
return value; an array is several. The primitive `null` return type means no return values.

### 4.4 Committed format and runtime loading

The committed database is a Postcard encoding of our own schema: provenance, a sorted
class list, and a sorted enum list. Postcard is compact and fast to decode; it is not the
API dump's JSON and is not readable as the dump. Collections are sorted at construction, so
encoding is independent of input order:

- classes and enums by name;
- declared properties, events, functions and callbacks by name;
- serialized forms by name;
- defaults by property name;
- enum items by numeric value, then name.

The crate embeds the file with `include_bytes!` and decodes it once per process behind a
`LazyLock`. There is no runtime file access, no environment-dependent path and no network
access. The current file is 658,257 bytes (about 643 KiB) for the whole pinned API surface,
including the curated default sources.

`format_version` is `3`. Adding, removing or reinterpreting a wire field or enum variant
means bumping it, regenerating the database and updating this spec.

### 4.5 Defaults coverage

The database stores 2,784 explicit default overrides. Of these, 2,670 remain from the
dump's own `Default` fields and 114 come from the curated file
`crates/rbx-reflection/data/default_overrides.json`; 10 curated entries replace a dump
entry for the same class and property so the source is more specific. The dump publishes a
default only on the class that declares a property, and only for classes Studio could
instantiate: declarations on abstract or otherwise non-creatable classes carry a sentinel
instead. Six dump-published spellings are still not parsed: five `ColorSequence` values use
a packed string and one `TweenInfo` value uses a textual descriptor. The five colour
sequences are supplied by curated entries instead; `TweenInfo` remains unsupported.

The curated file is our own schema: one entry per class and canonical property, a typed
value, and a source object. Each entry cites either a Creator Documentation property page
(CC BY 4.0) pinned at `8e4567e7c7d1905eb160a7b44ccfbe2fc87526fa`, or an official
`Roblox/rbx-test-files` fixture (MIT) pinned at
`91182f4016e67a8d162fc41176a9ae3275463fd1`. Only facts are stored; no prose, description
or documentation table is copied. The generator rejects a `Dump` source, an empty
reference, a duplicate class/property entry and a target that does not resolve;
`from_parts` rejects a value whose type does not match the property and an enum item whose
numeric value or enumeration is wrong.

Coverage now includes:

- **Physics and BasePart/Part.** `CanCollide`, `CanQuery` and `CanTouch` true,
  `CollisionGroup = "Default"`, `Material = Plastic`, `Size = (4, 1, 2)`, grey `Color`,
  `CastShadow`, `FormFactorPart.FormFactor`, and `Enabled` true on `JointInstance`,
  `Constraint` and `WeldConstraint`.
- **Workspace physics.** `Gravity = 196.2`, `FallenPartsDestroyHeight = -500`,
  `FallHeightEnabled = true`, `AirDensity = 0.001225`, `AirTurbulenceIntensity = 0`,
  `GlobalWind = (0, 0, 0)`, and `FluidForces = Default`. The documented streaming radii
  (`StreamingMinRadius = 64`, `StreamingTargetRadius = 1024`) are also recorded.
- **GUI.** `LayerCollector.Enabled`/`ResetOnSpawn` true and `ZIndexBehavior = Sibling`;
  `SurfaceGuiBase.Active` true; `GuiObject.Size = (0, 0, 0, 0)`, `Interactable` true,
  `InputSink = None`; `GuiButton.InputSink = Activate`, `AutoButtonColor` true and
  `Style = Custom`; plus the earlier visual/layout fields (`Visible`, `ZIndex`,
  `BorderSizePixel`, background and border colours, `Position`, `SizeConstraint`,
  `AutoLocalize`).
- **Enum defaults omitted by the dump.** The dump publishes a default only on a
  declaration of a creatable class; enum declarations on abstract and service classes
  carry an `__api_dump_*` sentinel instead. The generator therefore does not drop a value
  that is present: where the public source still states the value, the curated layer
  records it. This pass covers 27 declarations: the four
  `GuiBase2d.SelectionBehaviorUp`/`Down`/`Left`/`Right` directions are
  `SelectionBehavior.Escape`; `GuiObject.AutomaticSize = None`; the six
  `BasePart.*Surface` fields are `SurfaceType.Smooth`; `SpotLight.Face`,
  `SurfaceLight.Face` and `SurfaceGuiBase.Face` are `NormalId.Front`;
  `BaseScript.RunContext = Legacy`; `Player.CameraMode = Classic` and
  `Player.DevCameraOcclusionMode = Zoom`; `StarterGui.ScreenOrientation = Sensor`;
  `DraggerService.DraggerCoordinateSpace = Object` and
  `DraggerService.DraggerMovementMode = Geometric`;
  `RenderSettings.FrameRateManager = Automatic`,
  `RenderSettings.GraphicsMode = Automatic` (value 1),
  `RenderSettings.MeshPartDetailLevel = DistanceBased` and
  `RenderSettings.ViewMode = None`; `RunService.RunState = Stopped`;
  `FaceInstance.Face = Front`; and `TriangleMeshPart.FluidFidelity = Automatic`.
  `GuiBase2d.SelectionBehavior*` resolves through inheritance, so
  `GuiObject.SelectionBehaviorUp` and every concrete GUI class receive `Escape` rather
  than `None`. The audit test records 84 further script-visible enum declarations that
  still have no public default and therefore resolve to `None`.
- **Lighting.** `Ambient = black`, `GlobalShadows = true`, `ShadowSoftness = 0.2`,
  `Brightness = 1` and `ClockTime = 14`. These follow the Creator Documentation and the
  rendering spec where the dump and the all-instances fixture disagree.
- **Local lights.** `Light.Enabled` true, `Brightness = 1`, `Color = white`,
  `Shadows = false`; `PointLight.Range = 8`; `SpotLight.Range = 16`,
  `SpotLight.Angle = 90`; `SurfaceLight.Range = 16`, `SurfaceLight.Angle = 90`.
- **Post effects and sound.** `PostEffect.Enabled` true, `SoundEffect.Enabled` true and
  `SoundEffect.Priority = 0`, alongside the earlier `Sound.Volume`/`PlaybackSpeed`.
- **Rendering gradients.** `Beam`, `Trail`, `ParticleEmitter`, `ParticleEmitter2D` and
  `UIGradient` `Color` default to a constant white `ColorSequence`.
- **Script and Camera.** `Script.Enabled = true`, `Camera.FieldOfView = 70` and
  `Camera.CameraType = Fixed`.
- **Players and StarterPlayer.** `Players.CharacterAutoLoads = true`,
  `Players.RespawnTime = 5`, `Players.MaxPlayers = 12` (from the fixture's serialized
  `MaxPlayersInternal`), and `Players.UseStrafingAnimations = false`. The same dump already
  publishes the `StarterPlayer` character defaults (`CharacterWalkSpeed = 16`,
  `CharacterJumpPower = 50`, `CharacterJumpHeight = 7.2`, `CharacterMaxSlopeAngle = 89`,
  `CharacterUseJumpPower = true`, etc.) and the `Humanoid` movement/health defaults, so no
  curated entry is needed for them.

Runtime resolution is:

1. the nearest class in the superclass chain with an explicit override;
2. `Instance.Name` defaults to the queried class name;
3. otherwise the type's zero value, when the type defines one;
4. an enum-typed property with no override has no implicit zero and returns `None`.

`ReflectionDatabase::default_kind` classifies the result as `Dump`, `Curated`,
`ZeroFallback` or `Name`; `default_override` and `default_source` expose the winning
override and its public source. `ZeroFallback` is the signal that materialised data may
still contradict the engine: a property can legitimately use a type zero, but nil content,
empty references, zero velocities, font faces and several constraint/streaming values are
still placeholders until a source is recorded.

The audit test in `crates/rbx-reflection/tests/defaults_audit.rs` covers the rendering,
GUI, lighting, light, sound, physics, Humanoid, Camera, Players and StarterPlayer areas. It
counts properties declared on a class in those areas, excluding read-only, hidden,
not-scriptable, write-only and deprecated declarations, and records **115** remaining zero
fallbacks. The list is printed when the recorded number changes; it is a coverage metric,
not a claim that all 115 are wrong (many are legitimately nil, empty or zero).

The player-side materialization patches for `Workspace` physics and `Players` were deleted
once these curated values landed: the DOM materialises the defaults directly, and the
physics world reads the already-materialised `Workspace` values.

Decisions and derivations:

- **`GuiObject.Size = (0, 0, 0, 0)`.** The Creator Documentation page for `Size` does not
  print a default. The all-instances fixture serializes every concrete GUI class at
  `0, 0, 0, 0`; Studio's inserter sets a convenient 100×100 on insertion, which the fixture
  does not record. The pinned CoreScripts depend on the zero default: Foundation's
  `auto-xy` components rely on `Size` being a zero minimum, and the modern topbar builds
  auto-sized full-width rows without a size tag. The entry cites that fixture.
- **Lighting values follow the public reference, not the dump/fixture.** `Ambient` defaults
  to black and `ShadowSoftness` to `0.2` in the Creator Documentation, and `GlobalShadows`
  is true in the public lighting guide; the dump and the all-instances fixture record the
  older `0.5`/`0.5`/`false` values. The curated values match the documented engine and the
  rendering spec.

Two values need their derivation stated even though they are facts:

- **`Workspace.AirDensity = 0.001225`.** The Workspace page says the default is realistic
  sea-level density; the exact RMU/stud³ value is the one recorded in the project's physics
  units reference. The JSON number is finite in single precision.
- **`Players.MaxPlayers = 12`.** The visible property is read-only and the Creator
  Documentation does not print its default. Both official fixtures serialize
  `Players.MaxPlayersInternal = 12`, the backing value the engine presents through
  `MaxPlayers`; the entry cites that fixture.
- **GUI interaction defaults.** `GuiObject.Interactable = true`,
  `GuiButton.AutoButtonColor = true`, `GuiObject.InputSink = None`,
  `GuiButton.InputSink = Activate`, `LayerCollector.Enabled`/`ResetOnSpawn = true` and
  `ZIndexBehavior = Sibling` come from the Creator Documentation or the all-instances
  fixture. `InputSink` is explicitly documented as `None` on a `GuiObject` and `Activate`
  on a `GuiButton`; the remaining values are the documented interaction defaults.

P-12 through P-15 use the curated values. P-18 (`RunService` name) remains open because no
curated service-name override is recorded.

### 4.6 Serialized-name aliases

The dump represents legacy serialized names as separate properties tagged `Hidden` and
`NotScriptable`, with serialization flags. The generator pairs those declarations with a
canonical property on the same class using these rules:

1. the candidate is not itself `Hidden` + `NotScriptable`;
2. the value types match, or the alias stores `Color3uint8` and the candidate is a `Color`
   property of type `Color3`;
3. the names match ignoring ASCII case, or after stripping the historical decorations
   `_xml`, `_XML`, `xmlRead_` (with an optional trailing `_<number>`) or a trailing `Raw`;
4. when several candidates remain, prefer a non-deprecated one; if the tie persists the
   alias is left unpaired instead of guessing.

This produces 16 aliases, including `BasePart.size` -> `Size`, `Part.shape` -> `Shape`,
`BasePart.Color3uint8` -> `Color`, `Humanoid.Health_XML` -> `Health`,
`Sound.xmlRead_MaxDistance_3` -> `MaxDistance` and `Fire.heat_xml` -> `Heat`. Each form
records its name, target property, stored value type, `CanLoad`/`CanSave` and the
conversion (`Identity` or `Color3uint8ToColor3`). A property lookup by serialized name is
deliberately absent: `size` is not a property. The other 198 hidden, not-scriptable
declarations have no matching canonical property; they remain ordinary (hidden)
properties and are not file aliases.

### 4.7 Provenance, licence and attribution

The committed database carries a single structural provenance record: format version,
tracker commit and client version. It does not carry a build timestamp, so rebuilding the
same inputs produces the same bytes. Every explicit default override additionally records
a `DefaultSource` (`Dump`, `CreatorDocs` or `Fixture`) with the page or fixture path and
revision, so the curated layer in 4.5 is auditable per value.

The tracker repository states no licence. The owner-approved `AGENTS.md` exception covers
generating and committing this functional database; the project must not describe the dump
as MIT, CC BY or public-domain. The raw dump is excluded from Git and from the build. The
source's functional facts are transformed into a different schema, and no description text
is copied. `NOTICE.md` names the tracker revision and, for the curated defaults, the
creator-docs revision (CC BY 4.0) and the `rbx-test-files` revision (MIT). It must not be
omitted from a release; any new curated source must be added to it.

Builds and tests are offline and deterministic. The generator is the only component that
expects the raw dump; it also reads the committed curated defaults file. Neither is
consulted by `scripts/check.sh`.

### 4.8 Regeneration procedure

From the repository root:

```sh
mkdir -p target/reflection-dump
curl -sSL \
  -o target/reflection-dump/Full-API-Dump.json \
  https://raw.githubusercontent.com/MaximumADHD/Roblox-Client-Tracker/4b5c98b994505976bace94f57b458306d223e7f2/Full-API-Dump.json
sha256sum target/reflection-dump/Full-API-Dump.json
# must print 4ba1d54b7202feecee68ccdaefea31ee2bb3bc7a24b02f94b7e6e6b937a6f2d1

cargo run -p rbx-reflection-gen
cargo test -p rbx-reflection
scripts/check.sh
```

`cargo run -p rbx-reflection-gen` reads the committed curated defaults and writes
`crates/rbx-reflection/data/reflection.bin`. Re-running the generator with the same dump
and curated file must leave the binary byte-identical; the deterministic ordering in 4.4
is what makes that true. `target/` is ignored, so the raw dump cannot be committed
accidentally.

The curated defaults file is a reviewed source file: add, remove or correct an entry
there, regenerate, and review the binary diff plus the new attribution in `NOTICE.md`. It
is not generated, and its entries must keep a Creator Docs page or fixture citation.

To move to a newer tracker revision, update `PINNED_COMMIT`, `PINNED_VERSION` and
`PINNED_SHA256` in `crates/rbx-reflection-gen/src/main.rs`, update Section 2.1 of this
spec, regenerate, and review the database diff plus any test-vector changes as an API
change. To move to a newer creator-docs or fixture revision for a curated entry, update
that entry's `revision` field and `NOTICE.md` at the same time. Do not edit the binary
database by hand.

### 4.9 Decisions still needed

- **D1/D2/D3 - resolved.** The owner approved the dump as the source, the generator as the
  authoring workflow, and a committed generated database as the artefact. `NOTICE.md` now
  carries the tracker, creator-docs and fixture attributions.
- **D4 - Defaults policy.** The documented physics, Workspace physics, GUI, lighting,
  local-light, post-effect, sound-effect, gradient, enum and Players lifecycle defaults are
  curated with public citations. The area audit records 115 remaining script-visible zero
  fallbacks; expanding or deliberately accepting that list is ongoing, with the exact scope
  documented in 4.5. The enum audit records 84 remaining script-visible enum declarations
  without a public default; these deliberately return `None` rather than a guessed item.
  One entry is a project decision rather than a verbatim published default: the choice to
  prefer the Creator Documentation's lighting values over the older dump/fixture values.
  A service instance name (`RunService` -> `Run Service`) is still not curated.
- **D5 - Value representation.** Defaults are typed `DefaultValue` values in
  `rbx-reflection` and convert to `rbx_variant::Variant`; property types use
  `rbx_variant::VariantType` where one exists. Keeping the value layer in `rbx-variant`
  rather than a new crate is the current choice.
- **D6 - Security identity policy.** Labels are stored and normalised, but the mapping from
  a script identity (game, plugin, local user, internal) to allowed labels is still a
  project rule for `rbx-script`.
- **D7 - Refresh cadence.** The pin is updated deliberately, never automatically, and a
  refresh is reviewed like an API change.
- **D8 - Partial classes.** Every class from the dump is included even when some property
  types have no `rbx_variant` mapping; those types are exposed as
  `PropertyValueType::Unsupported`. Confirm that a complete generated mirror is preferable
  to omitting classes.
- **Alias gaps.** Ambiguous historical aliases are skipped. If file I/O later needs one,
  add an explicit reviewed alias entry rather than widening the heuristic.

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

The compiled-in database also supplies enum defaults that the dump leaves as sentinels.
These vectors run against the committed database, not the synthetic setup:

| ID | Input | Expected |
|---|---|---|
| P-29 | `default("GuiObject", "SelectionBehaviorUp")` | `Enum(SelectionBehavior.Escape)`, value 0 (inherited from `GuiBase2d`) |
| P-30 | `default("TextButton", "SelectionBehaviorRight")` | `Enum(SelectionBehavior.Escape)`, value 0 |
| P-31 | `default("Player", "DevCameraOcclusionMode")` | `Enum(DevCameraOcclusionMode.Zoom)`, value 0 |
| P-32 | `default("BasePart", "TopSurface")` | `Enum(SurfaceType.Smooth)`, value 0 |
| P-33 | `default("GuiObject", "SelectionBehaviorUp")` with no declaration on `GuiBase2d` | absent (`None`); an enum has no implicit zero |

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
   complete table. The generated database stores no name overrides, so the `Name` fallback
   yields the class name (`"RunService"`). A curated override table is needed if the engine
   is to match the observed names.
4. **Serialized names and aliases.** The API reference does not publish them. The pinned
   dump declares legacy forms as hidden, not-scriptable properties; the generator pairs 16
   of them with canonical properties using the rules in 4.6. The remaining hidden
   declarations and any alias the dump does not express remain unknown and are not guessed.
   Every new alias needed by file I/O should be added as a reviewed entry.
5. **Default values.** The dump publishes defaults only on declarations of creatable
   classes: 2,680 dump defaults are converted, ten are replaced by curated entries for the
   same class/property, and the database ends with 2,670 dump-sourced plus 114 curated
   overrides. Declarations on non-creatable classes carry a sentinel. Six dump spellings
   (`ColorSequence`, `TweenInfo`) are not parsed; the five colour-sequence values are
   supplied by curated entries and `TweenInfo` remains unsupported. The area audit still
   records 115 script-visible zero fallbacks and the enum audit records 84 script-visible
   enum declarations without a public default; expanding coverage is D4.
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
10. **Partial classes.** The generated database includes every class from the dump. A
    property whose type has no value-type mapping is exposed as
    `PropertyValueType::Unsupported`, and a class is never omitted. Whether consumers
    should filter such classes, or whether the engine should eventually omit them, is D8.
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
