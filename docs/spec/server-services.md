# Server data services, HTTP, teleport, marketplace and shutdown

Behavioural specification for the script-visible server services that reach
outside a single place session: `DataStoreService`, `MemoryStoreService`,
`MessagingService`, `HttpService`, `TeleportService` and `MarketplaceService`,
plus `DataModel:BindToClose` and the shutdown sequence. It also defines the
file-backed local backends that rustblox substitutes for Roblox's cloud
services and the deterministic test mode used by the conformance tests.

## 1. Scope

This spec covers:

- the script-facing object model and methods of `DataStoreService`,
  `GlobalDataStore`, `DataStore`, `OrderedDataStore`, their page objects,
  `DataStoreGetOptions`, `DataStoreSetOptions`, `DataStoreIncrementOptions`,
  `DataStoreKeyInfo`, `DataStoreKey`, `DataStoreObjectVersionInfo`,
  `DataStoreOptions`;
- value serialization, key/scope/value/metadata limits, versioning,
  cache behaviour, request budgets, per-key throughput and error codes for
  data stores;
- `MemoryStoreService`, `MemoryStoreQueue`, `MemoryStoreSortedMap` and
  `MemoryStoreHashMap`, including visibility timeouts, expiry, ordering,
  update retries, quotas and status codes;
- `MessagingService` topics, message envelopes, delivery, subscription
  lifecycle and rate limits;
- `HttpService:JSONEncode`, `JSONDecode`, `GenerateGUID` and `UrlEncode`, with
  exact rules and edge cases;
- `HttpService:RequestAsync`, `GetAsync` and `PostAsync` behind
  `HttpEnabled` and behind an explicit host flag;
- `TeleportService` at the level a single-machine local engine can emulate,
  including the offline policy;
- `MarketplaceService` product information, ownership, purchase prompts and
  receipt processing against a local catalogue, including the offline policy;
- `DataModel:BindToClose`/`RunService:BindToClose`, the close-reason argument,
  the 30-second wait and the complete shutdown order;
- the on-disk layout and determinism rules of the local backends.

Out of scope:

- the real Roblox cloud, Open Cloud endpoints, Studio-specific behaviour,
  Creator Hub, web APIs, moderation, chat filters, data-store snapshots and
  GDPR tooling;
- the secret store: `HttpService:GetSecret` is only mentioned where it
  affects request validation;
- the replication protocol, asset delivery, content fetching, audio, physics,
  rendering and input (`docs/spec/net-replication.md` excludes messaging and
  teleport as well);
- the scheduler, signal dispatch, script lifecycle and resumption points,
  which belong to `docs/spec/script-host.md` and
  `docs/spec/frame-pipeline.md`;
- how a particular HTTP client, hash function, RNG or compression library is
  implemented. The observable algorithms are specified; the crates and code
  are not.

Cross-spec contracts used here:

| Contract | Owner | Use in this spec |
|---|---|---|
| Script contexts, yielding, `pcall`, resumption points | `script-host.md` | service calls run in script threads; a throttled or waiting call yields the thread |
| Frame phases, Heartbeat/BindToClose position | `frame-pipeline.md` | delivery and shutdown points are anchored to phases |
| Reflection names, member types, security and enum values | `reflection.md` | member signatures and enum numbers are facts, not redefined |
| Service access security (`LocalUserSecurity`, `RobloxScriptSecurity`) | `reflection.md` | host-only configuration writes |

## 2. Sources

The specification was written from public documentation, public format
specifications, public community documentation and black-box API facts. No
decompiled or disassembled output and no proprietary source was used.

### 2.1 Documentation

Snapshot: creator-docs pages fetched on 2026-12-11. The `last_updated` stamp
on every fetched page is 2026-12-10.

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Roblox Creator Hub, *Data stores*: <https://create.roblox.com/docs/cloud-services/data-stores> | store model, set/update/read/increment/remove, metadata, ordered stores, scopes |
| S2 | Roblox Creator Hub, *Data store error codes and limits*: <https://create.roblox.com/docs/cloud-services/data-stores/error-codes-and-limits> | size limits, throughput, request-rate tables, error-code table |
| S3 | Roblox Creator Hub, *Data store versioning, listing, and caching*: <https://create.roblox.com/docs/cloud-services/data-stores/versioning-listing-and-caching> | UTC-hour versioning, 30-day retention, 4-second cache, serialization, scopes, `AllScopes` |
| S4 | Roblox Creator Hub, *Memory stores*: <https://create.roblox.com/docs/cloud-services/memory-stores> | data structures, expiry, memory/request quotas, status codes |
| S5 | Roblox Creator Hub, *Memory store queue*: <https://create.roblox.com/docs/cloud-services/memory-stores/queue> | invisibility timeout, add/read/remove/size |
| S6 | Roblox Creator Hub, *Memory store sorted map*: <https://create.roblox.com/docs/cloud-services/memory-stores/sorted-map> | sort-key ordering, bounds, update retries, limits |
| S7 | Roblox Creator Hub, *Memory store hash map*: <https://create.roblox.com/docs/cloud-services/memory-stores/hash-map> | hash map semantics, expiry, listing |
| S8 | Roblox Creator Hub, *Cross-server messaging*: <https://create.roblox.com/docs/cloud-services/cross-server-messaging> | topics, publish/subscribe |
| S9 | Roblox Creator Hub, *In-game HTTP requests*: <https://create.roblox.com/docs/cloud-services/http-service> | HTTP gating, limitations, Open Cloud note |
| S10 | Roblox Creator Hub, *Teleport between places*: <https://create.roblox.com/docs/projects/teleport> | teleport API shape, reserved servers, join data, failure handling |
| S11 | Roblox Creator Hub, *Developer products*: <https://create.roblox.com/docs/production/monetization/developer-products> | receipt processing, prompt flow, `ProcessReceipt` |
| S12 | Roblox Creator Hub API reference, classes `HttpService`, `DataStoreService`, `GlobalDataStore`, `DataStore`, `OrderedDataStore`, `MemoryStoreService`, `MemoryStoreQueue`, `MemoryStoreSortedMap`, `MemoryStoreHashMap`, `MessagingService`, `TeleportService`, `MarketplaceService`, `DataModel`, `Player` (2026-12-10 snapshot) | member signatures, defaults, method semantics, limits |
| S13 | Roblox Creator Hub, *Memory store sorted map/hash map/queue* per-method pages (same snapshot) | exact return tuples, limits (`count` ranges, expiration cap) |
| S14 | Roblox Creator Hub, *Developer products* and `ProcessReceipt` reference | receipt fields, retry triggers, acknowledgement rules |

### 2.2 Tracker and format sources

| Key | Source | Used for |
|:---:|:-------|:---------|
| T1 | Roblox-Client-Tracker `Full-API-Dump.json`, commit `4b5c98b994505976bace94f57b458306d223e7f2`, client `0.750.0.7502041` (the pinned dump recorded by `NOTICE.md`) | class names, inheritance, member names, parameter names and types, return types, security, enum item numbers |
| F1 | RFC 8259 / ECMA-404, JSON | grammar, string escapes, number syntax |
| F2 | RFC 3986, *Uniform Resource Identifier (URI): Generic Syntax* | unreserved character set for `UrlEncode` |
| F3 | RFC 4122, *A Universally Unique IDentifier (UUID) URN Namespace* | version-4 UUID layout and variant bits |
| F4 | Developer Forum announcement, *Changes to HttpService:JSONEncode and HttpService:JSONDecode* (2026-02-17, topic 4400205) | post-March-2026 encoding of `inf`, `-inf` and `NaN` |
| F5 | Developer Forum, *Generating zstd compressed data to please JSONDecode* (2025-03-16, topic 3553445) | observed buffer marker `{"m":null,"t":"buffer","zbase64":"..."}` and a decode example |

Only functional facts (names, types, flags, enum values, signatures) were
taken from T1. No description text is copied from `ReflectionMetadata.xml` or
from `Full-API-Dump.json`. The local backend formats, canonical JSON rules,
error-string format, budget algorithm, offline policies and every value marked
**rustblox choice** are decisions of this project.

### 2.3 Source conflicts

Two public sources contradict themselves or each other. This spec resolves
both explicitly and records them in section 13.

- S12's `HttpService:JSONEncode` page still says that `inf` and `nan` are
  emitted as bare non-JSON literals. F4 and the current shipping behaviour
  (rolled out March 2026) replace them with the marker object described in
  section 8.2. This spec follows F4 and the current date; the stale sentence
  is not used.
- S12's `UrlEncode` prose says that `-_.~` are unreserved, while its own
  example percent-encodes the period as `%2E` and truncates the UTF-8 bytes of
  `é` to `%C3`. This spec follows the prose and RFC 3986; the example is
  treated as a documentation defect.

## 3. Shared conventions

### 3.1 Values that cross a service boundary

Service arguments and results are restricted to the JSON-shaped subset of
`Variant`:

| Kind | Accepted | Notes |
|---|---|---|
| nil | yes | a stored nil is distinct from a missing key where the API returns key info |
| boolean | yes | |
| number | yes | IEEE-754 binary64 |
| string | yes | must be valid UTF-8; arbitrary bytes are rejected by JSON services |
| table | yes | recursively; array-like or string-keyed; no cycles |
| buffer | yes | up to 50 MiB; JSON services encode it with the buffer marker of 8.2 |
| instance, enum item, function, thread, userdata, `RBXScriptSignal`, `RBXScriptConnection`, `Secret` | no | raises the documented type error |

Unless a section says otherwise, a table argument is converted to a fresh
table on return; table identity and metatables never cross the boundary.
Integer parameters (`int`, `int64`, `User`) accept any number whose value is
integral and within the documented range; a fractional or non-finite number is
rejected.

### 3.2 Service time

Services that expose Unix times use **service time**:

```
service_time_ms = clock_epoch_ms + floor(simulated_seconds * 1000)
```

`clock_epoch_ms` is a host setting. In test mode it defaults to
`1735689600000` (2025-01-01T00:00:00Z) and never advances on its own. In
interactive mode it defaults to the system clock at host start. All timestamps
inside the local backends are absolute service-time milliseconds, so a
restart without a clock change continues where the previous run stopped.

All expiries, cache lifetimes, budget refills, rate windows, teleport waits and
the `BindToClose` timeout use service time. Wall-clock time MUST NOT be used by
any observable decision in test mode.

### 3.3 Deterministic test mode

Test mode is a host configuration, not a script-visible property. It has these
effects:

| Area | Test-mode rule |
|---|---|
| clock | service time advances only when the host advances the frame clock or a test hook calls `advance(dt)` |
| randomness | `HttpService:GenerateGUID`, `ReserveServer` IDs and purchase IDs draw from a seeded stream; the default seed is `0x72757374626c6f78` (`"rustblox"`) |
| filesystem | every test opens a fresh temporary data directory or passes `--data-reset` |
| network | `--http-allow` is off, so no socket is opened |
| iteration order | every unordered collection is serialised in the canonical order of section 3.6 |
| throttling | enabled unless `--budget-policy off`; budgets are still computed without wall-clock input |
| wall-clock waits | `ReadAsync(waitTimeout=-1)`, throttled calls and `BindToClose` waits suspend simulated time only |

Two runs with the same seed, epoch, script and call sequence produce
byte-identical backend files and identical script-visible results.

### 3.4 Error values

A failing service call raises a Luau error, so `pcall` returns `false` and an
error string. The canonical error-string form is:

```
<code>: <message>
```

for numeric codes, and

```
<Name>: <message>
```

for symbolic error names. `code` is the decimal number from the documentation
table; `Name` is the documented error name. A message that names a value
substitutes the value's canonical type name or the actual limit. Examples:

```
101: Key name can't be empty.
102: Key name exceeds the 50 character limit.
301: GetAsync request dropped. Request was throttled but queue was full.
KeyThrottled: The request rate exceeds the allowed maximum for the key.
```

The exact strings are part of the observable surface because scripts compare
them and log them. Sections 5.14, 6.8, 7.7, 8.9 and 10.7 list the strings this
spec fixes. Where the public documentation publishes only a message fragment,
the full string is a **rustblox choice**.

### 3.5 Measuring strings

- Character limits (data-store names, scopes, keys, metadata, topics, memory
  store names and keys) count Unicode scalar values, not UTF-8 bytes and not
  UTF-16 code units.
- Payload-size limits (data-store values, memory-store values, messaging
  messages) count UTF-8 bytes of the canonical JSON encoding of section 8.
- An invalid UTF-8 string is rejected by the JSON encoder and therefore by
  every service that serialises values; the data-store error code is 104.

### 3.6 Canonical collection order

Unless a section defines a semantic order, the following order is used when a
collection is serialised, paged or exposed through a `pairs`-style dictionary:

1. array part: index ascending;
2. object keys: UTF-8 byte sequence ascending (shorter prefix first);
3. numeric object keys are converted to their decimal string before sorting;
4. duplicate-producing conversions are impossible in a Luau table.

The ordering is deliberately fixed so test output does not depend on hash
seeds. It is a **rustblox choice**; the original engine does not promise
dictionary iteration order.

## 4. Local service backend

### 4.1 Host configuration

The local backend is configured by the `player` host. Scripts cannot change
these settings.

| Setting | Values | Default | Effect |
|---|---|---|---|
| `--data-dir PATH` | path | `./rbx-data` | root of all persistent service state |
| `--data-reset` | flag | off | deletes rustblox-owned state under the root before start |
| `--test-mode` | flag | off | section 3.3 |
| `--seed N` | 64-bit unsigned | `0x72757374626c6f78` | deterministic RNG seed |
| `--clock-epoch-ms N` | integer >= 0 | 1735689600000 in test mode, system time otherwise | service time origin |
| `--budget-policy enforce\|off` | enum | `enforce` | request budgets and per-key throughput |
| `--memorystore-quota enforce\|off` | enum | `off` | memory-store quotas and request units (6.7) |
| `--http-allow` | flag | off | permits real sockets at all |
| `--http-enabled` | flag | off | initial value of `HttpService.HttpEnabled` |
| `--teleport-policy deny\|local` | enum | `deny` | section 9.2 |
| `--marketplace-policy deny\|local` | enum | `deny` | section 10.2 |
| `--places-manifest PATH` | path | none | local place catalogue for teleport |
| `--marketplace-catalog PATH` | path | none | local product/pass catalogue |
| `--shutdown-timeout SECONDS` | number | 30 | section 11.6; values below 0 are usage errors |
| `--exit-on-empty` | flag | off | close with `ServerEmpty` when the last player leaves |

`--http-allow` and `--http-enabled` are independent gates; both must be on for
a request to leave the process. `--http-enabled` sets the initial property but
scripts still cannot write it (`LocalUserSecurity` in T1); only a host or a
test hook can.

### 4.2 Directory layout

```
<data-dir>/
  datastores/
    <enc(name)>/<enc(scope)>.json
  memorystore/
    queue/<enc(name)>.json
    sorted-map/<enc(name)>.json
    hash-map/<enc(name)>.json
  messaging/
    topics/<enc(topic)>/<seq>.json
    cursors/<enc(server-id)>.json
  teleport/
    reserved/<enc(code)>.json
    servers.json
    pending/<enc(guid)>.json
  marketplace/
    catalog.json          (read-only, supplied by the user)
    receipts.json
  secrets.json            (optional, supplied by the user)
```

`enc(s)` percent-encodes every UTF-8 byte outside `[A-Za-z0-9._-]` as `%XX`
with uppercase hex. The empty string is written as `%00`. An `AllScopes`
store is a view, not a file: it has no `<enc(*)>` file of its own and resolves
each `"<scope>/<key>"` argument to the sibling `<enc(scope)>.json` file for
the same name. A literal scope of `*` is still encoded as `%2A` so it cannot
collide with the view convention. `server-id` is `DataModel.JobId` when it is
non-empty, otherwise the host-generated GUID for the process.

The layout, file names and JSON member names below are a **rustblox choice**.
They exist so conformance tests can inspect state without a service API. A
later implementation may migrate them only through a format-version bump.

### 4.3 File protocol

Every state file is UTF-8 JSON with a top-level `format` integer. Files are
read whole, validated, modified in memory and rewritten whole. A writer:

1. takes an exclusive advisory lock on `<file>.lock` (creating it if absent);
2. reads the current file under the lock (or starts from the empty document);
3. validates `format`; an unknown version is an `InternalServerError` and the
   file is not modified;
4. writes the new document to `<file>.tmp`, flushes it, renames it over
   `<file>`, and flushes the directory where the platform supports it;
5. releases the lock.

Readers do not need the lock because the rename is atomic; a reader that sees
malformed JSON reports `InternalServerError: the local service backend is
corrupted` and leaves the file untouched. Locks are advisory and only protect
rustblox processes sharing the same root.

There is no checksum. JSON validity, required members and `format` are the
integrity checks. A failed write leaves the previous file in place.

### 4.4 Sharing between processes

All engine processes that point at the same root observe the same data:
datastore, memory-store, messaging and teleport registry state live only in
the files, never in a process-private authority. A process MAY cache file
contents, but it MUST re-read a file before a read-modify-write operation and
MUST detect that the underlying version changed. Data-store `UpdateAsync` and
memory-store `UpdateAsync` use compare-and-set on the version/sequence number
from section 4.3, which is the local equivalent of another server writing the
key.

The DataStore 4-second read cache and the MemoryStore in-process view are
per-process conveniences; they never make a write durable or visible to
another process.

### 4.5 Reset and corruption

`--data-reset` deletes `datastores/`, `memorystore/`, `messaging/`, `teleport/`
and `marketplace/receipts.json` under the root, and nothing outside it. A
user-supplied `marketplace/catalog.json`, `places-manifest` and
`secrets.json` are never deleted. Unknown files are left alone.

## 5. DataStoreService

### 5.1 Object model and identity

| Class | Created by | Identity |
|---|---|---|
| `DataStoreService` | the engine | singleton service |
| `DataStore` | `GetDataStore(name, scope, options)` or `GetGlobalDataStore()` | `(name, scope, allScopes)`; repeated calls with the same identity return the same object |
| `OrderedDataStore` | `GetOrderedDataStore(name, scope)` | `(name, scope)`; repeated calls return the same object |
| `DataStoreGetOptions` | `Instance.new` | per-call read options |
| `DataStoreSetOptions` | `Instance.new` | per-call user metadata |
| `DataStoreIncrementOptions` | `Instance.new` | per-call user metadata for increments |

`DataStore` and `OrderedDataStore` are `Instance`s, are `NotCreatable` and
`NotReplicated`, and are server-only. A client context that calls any method
raises:

```
DataStoreService: data stores are only accessible from the server
```

`GetDataStore(name, scope, options)` rules:

- `name` is required. Empty name raises
  `DataStoreNameEmpty: Data store name can't be empty.`; more than 50 scalar
  values raises
  `DataStoreNameLimit: Data store name exceeds the 50 character limit.`
- `scope` defaults to `"global"`. More than 50 scalar values raises
  `ScopeLimit: Scope exceeds the 50 character limit.`
- `options` may be nil or a `DataStoreOptions`. Any other value raises a type
  error. If `options.AllScopes` is true:
  - `scope` MUST be `""`; otherwise the call raises
    `DataStoreOptions: AllScopes requires an empty scope.`
  - the store is a view over every scope of that name (4.2); it has no state
    of its own;
  - every key argument MUST be `"<scope>/<key>"` with a non-empty scope and a
    non-empty key part. An unprefixed key raises
    `DataStoreOptions: AllScopes keys must be "<scope>/<key>".` The scope part
    is limited to 50 characters and the key part to 50 characters;
  - `ListKeysAsync` returns the `"<scope>/<key>"` form.
- A write through an `AllScopes` view targets the record for the prefix scope
  and is immediately visible through the ordinary store object for that
  `(name, scope)`, subject to that object's own read cache (5.4).
- `GetGlobalDataStore()` returns the store with `Name = "Global"` and scope
  `"u"` (S12). Its identity is fixed; `GetDataStore("Global", "u")` does not
  return the same object.

The `Name` property of a data-store object is the requested name; the object's
parent is `nil`.

### 5.2 Limits

| Component | Limit | Source |
|---|---|---|
| data-store name | 50 characters | S2 |
| scope | 50 characters | S2 |
| key name | 50 characters | S2 |
| serialised value | 4,194,304 UTF-8 bytes | S2 |
| metadata key | 50 characters | S2 |
| metadata value | 250 characters | S2 |
| metadata total | 300 characters across all keys and values | S2 |
| user IDs | 1,000 entries, each a non-negative integral `User` | S12 (limit not published; **rustblox choice**) |
| key-name empty | rejected | S2 |
| version retention | 30 days after being superseded | S3 |
| latest version | never expires | S3 |

A data-store value is serialised with the canonical JSON rules of section 8.2;
its size is the UTF-8 byte length of that JSON text. A nil value serialises as
`null` (4 bytes).

Metadata is a dictionary of string keys to scalar JSON values. Its character
count is the sum of the scalar counts of every key and every stringified
value, with numbers and booleans stringified through section 8.2. Tables and
nil are not accepted as metadata values. The values are copied on return; a
caller cannot mutate stored metadata.

User IDs are stored in the order supplied. Duplicates are preserved. A
non-integral or negative value raises:

```
513: Attribute userId format is invalid.
```

### 5.3 Serialisation

`SetAsync`, `UpdateAsync`, `IncrementAsync` and `RemoveAsync` store data as
canonical JSON. On read, the JSON is decoded with section 8.3. The round trip
may change table key order, convert numeric dictionary keys to strings (they
were stringified for encoding) and lose holes; see the open questions.

Error selection:

| Situation | Error |
|---|---|
| value is or contains a function, thread, userdata, Instance, EnumItem, signal, connection, Secret or other non-JSON Variant | `103: Can't allow <type> in DataStore.` |
| value is a table or buffer that cannot be encoded: cycle, key type other than string/number, invalid UTF-8, nesting deeper than 400, buffer above 50 MiB | `104: Can't store <type> in DataStore.` |
| encoded value larger than 4,194,304 bytes | `105: Serialized value exceeds 4194304 byte limit.` |
| `OrderedDataStore` value is not an integral number in `[-2^53, 2^53]` | `104: Can't store <type> in OrderedDataStore.` |

The `<type>` placeholder is `table`, `function`, `userdata`, `Instance`,
`EnumItem`, `number`, etc. For an unencodable table it is `table`; an
oversized buffer is reported as `buffer`.

### 5.4 `GetAsync`

```
GlobalDataStore:GetAsync(key, options?) -> value, keyInfo
```

- Validates the key (5.14). Invalid key errors occur before any cache or
  backend access and consume no budget.
- If `options` is a `DataStoreGetOptions` with `UseCache = false`, the read
  bypasses the cache. Any other value is a type error.
- A read that finds the latest version live returns the decoded value and a
  `DataStoreKeyInfo`. A read that finds no key, a deleted latest version, or an
  expired record returns `nil, nil`.
- A stored `null` returns `nil` and a non-nil key info, so the distinction
  between "missing" and "stored nil" is observable through the second result.
- `OrderedDataStore` returns `nil` as the key info because ordered stores have
  no versioning or metadata.
- A failed read raises; it never returns partial results.

#### Read cache

Each data-store object owns a cache keyed by the fully qualified key
(`"<scope>/<key>"` when `AllScopes` is on, otherwise `key`).

| Event | Cache effect |
|---|---|
| backend read | stores `(value, keyInfo)` and starts a 4,000 ms timer |
| cache hit inside the timer | returns the stored pair; no budget charge and no backend read |
| timer expiry | entry is treated as absent and lazily dropped |
| `GetAsync` hit after expiry | backend read, then cache is replaced and the timer restarted |
| `UseCache = false` | bypasses the lookup but still stores the backend result and restarts the timer |
| `SetAsync`, `UpdateAsync`, `IncrementAsync`, `RemoveAsync` through this object | replaces the cached entry (or removes it) and restarts the timer |
| a write through another store object or another process | no effect on this object's cache |

The cache stores the exact `value` and `keyInfo` pair. `CreatedTime` and
`Version` are those of the version that was read; they do not change while
the entry sits in the cache. `GetVersionAsync`, `GetVersionAtTimeAsync`,
`ListVersionsAsync`, `ListKeysAsync` and `ListDataStoresAsync` never consult
or populate this cache.

A cache hit returns a fresh copy of the value table; mutating the returned
table does not mutate the cache.

### 5.5 `SetAsync`

```
GlobalDataStore:SetAsync(key, value, userIds?, options?) -> versionOrNil
```

- Validates key, value size/type, `userIds` and `options` before touching the
  backend. `userIds` defaults to `{}`; `options` defaults to nil.
- The write replaces the latest value, user IDs and metadata. Omitted user IDs
  or metadata are stored as empty, not inherited.
- Versioning follows 5.9. Returns the version identifier string of the
  version that now holds the value.
- On an `OrderedDataStore` the value must be an integer; the write is
  unversioned, and the return value is `nil`.
- A failed write raises; a failed write may still have reached the backend in a
  real service. In the local backend the rename is atomic, so a raised error
  means no change was committed.
- `SetAsync` consumes one `StandardWrite` or `OrderedWrite` unit, not a read
  unit, and it does not consult the read cache.

### 5.6 `UpdateAsync`

```
GlobalDataStore:UpdateAsync(key, transform) -> value, keyInfo
```

`transform` is called with `(currentValue, currentKeyInfo)` and returns
`newValue, userIds?, metadata?`.

Algorithm:

1. Validate the key and that `transform` is a function. Both errors occur
   before any budget charge.
2. Charge one read unit and one write unit for the whole call. Internal retries
   in steps 3-6 do not charge again. If either budget is exhausted, the call
   waits or fails according to 5.13.
3. Read the latest committed version directly from the backend, bypassing the
   read cache. If the key is missing or its latest version is deleted, the
   arguments are `nil, nil`; otherwise they are the decoded value and a fresh
   key info.
4. Call `transform` synchronously in the current thread. It MUST NOT yield:
   calling `task.wait`, `wait`, a service call that yields, or anything else
   that suspends the thread raises
   `104: UpdateAsync callback cannot yield.` and no write occurs.
   An error raised by the callback propagates unchanged.
5. If the callback returns `nil`, cancel: no version is created, the cache is
   left unchanged, and the call returns `nil` and the latest key info (or
   `nil` if the key did not exist). The write unit is refunded; the read unit
   is not.
6. Otherwise, compare the backend sequence observed in step 3 with the current
   sequence under the file lock. If another writer changed it, discard the
   callback result and go to step 3. The callback is called again with the new
   latest value and key info. This repeats until success, cancellation, or 20
   attempts. If all 20 attempts conflict, the call raises
   `UpdateAsyncConflict: Exceeded maximum number of retries.` and commits
   nothing.
7. On success, store the returned value, user IDs and metadata. Omitted
   `userIds` and metadata are stored empty. Versioning follows 5.9. Return the
   stored value and its key info.

Return-shape rules:

- `newValue` may be nil; a nil value is stored as `null` and returned as `nil`
  with a key info, exactly like `SetAsync`.
- `userIds` must be an array; metadata must be a dictionary; invalid shapes
  raise 513.
- `keyInfo` on return has `Version`, `CreatedTime`, `UpdatedTime`,
  `GetUserIds()` and `GetMetadata()` for the newly written version.
- For an `OrderedDataStore`, the callback's second argument is `nil`, the
  returned value must be integral, user IDs and metadata are ignored, and the
  returned key info is `nil`.

Conflicts in the local backend come from another process writing the same key
or from the test hook in section 12.4. Within one process, script threads do
not run concurrently, so callbacks never observe an in-process race unless the
callback itself writes the same key through another store object; that write
is a normal conflict and triggers a retry.

### 5.7 `RemoveAsync`

```
GlobalDataStore:RemoveAsync(key) -> oldValue, oldKeyInfo
```

- Returns the latest value and key info before deletion. If the key was
  missing or already deleted, returns `nil, nil` and changes nothing.
- On a `DataStore`, creates a tombstone version. `GetAsync` then returns
  `nil, nil`; `GetVersionAsync` on an older version still returns that
  version until retention expires.
- On an `OrderedDataStore`, permanently deletes the entry and returns the old
  value and `nil` key info.
- Charges one `StandardRemove` or `OrderedRemove` unit.
- The writing object's read cache entry is removed.

### 5.8 `IncrementAsync`

```
GlobalDataStore:IncrementAsync(key, delta?, userIds?, options?) -> newValue
```

- `delta` defaults to `1` and must be integral; a fractional or non-finite
  value raises `106: Delta must be an integer.`
- `userIds` defaults to `{}`; `options` is a `DataStoreIncrementOptions` or
  nil.
- The backend is read under the file lock. A missing key or a stored nil is
  treated as `0`. The result is `current + delta`.
- The current value must be a finite number; otherwise the call raises
  `103: Can't increment a non-number value.` If it is a non-integral number,
  the call raises `103: Can't increment a non-integer value.`
- The result must be finite and exactly representable as a binary64 integer;
  otherwise `104: Can't store number in DataStore.`
- On a `DataStore` the write follows 5.9 and the returned value is the new
  number. On an `OrderedDataStore` it is unversioned and returns the new
  integer.
- Charges one write unit of the store's family. The writing object's cache is
  updated or removed.
- Increment treats the operation as read-modify-write atomically in the local
  backend. In a real service it is likewise atomic per key, which is why it
  exists separately from `UpdateAsync`.

### 5.9 Versioning

Versioning follows S3:

- The first write to a key in each UTC hour creates a version record.
  Successive writes to the same key in the same UTC hour overwrite that
  version's value in place and return the same version identifier.
- The version's `CreatedTime` is the first write in that hour. Its
  `UpdatedTime` is the most recent write in that hour. `GetVersionAsync` on
  that version returns the most recent value, not an earlier one.
- A version that has been superseded remains readable for 30 days after the
  superseding version was created, then it is purged. The latest version never
  expires.
- A `RemoveAsync` creates a tombstone version. Each older version keeps its
  own 30-day retention measured from the write that superseded it; the
  tombstone is retained for 30 days after the removal. When the tombstone
  expires, any remaining versions of that key are purged and the key
  disappears from listings.
- A write to a removed key creates a new live version. If the tombstone is in
  the current UTC hour, the new live version still gets a new identifier; the
  tombstone is not mutated into a live record.
- Version identifiers are opaque strings. This spec fixes them for determinism:

```
v<16-digit per-key sequence>-<13-digit created_ms>
e.g. v0000000000000007-1735689600000
```

  The sequence starts at 1 for each key and increases for every new version
  record, including tombstones. `GetVersionAtTimeAsync` uses `CreatedTime` and
  supersession, not the identifier text.

The local data-store file schema is:

```json
{
  "format": 1,
  "name": "PlayerData",
  "scope": "global",
  "all_scopes": false,
  "created_ms": 1735689600000,
  "updated_ms": 1735693200000,
  "keys": {
    "User_1234": {
      "next_version_seq": 3,
      "latest_version": "v0000000000000002-1735693200000",
      "versions": [
        {
          "version": "v0000000000000001-1735689600000",
          "created_ms": 1735689600000,
          "updated_ms": 1735689600000,
          "superseded_ms": 1735693200000,
          "deleted": false,
          "value_json": "{\"coins\":10}",
          "user_ids": [1234],
          "metadata": {"source": "join"}
        },
        {
          "version": "v0000000000000002-1735693200000",
          "created_ms": 1735693200000,
          "updated_ms": 1735693200000,
          "superseded_ms": null,
          "deleted": false,
          "value_json": "{\"coins\":20}",
          "user_ids": [],
          "metadata": {}
        }
      ]
    }
  }
}
```

A tombstone has `"deleted": true`, `"value_json": "null"` and `"expires_ms"`
set to `created_ms + 2592000000` (30 days). Every version carries an optional
`"expires_ms"`; it is present on tombstones and on superseded versions once
the purge time is computed. The reader treats `expires_ms <= service_time_ms`
as absent and removes the record on the next write. The top-level `created_ms`
is the first successful write to the store and `updated_ms` is its latest
successful write, remove or version purge; `ListDataStoresAsync` reports them
as `CreatedTime` and `UpdatedTime`.

An `OrderedDataStore` file has `"ordered": true` and a flat key map instead of
a version list:

```json
{
  "format": 1,
  "ordered": true,
  "name": "Points",
  "scope": "global",
  "created_ms": 1735689600000,
  "updated_ms": 1735689600000,
  "keys": {
    "Alex": { "value": 55, "updated_ms": 1735689600000, "created_ms": 1735689600000 }
  }
}
```

Ordered values are signed integers in `[-2^53, 2^53]`. Ordered stores do not
have versions, metadata or user IDs; any key-info result is `nil`.

### 5.10 Metadata, user IDs and `DataStoreKeyInfo`

`DataStoreKeyInfo` is a read-only object associated with one version:

| Member | Value |
|---|---|
| `Version` | the version identifier string |
| `CreatedTime` | version `created_ms` (milliseconds since Unix epoch) |
| `UpdatedTime` | version `updated_ms` |
| `GetUserIds()` | a fresh array copy of the stored user IDs |
| `GetMetadata()` | a fresh dictionary copy of the stored metadata |

The class is `NotCreatable`. Its properties are read-only; a write raises a
read-only error. `GetUserIds` and `GetMetadata` return empty containers when
the version stores none.

For `OrderedDataStore` methods that return a key info, the value is `nil`.
`GetVersionAsync`, `GetVersionAtTimeAsync` and the `UpdateAsync` callback use
the same object.

User metadata is supplied through:

- `DataStoreSetOptions:SetMetadata(dictionary)` for `SetAsync`;
- `DataStoreIncrementOptions:SetMetadata(dictionary)` for `IncrementAsync`;
- the third return value of an `UpdateAsync` callback.

`GetMetadata()` on either options object returns the value last set, or an
empty table. `SetMetadata` validates immediately: a non-table raises
`513: Attribute metadata format is invalid.`; a table that exceeds a limit
raises 511 at call time. The stored metadata is a snapshot; later mutation of
the argument table or of the table returned by `GetMetadata` does not affect
the stored record.

`SetAsync` and `IncrementAsync` replace metadata and user IDs with the supplied
values (empty when omitted). `UpdateAsync` does the same with the callback's
second and third returns. Metadata is never inherited implicitly.

### 5.11 Ordered stores and `GetSortedAsync`

```
OrderedDataStore:GetSortedAsync(ascending, pageSize?, minValue?, maxValue?)
    -> DataStorePages
```

- `ascending` is required; nil is treated as `true` in the local engine
  (**rustblox choice**).
- `pageSize` defaults to 50. The accepted range is 1 to 100; 0 means the
  default. Values below 1 or above 100 raise
  `106: PageSize must be within a predefined range.`
- `minValue` and `maxValue` are optional integers. A non-integral or
  non-number value raises `106: MinValue must be an integer.` or
  `106: MaxValue must be an integer.` If both are present and
  `maxValue < minValue`, the call raises
  `107: MaxValue must be greater than or equal to MinValue.`
- Filtering is inclusive at both ends.
- Ordering: ascending sorts by value ascending, then by key ascending
  (UTF-8 byte order); descending sorts by value descending, then by key
  descending. The secondary order in descending mode is a **rustblox choice**.
- The returned `DataStorePages` has `IsFinished`, `GetCurrentPage()` and
  `AdvanceToNextPageAsync()`. Each page entry is a table `{ key = string,
  value = integer }`. The first page is loaded before the call returns.
- `GetSortedAsync` charges one `OrderedList` unit.

`BatchGetAsync(keys)` on an ordered store:

- `keys` must be an array of 1 to 100 valid key names. Empty or oversized
  arrays raise `104: Can't store table in DataStore.` with the detail
  `BatchGetAsync requires 1 to 100 keys.`
- The result is a dictionary mapping each existing key to `{ value = number }`.
  Missing keys and keys whose value is nil are omitted.
- Charges one `OrderedRead` unit per requested key, in one batch. If the budget
  is insufficient, the call queues once as an `OrderedRead` request; when it
  runs it charges the whole batch.
- Calling it on a non-ordered store raises
  `BatchGetAsync: only OrderedDataStore supports this method.`
- No key info is returned.

### 5.12 Listing and page objects

`Pages`-derived objects share this contract:

| Member | Behaviour |
|---|---|
| `IsFinished` | true when the current page is the last page; initially computed when the first page is loaded |
| `GetCurrentPage()` | returns the current page array; repeated calls return the same array until `AdvanceToNextPageAsync` |
| `AdvanceToNextPageAsync()` | loads the next page, returns nothing, and raises `N/A: No pages to advance to.` when already finished |
| `Cursor` | on `DataStoreKeyPages` and `DataStoreListingPages`, the opaque cursor of the current position, or `""` at the start |

Cursors are opaque strings. The local backend encodes them as:

```
c1:<offset>:<count>
```

where `offset` is the zero-based index in the canonical listing and `count` is
the number of entries already returned. A malformed or out-of-range cursor
raises
`InvalidExclusiveStartKey: The provided exclusive start key is not valid.`

`DataStoreService:ListDataStoresAsync(prefix?, pageSize?, cursor?)`:

- lists data stores of the current universe whose name starts with `prefix`;
- only stores that contain at least one non-expired key record, including a
  tombstone, are listed;
- `pageSize` 0 means 32, accepted 1 to 100;
- each page entry is a `DataStoreInfo` with `DataStoreName`, `CreatedTime`
  (the store file's `created_ms`) and `UpdatedTime` (its `updated_ms`);
- charges one `StandardList` unit per page request.

`DataStore:ListKeysAsync(prefix?, pageSize?, cursor?, excludeDeleted?)`:

- `pageSize` 0 means 50, accepted 1 to 100;
- `excludeDeleted` defaults to false. When false, keys whose latest version is
  a tombstone are returned. When true, they are skipped; the call inspects at
  most 512 candidate keys, and if all are deleted it returns an empty page with
  a continuation cursor instead of claiming the end;
- with `AllScopes`, each `KeyName` is `"<scope>/<key>"`;
- each entry is a `DataStoreKey` with a read-only `KeyName`;
- charges one `StandardList` unit per page request.

`DataStore:ListVersionsAsync(key, sortDirection?, minDate?, maxDate?, pageSize?)`:

- `sortDirection` defaults to `Ascending`; nil is accepted as the default;
- `minDate`/`maxDate` are milliseconds; `0`/nil means no bound; both ends are
  inclusive; a negative date raises
  `106: Timestamp must not be negative.`
- expired versions are excluded;
- `pageSize` 0 means 1024; accepted 1 to 1024;
- entries are `DataStoreObjectVersionInfo` with `Version`, `CreatedTime` and
  `IsDeleted`;
- charges one `StandardList` unit per page request.

`DataStore:GetVersionAsync(key, version)`:

- returns the value and a `DataStoreKeyInfo` for that version;
- a tombstone returns `nil` and its key info;
- a version that does not exist, belongs to another key, or has expired
  returns `nil, nil`;
- charges one `StandardRead` unit.

`DataStore:GetVersionAtTimeAsync(key, timestamp)`:

- `timestamp` is milliseconds since the Unix epoch; it must be positive and at
  most `service_time_ms + 600000`. Otherwise
  `InvalidTimestamp: Timestamp must be positive and not more than ten minutes in the future.`
- returns the version that was current at that instant: the version whose
  `created_ms <= timestamp` and whose `superseded_ms` is either null or
  greater than `timestamp`. Because same-hour writes overwrite in place, the
  value returned for a time inside the hour is the final value of that hour's
  version.
- if no version existed yet, returns `nil, nil`;
- if the current version at that time was a tombstone, returns `nil` and the
  tombstone key info;
- charges one `StandardRead` unit.

`DataStore:RemoveVersionAsync(key, version)` is deprecated but implemented:

- permanently deletes one non-latest version, creates no tombstone and does
  not affect the latest value;
- removing the latest version raises
  `RemoveVersionAsync: the latest version cannot be removed.`;
- removes the version record immediately;
- charges the legacy `RemoveVersionAsync` budget (5 + 2 per player).

### 5.13 Budgets and throttling

#### Request-type rates

All rates are requests per minute per game server. `p` is the current number of
players connected to that server. The defaults are from S2:

| Budget | Enum | Rate | Used by |
|---|---|---:|---|
| Standard read | `StandardRead` | 60 + 40p | `GetAsync`, `GetVersionAsync`, `GetVersionAtTimeAsync`, read half of `UpdateAsync` |
| Standard write | `StandardWrite` | 60 + 40p | `SetAsync`, `IncrementAsync`, write half of `UpdateAsync` |
| Standard list | `StandardList` | 5 + 2p | `ListKeysAsync`, `ListVersionsAsync`, `ListDataStoresAsync` |
| Standard remove | `StandardRemove` | 60 + 40p | `RemoveAsync` |
| Ordered read | `OrderedRead` | 60 + 40p | ordered `GetAsync`, `BatchGetAsync`, read half of ordered `UpdateAsync` |
| Ordered write | `OrderedWrite` | 30 + 5p | ordered `SetAsync`, `IncrementAsync`, write half of ordered `UpdateAsync` |
| Ordered list | `OrderedList` | 5 + 2p | `GetSortedAsync` |
| Ordered remove | `OrderedRemove` | 30 + 5p | ordered `RemoveAsync` |
| Legacy remove-version | `RemoveVersionAsync` | 5 + 2p | `RemoveVersionAsync` only |

`UpdateAsync` consumes one read unit and one write unit of the store's family
for the whole call, regardless of internal retries (5.6).

The legacy enum values in `Enum.DataStoreRequestType` map to budgets as
follows: `GetAsync` and `GetVersionAsync` to standard read, `SetIncrementAsync`
to standard write, `UpdateAsync` to the smaller available value of standard
read and standard write, `GetSortedAsync` to ordered list,
`SetIncrementSortedAsync` to ordered write, `OnUpdate` to standard read,
`ListAsync` to standard list, and `RemoveVersionAsync` to the legacy
remove-version budget. `Standard*`/`Ordered*` map to themselves.

#### Token bucket

Budget state is deterministic integer arithmetic:

- one request costs 1,000 milli-request units;
- the bucket capacity is `rate * 1000` milli-units;
- at server start the bucket is full;
- `refill(now)` adds `floor((rate * elapsed_ms + remainder) / 60)` milli-units,
  keeps `remainder = (rate * elapsed_ms + remainder) mod 60`, lasts
  `now` as the refill time and clamps the bucket to capacity;
- `GetRequestBudgetForRequestType` first refills and returns
  `floor(milli_units / 1000)`;
- when the player count changes, the capacity is recomputed on the next refill
  and the bucket is clamped to the new capacity;
- when `--budget-policy off`, refill is skipped and the reported budget is
  `2147483647` for every accepted request type.

#### Throttled requests

If the bucket lacks 1,000 milli-units, the request is placed in a FIFO queue
for its request class:

| Queue | Request types | Limit |
|---|---|---:|
| get | standard read | 30 |
| set | standard write | 30 |
| ordered get | ordered read | 30 |
| ordered set | ordered write | 30 |

List, remove and legacy remove-version requests have no queue.

- Queued requests are serviced in FIFO order whenever service time advances,
  and only while the bucket has units. A queued call yields its script thread
  until it is charged, and then proceeds. Queued calls do not expire.
- If the queue already holds 30 entries, the new request fails immediately
  with the numeric throttle error for the method: `301` for standard reads,
  `302` for `SetAsync`, `303` for `IncrementAsync`, `304` for `UpdateAsync`,
  `305` for `GetSortedAsync`, `306` for removes.
- A list or legacy remove-version request that cannot be charged fails
  immediately with the symbolic `*Throttle` error from 5.14.
- A request whose budget rate is 0 waits forever; a script that needs to
  proceed can raise the limit with `SetRateLimitForRequestType` from another
  thread.

`DataStoreService:AutomaticRetry` is accepted but has no effect in the local
engine. `LegacyNamingScheme` is accepted but unsupported; reads return false
and writes raise a security error.

#### Per-key throughput

When budgets are enforced, every key also has two sliding windows:

| Direction | Limit | Requests counted | Request size |
|---|---:|---|---|
| read | 25 MiB per 60,000 ms | `GetAsync`, `GetVersionAsync`, `GetVersionAtTimeAsync`, `BatchGetAsync`, read half of `UpdateAsync` | serialised size of the value returned or read, rounded up to the next 1,024 bytes; 0 bytes counts as 1,024 |
| write | 4 MiB per 60,000 ms | `SetAsync`, `IncrementAsync`, write half of `UpdateAsync`, `RemoveAsync` | serialised size of the value written or removed, rounded up to the next 1,024 bytes; 0 bytes counts as 1,024 |

The window is checked before the request executes, including the current
request. If it would exceed the limit, the call raises
`KeyThrottled: The request rate exceeds the allowed maximum for the key.`
No byte charge is recorded for a denied request. Charges older than 60,000 ms
are discarded lazily. `RemoveAsync` charges the size of the removed value under
the write window, not the read window.

`SetRateLimitForRequestType(requestType, baseLimit, perPlayerLimit)`:

- applies the formula `rate = baseLimit + perPlayerLimit * p` immediately for
  the new server; the new limit replaces any previous one;
- accepts the modern types and the legacy `GetAsync`, `SetIncrementAsync`,
  `GetSortedAsync`, `SetIncrementSortedAsync`, `ListAsync`,
  `GetVersionAsync` and `RemoveVersionAsync`;
- `UpdateAsync` and `OnUpdate` raise
  `SetRateLimitForRequestType: cannot configure UpdateAsync.` /
  `... OnUpdate.`;
- the constraints from S12 are enforced: standard/ordered types accept
  `baseLimit` and `perPlayerLimit` in `[0, 10000]` and `[0, 200]`;
  `GetAsync`/`SetIncrementAsync` accept `[0, 60]` and `[0, 40]`;
  `GetSortedAsync`/`ListAsync`/`GetVersionAsync`/`RemoveVersionAsync` accept
  `[0, 5]` and `[0, 2]`; `SetIncrementSortedAsync` accepts `[0, 30]` and
  `[0, 5]`. An out-of-range value raises
  `SetRateLimitForRequestType: value is out of range.`
- calling it does not consume a request unit.

### 5.14 Error reference

Numeric codes and messages follow S2; where S2 gives only a fragment the full
string below is a **rustblox choice**.

| Code | Name | Canonical message |
|---:|---|---|
| 101 | `KeyNameEmpty` | `101: Key name can't be empty.` |
| 102 | `KeyNameLimit` | `102: Key name exceeds the 50 character limit.` |
| 103 | `ValueNotAllowed` | `103: Can't allow <type> in DataStore.` |
| 104 | `CantStoreValue` | `104: Can't store <type> in DataStore.` |
| 105 | `ValueTooLarge` | `105: Serialized value exceeds 4194304 byte limit.` |
| 106 | `MaxValueInvalid` | `106: MaxValue must be an integer.` |
| 106 | `MinValueInvalid` | `106: MinValue must be an integer.` |
| 106 | `PageSizeGreater` / `PageSizeLesser` | `106: PageSize must be within a predefined range.` |
| 107 | `MinMaxOrderInvalid` | `107: MaxValue must be greater than or equal to MinValue.` |
| 301 | `GetAsyncThrottle` | `301: GetAsync request dropped. Request was throttled but queue was full.` |
| 302 | `SetAsyncThrottle` | `302: SetAsync request dropped. Request was throttled but queue was full.` |
| 303 | `IncreAsyncThrottle` | `303: IncrementAsync request dropped. Request was throttled but queue was full.` |
| 304 | `UpdateAsyncThrottle` | `304: UpdateAsync request dropped. Request was throttled but queue was full.` |
| 305 | `GetSortedThrottle` | `305: GetSorted request dropped. Request was throttled but queue was full.` |
| 306 | `RemoveAsyncThrottle` | `306: RemoveAsync request dropped. Request was throttled but queue was full.` |
| 401 | `DataModelNoAccess` | `401: Request failed. DataModel is inaccessible while the experience is shutting down.` |
| 511 | `AttributeSizeTooLarge` | `511: Metadata attribute size exceeds 300 character limit.` |
| 512 | `UserIdLimitExceeded` | `512: UserID size exceeds 1000 limit.` |
| 513 | `AttributeFormatError` | `513: Attribute metadata format is invalid.` |
| 513 | `AttributeFormatError` | `513: Attribute userId format is invalid.` |

Symbolic errors:

| Name | Canonical message |
|---|---|
| `GetVersionAsyncThrottle` | `GetVersionAsync request dropped. Request was throttled.` |
| `GetVersionAtTimeAsyncThrottle` | `GetVersionAtTimeAsync request dropped. Request was throttled.` |
| `ListDataStoresAsyncThrottle` | `ListDataStoresAsync request dropped. Request was throttled.` |
| `ListKeysAsyncThrottle` | `ListKeysAsync request dropped. Request was throttled.` |
| `ListVersionsAsyncThrottle` | `ListVersionsAsync request dropped. Request was throttled.` |
| `RemoveVersionAsyncThrottle` | `RemoveVersionAsync request dropped. Request was throttled.` |
| `StandardReadExperienceThrottled` | `StandardRead request was throttled by experience limits.` |
| `StandardWriteExperienceThrottled` | `StandardWrite request was throttled by experience limits.` |
| `StandardListExperienceThrottled` | `StandardList request was throttled by experience limits.` |
| `StandardRemoveExperienceThrottled` | `StandardRemove request was throttled by experience limits.` |
| `OrderedReadExperienceThrottled` | `OrderedRead request was throttled by experience limits.` |
| `OrderedWriteExperienceThrottled` | `OrderedWrite request was throttled by experience limits.` |
| `OrderedListExperienceThrottled` | `OrderedList request was throttled by experience limits.` |
| `OrderedRemoveExperienceThrottled` | `OrderedRemove request was throttled by experience limits.` |
| `DatastoreThrottled` | `The request rate exceeds the allowed maximum for the datastore.` |
| `KeyThrottled` | `The request rate exceeds the allowed maximum for the key.` |
| `KeyNotFound` | `The requested key doesn't exist.` |
| `InvalidExclusiveStartKey` | `The provided exclusive start key is not valid.` |
| `InvalidJson` | `The provided value exceeds the maximum allowed JSON nesting depth of 400.` |
| `InvalidTimestamp` | `Timestamp must be positive and not more than ten minutes in the future.` |
| `InternalServerError` | `An internal server error occurred.` |
| `UpdateAsyncConflict` | `Exceeded maximum number of retries.` |
| `RemoveVersionAsync` | `the latest version cannot be removed.` |
| `DataStoreNameEmpty` | `Data store name can't be empty.` |
| `DataStoreNameLimit` | `Data store name exceeds the 50 character limit.` |
| `ScopeLimit` | `Scope exceeds the 50 character limit.` |
| `DataStoreOptions` | `AllScopes requires an empty scope.` |
| `BatchGetAsync` | `only OrderedDataStore supports this method.` |

`GetAsync` and `GetVersionAsync` never raise `KeyNotFound` for a missing key;
they return nil results. `KeyNotFound` is reserved for callers that explicitly
request a key through list/version APIs with a predicate that cannot be
satisfied.

Experience-level shared budgets (the `*ExperienceThrottled` names and
`DatastoreThrottled`) are not modelled by the single-machine local engine; the
symbolic strings are reserved so a script that pattern-matches the public error
list still works. Per-server rate limits and the per-key windows of 5.13 are
implemented. `401` is emitted only after the shutdown wait expires (11.5).

## 6. MemoryStoreService

### 6.1 Object model and identity

| Class | Created by | Identity |
|---|---|---|
| `MemoryStoreService` | the engine | singleton |
| `MemoryStoreQueue` | `GetQueue(name, invisibilityTimeout?)` | `(queue, name)`; repeated calls return the same object |
| `MemoryStoreSortedMap` | `GetSortedMap(name)` | `(sorted-map, name)` |
| `MemoryStoreHashMap` | `GetHashMap(name)` | `(hash-map, name)` |

All memory-store objects and data structures are server-only. A client call
raises:

```
MemoryStoreService: memory stores are only accessible from the server
```

Names are 1 to 128 Unicode scalar values. Empty or oversized names raise:

```
MemoryStoreService: name must be between 1 and 128 characters.
```

The original published limits cover keys and values, not structure names; the
name limit is a **rustblox choice**. Structure names are global within a data
root; the same name in another kind is a different structure.

`GetQueue(name, invisibilityTimeout?)`:

- `invisibilityTimeout` defaults to 30 seconds and must be a finite number
  greater than 0; values above 0 are rounded up to whole seconds. An invalid
  value raises `InvalidRequest: invisibilityTimeout must be positive.`
- The timeout is captured by the queue object. Two `GetQueue` calls with the
  same name and different timeouts return objects that share items but use
  their own timeout for reads. The item's invisible-until time is computed
  from the reading object's timeout.

### 6.2 Common value, key and expiry rules

- Keys are 1 to 128 Unicode scalar values. Empty or oversized keys raise
  `InvalidRequest: key must be between 1 and 128 characters.`
- Values are serialised with section 8.2. The UTF-8 byte length MUST NOT
  exceed 32,768. Larger values raise
  `ItemValueSizeTooLarge: Value size exceeds limit (32 KB).`
- Expiration is an integer number of seconds in `[0, 3888000]` (45 days).
  A value outside that range raises
  `InvalidExpirationTime: The field 'expiration' time must be between 0 and 3,888,000.`
  `0` means the item expires at the write instant and is therefore absent
  immediately. Omitted defaults are 3,888,000 for queue `AddAsync` and sorted
  map `SetAsync`/`UpdateAsync`; the expiration is required for hash map
  `SetAsync`/`UpdateAsync` (S7).
- Expiry is absolute service time: `expires_ms = write_ms +
  expiration_seconds * 1000`. An item is absent when
  `service_time_ms >= expires_ms`. Physical deletion is lazy and has no
  observable effect beyond the item being absent.
- A write to an expired key is a create, not an overwrite.
- Every operation is atomic per structure under the file lock.

### 6.3 `MemoryStoreQueue`

An item record:

```json
{
  "seq": 1,
  "value_json": "\"User_1234\"",
  "priority": 0.0,
  "added_ms": 1735689600000,
  "expires_ms": 1735689660000,
  "read_id": "",
  "invisible_until_ms": 0
}
```

#### `AddAsync(value, expiration?, priority?)`

- `priority` defaults to 0 and must be a finite number; NaN, `inf` and `-inf`
  raise `InvalidRequest: priority must be finite.`
- Appends an item with the next per-queue `seq`. Higher priority is read
  first; equal priority is FIFO by `seq`.
- Returns nothing. Charges one request unit.
- If `expiration` is omitted, 3,888,000 is used.

#### `ReadAsync(count, allOrNothing?, waitTimeout?)`

- `count` must be an integer 1 to 100; otherwise
  `InvalidRequest: count must be between 1 and 100.`
- `allOrNothing` defaults to false, `waitTimeout` defaults to -1 (wait
  indefinitely).
- A read selects the highest-priority visible items in `seq` order. Visible
  means not expired and `invisible_until_ms <= now`.
- If `allOrNothing` is false, the read returns however many visible items
  exist, up to `count`. If none exist, it returns `{}` and `""` immediately
  only when `waitTimeout` is 0; with a positive timeout it retries every 2,000
  ms of service time until the timeout elapses, then returns `{}, ""`.
- If `allOrNothing` is true, the read returns nothing unless at least `count`
  visible items exist; it uses the same polling rule.
- A successful read returns `(values, id)` where `values` is an array of the
  decoded values in read order and `id` is a string identifying the group. The
  selected items are marked invisible for the queue object's invisibility
  timeout.
- `id` format: `q<read_seq>-<first_seq>-<last_seq>`, for example
  `q3-7-9`. `read_seq` is a per-queue counter. The same `id` is never reused.
- Polling counts as one request unit for the initial attempt and one more for
  every 2,000 ms poll. A wait that never becomes satisfiable keeps the thread
  suspended and consumes units at the poll rate.
- An empty result charges one unit and returns `""` as the id.

#### `RemoveAsync(id)`

- Looks up the read group `id`.
- Removes every item in the group that is still marked with that `read_id` and
  whose `invisible_until_ms > now`. Items whose invisibility has expired are
  left in the queue and become visible again.
- An unknown id, an id from another queue, or an id whose items all became
  visible again is a no-op.
- Returns nothing and charges one unit.

#### `GetSizeAsync(excludeInvisible?)`

- Counts non-expired items.
- `excludeInvisible` defaults to false. When true, items with
  `invisible_until_ms > now` are excluded.
- Returns an integer and charges one unit.

Queue errors use the status strings in 6.8. A failed operation raises; a read
that legitimately finds nothing is not an error.

### 6.4 `MemoryStoreSortedMap`

An item record:

```json
{
  "value_json": "1000",
  "sort_key": { "kind": "number", "value": 3.14152 },
  "expires_ms": 1735689630000
}
```

`sort_key.kind` is `number`, `string` or `none`; `value` is present for the
first two.

#### Ordering comparator

Items are ordered by the following ascending comparator:

1. category: numeric sort key = 0, string sort key = 1, no sort key = 2;
2. within category 0, numeric sort key ascending (numeric `-0` equals `0`;
   NaN is rejected, so total order holds);
3. within category 1, UTF-8 bytes of the sort key ascending;
4. within category 2, no sort-key comparison;
5. then key UTF-8 bytes ascending.

Descending mode reverses the entire comparator, including the key tie-break
(**rustblox choice**). This yields the example order in S6:

```
player1/2, player2/1, player4/2, player5/2, player3/3.14, player6/"someString", player0, player7
```

#### Methods

`SetAsync(key, value, expiration, sortKey?)`

- `sortKey` may be nil, a finite number or a string. `NaN`, `inf` and tables
  raise `InvalidRequest: Unable to convert sortKey to a valid number or string.`
- Writes the value, sort key and expiry. Returns `true` if a live item was
  overwritten and `false` if the key was new or expired. Charges one unit.
- `expiration` is optional in the local engine when called from Luau despite
  the API dump marking it required; omitted means 3,888,000. The reference
  says the default is 45 days (S6).

`GetAsync(key)`

- Returns `(value, sortKey)`, or `(nil, nil)` when the key is absent or
  expired. Charges one unit.

`GetRangeAsync(direction, count, exclusiveLowerBound?, exclusiveUpperBound?)`

- `direction` is `Enum.SortDirection.Ascending` or `Descending`.
- `count` must be 1 to 200; otherwise
  `InvalidRequest: count must be between 1 and 200.`
- A bound is nil or a table with optional `key` (string) and `sortKey`
  (number or string). Unknown fields are ignored. A bound with neither field
  is treated as nil. A malformed field raises
  `InvalidRequest: invalid bound.`
- A bound is converted to a synthetic item for comparison: a missing `key`
  is `""`; a missing `sortKey` means category 2. The lower bound excludes
  items `<= bound`; the upper bound excludes items `>= bound`. Both are
  exclusive. When both are present, the lower check is applied first.
- Returns an array of `{ key = string, value = Variant, sortKey = Variant }`
  in the requested order, capped at `count`. Charges one unit per returned
  item, with a minimum of one unit for an empty result (S4).

`UpdateAsync(key, transform, expiration?)`

- Calls `transform(currentValue, currentSortKey)`; absent key passes
  `nil, nil`.
- The callback returns `newValue, newSortKey?`. Returning nil cancels.
- The callback must not yield. If it does, or raises, the call fails with
  `TransformCallbackFailed: Failed to invoke transformation callback function.`
  and no write occurs.
- The new value and sort key are stored only if the item was unchanged since
  it was read. On conflict the callback is called again with the latest value
  and sort key. After 8 attempts (initial plus 7 retries) the call raises
  `UpdateConflict: Exceeded max number of retries.` The attempt count is a
  **rustblox choice**; S6 publishes a maximum but not its value.
- On success returns `(newValue, newSortKey)`. When cancelled returns
  `(nil, nil)` and leaves the item unchanged.
- Expiration defaults to 3,888,000 if omitted. Charges one unit on success,
  including retries.

`RemoveAsync(key)`

- Removes a live item; removing an absent or expired key is a no-op.
- Returns nothing and charges one unit.

`GetSizeAsync()`

- Counts non-expired items, returns an integer and charges one unit.

### 6.5 `MemoryStoreHashMap`

`SetAsync(key, value, expiration)`

- Writes the value and expiry. Returns `true` if a live item was overwritten
  and `false` otherwise. Charges one unit; S4 says `SetAsync` counts against
  the write-side per-key limit.
- `expiration` is required; use 6.2 for validation.

`GetAsync(key)`

- Returns the value or `nil` when absent or expired. Charges one unit.

`UpdateAsync(key, transform, expiration)`

- Calls `transform(currentValue)`; an absent key passes `nil`.
- The callback returns the new value or nil to cancel.
- Same no-yield, retry and conflict rules as 6.4, including 8 attempts and
  `UpdateConflict`. Returns the final value, or `nil` when cancelled.
- Charges a minimum of two request units (S4).

`RemoveAsync(key)`

- Removes a live item; absent/expired is a no-op. Returns nothing.

`ListItemsAsync(count)`

- `count` must be 1 to 200; otherwise
  `InvalidRequest: count must be between 1 and 200.`
- Returns a `MemoryStoreHashMapPages` listing live items in canonical key
  order (UTF-8 bytes). Each entry is `{ key = string, value = Variant }`.
- Charges `number of pages scanned + number of items returned` units; the
  local backend treats one page request as one scanned partition, so the
  minimum charge is 1 + returned count (S4).

### 6.6 Expiry and process behaviour

- Expiry is evaluated on every operation. A structure file may still contain
  expired records; they are skipped and pruned on the next write.
- Reads that yield (queue `waitTimeout`, throttled requests) let service time
  advance, so expiry and invisibility can change while a call is suspended.
- Restarting a process does not extend an expiry or an invisibility window:
  both are absolute service-time values in the file. A clock reset backwards
  can make an expired item visible again; test mode therefore fixes the epoch.
- Data is not durable across `--data-reset` and is not replicated to other
  data roots.

### 6.7 Quotas and request units

Quotas are enforced only when `--memorystore-quota enforce` is set; the local
engine defaults to `off`, because a single-machine test has no meaningful
player count.

With enforcement on:

- request units per minute for the whole data root:
  `1000 + 120 * concurrent_users`;
- memory quota: `64 KiB + 1.2 KiB * concurrent_users`;
- a single sorted map or queue: at most 1,000,000 items and 100 MB of key plus
  value bytes;
- a value is at most 32 KB;
- unit costs: most calls 1; `GetRangeAsync` and `ReadAsync` one per returned
  item (minimum 1); `ReadAsync` also one per two seconds of waiting;
  `MemoryStoreHashMap:UpdateAsync` at least 2; `ListItemsAsync` scanned
  partitions plus items returned;
- memory accounting is the canonical JSON byte length plus key bytes.

When a limit is exceeded, the request fails without changing state:

| Condition | Error string |
|---|---|
| value > 32 KB | `ItemValueSizeTooLarge: Value size exceeds limit (32 KB).` |
| structure > 100 MB | `DataStructureMemoryOverLimit: Exceeds data structure level memory size limit (100 MB).` |
| structure > 1,000,000 items | `DataStructureItemsOverLimit: Exceeds data structure level item count limit (1M).` |
| data-root memory > quota | `TotalMemoryOverLimit: Exceeds universe-level memory quota.` |
| request units > quota | `TotalRequestsOverLimit: Exceeds universe-level request unit limit.` |
| per-structure request units > 100,000/min | `DataStructureRequestsOverLimit: Exceeds data structure level request unit limit (100,000 request units per minute).` |
| per-partition/per-key limit | `PartitionRequestsOverLimit: Exceeds per-partition request unit limit.` |

A request that decreases memory (remove, expiry-driven prune, smaller
overwrite) always succeeds even when the quota is exhausted.

### 6.8 MemoryStore errors

Errors are strings of the form `<Status>: <message>`.

| Status | Emitted for |
|---|---|
| `InvalidRequest` | malformed key, count, bound, sort key, priority, name or timeout |
| `InvalidExpirationTime` | expiration outside `[0, 3888000]` |
| `ItemValueSizeTooLarge` | value above 32 KB |
| `DataStructureMemoryOverLimit` | 100 MB structure limit or structure memory quota |
| `DataStructureItemsOverLimit` | 1,000,000 item limit |
| `DataStructureRequestsOverLimit` | structure request quota |
| `PartitionRequestsOverLimit` | per-key or per-partition quota |
| `TotalRequestsOverLimit` | data-root request quota |
| `TotalMemoryOverLimit` | data-root memory quota |
| `NoItemFound` | reserved for a future lookup that requires one item; current read/update calls return nil/empty instead |
| `DataUpdateConflict` | a compare-and-set conflict that exhausted the retry budget; the older alias of `UpdateConflict` |
| `UpdateConflict` | 8-attempt update retry exhaustion |
| `TransformCallbackFailed` | callback yielded or raised |
| `RequestThrottled` | recent requests hit one or more limits |
| `AccessDenied` | structure belongs to another universe in the local manifest (reserved) |
| `InternalError` | malformed backend file |
| `UnpublishedPlace` | host has no local universe id |
| `InvalidClientAccess` | called from a client context |

Only the rows used by 6.1-6.7 are emitted by the local engine; the others are
reserved so scripts written against the public status list keep working.

### 6.9 Backend files

Queue file:

```json
{
  "format": 1,
  "kind": "queue",
  "name": "Queue1",
  "next_item_seq": 4,
  "next_read_seq": 2,
  "items": [
    { "seq": 1, "value_json": "\"User_1234\"", "priority": 0.0,
      "added_ms": 1735689600000, "expires_ms": 1735689660000,
      "read_id": "q1-1-1", "invisible_until_ms": 1735689630000 }
  ]
}
```

Sorted-map file:

```json
{
  "format": 1,
  "kind": "sorted-map",
  "name": "SortedMap1",
  "items": {
    "User_1234": {
      "value_json": "1000",
      "sort_key": { "kind": "number", "value": 3.14152 },
      "expires_ms": 1735689630000,
      "updated_ms": 1735689600000
    }
  }
}
```

Hash-map file:

```json
{
  "format": 1,
  "kind": "hash-map",
  "name": "HashMap1",
  "items": {
    "User_1234": {
      "value_json": "1000",
      "expires_ms": 1735689630000,
      "updated_ms": 1735689600000
    }
  }
}
```

A structure file is created lazily on the first write. `GetQueue`,
`GetSortedMap` and `GetHashMap` never fail because a file is absent.

## 7. MessagingService

### 7.1 API and access

`MessagingService` is a `NotCreatable`, `NotReplicated` server-only service.
A client call raises:

```
MessagingService: cross-server messaging is only accessible from the server
```

Methods:

```
MessagingService:PublishAsync(topic: string, message: Variant) -> ()
MessagingService:SubscribeAsync(topic: string, callback: function) -> RBXScriptConnection
```

### 7.2 Topics, messages and envelope

- A topic is 1 to 80 Unicode scalar values (S12). Empty or oversized topics
  raise `PublishAsync: topic must be between 1 and 80 characters.` or
  `SubscribeAsync: topic must be between 1 and 80 characters.`
- `message` is any value accepted by section 3.1. It is serialised with the
  canonical JSON rules of 8.2 before publishing. `nil` is serialised as
  `null`; functions, instances, cycles and invalid UTF-8 raise
  `PublishAsync: message is not serializable.`
- The serialised message must not exceed 1,024 UTF-8 bytes (S12). Larger
  messages raise `PublishAsync: message exceeds the 1kB limit.`
- A received callback argument is a fresh table:

  ```
  { Data = <decoded message>, Sent = <Unix seconds> }
  ```

  `Sent` is `floor(sent_ms / 1000)` using service time. `Data` is decoded with
  8.3 and is a fresh copy per subscriber.

### 7.3 Subscriptions

`SubscribeAsync(topic, callback)`:

- `callback` must be a function; otherwise
  `SubscribeAsync: callback must be a function.`
- The call yields until the subscription is registered, then returns an
  `RBXScriptConnection`.
- Multiple subscriptions to the same topic in one server are allowed. Each
  gets its own callback and its own delivery cursor.
- `Disconnect()` removes the subscription immediately. A callback that is
  already running is not stopped; no further messages are delivered to that
  subscription.
- The subscription's first message is the first message published after the
  subscription was registered. Messages that existed before registration are
  not replayed.
- If the process dies between a callback starting and its cursor being
  persisted, the message is delivered again after restart. Delivery is
  therefore at-least-once, matching the best-effort contract of S8/S12.

### 7.4 Delivery in the local backend

The local engine emulates several servers with one shared data root.

- `PublishAsync` writes a record to
  `<data-dir>/messaging/topics/<enc(topic)>/<seq>.json` and returns after the
  atomic rename.
- Delivery happens at the **Heartbeat resumption point** of the publishing
  process and of every other process sharing the root. A message published
  during a frame is delivered in the same frame if the publisher's Heartbeat
  phase has not yet passed, otherwise in the next frame. This anchor is a
  **rustblox choice**; the public documentation only promises "typically
  within 1-2 seconds".
- Delivery order per topic is ascending `seq`, which is publish order.
  Messages on different topics have no relative order.
- The publisher's own subscriptions receive the message.
- Each callback runs in its own script thread. Callbacks may yield; delivery
  of later messages does not wait for an earlier callback to finish.
- An error in a callback is reported through the script context's normal
  error path and does not stop other subscriptions or later messages.
- A message older than 300,000 ms of service time is not delivered and is
  pruned. This retention window is a **rustblox choice**; the public
  documentation gives no retention value.

### 7.5 Rate limits

Per game server (process), with `p` players:

| Operation | Limit | Exceeding |
|---|---:|---|
| Publish | 600 + 240p messages/minute | raises `PublishAsync: message rate exceeded.` |
| Subscribe requests | 240 requests/minute | raises `SubscribeAsync: subscribe rate exceeded.` |
| Active subscriptions | 20 + 8p | raises `SubscribeAsync: subscription limit exceeded.` |
| Received messages per topic | 40 + 80 * number of servers per minute | excess messages are dropped for that subscription |
| Received messages for the whole game | 400 + 200 * number of servers per minute | excess messages are dropped for that process |

Publish and subscribe limits use a token bucket with capacity equal to the
per-minute limit, refilled with the same integer algorithm as 5.13. A publish
or subscribe request that lacks a token raises immediately; it is not queued.
The "number of servers" is the number of live cursor files under
`messaging/cursors/` seen at the start of the delivery pass, with a minimum of
one.

Dropped received messages are observable only as absence. The publisher still
sees a successful `PublishAsync`.

### 7.6 Callback lifecycle

- The connection object is the same `RBXScriptConnection` type as other
  signals. `Connected` is true until `Disconnect`.
- A callback's thread is started at the Heartbeat delivery point. The
  subscription cursor advances when the callback thread returns or errors.
- If a callback is still running when the server shuts down, the shutdown
  sequence does not wait for it; the message remains unacknowledged and may be
  delivered on a later run if the cursor was not advanced.
- Killing the script that created a subscription disconnects it, because the
  connection is owned by that script context (script-host 7.5).

### 7.7 Errors

| Situation | Error string |
|---|---|
| empty/oversized topic (publish) | `PublishAsync: topic must be between 1 and 80 characters.` |
| empty/oversized topic (subscribe) | `SubscribeAsync: topic must be between 1 and 80 characters.` |
| callback not a function | `SubscribeAsync: callback must be a function.` |
| unserialisable message | `PublishAsync: message is not serializable.` |
| message above 1 KiB | `PublishAsync: message exceeds the 1kB limit.` |
| publish rate | `PublishAsync: message rate exceeded.` |
| subscribe rate | `SubscribeAsync: subscribe rate exceeded.` |
| subscription count | `SubscribeAsync: subscription limit exceeded.` |
| client context | `MessagingService: cross-server messaging is only accessible from the server` |

### 7.8 Backend files

A topic record:

```json
{
  "format": 1,
  "seq": 12,
  "sent_ms": 1735689600123,
  "publisher": "0f4a...",
  "data_json": "{\"kind\":\"announcement\",\"text\":\"hello\"}"
}
```

A cursor file:

```json
{
  "format": 1,
  "server_id": "0f4a...",
  "topics": { "Announcements": 11 }
}
```

`server_id` comes from `DataModel.JobId` or the host GUID. The cursor is
written after each callback completes. Topic files are pruned lazily when a
publish or delivery pass sees `sent_ms + 300000 <= service_time_ms`.

## 8. HttpService

### 8.1 Availability and gates

| Function group | Server | Client | Requires `HttpEnabled` | Requires `--http-allow` |
|---|:---:|:---:|:---:|:---:|
| `JSONEncode`, `JSONDecode`, `GenerateGUID`, `UrlEncode` | yes | yes | no | no |
| `RequestAsync`, `GetAsync`, `PostAsync` | yes | no | yes | yes |
| `GetSecret` | yes | yes | no | no |

- `HttpEnabled` is a read-only script property with a `LocalUserSecurity`
  write. Its initial value is the host setting, default false.
- Network methods called from a client raise
  `HttpService: HTTP requests can only be made from the server`.
- If `HttpEnabled` is false, network methods raise
  `HttpService: HTTP requests are not enabled.` before validating arguments.
- If the host flag `--http-allow` is off, they raise
  `HttpService: HTTP requests are disabled by the host.` This is the rustblox
  offline policy (**rustblox choice**): no DNS lookup, socket, proxy or
  network capability is created. JSON, GUID and URL encoding still work.

`GetSecret(key)` reads `secrets.json` from the data root and returns an
in-memory `Secret` value, or nil when the key is absent. The value prints as
`Secret(<redacted>)` and cannot be converted to a string. Secrets are out of
scope beyond being accepted in headers and URLs.

### 8.2 `JSONEncode`

`HttpService:JSONEncode(input)` returns a JSON text. It never consults the
network or `HttpEnabled`.

Accepted input: nil is rejected at top level; booleans, finite and
non-finite numbers, strings, buffers and tables are accepted recursively.
Instances, enums, functions, threads, userdata and cycles are rejected.

#### Table classification

Let `keys` be the keys of the table.

1. An empty table encodes as `[]`.
2. It is an **array** when `keys == {1, 2, ..., n}` for some `n >= 1`: no
   holes, no non-integer keys, no string keys. Encode `n` elements in index
   order.
3. Otherwise it is an **object**. Every key must be a string or a finite
   integer number. Integer keys are converted to their base-10 string with no
   sign for non-negative values. Keys are sorted by UTF-8 bytes ascending
   (section 3.6). A string key that duplicates a converted numeric key is
   impossible in one Luau table.
4. A mixed table that is also an array (for example `{1, 2, a = 3}`) encodes
   as the array and the string keys are dropped, matching S12. A mixed table
   that is not a contiguous array is encoded as an object containing both
   numeric and string keys.
5. A hole (for example `{[1] = 1, [3] = 3}`) is not an array; it becomes
   `{"1":1,"3":3}`. This is a **rustblox choice** (S12 only advises against
   holes).

#### Numbers

- `0` and `-0` encode as `0`.
- `NaN` encodes as `{"m":null,"t":"numeric","v":"NaN"}`.
- `+inf` encodes as `{"m":null,"t":"numeric","v":"inf"}`.
- `-inf` encodes as `{"m":null,"t":"numeric","v":"-inf"}`.
  These three marker objects are the current post-March-2026 behaviour from
  F4. The object keys are ordered `m`, `t`, `v` by the normal key sort.
- Any other number encodes with the shortest decimal string that round-trips
  to the same binary64 value. Using that shortest digit string with `n`
  significant digits and a base-10 exponent `e` (the position of the first
  digit, so `value = 0.d1...dn * 10^(e+1)`):
  - if `-6 <= e < 21`, use plain decimal notation with no trailing zeros and
    no trailing decimal point: `1`, `1.5`, `123.456`, `0.001`,
    `100000000000000000000`;
  - otherwise use scientific notation with one digit before the point:
    `1.2345678901234567e300`, `1e-7`, `1e21`;
  - the exponent has no `+` and no leading zeros; negative exponents keep the
    `-`;
  - the letter is lowercase `e`.
  This is the ECMAScript number-to-string rule, chosen for determinism
  (**rustblox choice**; S12 does not publish a number format).

#### Strings

- The input must be valid UTF-8; invalid bytes raise
  `JSONEncode: string is not valid UTF-8`.
- `"` becomes `\"`, `\` becomes `\\`.
- U+0008, U+0009, U+000A, U+000C and U+000D use `\b`, `\t`, `\n`, `\f`,
  `\r`.
- Other code points below U+0020 use `\u00xx` with lowercase hex.
- All other code points are emitted as their UTF-8 bytes. `/` is not escaped;
  non-ASCII is not escaped.

#### Buffers

- A buffer is limited to 50 MiB (52,428,800 bytes) of raw content. Larger
  buffers raise `JSONEncode: buffer exceeds the 50 MiB limit`.
- A buffer encodes as the marker object
  `{"m":null,"t":"buffer","zbase64":"<text>"}`. `<text>` is standard padded
  base64 of a zstd frame of the raw bytes. The zstd frame must pledge its
  content size. The compression level is 3 for determinism, but a decoder
  accepts any valid zstd frame.
- The exact compressed bytes are not fixed by this spec because zstd output
  depends on the library version; a round trip must return the original
  bytes. See 13 item 36.
- The marker keys sort as `m`, `t`, `zbase64`.

#### Structural limits and errors

- Nesting depth is limited to 400 open arrays/objects. The 401st raises
  `JSONEncode: table nesting exceeds 400`.
- A cyclic table raises `JSONEncode: cyclic table`.
- A non-string, non-number key raises `JSONEncode: invalid table key type`.
- A function, thread, userdata, instance, enum or other unsupported value
  raises `JSONEncode: unsupported value type <type>`.
- Top-level nil raises `JSONEncode: input may not be nil`.

### 8.3 `JSONDecode`

`HttpService:JSONDecode(input)` accepts one complete JSON text, optionally
surrounded by RFC 8259 whitespace. It returns a Luau value.

#### Grammar

- The input must be valid UTF-8. A byte-order mark (U+FEFF) at the start is
  invalid. Invalid UTF-8 raises
  `JSONDecode: invalid UTF-8 at byte <n>`.
- The accepted grammar is RFC 8259: `null`, `true`, `false`, numbers, strings,
  arrays and objects. Comments, trailing commas, single quotes, unquoted keys,
  leading `+`, leading zeros, hexadecimal numbers, `NaN`, `Infinity` and
  control characters inside strings are invalid.
- Nesting depth is 400; deeper input raises
  `JSONDecode: nesting exceeds 400 at byte <n>`.
- Trailing non-whitespace after the value is invalid.
- Empty or whitespace-only input raises
  `JSONDecode: unexpected end of input`.

#### Mapping to Luau

| JSON | Luau |
|---|---|
| `null` | nil |
| `true` / `false` | boolean |
| number | binary64 number |
| string | string |
| array | table with keys `1..n`, except that `null` elements create holes and consume an index |
| object | table with string keys |
| buffer marker (8.3) | buffer |

- An object key is always a string, including `"1"` and `"1.5"`. S12 states
  that keys are strings or numbers and that string keys are ignored when both
  occur; the original mechanism is not specified, so rustblox always keeps
  object keys as strings (**rustblox choice**; see 13).
- A duplicate object key uses the last value. `null` object values are
  omitted, so a key whose value is `null` is absent.
- A `null` array element is omitted from the table but still occupies its
  index; `[1,null,3]` decodes to a table with keys 1 and 3.
- Top-level `null` returns nil.
- Top-level scalars are accepted. `JSONDecode("\"x\"")` returns `"x"`;
  `JSONDecode("1")` returns 1.
- Numbers follow the RFC grammar and are rounded to the nearest binary64.
  Values whose exact magnitude exceeds the finite binary64 range raise
  `JSONDecode: number out of range at byte <n>`. Underflow to zero is allowed.
  `-0` decodes as negative zero.

#### Strings and surrogates

- Escapes: `\" \\ \/ \b \f \n \r \t \uXXXX`.
- A `\uXXXX` high surrogate U+D800-U+DBFF must be immediately followed by
  `\uDC00`-`\uDFFF`; the pair becomes one code point. A lone or reversed
  surrogate raises
  `JSONDecode: invalid surrogate pair at byte <n>`.
- Unescaped code points U+0000-U+001F raise
  `JSONDecode: control character in string at byte <n>`.

#### Marker objects

After an object is decoded, rustblox checks for the numeric and buffer
markers. The object's opening-brace byte offset is kept for errors.

Numeric marker:

- no keys other than `m`, `t` and `v`;
- `m` absent (a decoded `null` is absent) or, if present, the value nil
  (which cannot be observed);
- `t == "numeric"`;
- `v` equal to the string `"inf"`, `"-inf"` or `"NaN"`.

The object is replaced by the corresponding number (`inf`, `-inf`, `NaN`).
Any extra key, a non-matching `t`, or any other `v` leaves it as a normal
table. This is the inverse of 8.2 and follows F4. A user-supplied JSON object
that happens to match this shape is indistinguishable from the marker; see 13.

Buffer marker:

- no keys other than `m`, `t` and `zbase64`;
- `m` absent;
- `t == "buffer"`;
- `zbase64` is a string.

The string is base64-decoded, then zstd-decompressed. The decompressed content
must be at most 50 MiB. The object is replaced by a buffer with those bytes.
Invalid base64, an invalid zstd frame, a frame without a pledged content size,
or output above 50 MiB raises:

```
JSONDecode: invalid buffer at byte <n>
```

where `<n>` is the opening brace of the object. The published marker form is
`{"m":null,"t":"buffer","zbase64":"..."}` (F5). Extra keys, a nil `zbase64`,
or a non-string value leave the object as a normal table.

#### Error string

All parse errors use:

```
JSONDecode: <reason> at byte <n>
```

where `<n>` is the 1-based byte offset of the first offending byte. Input that
ends early uses the offset one past the last byte. The reason texts are listed
in 8.9.

### 8.4 `GenerateGUID`

```
HttpService:GenerateGUID(wrapInCurlyBraces?) -> string
```

- `wrapInCurlyBraces` defaults to true (S12).
- The result is a version-4 UUID in canonical lowercase text:
  `xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`, where `y` is one of `8`, `9`, `a`,
  `b` (RFC 4122 variant 1). It is 36 characters without braces.
- With `true`, the result is `{...}` and is 38 characters.
- In test mode the 122 random bits come from a deterministic stream seeded by
  `--seed`. The stream MUST NOT repeat a UUID within one process; a 128-bit
  counter mixed with the seed is sufficient. Interactive mode uses the host's
  cryptographic RNG.
- The function works whether or not HTTP requests are enabled.

Format examples:

```
db454790-7563-44ed-ab4b-397ff5df737b
{94b717b2-d54f-4340-a504-bd809ef5bf5c}
```

### 8.5 `UrlEncode`

```
HttpService:UrlEncode(input) -> string
```

- The input is treated as UTF-8 bytes.
- Every byte in `A-Z`, `a-z`, `0-9`, `-`, `_`, `.` and `~` is emitted
  unchanged (RFC 3986 unreserved set).
- Every other byte is emitted as `%` followed by two uppercase hexadecimal
  digits.
- Space is `%20`, never `+`.
- Empty input returns the empty string.
- The UTF-8 bytes of a non-ASCII code point are encoded individually; `é`
  (C3 A9) becomes `%C3%A9`.
- This follows the S12 prose, not its contradictory sample (section 2.3).

### 8.6 `RequestAsync`

```
HttpService:RequestAsync(requestOptions: table) -> responseTable
```

#### Request validation

`requestOptions` must be a table. Recognised keys:

| Key | Type | Required | Default | Rule |
|---|---|:---:|---|---|
| `Url` | string | yes | — | absolute `http://` or `https://` URL; other schemes raise |
| `Method` | string | no | `GET` | `GET`, `HEAD`, `POST`, `PUT`, `DELETE`, `OPTIONS`, `TRACE`, `PATCH`; case-insensitive, stored uppercase |
| `Headers` | table | no | `{}` | string keys to string values; names case-insensitive |
| `Body` | string | no | `""` | not allowed with `GET` or `HEAD` |
| `Compress` | `Enum.HttpCompression` | no | `None` | `None` or `Gzip` |
| `Timeout` | integer | no | 30 | `1..30` seconds; 0 or above 30 raises |

Unknown keys are ignored (**rustblox choice**). A wrong type for a known key
raises `HttpService: invalid request option <name>`.

Header rules:

- Header names are sent lowercase. `Content-Length`, `User-Agent` and
  `Roblox-Id` cannot be supplied; they are ignored with a reported warning,
  not an error (**rustblox choice**).
- `Headers` values must be strings. Duplicate names differing only by case
  are merged with the last value.
- `Content-Type` may be supplied directly.
- `x-api-key` may be a `Secret`; its real value is used for the wire request
  and never printed.

#### Execution

- The two gates (8.1) are checked first, then the options table, method and
  body, then the URL. This order is fixed so tests observe the same error when
  several things are wrong.
- The URL must be absolute, use `http` or `https`, contain no userinfo, and
  have a host. Ports below 1024 except 80 and 443 are refused, and port 1194 is
  refused (S9). A refused URL raises
  `HttpService: URL is not allowed: <url>`.
- Redirects are not followed. A 3xx response is returned as an ordinary
  response with `Success = false`. This is a **rustblox choice**.
- `Compress = Gzip` gzips the request body and sets
  `Content-Encoding: gzip`. A gzipped response is always decompressed
  transparently, whether or not the request set `Compress`.
- The default timeout is 30 seconds of wall time. In test mode no socket is
  opened, so a network call always raises the host-disabled error.
- The request body and response body are byte strings; no charset conversion
  is performed.

#### Response

A successful round trip returns a table with exactly:

| Key | Type | Value |
|---|---|---|
| `Success` | boolean | true iff `200 <= StatusCode <= 299` |
| `StatusCode` | integer | HTTP status |
| `StatusMessage` | string | reason phrase from the response, or the standard reason for the status |
| `Headers` | table | lowercased header names to string values; repeated headers joined with `", "` |
| `Body` | string | raw response bytes; empty string for `HEAD` |

A `4xx` or `5xx` response is not an error; `pcall` succeeds and `Success` is
false. Timeouts, DNS failures, TLS failures, connection resets and malformed
responses raise:

```
HttpService: request failed: <reason>
```

where `<reason>` is the underlying error text. The exact text is not fixed
beyond the prefix (**rustblox choice**).

#### Request limit

Each process has a token bucket of 500 external requests per minute with
capacity 500, refilled by the 5.13 algorithm. A request that would exceed it
raises:

```
HttpService: requests exceeded the limit of 500 requests per minute
```

Open Cloud requests are not implemented, so the separate 2,500/min budget of
S9 does not apply.

### 8.7 `GetAsync` and `PostAsync`

```
HttpService:GetAsync(url, nocache?, headers?) -> string
HttpService:PostAsync(url, data, contentType?, compress?, headers?) -> string
```

- `GetAsync` is equivalent to `RequestAsync { Url = url, Method = "GET",
  Headers = headers }` and returns the response `Body`. `nocache` is accepted
  and has no effect because the local engine implements no response cache.
  This is a **rustblox choice**.
- `PostAsync` is equivalent to `RequestAsync { Url = url, Method = "POST",
  Body = data, Headers = headers, Compress = Gzip if compress else None }`
  and returns the response `Body`. The `Content-Type` header is set from
  `contentType`:

  | Enum | Header |
  |---|---|
  | `ApplicationJson` (default) | `application/json` |
  | `ApplicationXml` | `application/xml` |
  | `ApplicationUrlEncoded` | `application/x-www-form-urlencoded` |
  | `TextPlain` | `text/plain` |
  | `TextXml` | `text/xml` |

- Both methods require the same gates as `RequestAsync` and raise the same
  errors. They never return the status code; a non-2xx response still returns
  its body. A caller that needs `Success` or `StatusCode` uses
  `RequestAsync`.

### 8.8 Interaction with DataStore

DataStore value sizes and encoding use the same canonical JSON encoder as
8.2, including the special-number marker objects. A DataStore value that
contains `inf` therefore occupies the marker object's bytes (44 bytes for
`inf` including quotes, without surrounding structure) rather than the three
bytes of the old non-standard literal. This is observable through the 4 MiB
limit and the `ValueTooLarge` boundary. A buffer is stored as its
`t = "buffer"` marker, so its stored size is the base64/zstd text plus the
marker keys, not the raw byte count; the 50 MiB buffer limit is checked
before that encoding.

### 8.9 HTTP and JSON error reference

| Situation | Error string |
|---|---|
| `HttpEnabled` false | `HttpService: HTTP requests are not enabled.` |
| host flag off | `HttpService: HTTP requests are disabled by the host.` |
| client network call | `HttpService: HTTP requests can only be made from the server` |
| request options not a table | `HttpService: request options must be a table` |
| missing/invalid URL | `HttpService: invalid Url` |
| unsupported scheme | `HttpService: URL scheme must be http or https` |
| disallowed port | `HttpService: URL is not allowed: <url>` |
| body with GET/HEAD | `HttpService: Body is not allowed for GET or HEAD` |
| unsupported method | `HttpService: unsupported Method <name>` |
| bad timeout | `HttpService: Timeout must be between 1 and 30` |
| timeout/connection failure | `HttpService: request failed: <reason>` |
| request budget | `HttpService: requests exceeded the limit of 500 requests per minute` |
| encode unsupported value | `JSONEncode: unsupported value type <type>` |
| encode cycle | `JSONEncode: cyclic table` |
| encode invalid key | `JSONEncode: invalid table key type` |
| encode depth | `JSONEncode: table nesting exceeds 400` |
| encode invalid UTF-8 | `JSONEncode: string is not valid UTF-8` |
| encode top-level nil | `JSONEncode: input may not be nil` |
| encode buffer too large | `JSONEncode: buffer exceeds the 50 MiB limit` |
| decode invalid buffer | `JSONDecode: invalid buffer at byte <n>` |
| decode invalid UTF-8 | `JSONDecode: invalid UTF-8 at byte <n>` |
| decode syntax | `JSONDecode: invalid JSON at byte <n>: <reason>` |
| decode depth | `JSONDecode: nesting exceeds 400 at byte <n>` |
| decode bad surrogate | `JSONDecode: invalid surrogate pair at byte <n>` |
| decode control character | `JSONDecode: control character in string at byte <n>` |
| decode number range | `JSONDecode: number out of range at byte <n>` |
| decode early end | `JSONDecode: unexpected end of input` |

## 9. TeleportService

### 9.1 Access and emulated surface

`TeleportService` is a server-side service for initiating teleports and a
client-side service for teleport settings and arrival data.

| Member | Side | Local support |
|---|---|---|
| `TeleportAsync(placeId, players, options?)` | server | full local policy |
| `Teleport(placeId, player, data?, gui?)` (deprecated) | client | maps to `TeleportAsync` in local policy |
| `TeleportToPlaceInstance`, `TeleportToPrivateServer`, `TeleportToSpawnByName`, `TeleportPartyAsync` | server | maps to `TeleportAsync` with the matching routing field |
| `ReserveServerAsync`, `ReserveServer` (deprecated) | server | local reserved-server registry |
| `GetPlayerPlaceInstanceAsync` | server | local server registry |
| `GetLocalPlayerTeleportData` | client | arrival payload |
| `GetArrivingTeleportGui` | client | returns the object supplied with the arrival, or nil |
| `GetTeleportSetting`, `SetTeleportSetting` | client | per-player in-memory map |
| `TeleportCancel` | server | cancels a queued, not yet started teleport |
| `TeleportSwitchServer`, `TeleportReconnect` | server | maps to `TeleportAsync` against the same place |
| `PromptExperienceDetails*`, `TeleportTrustedBackForth`, history methods | either | not implemented; raise |
| `CustomizedTeleportUI` property | either | deprecated; reads and writes are accepted and ignored |

### 9.2 Offline policy

The host setting `--teleport-policy` selects one of two behaviours. Both the
deny default and the local manifest mechanism are a **rustblox choice**; the
original service always requires Roblox's backend.

**`deny` (default).** No teleport ever happens. Every initiating method
(`TeleportAsync`, `Teleport`, `TeleportToPlaceInstance`,
`TeleportToPrivateServer`, `TeleportToSpawnByName`, `TeleportPartyAsync`,
`ReserveServerAsync`, `ReserveServer`, `TeleportSwitchServer`,
`TeleportReconnect`) raises:

```
TeleportService: teleports are disabled in the local engine
```

`TeleportInitFailed` is not fired because the failure is synchronous and the
request never entered the queue. `GetPlayerPlaceInstanceAsync` raises the same
error. `GetTeleportSetting`/`SetTeleportSetting` and
`GetLocalPlayerTeleportData` still work.

**`local`.** Teleports are allowed only between places listed in the local
manifest and only within one universe. The manifest is user-supplied JSON:

```json
{
  "format": 1,
  "universe_id": 1,
  "start_place_id": 1,
  "places": {
    "1": { "file": "places/start.rbxl", "spawns": ["SpawnLocation"] },
    "2": { "file": "places/lobby.rbxl", "spawns": ["SpawnLocation", "VIP"] }
  }
}
```

- A place id not in `places` is `Enum.TeleportResult.GameNotFound`.
- A `spawnName` that is not listed for the destination is a preflight error
  (9.3); omitting it uses the first spawn.
- Teleporting into the same place is allowed and starts a fresh local server.
- The local engine never contacts Roblox, so `TeleportData` and the arrival
  payload are only as trustworthy as the local handoff file.

### 9.3 Validation and preflight errors

`TeleportAsync(placeId, players, options?)`:

- must run on the server; a client call raises
  `TeleportAsync called from Client`;
- `placeId` must be an integer >= 0, otherwise
  `TeleportAsync: invalid placeId`;
- `players` must be a non-empty array of at most 50 `Player` instances,
  each currently in `Players`, with no duplicates, otherwise
  `TeleportAsync: players must be a non-empty array of Player instances`
  (more than 50 uses
  `TeleportAsync: no more than 50 players can be teleported at once.`);
- `options` must be nil or a `TeleportOptions`; another value raises
  `TeleportAsync: TeleportOptions not of correct type`;
- at most one of `ReservedServerId`, `VipServerId`,
  `ReservedServerAccessCode`, `ShouldReserveServer` and `ServerInstanceId`
  may be set; more than one raises
  `TeleportAsync: incompatible teleport options`;
- `TeleportData` is read with `TeleportOptions:GetTeleportData()` and is
  serialised with canonical JSON. An unserialisable value raises
  `TeleportAsync: teleport data is not serializable`.

The deprecated methods apply the same rules to their matching argument lists.
`Teleport` is client-only and permitted only for the local player; it raises
for another player. `TeleportToPrivateServer` requires a reserved access code;
`TeleportToPlaceInstance` requires a non-empty instance id.

Preflight failures raise and do not start a teleport. Failures discovered
after preflight (unknown place, unauthorized code, flooded, already
teleporting, destination full) are reported asynchronously in 9.6.

### 9.4 Successful teleport lifecycle

1. `TeleportAsync` returns immediately:
   - if `options` contains `ShouldReserveServer`, a `TeleportAsyncResult`
     whose `ReservedServerAccessCode` and `PrivateServerId` identify the newly
     reserved server;
   - if `options` contains `ReservedServerId`, `ReservedServerAccessCode` or
     `VipServerId`, a `TeleportAsyncResult` with the resulting
     `PrivateServerId` and an empty reserved access code unless one was
     allocated;
   - otherwise `nil`.
2. The request is queued in the server. At the end of the **simulation
   group**, after `PostSimulation` and before the Heartbeat delivery pass of
   the same frame, the server:
   - removes the listed players from `Players` in `PlayerAdded` order;
   - fires `Players.PlayerRemoving` for each with the normal exit reason;
   - writes `<data-dir>/teleport/pending/<guid>.json` containing the
     destination place, spawn, universe, reserved/private server ids, the
     serialised teleport data, source place id, source job id, the player
     list and the custom loading screen reference (or nil);
   - fires `TeleportService.TeleportInProgress` once per player with
     `(player, teleportInfo)`, where `teleportInfo` has `PlaceId`,
     `SpawnName`, `TeleportData`, `ReservedServerId`, `VipServerId` and
     `ServerInstanceId` keys; absent routing values are `nil`.
3. The host starts the destination place as a new local server. It reads the
   pending file, creates the listed players, and each arriving player has a
   join data table whose `TeleportData` key is the decoded payload. On a
   client, `GetLocalPlayerTeleportData()` returns the same value and
   `LocalPlayerArrivedFromTeleport` fires once with `(loadingGui, dataTable)`.
   The pending file is deleted after the destination consumes it.
4. A single-process host that cannot load a second place MUST still perform
   steps 1-2 and leave the pending file for the next `player` run. This is a
   **rustblox choice** that keeps the observable state faithful; see 13.

`TeleportPartyAsync` follows the same path but returns a party id string
(`party-<16 hex>`) instead of a result object. `TeleportAsync` with a group is
the preferred form.

### 9.5 Reserved servers, VIP servers and server instances

- `ReserveServerAsync(placeId)` returns `(accessCode, privateServerId)`:
  - `accessCode` is `reserved-` followed by 32 lowercase hex characters;
  - `privateServerId` is a version-4 UUID without braces;
  - the pair and its place are stored in
    `<data-dir>/teleport/reserved/<enc(code)>.json`;
  - repeating the call for the same place creates a new pair; reusing a code
    routes to the existing private server.
- `TeleportOptions.ReservedServerId` is the developer-generated id. The first
  teleport with a new id creates the local server; later teleports with the
  same id route to it. In the local engine the id itself is the private-server
  identity, and the result's `PrivateServerId` is that id.
- `TeleportOptions.ReservedServerAccessCode` is the code returned by
  `ReserveServerAsync`; an unknown or expired code is `Unauthorized`.
- `TeleportOptions.VipServerId` must match a private-server id present in the
  local manifest; otherwise `Unauthorized`. The local engine does not sell VIP
  servers; this is an offline-policy limitation.
- `TeleportOptions.ServerInstanceId` must match a server registered in
  `<data-dir>/teleport/servers.json`; otherwise `GameNotFound`.
- `TeleportOptions.ForcePublicServer` is accepted and ignored because the
  local engine has no VIP inference.

### 9.6 Asynchronous failures

If a queued teleport fails before the players are removed, the server fires,
at the next Heartbeat:

```
TeleportService.TeleportInitFailed(player, teleportResult, errorMessage,
    placeId, teleportOptions)
```

once per listed player, in `PlayerAdded` order. The players stay in the
server. Mapping:

| Cause | `TeleportResult` | `errorMessage` |
|---|---|---|
| place not in manifest | `GameNotFound` (2) | `destination place is not available locally` |
| no free slot for a new server | `GameFull` (4) | `destination server is full` |
| unknown reserved/VIP code | `Unauthorized` (5) | `invalid private server code` |
| player already has a queued teleport | `IsTeleporting` (7) | `player is already teleporting` |
| more than 10 teleport requests in 60,000 ms for the server | `Flooded` (6) | `teleport request rate exceeded` |
| any other local failure | `Failure` (1) | a short diagnostic |

The 10-per-minute flood limit is a **rustblox choice**. A failed request
consumes one rate slot. `TeleportInitFailed` is also the event used by the
deprecated client `Teleport` path.

`TeleportCancel` clears the queued request for the calling server. Players who
have already been removed cannot be cancelled. Calling it with no queued
request is a no-op.

### 9.7 Teleport settings and arrival data

- `SetTeleportSetting(key, value)` stores a per-player value in process
  memory. `GetTeleportSetting(key)` returns it or nil.
- Settings are visible only to the local player on a client. A server call
  raises `TeleportService: teleport settings are client-only.`
- Settings survive a local teleport within one process and are discarded when
  the process exits. This matches S12's "stored locally" description.
- `GetLocalPlayerTeleportData` on a server returns nil; on a client with no
  arrival payload it returns nil.
- `GetArrivingTeleportGui` returns the `customLoadingScreen` value carried in
  the pending file, or nil. The local engine does not parent it into
  `CoreGui`; that UI behaviour is out of scope.

### 9.8 `GetPlayerPlaceInstanceAsync`

```
TeleportService:GetPlayerPlaceInstanceAsync(userId) -> currentInstance,
    errorMessage, placeId, instanceId
```

- Server-only.
- Reads `<data-dir>/teleport/servers.json`. A live entry is
  `{ job_id, place_id, universe_id, players: [userId, ...], started_ms,
  heartbeat_ms }`. An entry whose `heartbeat_ms` is older than 60,000 ms of
  service time is considered dead and is ignored.
- If the user is found: returns `(false, "", placeId, jobId)`; if the user is
  in the current server it returns `(true, "", placeId, jobId)`.
- If the user is not found: raises
  `GetPlayerPlaceInstanceAsync: player is not in a local server`.
- In `deny` mode it raises the 9.2 policy error instead.

The local registry is updated at Heartbeat and removed during shutdown.

### 9.9 Teleport errors

| Situation | Error string |
|---|---|
| policy deny | `TeleportService: teleports are disabled in the local engine` |
| client call to a server method | `TeleportAsync called from Client` |
| invalid place id | `TeleportAsync: invalid placeId` |
| bad player list | `TeleportAsync: players must be a non-empty array of Player instances` |
| more than 50 players | `TeleportAsync: no more than 50 players can be teleported at once.` |
| wrong options type | `TeleportAsync: TeleportOptions not of correct type` |
| conflicting routing fields | `TeleportAsync: incompatible teleport options` |
| serialisation of teleport data | `TeleportAsync: teleport data is not serializable` |
| server-only settings | `TeleportService: teleport settings are client-only.` |
| unknown player lookup | `GetPlayerPlaceInstanceAsync: player is not in a local server` |

## 10. MarketplaceService

### 10.1 Access and the emulated surface

`MarketplaceService` is available on both sides. `ProcessReceipt` and
`BindReceiptHandler` are server-only; assigning `ProcessReceipt` from a client
raises `MarketplaceService: ProcessReceipt can only be set from the server`.

The local engine implements:

| Member | Support |
|---|---|
| `GetProductInfo`, `GetProductInfoAsync` | local catalogue |
| `GetDeveloperProductsAsync` | pages over the catalogue |
| `UserOwnsGamePassAsync` | catalogue ownership |
| `PlayerOwnsAssetAsync`, `PlayerOwnsBundleAsync` | catalogue ownership |
| `PromptProductPurchase`, `PromptGamePassPurchase`, `PromptPurchase`, `PromptBundlePurchase` | local prompt flow |
| `ProcessReceipt`, `BindReceiptHandler` | local receipt flow |
| `PromptPremiumPurchase`, `PromptRobloxSubscriptionPurchase`, `PromptSubscriptionPurchase`, `PromptBulkPurchase`, `PromptCancelSubscription`, `PromptVIPServerPurchase` | recorded locally; close with no purchase per 10.7 |
| `PromptRobuxTransferAsync`, collectibles/native prompts, `OpenShop` | unsupported; raises per 10.7 |
| `IsPurchaseSimulated`, `ClearProductInfoCaches`, `PlayerCanMakePurchases` | host-only or no-op |

### 10.2 Offline policy

The host setting `--marketplace-policy` selects a behaviour. Both the deny
default and the local catalogue are a **rustblox choice**; no real currency,
purchase or receipt ever leaves the machine.

**`deny` (default).** No purchase can complete and no Robux exists.

- Every `Prompt*` method validates its arguments, returns immediately and
  schedules the corresponding `*Finished` event with a failure value at the
  next Heartbeat. No receipt is created and no balance changes.
- `GetProductInfo`/`GetProductInfoAsync` raise
  `MarketplaceService: product information is not available offline (id <id>)`.
- `UserOwnsGamePassAsync` returns false; `PlayerOwnsAssetAsync` and
  `PlayerOwnsBundleAsync` return false.
- `GetDeveloperProductsAsync` returns a finished, empty pages object.
- `ProcessReceipt` may be assigned; it is never called.

**`local`.** Products, passes and simulated balances come from a
user-supplied catalogue. The catalogue is read-only; purchases and receipts
are written to `<data-dir>/marketplace/receipts.json`.

```json
{
  "format": 1,
  "universe_id": 1,
  "purchase_mode": "auto",
  "robux": { "1234": 500 },
  "products": {
    "100": {
      "name": "100 Coins",
      "description": "Adds 100 coins.",
      "price": 10,
      "is_for_sale": true,
      "icon_asset_id": 0
    }
  },
  "game_passes": {
    "456": {
      "name": "VIP",
      "description": "VIP access.",
      "price": 25,
      "is_for_sale": true,
      "icon_asset_id": 0
    }
  },
  "ownership": { "1234": [456] }
}
```

`purchase_mode` is `auto` or `deny`; `auto` approves a prompt when the player
has enough simulated Robux. The default in a catalogue that omits the field is
`deny`. There is no real money, no Roblox fee and no cross-experience sale.

### 10.3 Product information

`GetProductInfoAsync(assetId, infoType?)`:

- `infoType` defaults to `Enum.InfoType.Asset`.
- The catalogue is searched by `infoType`:
  - `Product`: `products[assetId]`;
  - `GamePass`: `game_passes[assetId]`;
  - `Asset`, `Bundle`, `Subscription`: not supported offline; raise
    `MarketplaceService: infoType <name> is not available offline`.
- An unknown id raises `MarketplaceService: product <id> not found`.
- The returned dictionary has at least:

| Key | Value |
|---|---|
| `Name` | catalogue name |
| `Description` | catalogue description or nil |
| `PriceInRobux` | catalogue price |
| `IsForSale` | catalogue flag |
| `IsPublicDomain` | false |
| `TargetId` | the requested id |
| `ProductId` | present only for `InfoType.Product` |
| `Creator` | `{ CreatorType = "User", CreatorTargetId = 1, Name = "local", Id = 1 }` |

Additional keys from S12 may be omitted; the local engine never invents
prices. `GetProductInfo` is an alias and emits the same result. No network
call and no cache is used.

`GetDeveloperProductsAsync()` returns a `Pages` object whose entries have
`Name`, `Description`, `PriceInRobux`, `ProductId` and `IconImageAssetId`
(zero when absent). `IsFinished` is true after the first page.

`UserOwnsGamePassAsync(userId, gamePassId)`:

- returns true when `ownership[userId]` contains `gamePassId` or the receipt
  log records a granted purchase for that pair;
- returns false otherwise;
- never raises for an unknown user or pass in `local` mode; in `deny` mode it
  returns false without consulting a catalogue.

`PlayerOwnsAssetAsync` and `PlayerOwnsBundleAsync` follow the same rule using
an `assets`/`bundles` map if present in the catalogue; without those maps they
return false.

### 10.4 Purchase prompts

A prompt is accepted from a server `Script` for any player, or from a client
for the local player. Invalid arguments raise a type error. Only one prompt
per player may be open; a second `Prompt*` before the first resolves is
ignored, with no event and no error (S12's prompt behaviour).

At the next Heartbeat the prompt resolves:

1. The player must still be in the server and have a simulated balance.
2. If `purchase_mode` is not `auto`, the item is not for sale, or the balance
   is below `price`, the prompt fails. Fire the corresponding `*Finished`
   event with `false`, charge nothing and create no receipt.
3. Otherwise deduct `price` from the player's balance, assign a receipt
   `PurchaseId`, append an unresolved receipt record, and fire the
   `*Finished` event with `true`.

Events and arguments:

| Prompt | Finished event | Failure value |
|---|---|---|
| `PromptProductPurchase` | `PromptProductPurchaseFinished(userId, productId, isPurchased)` | `isPurchased = false` |
| `PromptGamePassPurchase` | `PromptGamePassPurchaseFinished(player, gamePassId, wasPurchased)` | `wasPurchased = false` |
| `PromptPurchase` | `PromptPurchaseFinished(player, assetId, isPurchased)` | `isPurchased = false` |
| `PromptBundlePurchase` | `PromptBundlePurchaseFinished(player, bundleId, wasPurchased)` | `wasPurchased = false` |
| `PromptPremiumPurchase` | `PromptPremiumPurchaseFinished()` | no argument |

`PromptProductPurchaseFinished` is informational only. S11 explicitly warns
that it is not proof of a granted purchase; the authoritative path is
`ProcessReceipt` (10.5).

For a game pass that is already owned, the local engine fires
`PromptGamePassPurchaseFinished(..., false)` and charges nothing. This is a
**rustblox choice**; it avoids a double charge in the simulated balance.

### 10.5 Receipts and `ProcessReceipt`

When a product prompt succeeds, the local engine appends a receipt:

```json
{
  "purchase_id": "purchase-00000001",
  "player_id": 1234,
  "product_id": 100,
  "place_id_where_purchased": 1,
  "currency_spent": 10,
  "currency_type": 1,
  "status": "open",
  "created_ms": 1735689600000
}
```

`purchase_id` is `purchase-` followed by a zero-padded 8-digit per-universe
sequence. `currency_type` is `Enum.CurrencyType.Robux` (1).

The `receiptInfo` table passed to a handler or to `ProcessReceipt` has:

| Key | Type |
|---|---|
| `PurchaseId` | string |
| `PlayerId` | number |
| `ProductId` | number |
| `PlaceIdWherePurchased` | number |
| `CurrencySpent` | number |
| `CurrencyType` | `Enum.CurrencyType.Robux` |

`ProcessReceipt` rules:

- It is a callback property, not a function. Assigning a function stores it;
  assigning nil clears it. A second non-nil assignment replaces the previous
  one in the local engine; the real engine documents "only set once", and the
  replacement is a **rustblox choice**.
- It is invoked for every open receipt while the buyer is present: at the
  moment the purchase resolves, and again whenever the buyer joins the server.
  There is no timer. When several receipts are open, their relative order is
  the receipt sequence order (deterministic; S14 says the real order is not
  deterministic).
- The callback runs in its own script thread and may yield for as long as the
  server lives (S14). Its result is accepted when it returns.
- `Enum.ProductPurchaseDecision.PurchaseGranted` marks the receipt granted and
  removes it from the open list. The record stays in `receipts.json` with
  `"status": "granted"` so ownership and idempotency checks can still see it.
- `Enum.ProductPurchaseDecision.NotProcessedYet` leaves it open; it is retried
  on the next trigger. The purchase is never refunded.
- Any other return value raises
  `ProcessReceipt: must return Enum.ProductPurchaseDecision` in the callback
  thread and leaves the receipt open.
- An error in the callback leaves the receipt open and is reported through the
  normal script error path.
- If no `ProcessReceipt` and no matching bound handler exist, the receipt is
  auto-acknowledged (S14) and no Lua code is run.

`BindReceiptHandler(transactionType, handler, filter?)`:

- supported for `Enum.ReceiptType.DeveloperProduct`;
  `RobuxTransferSender`/`RobuxTransferReceiver` raise
  `BindReceiptHandler: receipt type is not available in the local engine`;
- a filtered handler matches only the listed `ProductId`s; a catch-all handler
  omits `filter`; a bound handler takes precedence over `ProcessReceipt`;
- duplicate filtered product ids or a second catch-all for the same receipt
  type raise `BindReceiptHandler: handler already registered`;
- the handler returns `Enum.ReceiptDecision.Processed` or
  `NotProcessedYet`; any other value is treated as `NotProcessedYet` and an
  error is reported;
- disconnecting the returned connection unregisters the handler;
- receipt info is the same table as `ProcessReceipt`.

Receipt idempotency is the script's responsibility: the engine may invoke a
handler more than once for the same `PurchaseId` (on redelivery or on a second
server if the same player is present there). S14 states the same guarantee.

### 10.6 Prompt concurrency and shutdown

- A prompt that is open when its player leaves is discarded without an event.
- A prompt that is open when shutdown starts is discarded; no `*Finished`
  fires after the shutdown sequence begins.
- Receipt callbacks are ordinary script threads. Shutdown does not wait for a
  yielded `ProcessReceipt` beyond the `BindToClose` timeout; the receipt stays
  open in `receipts.json`.

### 10.7 Prompts without a purchase backend and errors

The prompt kinds whose purchase UI has no local backend are recorded like the
catalogue prompts and obey the same one-open-prompt-per-player rule. The
client cannot show their platform UI, so each prompt closes at the next
Heartbeat without a purchase and fires its documented close event:

| Prompt | Close event |
|---|---|
| `PromptPremiumPurchase(player)` | `PromptPremiumPurchaseFinished()` (no arguments) |
| `PromptRobloxSubscriptionPurchase(user)` | `PromptRobloxSubscriptionPurchaseFinished(user, false)` |
| `PromptSubscriptionPurchase(user, subscriptionId)` | `PromptSubscriptionPurchaseFinished(user, subscriptionId, false)` |
| `PromptBulkPurchase(player, lineItems, options)` | `PromptBulkPurchaseFinished(player, Enum.MarketplaceBulkPurchasePromptStatus.Aborted, results)`; `results.RobuxSpent` is 0 and every item reports `Enum.MarketplaceItemPurchaseStatus.SystemError` |
| `PromptCancelSubscription(user, subscriptionId)` | none |
| `PromptVIPServerPurchase(player)` | none |

`PromptBulkPurchase` is server-only and validates the documented line-item
shape: at most 20 items, at most one `PurchaseOptions` entry per item, and no
`PurchaseOption.TimedOption`. `PromptRobuxTransferAsync` validates the sender,
the positive receiver id and the positive amount and then raises the
unsupported-method error because no Robux can move in the local engine.

These methods raise
`MarketplaceService: <method> is not available in the local engine.`:

`PromptCollectiblesPurchase`, `PromptCollectibleBundlePurchase`,
`PromptNativePurchase`, `PromptNativePurchaseWithContext`,
`PromptThirdPartyPurchase`, `OpenShop`, `PromptExperienceDetailsAsync`,
`RankProductsAsync`, `RecommendTopProductsAsync`,
`SignalClientPurchaseSuccess`, `SignalServerLuaDialogClosed` and the
`Signal*` test/admin methods.

The subscription, pass-ownership, price-level and Robux-transfer query
members (`GetPassOwnershipAsync`, `GetRobloxSubscriptionDetailsAsync`,
`GetSubscriptionProductInfoAsync`, `GetUserSubscriptionDetailsAsync`,
`GetUserSubscriptionPaymentHistoryAsync`, `GetUserSubscriptionStatusAsync`,
`GetUsersPriceLevelsAsync`, `CanUsersTransferRobuxAsync`) have no local
backend. Each validates its documented arguments and raises
`MarketplaceService:<method> requires the Roblox <service> service, which
this client does not have`.

| Situation | Error string |
|---|---|
| policy deny product info | `MarketplaceService: product information is not available offline (id <id>)` |
| unknown product | `MarketplaceService: product <id> not found` |
| unsupported info type | `MarketplaceService: infoType <name> is not available offline` |
| client sets `ProcessReceipt` | `MarketplaceService: ProcessReceipt can only be set from the server` |
| invalid `ProcessReceipt` return | `ProcessReceipt: must return Enum.ProductPurchaseDecision` |
| duplicate handler | `BindReceiptHandler: handler already registered` |
| unsupported receipt type | `BindReceiptHandler: receipt type is not available in the local engine` |
| unsupported prompt or method | `MarketplaceService: <method> is not available in the local engine.` |
| unavailable query backend | `MarketplaceService:<method> requires the Roblox <service> service, which this client does not have` |

## 11. BindToClose and shutdown

### 11.1 Registration

```
DataModel:BindToClose(callback)
RunService:BindToClose(callback)   -- deprecated alias
```

- `callback` must be a function; otherwise
  `BindToClose: callback must be a function`.
- Multiple callbacks may be registered. They share one list in registration
  order; the two methods are aliases for the same list.
- Registration after the shutdown sequence has begun raises
  `BindToClose: the server is already shutting down`.
- `callback` may take zero or one parameter. A function whose arity is at
  least one receives the `Enum.CloseReason` value; a zero-arity function is
  called with no arguments. A variadic function counts as accepting the
  parameter.
- The return value is ignored.

### 11.2 Invocation model

The public documentation says bound functions are called in parallel and the
server waits up to 30 seconds (S12). A single-threaded script host cannot run
them literally at the same time, so the local engine defines a deterministic
emulation:

1. All callbacks are started in registration order. Each runs until it
   returns, errors or yields.
2. Callback threads that yielded are kept in registration order and resumed
   round-robin at each subsequent scheduler turn until all have returned.
3. A callback that errors is reported through the script error path and is
   removed; the others continue.
4. `task.wait`, `task.delay`, `task.spawn`, signal dispatch and the deferred
   queue behave exactly as in `script-host.md`. `task.wait` inside a callback
   uses service time, which advances during the shutdown wait.
5. A callback may call `BindToClose` only before shutdown; during shutdown the
   call raises 11.1.
6. The wait budget is 30,000 ms of service time, measured from the start of
   the first callback. `--shutdown-timeout` overrides it; 0 means the
   callbacks are started and the wait expires immediately, so any callback
   that does not finish without yielding is cancelled.
7. When the budget expires, every callback thread still alive is cancelled
   and its remaining code does not run. Shutdown continues.

No Heartbeat, `PreSimulation`, `PostSimulation`, render or input phase runs
after the callbacks finish. The deferred queue is drained during callback
resumption, and the BindToClose point itself is the final resumption point of
`frame-pipeline.md`.

### 11.3 Close reasons

`Enum.CloseReason` values (T1):

| Value | Name | Local selection |
|---:|---|---|
| 0 | `Unknown` | fallback |
| 1 | `RobloxMaintenance` | test hook only |
| 2 | `DeveloperShutdown` | `player` stop, Ctrl-C, SIGTERM, a host-requested stop |
| 3 | `DeveloperUpdate` | place reload/update by the host |
| 4 | `ServerEmpty` | last player leaves while `--exit-on-empty` is set |
| 5 | `OutOfMemory` | test hook only |
| 6 | `Moderation` | test hook only |

Teleports are disabled while the reason is `Moderation`; a teleport attempted
in that window raises the 9.2 policy error. This mirrors S12's moderation
clause.

### 11.4 Shutdown order

The complete sequence, after the last ordinary frame:

1. The last Heartbeat of the frame completes.
2. The server enters `Closing`. New `PlayerAdded` events stop; new teleport
   requests are rejected; prompts stop resolving.
3. `BindToClose` callbacks start (11.2). DataStore, MemoryStore and
   MessagingService remain usable while the wait budget lasts.
4. Either all callbacks finish or the budget expires. At expiry, data-store
   operations begin failing with
   `401: Request failed. DataModel is inaccessible while the experience is shutting down.`
5. `Players.PlayerRemoving` fires for every remaining player, in
   `PlayerAdded` order. Each player is then removed; `ChildRemoved` follows.
6. Every script context is stopped, all connections are disconnected, and no
   further script code runs. Pending `ProcessReceipt` and messaging callbacks
   are abandoned.
7. The DataModel is destroyed. The host flushes and closes the data root:
   pending writes are atomic and already durable; the messaging cursors are
   written; the server's entry is removed from
   `teleport/servers.json`.
8. The process exits with status 0 for a normal close, 1 for a close caused by
   an unhandled host error, or the signal-derived status.

The order of steps 5 and 6 relative to `BindToClose` is a **rustblox choice**;
the public documentation does not publish a total order. The sequence keeps
`BindToClose` usable for saving data, as S12 recommends.

### 11.5 Service availability during shutdown

| Service | During the 30 s wait | After the wait / after step 6 |
|---|---|---|
| DataStoreService | reads and writes allowed | raises 401 |
| MemoryStoreService | reads and writes allowed | local calls stop, threads are cancelled |
| MessagingService | publish allowed; delivery continues at Heartbeat | no more delivery |
| HttpService | requests allowed if gates are open | no more requests |
| TeleportService | rejected (closing) | rejected |
| MarketplaceService | prompts rejected; open receipts may finish | callbacks abandoned |

### 11.6 Exit triggers

- `player run --frames N` runs the frame loop and then performs 11.4 with the
  host-selected reason.
- Ctrl-C and SIGTERM request a graceful close with `DeveloperShutdown`; a
  second signal terminates the process immediately.
- `--exit-on-empty` requests a close with `ServerEmpty` when the last player
  is removed for a reason other than a teleport.
- A host error or failed `BindToClose` callback does not abort the sequence;
  errors are reported and shutdown continues.

## 12. Test vectors

### 12.1 Harness and test-only controls

The vectors below assume:

- test mode, a fresh data root, `--budget-policy enforce` unless stated;
- `T0 = 1735689600000` (2025-01-01T00:00:00Z);
- one server unless stated; `p` is the player count;
- all calls are made from a server `Script` unless stated.

Test-only host controls (not script-visible, compiled out of release builds or
gated behind a non-default feature):

| Control | Effect |
|---|---|
| `advance_ms(n)` | advance service time by `n` without running script code |
| `set_player_count(n)` | change `p` for budget and quota formulas |
| `force_datastore_conflicts(key, n)` | before the next `n` compare-and-set writes to `key`, mutate the backend to `<attempt>-external` and report a conflict |
| `force_memorystore_conflicts(structure, key, n)` | the same for a memory-store item |
| `set_http_transport(fn)` | install a fake transport; no socket is opened |
| `set_clock_epoch_ms(n)` | change the clock origin before service start |
| `set_close_reason(e)` | choose the reason passed to `BindToClose` |
| `reset_services()` | wipe `datastores/`, `memorystore/`, `messaging/`, `teleport/` and receipts |

The conflict hooks make the retry vectors deterministic. They are the only
way a single-threaded host can produce a compare-and-set race.

### 12.2 JSON encode

Inputs are Luau values. The `expected` column is the exact UTF-8 output.

| ID | Input | Expected |
|---|---|---|
| J1 | `{}` | `[]` |
| J2 | `{1, 2, 3}` | `[1,2,3]` |
| J3 | `{a = 1}` | `{"a":1}` |
| J4 | `{b = 2, a = 1}` | `{"a":1,"b":2}` |
| J5 | `{1, 2, a = 3}` | `[1,2]` |
| J6 | `{[2] = "x"}` | `{"2":"x"}` |
| J7 | `{[1] = 1, [3] = 3}` | `{"1":1,"3":3}` |
| J8 | `{["10"] = 1, ["2"] = 2}` | `{"10":1,"2":2}` |
| J9 | `true` | `true` |
| J10 | `false` | `false` |
| J11 | `0` | `0` |
| J12 | `-0.0` | `0` |
| J13 | `1.0` | `1` |
| J14 | `1.5` | `1.5` |
| J15 | `1 / 3` | `0.3333333333333333` |
| J16 | `1e20` | `100000000000000000000` |
| J17 | `1e21` | `1e21` |
| J18 | `1e-6` | `0.000001` |
| J19 | `1e-7` | `1e-7` |
| J20 | `5e-324` | `5e-324` |
| J21 | `1.2345678901234567e300` | `1.2345678901234567e300` |
| J22 | `9007199254740993` | `9007199254740992` |
| J23 | `0/0` (NaN) | `{"m":null,"t":"numeric","v":"NaN"}` |
| J24 | `math.huge` | `{"m":null,"t":"numeric","v":"inf"}` |
| J25 | `-math.huge` | `{"m":null,"t":"numeric","v":"-inf"}` |
| J26 | `"\u{1}"` | `"\u0001"` |
| J27 | `"\u{8}\u{9}\u{A}\u{C}\u{D}"` | `"\b\t\n\f\r"` |
| J28 | `"a\"b\\c"` | `"a\"b\\c"` |
| J29 | `"é"` | `"é"` (raw UTF-8) |
| J30 | `"a/b"` | `"a/b"` (slash not escaped) |

Error vectors:

| ID | Input | Expected error |
|---|---|---|
| J31 | table containing itself | `JSONEncode: cyclic table` |
| J32 | `{[true] = 1}` | `JSONEncode: invalid table key type` |
| J33 | `{f = function() end}` | `JSONEncode: unsupported value type function` |
| J34 | `nil` | `JSONEncode: input may not be nil` |
| J35 | 401 nested arrays | `JSONEncode: table nesting exceeds 400` |
| J36 | 400 nested arrays | succeeds |
| J37 | string containing byte `0xFF` | `JSONEncode: string is not valid UTF-8` |
| J38 | 51 MiB buffer | `JSONEncode: buffer exceeds the 50 MiB limit` |

Buffer vectors:

| ID | Input | Expected |
|---|---|---|
| J39 | `buffer.fromstring("rustblox")` | an object with `m = nil`, `t = "buffer"` and a `zbase64` string; `JSONDecode` returns a buffer whose bytes are `rustblox` |
| J40 | `{"m":null,"t":"buffer","zbase64":"KLUv/SA8rQAAeEhlbGxvRnJvbVJvYmxveAEAijnr"}` | a buffer whose bytes are `"HelloFromRoblox"` repeated four times (F5) |

### 12.3 JSON decode

| ID | Input | Expected value |
|---|---|---|
| D1 | `[]` | empty table; re-encode is `[]` |
| D2 | `{}` | empty table; re-encode is `[]` |
| D3 | `{"a":1}` | table with `a = 1` |
| D4 | `[1,2,3]` | keys 1, 2, 3 |
| D5 | `null` | nil |
| D6 | `"x"` | `"x"` |
| D7 | `123` | `123` |
| D8 | `true` | `true` |
| D9 | `{"a":1,"a":2}` | table with `a = 2` |
| D10 | `{"1":"a"}` | key `"1"` (string) |
| D11 | `{"a":1,"1":2}` | keys `"a"` and `"1"` |
| D12 | `[1,null,3]` | keys 1 and 3 only (index 2 is a hole) |
| D13 | `{"a":null}` | empty table |
| D14 | `"\u00E9"` | `"é"` |
| D15 | `"\uD83D\uDE00"` | `"😀"` |
| D16 | `{"m":null,"t":"numeric","v":"inf"}` | `math.huge` |
| D17 | `{"t":"numeric","v":"NaN"}` | NaN |
| D18 | `{"m":null,"t":"numeric","v":"-inf"}` | `-math.huge` |
| D19 | `{"m":null,"t":"numeric","v":"Infinity"}` | table `{t = "numeric", v = "Infinity"}` |
| D20 | `{"m":1,"t":"numeric","v":"inf"}` | ordinary table, not a number |
| D21 | `{"m":null,"t":"numeric","v":"inf","x":1}` | ordinary table, not a number |
| D22 | `9007199254740993` | `9007199254740992` |
| D23 | `-0` | negative zero; re-encode is `0` |

Decode errors. `byte` is the 1-based offset.

| ID | Input | Expected error |
|---|---|---|
| D24 | `[1,]` | `JSONDecode: invalid JSON at byte 4: unexpected token` |
| D25 | `{"a":01}` | `JSONDecode: invalid JSON at byte 7: unexpected digit after leading zero` |
| D26 | `"abc` | `JSONDecode: unexpected end of input` |
| D27 | `[1]x` | `JSONDecode: invalid JSON at byte 4: trailing data` |
| D28 | `// comment` | `JSONDecode: invalid JSON at byte 1: unexpected token` |
| D29 | leading BOM then `{}` | `JSONDecode: invalid JSON at byte 1: unexpected token` |
| D30 | `"\uD800"` | `JSONDecode: invalid surrogate pair at byte 2` |
| D31 | `1e309` | `JSONDecode: number out of range at byte 1` |
| D32 | 401 nested arrays | `JSONDecode: nesting exceeds 400 at byte 401` |
| D33 | string byte `0xFF` | `JSONDecode: invalid UTF-8 at byte 2` |
| D34 | `"a` + U+0001 + `b"` | `JSONDecode: control character in string at byte 3` |
| D35 | empty string | `JSONDecode: unexpected end of input` |
| D36 | spaces only | `JSONDecode: unexpected end of input` |
| D37 | `{"a" 1}` | `JSONDecode: invalid JSON at byte 6: expected colon` |
| D38 | `{"m":null,"t":"buffer","zbase64":"not-base64!"}` | `JSONDecode: invalid buffer at byte 1` |

### 12.4 GUID and URL encoding

GUID:

| ID | Setup | Expected |
|---|---|---|
| G1 | default call | matches `^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$` |
| G2 | `GenerateGUID(false)` | 36 characters, no braces, same pattern |
| G3 | `GenerateGUID(true)` | 38 characters, first `{`, last `}`, inner pattern |
| G4 | injected RNG bytes `00 11 22 33 44 55 66 77 88 99 aa bb cc dd ee ff` | `00112233-4455-4677-8899-aabbccddeeff` |
| G5 | injected RNG all zeros | `00000000-0000-4000-8000-000000000000` |
| G6 | two runs with `--seed 0` | identical first 100 UUIDs |
| G7 | 10,000 calls in one run | all distinct |

`UrlEncode`:

| ID | Input | Expected |
|---|---|---|
| U1 | `""` | `""` |
| U2 | `"a b"` | `a%20b` |
| U3 | `"-_.~"` | `-_.~` |
| U4 | `"a+b&c=d"` | `a%2Bb%26c%3Dd` |
| U5 | `"é"` | `%C3%A9` |
| U6 | `"https://www.roblox.com/discover#/"` | `https%3A%2F%2Fwww.roblox.com%2Fdiscover%23%2F` |
| U7 | `"Je suis allé au cinéma."` | `Je%20suis%20all%C3%A9%20au%20cinema.` |

U6/U7 show the deliberate difference from S12's sample: the period is
unreserved and is not encoded, and the full UTF-8 sequence of `é` is encoded.
See 2.3 and 13 item 1.

### 12.5 DataStore versioning, metadata and cache

All calls use `GetDataStore("PlayerData")` with the default scope.

| Step | Time (ms after T0) | Call | Expected |
|---:|---:|---|---|
| 1 | 0 | `SetAsync("k", "a", {123}, opts{src="join"})` | `v0000000000000001-1735689600000` |
| 2 | 0 | `GetAsync("k")` | `"a"`, info Version v1, Created 1735689600000, Updated 1735689600000, UserIds `{123}`, Metadata `{src="join"}` |
| 3 | 600000 | `SetAsync("k", "b")` | same v1 |
| 4 | 600000 | `GetAsync("k")` | `"b"`, Created T0, Updated T0+600000 |
| 5 | 600000 | `GetVersionAsync("k", v1)` | `"b"`, Version v1 |
| 6 | 3600000 | `SetAsync("k", "c")` | `v0000000000000002-1735693200000` |
| 7 | 3600000 | `GetVersionAsync("k", v1)` | `"b"`, Created T0, Updated T0+600000, Version v1 |
| 8 | 3600000 | `ListVersionsAsync("k")` | `{v1@T0, v2@T0+3600000}`, both `IsDeleted = false` |
| 9 | 3600001 | `GetVersionAtTimeAsync("k", T0+1800000)` | `"b"`, Version v1 |
| 10 | 3600001 | `GetVersionAtTimeAsync("k", T0+1000)` | `"b"`, Version v1 (not `"a"`; same-hour writes overwrite) |
| 11 | 7200000 | `RemoveAsync("k")` | `"c"`, info v2 |
| 12 | 7200000 | `GetAsync("k")` | `nil, nil` |
| 13 | 7200000 | `GetVersionAsync("k", v3)` | `nil`, info Version v3, Created T0+7200000 |
| 14 | 7200000 | `ListVersionsAsync("k")` | v1, v2, v3; v3 `IsDeleted = true` |
| 15 | 1738285199999 | `ListVersionsAsync("k")` | v1, v2, v3 |
| 16 | 1738285200000 | `ListVersionsAsync("k")` | v2, v3; v1 purged at its supersede time plus 30 days |
| 17 | 1738288800000 | `ListVersionsAsync("k")` | empty; `ListKeysAsync` does not return `"k"` |
| 18 | 1738288800000 | `GetAsync("k")` | `nil, nil` |

The purge instants follow per-version retention: v1 was superseded at
`T0 + 3600000` and expires at `1738285200000` (T0 plus 30 days plus 1 hour);
v2 was superseded by the tombstone at `T0 + 7200000` and expires with the
tombstone at `1738288800000` (T0 plus 30 days plus 2 hours). Ties are
inclusive: at exactly the expiry instant the record is absent.

Ordered store vector:

| Step | Call | Expected |
|---:|---|---|
| 1 | `GetOrderedDataStore("Points")` | object |
| 2 | `SetAsync("Alex", 55)`, `SetAsync("Charley", 32)`, `SetAsync("Sydney", 68)` | each returns nil |
| 3 | `GetAsync("Alex")` | `55`, `nil` |
| 4 | `GetSortedAsync(false, 3):GetCurrentPage()` | Sydney 68, Alex 55, Charley 32 |
| 5 | `GetSortedAsync(false, 2)` then advance | page 1: Sydney, Alex, `IsFinished=false`; page 2: Charley, `IsFinished=true` |
| 6 | advance after page 2 | error `N/A: No pages to advance to.` |
| 7 | `GetSortedAsync(true, 50, 40, 60)` | Alex 55 only |
| 8 | `GetSortedAsync(false, 0)` | default page size 50 |
| 9 | `GetSortedAsync(false, 101)` | `106: PageSize must be within a predefined range.` |
| 10 | `GetSortedAsync(false, 50, 60, 40)` | `107: MaxValue must be greater than or equal to MinValue.` |
| 11 | `SetAsync("x", 1.5)` | `104: Can't store number in OrderedDataStore.` |
| 12 | `BatchGetAsync({"Alex", "Nope"})` | `{Alex = {value = 55}}` |
| 13 | `RemoveAsync("Alex")` | `55, nil`; later `GetAsync("Alex")` is `nil, nil` |

Cache vector (two instances that see the same record):

- A = `GetDataStore("D", "x")`.
- B = `GetDataStore("D", "", DataStoreOptions{AllScopes = true})`;
  B's key is `"x/k"`.

| Step | Time | Action | Expected |
|---:|---:|---|---|
| 1 | T0 | A: `GetAsync("k")` | backend value `"one"`; cache A set until T0+4000 |
| 2 | T0+1000 | B: `SetAsync("x/k", "two")` | succeeds; B's cache updated, A's cache unchanged |
| 3 | T0+2000 | A: `GetAsync("k")` | `"one"` from cache; read budget unchanged |
| 4 | T0+4001 | A: `GetAsync("k")` | cache expired; backend `"two"`; new TTL T0+8001 |
| 5 | T0+4500 | B: `SetAsync("x/k", "three")` | succeeds |
| 6 | T0+5000 | A: `GetAsync("k", UseCache=false)` | backend `"three"`; cache replaced; TTL T0+9000 |
| 7 | T0+9001 | A: `GetAsync("k")` | `"three"` from backend |

Metadata and user-ID vector:

| Step | Call | Expected |
|---:|---|---|
| 1 | `SetAsync("m", "v", {456, 123, 123}, opts)` with metadata `{a = "1", b = "2"}` | succeeds |
| 2 | `GetAsync("m")` | info: UserIds `{456, 123, 123}` in order; Metadata `{a = "1", b = "2"}` |
| 3 | `SetAsync("m", "v2")` | same UTC hour, same version id |
| 4 | `GetAsync("m")` | info: UserIds `{}`, Metadata `{}` |
| 5 | `SetAsync("m2", 1, {x = "bad"})` | `513: Attribute userId format is invalid.` |
| 6 | `SetAsync("m3", 1, 1001 user ids)` | `512: UserID size exceeds 1000 limit.` |
| 7 | `opts:SetMetadata({[51-character key] = 1})` | `511: Metadata attribute size exceeds 300 character limit.` |

Increment vector:

| Step | Call | Expected |
|---:|---|---|
| 1 | `IncrementAsync("n", 5)` on a missing key | `5`; version created |
| 2 | `IncrementAsync("n", -2)` | `3`; same version |
| 3 | `SetAsync("n", 1.5)` then `IncrementAsync("n")` | `103: Can't increment a non-integer value.` |
| 4 | `SetAsync("n", "x")` then `IncrementAsync("n")` | `103: Can't increment a non-number value.` |
| 5 | `IncrementAsync("n", 0.5)` | `106: Delta must be an integer.` |
| 6 | `IncrementAsync("n", 0)` | current value unchanged; a write version/update still occurs |

### 12.6 `UpdateAsync` retry semantics

Backend starts with `k = "v1"` at T0. The callback is:

```lua
local calls, seen = 0, {}
local function transform(value, info)
    calls += 1
    seen[calls] = value
    return value .. "+local"
end
```

Vector 1: `force_datastore_conflicts("k", 2)`.

| Attempt | Read value | Hook action | Result |
|---:|---|---|---|
| 1 | `"v1"` | sets backend to `"v2-external"`, reports conflict | discarded |
| 2 | `"v2-external"` | sets backend to `"v3-external"`, reports conflict | discarded |
| 3 | `"v3-external"` | none | CAS succeeds |

Expected: `calls = 3`, `seen = {"v1", "v2-external", "v3-external"}`, return
value `"v3-external+local"`, backend value `"v3-external+local"`, exactly one
standard read unit and one standard write unit charged for the whole call.

Vector 2: cancellation on the second attempt.

- `force_datastore_conflicts("k", 1)`;
- callback returns nil on attempt 2.

Expected: callback called twice; second input `"v2-external"`; result
`nil, <key info of v2-external>`; backend remains `"v2-external"`; write unit
refunded, read unit consumed once.

Vector 3: callback error.

- callback calls `error("boom")`.

Expected: `pcall` returns false with `"boom"` (unchanged); backend unchanged.

Vector 4: yielding callback.

- callback calls `task.wait(1)`.

Expected: error `104: UpdateAsync callback cannot yield.`; backend unchanged.

Vector 5: retry exhaustion.

- `force_datastore_conflicts("k", 20)`.

Expected: callback called exactly 20 times; all CAS attempts fail; error
`UpdateAsyncConflict: Exceeded maximum number of retries.`; backend remains
the hook's last external value.

### 12.7 Budget accounting

#### Standard read, rate 60/min

`p = 0`, `--budget-policy enforce`. Capacity 60, bucket starts full.

| Step | Time | Action | `GetRequestBudgetForRequestType(StandardRead)` | Note |
|---:|---:|---|---:|---|
| 1 | 0 | start | 60 | full burst |
| 2 | 0 | 60 x `GetAsync` missing keys | 0 | 60,000 milli-units spent |
| 3 | 0 | thread G starts `GetAsync` | 0 | queued; no immediate error |
| 4 | 500 | advance | 0 | 500 milli-units accrued |
| 5 | 1000 | advance | 0 | G charged and resumes at this instant |

At exactly 1,000 ms the refill is 1,000 milli-units, the queued request takes
them, and the reported budget is 0 again. A second `GetAsync` started at step
5 would queue.

#### Independent budgets and rate change

| Step | Time | Action | Expected |
|---:|---:|---|---|
| 1 | 0 | fresh server, `p=0` | StandardRead 60, StandardWrite 60 |
| 2 | 0 | 60 reads | StandardRead 0 |
| 3 | 0 | `SetRateLimitForRequestType(StandardRead, 120, 60)` | accepted; rate 120, capacity 120, tokens 0 |
| 4 | 0 | `GetRequestBudget(StandardRead)` | 0 |
| 5 | 500 | advance | budget 1 (`120 * 500 / 60 = 1000` milli-units) |
| 6 | 1000 | advance | budget 2 |
| 7 | 1000 | `set_player_count(1)` | rate becomes 180, capacity 180, budget still 2 |
| 8 | 2000 | advance | budget 5 (`+180 * 1000 / 60 = 3000` milli-units) |
| 9 | 2000 | `GetRequestBudget(StandardWrite)` | 60; the read change did not affect write |

#### Queue capacity

Fresh server, rate 60/min, bucket emptied by 60 reads.

- Start 30 threads that call `GetAsync`; each queues.
- The 31st call fails with
  `301: GetAsync request dropped. Request was throttled but queue was full.`
- Advance 29,999 ms: 29 of the 30 queue entries have been charged, one
  remains (refill 29,999 milli-units).
- Advance 1 ms: the 30th is charged and the queue is empty.
- Reported budget is 0 after each charge.

#### `UpdateAsync` uses both families

Fresh server, read rate 60, write rate forced to 0:

1. `SetRateLimitForRequestType(StandardWrite, 0, 0)`.
2. `UpdateAsync("k", f)` starts. It reads (60 -> 59) and then waits for a
   write unit; it is in the set queue.
3. Advance 60,000 ms: still queued, because write rate is 0.
4. `SetRateLimitForRequestType(StandardWrite, 60, 0)` from another thread.
5. Advance 1,000 ms: one write unit accrues, the queued request completes.
   Read budget remains 59, write budget 0.
6. The operation's internal callback executions (none in this vector) do not
   charge again.

#### Enforcement off

With `--budget-policy off`, after 1,000,000 reads,
`GetRequestBudgetForRequestType(StandardRead)` is `2147483647`, no call ever
queues, and no throttle error is raised.

### 12.8 DataStore error strings

| ID | Setup | Expected error |
|---|---|---|
| E1 | `GetAsync("")` | `101: Key name can't be empty.` |
| E2 | `GetAsync(51 x "a")` | `102: Key name exceeds the 50 character limit.` |
| E3 | `SetAsync("k", function() end)` | `103: Can't allow function in DataStore.` |
| E4 | `SetAsync("k", cyclic)` | `104: Can't store table in DataStore.` |
| E5 | `SetAsync("k", 4,194,303 x "a")` | `105: Serialized value exceeds 4194304 byte limit.` |
| E6 | `SetAsync("k", 4,194,302 x "a")` | succeeds (JSON length exactly 4,194,304) |
| E7 | `GetVersionAtTimeAsync("k", 0)` | `Timestamp must be positive and not more than ten minutes in the future.` |
| E8 | `GetVersionAtTimeAsync("k", now + 600001)` | same as E7 |
| E9 | `ListKeysAsync("", 50, "c1:999:0")` | `The provided exclusive start key is not valid.` |
| E10 | `GetDataStore(51 x "a")` | `Data store name exceeds the 50 character limit.` |
| E11 | `GetDataStore("d", 51 x "a")` | `Scope exceeds the 50 character limit.` |
| E12 | `GetDataStore("d", "x", AllScopes)` | `AllScopes requires an empty scope.` |
| E13 | `opts:SetMetadata({[51-character key] = 1})` | `511: Metadata attribute size exceeds 300 character limit.` |
| E14 | `SetAsync("k", 1, 1001 ids)` | `512: UserID size exceeds 1000 limit.` |

For E5/E6, the canonical JSON of a string adds two quote bytes, so the test
lengths are 4,194,303 and 4,194,302. Note that the error reports the numeric
limit without separators.

### 12.9 MemoryStore queue timeline

Queue `Q` with invisibility timeout 30 s. `T0 = 1735689600000`.

| Step | Time | Action | Expected |
|---:|---:|---|---|
| 1 | T0 | `AddAsync("A", 60, 0)` | appended seq 1 |
| 2 | T0+1000 | `AddAsync("B", 60, 0)` | seq 2 |
| 3 | T0+2000 | `AddAsync("C", 300, 5)` | seq 3 |
| 4 | T0+2500 | `ReadAsync(1, false, 0)` | `{"C"}`, id `q1-3-3`; C invisible until T0+32500 |
| 5 | T0+2600 | `ReadAsync(10, false, 0)` | `{"A","B"}`, id `q2-1-2`; both invisible until T0+32600 |
| 6 | T0+2700 | `GetSizeAsync()` | 3 |
| 7 | T0+2700 | `GetSizeAsync(true)` | 1 |
| 8 | T0+2800 | `RemoveAsync("q1-3-3")` | C removed; size 2 |
| 9 | T0+2900 | `ReadAsync(10, false, 0)` | `{}`, `""` (A and B still invisible) |
| 10 | T0+3000 | `RemoveAsync("q2-1-2")` | A and B removed; size 0 |
| 11 | T0+5000 | `AddAsync("D", 10, 0)` | seq 4 |
| 12 | T0+5100 | `ReadAsync(1, false, 0)` | `{"D"}`, id `q3-4-4`; invisible until T0+35100 |
| 13 | T0+15000 | `GetSizeAsync()` | 0 (D expired at T0+15000) |
| 14 | T0+15100 | `RemoveAsync("q3-4-4")` | no effect |
| 15 | T0+20000 | `AddAsync("E", 100, 0)` | seq 5 |
| 16 | T0+20100 | `ReadAsync(1, false, 0)` | `{"E"}`, id `q4-5-5`; invisible until T0+50100 |
| 17 | T0+50100 | `RemoveAsync("q4-5-5")` | no effect (invisibility expired; E is visible again) |
| 18 | T0+50101 | `ReadAsync(1, false, 0)` | `{"E"}`, new id `q5-5-5` |
| 19 | T0+120100 | `GetSizeAsync()` | 0 (E expired at T0+120000) |
| 20 | T0+130000 | `AddAsync("F", 100, 0)`, `AddAsync("G", 100, 0)` | seq 6, 7 |
| 21 | T0+130001 | `ReadAsync(3, true, 0)` | `{}`, `""`; both remain visible |
| 22 | T0+130002 | `ReadAsync(1, true, 0)` | `{"F"}`, id `q6-6-6` |
| 23 | T0+130003 | `AddAsync("H", 100, 1)`, `AddAsync("I", 100, 1)` | seq 8, 9 |
| 24 | T0+130004 | `ReadAsync(2, false, 0)` | `{"H","I"}` (higher priority before F/G) |

`allOrNothing` never marks items invisible when it returns an empty result.
`ReadAsync` with `waitTimeout = 2` and no visible item returns after 2,000 ms
of service time with `{}, ""`; with `waitTimeout = -1` it remains suspended.

### 12.10 MemoryStore sorted map and hash map

Sorted map `M`, writes at T0 with expiration 1000 except `a` with 10:

```
SetAsync("a", 1, 10, 2)
SetAsync("b", 2, 1000, 1)
SetAsync("c", 3, 1000)          -- no sort key
SetAsync("d", 4, 1000, "x")
SetAsync("e", 5, 1000, 2)
```

| Step | Call | Expected |
|---:|---|---|
| 1 | `SetAsync("a", ...)` | `false` |
| 2 | `SetAsync("a", ..., 2)` again | `true` |
| 3 | `GetAsync("a")` | `1, 2` |
| 4 | `GetRangeAsync(Ascending, 10)` | b(1), a(2), e(2), d("x"), c(none) |
| 5 | `GetRangeAsync(Descending, 10)` | c, d, e, a, b |
| 6 | `GetRangeAsync(Ascending, 10, {key="a", sortKey=2})` | e, d, c |
| 7 | `GetRangeAsync(Ascending, 10, nil, {key="d", sortKey="x"})` | b, a, e |
| 8 | `GetRangeAsync(Ascending, 10, {key="a", sortKey=2}, {key="d", sortKey="x"})` | e |
| 9 | `GetRangeAsync(Ascending, 0)` | `InvalidRequest: count must be between 1 and 200.` |
| 10 | `GetRangeAsync(Ascending, 201)` | same as 9 |
| 11 | `SetAsync("f", 1, 10, {})` | `InvalidRequest: Unable to convert sortKey to a valid number or string.` |
| 12 | `SetAsync("g", 1, 3888001)` | `InvalidExpirationTime: The field 'expiration' time must be between 0 and 3,888,000.` |
| 13 | `SetAsync("h", 32767 x "a", 10)` | `ItemValueSizeTooLarge: Value size exceeds limit (32 KB).` |
| 14 | T0+10000: `GetSizeAsync()` | 4 (`a` expired) |
| 15 | T0+10000: `GetAsync("a")` | `nil, nil` |

`UpdateAsync` on `b` returns `(2, 1)` in the callback; returning `(20, 5)`
stores value 20 and sort key 5. Returning nil cancels and returns `nil, nil`
with the item unchanged. A callback that yields raises
`TransformCallbackFailed: Failed to invoke transformation callback function.`

Hash map vector:

| Step | Call | Expected |
|---:|---|---|
| 1 | `SetAsync("k2", "b", 10)` | `false` |
| 2 | `SetAsync("k1", "a", 10)` | `false` |
| 3 | `SetAsync("k1", "c", 10)` | `true` |
| 4 | `GetAsync("k1")` | `"c"` |
| 5 | `ListItemsAsync(200):GetCurrentPage()` | `{k1 = "c"}, {k2 = "b"}` in that order |
| 6 | T0+10000: `GetAsync("k1")` | nil |
| 7 | T0+10000: `ListItemsAsync(200)` | empty page, `IsFinished = true` |
| 8 | `UpdateAsync("k3", function(v) return (v or 0) + 1 end, 10)` | `1` |
| 9 | repeat step 8 | `2` |
| 10 | `UpdateAsync("k3", function() return nil end, 10)` | `nil`; value stays `2` |
| 11 | `SetAsync(129 x "k", 1, 10)` | `InvalidRequest: key must be between 1 and 128 characters.` |
| 12 | `SetAsync("k", 32,767 x "a", 10)` | `ItemValueSizeTooLarge: Value size exceeds limit (32 KB).` |
| 13 | `SetAsync("k", 32,766 x "a", 10)` | succeeds (JSON length 32,768) |

### 12.11 Messaging

Two processes P1 and P2 share a data root and are subscribed to topic `"T"`.

| Step | Time | Action | Expected |
|---:|---:|---|---|
| 1 | T0 | P1 and P2 `SubscribeAsync("T", cb)` | both registered; cursors start at 0 |
| 2 | T0+100 | P1 `PublishAsync("T", "m1")` before Heartbeat | both callbacks receive `{Data = "m1", Sent = 1735689600}` in the same frame |
| 3 | T0+200 | P2 publishes `{n = 1}` after its Heartbeat | delivered at the next frame to both; `Data.n == 1` |
| 4 | T0+300 | 1,022-character string | accepted (JSON length 1,024) |
| 5 | T0+400 | 1,023-character string | `PublishAsync: message exceeds the 1kB limit.` |
| 6 | T0+500 | 81-character topic | `PublishAsync: topic must be between 1 and 80 characters.` |
| 7 | T0+600 | P3 subscribes then disconnects before Heartbeat | P3 receives nothing |
| 8 | T0+700 | P1's callback errors, P2's does not | P2 still receives; the error is reported once |
| 9 | T0+800 | publish with a function payload | `PublishAsync: message is not serializable.` |

A message published before a subscription is registered is not replayed.
Messages with `sent_ms + 300000 <= now` are pruned and are never delivered.

### 12.12 HTTP gates and requests

Gates:

| ID | `HttpEnabled` | `--http-allow` | Call | Expected |
|---|---|---:|---|---|
| H1 | false | on | `RequestAsync` | `HttpService: HTTP requests are not enabled.` |
| H2 | true | off | `RequestAsync` | `HttpService: HTTP requests are disabled by the host.` |
| H3 | false | off | `RequestAsync` | H1's error (property gate is checked first) |
| H4 | false | off | `JSONEncode({})` | `[]` |
| H5 | false | off | `GenerateGUID()` | valid UUID |
| H6 | false | off | `UrlEncode("a b")` | `a%20b` |
| H7 | true | on | client `RequestAsync` | `HttpService: HTTP requests can only be made from the server` |
| H8 | true | off | `GetAsync("https://example.com")` | H2's error; no DNS activity |

Request behaviour with the fake transport:

| ID | Transport | Call | Expected |
|---|---|---|---|
| H9 | 200, body `"ok"`, headers `X-Test: yes` | `RequestAsync{Url="https://example.com"}` | `Success=true`, 200, `Body="ok"`, `Headers["x-test"]="yes"` |
| H10 | 404, body `"missing"` | `RequestAsync{...}` | `Success=false`, 404, body `"missing"`; no error |
| H11 | 404, body `"missing"` | `GetAsync(url)` | returns `"missing"` (no status) |
| H12 | 200 | `PostAsync(url, "{}", ApplicationJson)` | captured `Content-Type: application/json` and body `{}` |
| H13 | 200 | `RequestAsync{Method="GET", Body="x"}` | `HttpService: Body is not allowed for GET or HEAD` |
| H14 | 200 | `RequestAsync{Url="ftp://example.com"}` | `HttpService: URL scheme must be http or https` |
| H15 | 200 | `RequestAsync{Timeout=31}` | `HttpService: Timeout must be between 1 and 30` |
| H16 | 200 | 501st request in one minute | `HttpService: requests exceeded the limit of 500 requests per minute` |
| H17 | 302 with `Location` | `RequestAsync{...}` | `Success=false`, 302; redirect not followed |

### 12.13 Teleport

Policy `deny`:

| ID | Call | Expected |
|---|---|---|
| P1 | `TeleportAsync(2, {player})` | `TeleportService: teleports are disabled in the local engine` |
| P2 | `ReserveServerAsync(2)` | same |
| P3 | `GetPlayerPlaceInstanceAsync(userId)` | same |
| P4 | `SetTeleportSetting("k", 1)` from a client | `1` retrievable with `GetTeleportSetting("k")` |

Policy `local`, manifest with places 1 and 2:

| ID | Call | Expected |
|---|---|---|
| P5 | `TeleportAsync(999, {player})` | no raise; next Heartbeat `TeleportInitFailed(player, GameNotFound, "destination place is not available locally", 999, nil)`; player still present |
| P6 | `TeleportAsync(2, {})` | `TeleportAsync: players must be a non-empty array of Player instances` |
| P7 | `TeleportAsync(2, {51 players})` | `TeleportAsync: no more than 50 players can be teleported at once.` |
| P8 | options with `ReservedServerId` and `VipServerId` | `TeleportAsync: incompatible teleport options` |
| P9 | `TeleportAsync(2, {player})` with data `{x = 1}` | player present until PostSimulation, removed afterwards; `TeleportInProgress` fires; pending file exists; after destination boots, `Player:GetJoinData().TeleportData.x == 1` |
| P10 | `ReserveServerAsync(2)` | `reserved-<32 hex>`, `<uuid>`; first teleport with the id returns `TeleportAsyncResult.PrivateServerId == id` |
| P11 | 11 teleport requests within 60 s | the 11th is queued, then fails at the next Heartbeat with `Flooded` (6) |
| P12 | two `TeleportAsync` for the same player before the frame ends | second fails with `IsTeleporting` (7) |

### 12.14 Marketplace

Catalogue from 10.2, player 1234 balance 500, product 100 price 10, pass 456
already owned.

| ID | Setup | Expected |
|---|---|---|
| M1 | `GetProductInfoAsync(100, Product)` | Name, PriceInRobux 10, IsForSale true, ProductId 100, TargetId 100 |
| M2 | `GetProductInfoAsync(999, Product)` | `MarketplaceService: product 999 not found` |
| M3 | `UserOwnsGamePassAsync(1234, 456)` | true |
| M4 | `UserOwnsGamePassAsync(1234, 999)` | false |
| M5 | `PromptProductPurchase(player, 100)`; next Heartbeat | `PromptProductPurchaseFinished(1234, 100, true)`; balance 490; one open receipt |
| M6 | `ProcessReceipt` returns `PurchaseGranted` | receipt removed; no further callback for it |
| M7 | `ProcessReceipt` returns `NotProcessedYet` | receipt stays open; callback called again on the next purchase resolution and on the player's next join |
| M8 | no `ProcessReceipt` | receipt auto-acknowledged; no Lua callback; no grant |
| M9 | balance 5, prompt 100 | `PromptProductPurchaseFinished(1234, 100, false)`; balance 5; no receipt |
| M10 | `PromptGamePassPurchase(player, 456)` (owned) | `PromptGamePassPurchaseFinished(player, 456, false)`; balance unchanged |
| M11 | policy `deny`, prompt 100 | Finished false; `GetProductInfoAsync` raises the offline error |
| M12 | `BindReceiptHandler(DeveloperProduct, h1, {100})` and a catch-all `h2` | product 100 goes to h1; product 200 goes to h2 |
| M13 | duplicate filtered handler for 100 | `BindReceiptHandler: handler already registered` |
| M14 | handler returns an invalid value | error `ProcessReceipt: must return Enum.ProductPurchaseDecision` (or `NotProcessedYet` for a bound handler); receipt remains open |

`PurchaseId` values are `purchase-00000001`, `purchase-00000002`, ... in
resolution order. `CurrencyType` is `Enum.CurrencyType.Robux` (1).

### 12.15 BindToClose order and timeout

Callbacks registered in this order:

```lua
game:BindToClose(function(reason)  -- A
    print("A-start", reason)
    task.wait(1)
    print("A-end")
end)
game:BindToClose(function()        -- B
    print("B")
end)
```

Shutdown at simulated time 100 s:

| Step | Expected output |
|---:|---|
| 1 | `A-start 2` |
| 2 | `B` |
| 3 | one second of service time passes |
| 4 | `A-end` |
| 5 | `Players.PlayerRemoving` for each player |
| 6 | process exits 0 |

Timeout vector: callback C prints `C-start`, calls `task.wait(31)`, prints
`C-end`; timeout 30 s. Expected: `C-start`, then at 30 s C is cancelled,
`C-end` never prints, shutdown continues, exit 0.

Additional vectors:

| ID | Setup | Expected |
|---|---|---|
| S1 | A errors, B registered after A | B still runs; error reported once |
| S2 | `BindToClose` called from inside a shutdown callback | `BindToClose: the server is already shutting down` |
| S3 | `BindToClose(5)` | `BindToClose: callback must be a function` |
| S4 | callback with one parameter | receives `Enum.CloseReason.DeveloperShutdown` (2) by default |
| S5 | `set_close_reason(Moderation)`; `TeleportAsync` inside a callback | teleport policy error |
| S6 | `SetAsync` inside a callback within the timeout | succeeds |
| S7 | `SetAsync` after the timeout | `401: Request failed. DataModel is inaccessible while the experience is shutting down.` |
| S8 | `--exit-on-empty`, last player leaves | close reason 4 (`ServerEmpty`) |

## 13. Open questions and canonical choices

Where the public sources are silent or contradictory, rustblox chooses the
following. Each item is a candidate for revision if new public information
appears.

| # | Question | Canonical choice |
|---:|---|---|
| 1 | Does `UrlEncode` encode `.`? S12's prose says no, its sample says `%2E`. | Follow RFC 3986 / the prose: `.` is unreserved. The sample is treated as a docs bug. |
| 2 | What exact decimal text does `JSONEncode` produce for a number? | Shortest round-tripping digits with ECMAScript plain/scientific thresholds. |
| 3 | How do table holes encode? S12 only warns against them. | A non-contiguous numeric table is an object with decimal string keys. |
| 4 | Are decoded JSON object keys strings or numbers? S12 says "strings or numbers" without a rule. | Always strings; numeric-looking keys stay strings. |
| 5 | Can a user object be mistaken for an `inf`/`NaN`/buffer marker? | Yes. A table with exactly `t = "numeric"` and `v = "inf"`/`"-inf"`/`"NaN"` decodes as a number; a table with exactly `t = "buffer"` and a valid `zbase64` decodes as a buffer. |
| 6 | S12 says `inf`/`nan` are emitted as bare literals; F4 says marker objects. | Follow F4 (current post-March-2026 behaviour). |
| 7 | Is the 4 MiB data-store limit characters or bytes? S2 says characters. | UTF-8 bytes of canonical JSON. |
| 8 | What do real version ids look like? Not published. | `v<16-digit sequence>-<13-digit created_ms>`, per 5.9. |
| 9 | Are earlier values within one UTC hour recoverable? S3 says successive writes overwrite. | No: the hour's version holds only the final value. |
| 10 | When exactly is a superseded version purged? | `superseded_ms + 30 days`, inclusive; tombstones purge all versions 30 days after removal. |
| 11 | What is the server's startup burst? S2 says a one-time burst without a value. | Bucket capacity equals the per-minute rate and starts full. |
| 12 | Which throttled methods use the four documented queues? | Only read/write families; list/remove fail immediately. |
| 13 | How many `UpdateAsync` retries? S12 says "as many as needed". | 20 callback calls, then `UpdateAsyncConflict`. |
| 14 | Does a write inherit old metadata when none is supplied? S1 warns that it does not. | No: omitted metadata and user IDs become empty. |
| 15 | What is the user-ID array limit? S2 calls it dynamic. | 1,000 entries. |
| 16 | What is `GetGlobalDataStore`'s identity? S12 gives scope `u` but not a name. | Name `"Global"`, scope `"u"`. |
| 17 | How are equal ordered-data-store values tie-broken in descending order? Not published. | The entire ascending comparator, including key order, is reversed. |
| 18 | What is the memory-store structure-name limit? Not published. | 1 to 128 Unicode scalar values. |
| 19 | How many memory-store `UpdateAsync` retries? S4 says a maximum but not its value. | 8 attempts, then `UpdateConflict`. |
| 20 | Are memory-store quotas enforced by default locally? | No (`--memorystore-quota off`); scripts cannot observe a quota unless the host enables it. |
| 21 | Should `NoItemFound` be raised for an empty queue read? | No: reads return `{}, ""`; the status is reserved. |
| 22 | When is a published message delivered locally? S8/S12 promise 1-2 s, best effort. | At the Heartbeat pass of the same frame if not yet passed, else the next frame; retention 300 s; at-least-once after a crash. |
| 23 | Does `GetAsync` cache responses? S12 mentions `nocache` but not a TTL. | No response cache is implemented; `nocache` is accepted and ignored. |
| 24 | Are HTTP redirects followed? | No; 3xx is returned as a response. |
| 25 | What is the default HTTP request timeout? S12 only says it can be lowered. | 30 seconds; configurable 1 to 30 via `Timeout`. |
| 26 | Which headers can scripts set? S12 lists some locked headers. | `Content-Length`, `User-Agent` and `Roblox-Id` are ignored with a warning; others pass through. |
| 27 | Does a teleport require a second place to boot inside the same process? | No: the handoff file may be consumed by a later run; a same-process host may restart into it. |
| 28 | Are teleport preflight and destination failures both errors? S12 says both can happen. | Preflight raises; destination failures fire `TeleportInitFailed` asynchronously. |
| 29 | What are the offline marketplace semantics? | Default `deny`: prompts fail, no receipts, no balance. `local` uses a user-supplied catalogue and simulated Robux. |
| 30 | Can `ProcessReceipt` be reassigned? S14 says "only one time". | The local engine allows replacement; the last assignment wins. |
| 31 | Is `PlayerRemoving` before or after `BindToClose`? Not published. | After all `BindToClose` callbacks or their timeout. |
| 32 | How is "parallel" `BindToClose` emulated? | Start in registration order, then round-robin resume; this is deterministic and observable. |
| 33 | Is the 30-second shutdown wait wall-clock or simulated? | Service time, so tests are deterministic. |
| 34 | What is the default close reason? | `DeveloperShutdown` for a host stop; `ServerEmpty` only with `--exit-on-empty`; `Unknown` otherwise. |
| 35 | Are the backend file schemas a stable public format? | No. They are an internal test surface with `format` versioning; see 4.3. |
| 36 | Are the zstd bytes in a buffer marker stable? | No: level 3 with a pledged content size, but the library version can change the bytes. Tests compare the decoded bytes, not the base64 text. |
| 37 | Does a stored nil differ from a missing key? | Yes: both return `nil` as the value, but a stored nil returns a non-nil `DataStoreKeyInfo`; a missing key returns `nil, nil`. |
| 38 | May a memory-store `UpdateAsync` callback yield? | No. A yield or error raises `TransformCallbackFailed` and writes nothing. S4 does not say. |
| 39 | What does `GetVersionAsync` return for a tombstone? | `nil` plus the tombstone's key info; `GetAsync` returns `nil, nil`. |

## 14. Integration notes

This section names the boundaries an implementation should use; it does not
change any crate layering.

### 14.1 Service traits and contexts

- `rbx-script` owns the script-facing method tables, argument conversion and
  yielding. It defines traits for the data-store, memory-store, messaging,
  HTTP, teleport, marketplace and shutdown providers. `player` implements
  them over the file backend.
- Server contexts receive the real implementations. Client contexts receive
  the read-only subset of `HttpService` and `MarketplaceService` plus the
  teleport settings/arrival members; server-only methods raise the exact
  errors in sections 5.1, 6.1, 7.1, 9.1 and 10.1.
- The provider boundary takes and returns `Variant` values, not files or
  `serde_json` values. Canonical JSON encoding (8.2) belongs to the provider
  implementation, not to the Luau host.

### 14.2 Frame hooks

| Point | Action |
|---|---|
| before `PreAnimation` (or first phase on a server) | nothing service-specific |
| after `PostSimulation`, before Heartbeat delivery | drain the teleport handoff queue (9.4) |
| Heartbeat resumption point | deliver messaging records (7.4); resolve prompts (10.4); update `teleport/servers.json` |
| after the last frame | run `BindToClose` and the shutdown order (11.4) |

The ordering matches `frame-pipeline.md`: `BindToClose` is the final
resumption point and no ordinary frame phases follow it.

### 14.3 Backend ownership

- All paths in 4.2 are owned by the `player` engine wiring, not by
  `rbx-script`. Tests may pass a temporary root per case.
- The backend uses the canonical JSON encoder from 8.2 and the canonical
  collection order from 3.6. It must not depend on `serde_json`'s default key
  order, float formatting or `null` handling unless those are configured to
  match this spec.
- Atomic rename, advisory locks and format-version validation are required
  for cross-process tests. No service may keep a second authoritative copy of
  a datastore record.

### 14.4 Test hooks

The controls in 12.1 are host-side. They must not be reachable from Luau. The
HTTP fake transport is a trait object in the provider; test mode with
`--http-allow` off never constructs a real transport, so a test that installs
a fake cannot accidentally open a socket.

### 14.5 Security summary

| Operation | Identity required |
|---|---|
| read/write data stores, memory stores, messaging | server |
| network methods | server, `HttpEnabled = true`, host flag on |
| write `HttpEnabled` | host only (`LocalUserSecurity`) |
| teleport initiation | server |
| teleport settings, arrival data | client (local player) |
| `ProcessReceipt` assignment and receipt handlers | server |
| prompt methods | server for any player; client for the local player only |
| `BindToClose` | any context, but the callback runs only at host shutdown |

These requirements are representations of the reflected security flags in
`reflection.md`; they do not widen or narrow those flags.





### 14.6 Implementation notes (`rbx-services`)

These notes record implementation decisions and the places where a vector in
section 12 disagrees with the normative algorithm above. The crate is
`crates/rbx-services`; the script-facing mapping of Luau values onto its model
belongs to `rbx-script` and `player`.

**Value model.** `value::Value` is a JSON-shaped table model: `Null`, `Bool`,
`Number`, `String` (raw bytes, validated only by the encoder), `Buffer`,
`Table`, a `Cyclic` marker and an `Unsupported` type marker. Tables keep
numeric and string keys separate so the array/object/mixed classification of
8.2 is implemented in one place. The Luau-to-model walk inserts `Cyclic` where
it detects a repeated table and `Unsupported` for a value kind that cannot be
serialised; the canonical encoder then produces the exact `JSONEncode:` and
DataStore 103/104 texts. Decoded object keys are always strings, `null`
members are omitted and array holes are preserved as missing numeric keys.

**JSON.** Number formatting derives the shortest round-trip digits from Rust's
`LowerExp` output and applies the ECMAScript plain/scientific thresholds.
Buffer markers use a strict padded standard base64 and a deterministic zstd
frame built from raw and run-length blocks with a pledged content size; the
decoder accepts any `ruzstd`-decodable frame that pledges its size and stays
within 50 MiB. Locks are `fs2` advisory locks on `<file>.lock`; writes use
`<file>.tmp`, `fsync` and rename.

**DataStore read cache.** A missing key (`nil, nil`) is not cached. A stored
nil is cached because it returns a non-nil `DataStoreKeyInfo`. This keeps the
budget vector of 12.7 observable: 60 reads of missing keys charge 60 units.
Writes through a different object or process do not touch this object's cache
until its 4,000 ms entry expires.

**Budgets.** `datastore::budget::BudgetSet` exposes `CallResult::Queued` with a
ticket. The host suspends the script thread, services the ticket when service
time advances and repeats the operation with `Charge::Paid`. `UpdateAsync`
acquires one read and one write unit as a pair; if only the write is missing
the read is charged immediately and the write is queued. Cancellation refunds
the write unit. Per-key byte windows are charged once per call.

**MemoryStore scope.** Value size, expiration, name/key ranges, queue counts,
sort keys, bounds, visibility, expiry, retries and the always-on 1,000,000
item / 100 MB structure limits are implemented. The data-root request-unit and
memory quotas and the per-partition request-unit quota of 6.7 are host policy
(`--memorystore-quota`, default off) and are not modelled by this crate; the
default local behaviour is therefore unchanged. Queue reads return
`QueueRead::next_poll_ms`; `read_continue` resumes with the original deadline.

**Vector discrepancies followed by the prose.**

- 12.9 step 7: three items are invisible at `T0+2700`, so
  `GetSizeAsync(true)` is 0 by the prose rule, not 1.
- 12.4 U7: the input's second `é` is encoded as `%C3%A9` by the prose and RFC
  3986. The table's `cinema.` drops it; the encoder follows the prose.
- 12.7 "Independent budgets": at `p=1` the documented formula gives standard
  write `60 + 40 = 100/min`; the bucket at `T0+2000` reports 61, not 60. The
  read budget at step 5 has also refilled to its capacity by `T0+1000`; the
  charge/reservation state is the observable part. The implementation follows
  the bucket algorithm, not those two cells.

**Marketplace.** `GetProductInfoAsync`/`GetProductInfo` support only
`InfoType.Product` and `InfoType.GamePass`, per 10.3; `Asset`, `Bundle` and
`Subscription` raise the offline info-type error. Asset and bundle ownership
checks still use the optional catalogue maps. Receipts keep the per-universe
`purchase-<8 digits>` sequence in `marketplace/receipts.json`; a granted
receipt stays in the file with `"status":"granted"`.

**HTTP, teleport and messaging.** `http::HttpTransport` is the only network
boundary and nothing installs one automatically; JSON, GUID and URL encoding
never consult the gates. Teleport writes the source job id supplied by the
host through `TeleportService::set_source_job_id`. Messaging cursor files hold
the minimum acknowledged position across a process's subscriptions of a
topic. `BindToClose` and the shutdown sequence of section 11 belong to the
script host and are not part of this crate.

### 14.7 Script-host wiring (`rbx-script`, `player`)

The script-facing half lives in `crates/rbx-script/src/services.rs` (provider
traits and value bridge) and `services_api.rs` (Luau methods, yielding and
frame hooks), wired by `crates/player/src/engine/services.rs`.

**Provider boundary.** `rbx_variant::Variant` has no table variant, so the
provider traits exchange a dedicated JSON-shaped `ServiceValue` model instead
of nesting tables inside `Variant`. Scalars use the same kinds as `Variant`
(boolean, binary64 number, byte string, buffer); tables are owned
`ServiceTable` values with numeric and byte-string keys. This preserves the
section 3.1 rule that table identity and metatables never cross the boundary
and keeps the provider free of Luau and DOM types. Values reach luau as fresh
tables and buffers; `DataStoreKeyInfo` and page objects are real
`NotCreatable` instances created by the host.

**Yielding.** Each Luau method is a small trampoline calling a Rust "begin"
function and then the host's `service_wait` resumption point. A begin
function either returns a packed result or parks the calling thread with a
retry record. Parked DataStore requests carry their budget ticket; the host
retries them with the paid charge once `CallResult` reports the ticket
complete, which happens when service time advances. Memory-store queue reads
park with the provider's `next_poll_ms` and resume through `read_continue`
with the original wait deadline. A retried call resumes the original script
thread with its return values, or raises its error text unchanged; errors are
raised with `error(text, 0)` so `pcall` observes the exact section 3.4
string without Luau's callback prefix.

**Frame placement.** The host advances the service clock from the script
clock once per frame, before the frame phases, and services parked calls at
the same point. After `PostSimulation` it drains teleport handoffs; the Heartbeat
pass delivers messaging records, resolves marketplace prompts and processes
resulting receipts. This matches 14.2. `BindToClose` and shutdown advance the
same service clock in 1/60 s steps, resume timers and parked calls, then fire
`Players.PlayerRemoving` and stop scripts as in 11.4.

**Identity and state.** The host keeps the single instance for each
`(name, scope, allScopes)` standard store, `(name, scope)` ordered store,
queue `(name, timeout)`, sorted map and hash map. The provider keeps the
matching backend object so the DataStore read cache belongs to the script
object as 5.4 requires. Options metadata, `DataStoreKeyInfo` fields, page
snapshots, receipts and `BindToClose` callbacks are host-side maps keyed by
referent.

**Messaging.** Delivery starts one script thread per message at Heartbeat.
The provider cursor advances at that point, so a crash mid-callback can
redeliver (at-least-once) and later messages are not blocked by a yielding
callback, matching 7.4. Disconnecting the returned `RBXScriptConnection`
marks the record dead; the next delivery pass disconnects the provider
subscription. Cursors are persisted during shutdown.

**HTTP.** `HttpService` methods never consult the gates for JSON, GUID or URL
encoding. `RequestAsync`, `GetAsync` and `PostAsync` delegate the three gate
checks and argument validation to the provider, so the documented order is
kept. `player` installs a real blocking transport (the `ureq` crate, no
redirects) only when `--http-allow` is set; with the flag off no transport is
constructed, and tests install a fake through
`ServicesHost::set_http_transport`.

**Teleport and marketplace.** Deny is checked before request validation. The
local policy queues teleports in the provider; the post-simulation drain
fires `TeleportInitFailed` or removes players and fires
`TeleportInProgress`/`PlayerRemoving`. The pending handoff file is left for a
later run; starting the destination is a host responsibility (13 item 27).
Marketplace prompts resolve at Heartbeat and fire the documented
`*Finished` signals. Developer-product receipts are passed to a matching
`BindReceiptHandler` callback, then `ProcessReceipt`, otherwise
auto-acknowledged; `PurchaseGranted`/`Processed` acknowledges the receipt
through the provider. The current host invokes receipt callbacks
synchronously; a callback that yields is reported and the receipt stays open
rather than suspending for the server lifetime (a deliberate local
limitation of the single-threaded host).

**CLI.** `player run`, `player session` and `player play` accept `--data-dir`
(default `./rbx-data`), `--data-reset`, `--test-mode`, `--seed` (decimal or
`0x` hex), `--clock-epoch-ms`, `--budget-policy enforce|off`,
`--memorystore-quota enforce|off`, `--http-allow`, `--http-enabled`,
`--teleport-policy deny|local`, `--marketplace-policy deny|local`,
`--places-manifest`, `--marketplace-catalog`, `--shutdown-timeout` and
`--exit-on-empty`. `--data-reset` deletes only the rustblox-owned directories
of 4.5.

**Pre-boot installation.** `Session::with_content_and_setup` runs an additive
setup callback after the server `Engine` is built but before the server's
first resumption point. `player session` and `player play` build their
`ServicesHost` first and install it through that hook, so a server script can
call `DataStoreService` and the other services while it is still booting.
