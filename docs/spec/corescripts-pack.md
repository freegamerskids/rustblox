# CoreScripts, CorePackages and Lua app pack

Behavioural specification for how the official client delivers the Luau that
rustblox runs in place of its fallback core UI: where the files live, how they
are packaged, how the instance tree maps into the DataModel, and how each
script's `Source` is encoded.

## 1. Scope

This document covers:

- the on-disk and in-archive location of the official CoreScripts,
  CorePackages and Lua app content for the pinned client
  `0.750.0.7502041` (`version-70bb79661b974de9`) and for the Android client
  currently installed through Sober (`2.748.0.1527`);
- the binary model container and the instance tree inside it;
- the two `Source` encodings: plain text and the compiled-source container;
- why the content is *not* found inside the desktop executables despite being
  a built-in runtime source;
- how `rbx-clientpack` and `player corescripts` expose the tree.

Out of scope:

- decompiling, translating or executing the compiled chunks; this spec records
  their byte layout only;
- the engine APIs the scripts call, which are covered by the other specs;
- the contents of the scripts themselves, which are never committed or
  reproduced here.

## 2. Sources

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Setup package manifest `version-70bb79661b974de9-rbxPkgManifest.txt` from `setup.rbxcdn.com` | Package names, sizes and hashes |
| S2 | `extracontent-models.zip` from the pinned setup manifest | Model names, sizes and entry spelling |
| S3 | Black-box byte inspection of `RobloxPlayer` (Mach-O x86-64, 127,835,808 bytes), `RobloxPlayerBeta.exe` (PE32+ x86-64, 148,552,656 bytes) and the extracted Android `libroblox.so` (ELF x86-64, 118,268,784 bytes) | Presence or absence of an embedded pack; client version strings |
| S4 | `base.apk` (105,833,792 bytes) and `split_config.x86_64.apk` (54,727,642 bytes) from Sober's package directory | Android layout and per-platform differences |
| S5 | Black-box parsing of `UniversalApp.rbxm`, `InExperience.rbxm` and `CrossExpVoiceDataModelPatch.rbxm` with an independent binary-model reader | Instance counts, class names, paths and source counts |
| S6 | Public Luau bytecode documentation, `luau-lang/luau` `Common/include/Luau/Bytecode.h` (MIT), and a stock Luau 0.748 build used only as a parser probe | Field order of the serialized chunk, version/type ranges, and the fact that stock Luau does not accept the instruction stream |

No decompiled or disassembled code is reproduced. S3 is used only for the
observable facts "the eight-byte signature exists as a format constant" and
"the executable contains no pack"; the spec describes no control flow.

## 3. Where the content lives

### 3.1 Package, not executable

The Luau is delivered as **binary Roblox models** (`.rbxm`) under an
`ExtraContent/models` root. It is not compiled into the desktop player binary.

| File | Location | Size | Content |
|:-----|:---------|-----:|:--------|
| `extracontent-models.zip` | setup package `7d2c3672ad65f1646c934865f7dd7865`, packed 31,082,020, unpacked 31,158,797 | — | the three patch models below plus avatar/licence models |
| `UniversalApp/UniversalApp.rbxm` | inside that ZIP | 14,497,470 | Lua app, `CoreGui.RobloxGui`, `CorePackages`, `CoreScripts/LuaAppStarterScript` |
| `InExperience/InExperience.rbxm` | inside that ZIP | 16,213,530 | in-experience `CoreScripts`, `CoreGui.RobloxGui`, `CorePackages` |
| `CrossExpVoiceDataModelPatch/CrossExpVoiceDataModelPatch.rbxm` | inside that ZIP | 376,832 | voice/experience patch scripts |

An installed desktop client has the same files at
`<version directory>/ExtraContent/models/...`. On macOS the executable is at
`Roblox.app/Contents/MacOS/RobloxPlayer` and the content root is
`Roblox.app/Contents/Resources/ExtraContent/models`. On Windows the executable
is at `<version directory>/RobloxPlayerBeta.exe` and the content root is
`<version directory>/ExtraContent/models`.

The setup archives that contain an executable (`RobloxApp.zip`, and
`RobloxPlayerBeta.dll` inside it) contain no model entries. `RobloxApp.zip`
holds only the executables and a copyright file.

**Confirmed:** the pinned `extracontent-models.zip` contains all three models;
the desktop executables contain no `<roblox!` model, no model checksum string
and no serialized compiled-source payload. The eight-byte signature does occur
in the executables, but only as the engine's format-detection constant (a
read-only data constant, or an instruction immediate on some builds), never
followed by a serialized chunk.

### 3.2 Android

`base.apk` embeds the content under `assets/ExtraContent/models/`:

| Entry | Size |
|:------|-----:|
| `assets/ExtraContent/models/UniversalApp/UniversalApp.rbxm` | 13,995,870 |
| `assets/ExtraContent/models/InExperience/InExperience.rbxm` | 15,400,472 |
| `assets/ExtraContent/models/CrossExpVoiceDataModelPatch/CrossExpVoiceDataModelPatch.rbxm` | 367,116 |

`base.apk` also contains many avatar/content models under `assets/content/`
(e.g. `assets/content/avatar/abilities/*.rbxm`). Those are ordinary models,
not `PatchRoot` packs, and are out of scope for this document.

The Android client reports version `2.748.0.1527` in `libroblox.so` inside
`split_config.x86_64.apk`. The base APK alone does not contain that string;
the split APK is needed to identify the version. The Android package's counts
differ from 0.750 because it is a different client build:

| Pack | 0.750 models | Android 2.748 models |
|:-----|-------------:|---------------------:|
| `UniversalApp` scripts | 4,820 | 4,797 |
| `InExperience` scripts | 41,762 | 38,325 |
| `CrossExpVoiceDataModelPatch` scripts | 1,691 | 1,636 |

### 3.3 ZIP entry spelling

`extracontent-models.zip` uses backslashes as path separators
(`UniversalApp\UniversalApp.rbxm`, with entries for the directories as well).
The APK uses forward slashes. A reader must accept both and normalize to `/`
before matching names.

## 4. Model container and instance tree

### 4.1 Container

The files are ordinary binary Roblox models: the eight-byte signature
`<roblox!`, the six-byte `0x89 ff 0d 0a 1a 0a` terminator, a 16-bit version
(`0` in these files), then the usual chunk stream (`SSTR`, `INST`, `PROP`,
`PRNT`, `END`). Property chunks may be LZ4- or zstd-compressed; the
`Source` bytes are only visible after chunk decompression. `rbx-formats`
already reads this container.

One root `Folder` is present. In the three patch models it is named
`PatchRoot`. Its children are:

| Child | Meaning |
|:------|:--------|
| `CoreScripts` | the internal core-script registry: a `StringValue` named `Assets`, starter scripts, the `CoreScripts` module library and (in the in-experience model) `ServerCoreScripts` and localisation tables |
| `DataModelInstances` | instances to insert into the DataModel: `CoreGui` and `CorePackages` |

### 4.2 Destination mapping

| Model path | Destination |
|:-----------|:------------|
| `PatchRoot/CoreScripts/...` | the core-script registry path `CoreScripts/...` |
| `PatchRoot/DataModelInstances/CoreGui/...` | DataModel `CoreGui/...` |
| `PatchRoot/DataModelInstances/CorePackages/...` | DataModel `CorePackages/...` |
| any other `PatchRoot` child | its own path |

`rbx-clientpack` strips `PatchRoot` and `DataModelInstances` from
`Entry::path` and keeps the original path in `Entry::raw_path`.

### 4.3 Instance classes and shapes

Observed classes: `Folder`, `ModuleScript`, `StringValue`,
`LocalizationTable`. **There are no `LocalScript` or `Script` instances in the
packs**; every executable item is a `ModuleScript`. The engine's starters load
the modules by name.

Notable nodes (names are observable data, not code):

| Path | Class | Notes |
|:-----|:------|:------|
| `CoreScripts/Assets` | `StringValue` | asset table used by core scripts |
| `CoreScripts/LuaAppStarterScript` | `ModuleScript` | Lua app bootstrap (UniversalApp) |
| `CoreScripts/StarterScript` | `ModuleScript` | in-experience client bootstrap |
| `CoreScripts/ServerStarterScript` | `ModuleScript` | server bootstrap |
| `CoreScripts/Connection`, `LoadingScript`, `challenge`, `CaptureModeModuleStarterScript`, `InterstitialAdStarterScript` | `ModuleScript` | named starters |
| `CoreScripts/CoreScripts/<name>` | `ModuleScript` | 56 modules in 0.750 |
| `CoreScripts/ServerCoreScripts/<name>` | `ModuleScript` | 20 modules in 0.750 |
| `CoreScripts/CoreScriptLocalization` and `...Trimmed` | `LocalizationTable` | core localisation |
| `CorePackages/LuauForgeChunks/bundled` | `ModuleScript` | 27,371,161 `Source` bytes in UniversalApp |
| `CorePackages/LuauForgeChunks/deferred` | `ModuleScript` | 4,019,362 `Source` bytes in UniversalApp |
| `CorePackages/LuauForgeContentManifest` | `ModuleScript` | 228 `Source` bytes |
| `CoreGui/RobloxGui/...` | `Folder`/`ModuleScript` | the Lua app and in-experience GUI modules |
| `CorePackages/Packages/_Index/<package>/...` | `Folder`/`ModuleScript` | Luau packages |

`AttributesSerialize` is empty on every instance in these packs, and `Tags` is
the empty shared-string value.

**Not in the pack:** there is no `StarterPlayer`, `PlayerScripts`,
`PlayerModule` or `PlayerScriptsLoader` tree. The player-script template is a
separate install artefact, not part of the CoreScripts content package.
rustblox's own template is described in `docs/spec/client-app.md`.

### 4.4 Measured tree sizes (0.750 content package)

| Pack | Instances | Folders | Scripts | Text sources | Bytecode sources | Source bytes |
|:-----|----------:|--------:|--------:|-------------:|-----------------:|-------------:|
| `UniversalApp` | 5,473 | 647 | 4,820 | 0 | 4,820 | 62,979,892 |
| `InExperience` | 44,775 | 3,005 | 41,762 | 0 | 41,762 | 70,889,548 |
| `CrossExpVoiceDataModelPatch` | 1,759 | 68 | 1,691 | 0 | 1,691 | 1,087,790 |

"Source bytes" counts the bytes after the eight-byte signature, including the
24-byte trailer. Top-level destination counts for `InExperience`:
`CorePackages` 42,364, `CoreGui` 2,324, `CoreScripts` 87. For `UniversalApp`:
`CorePackages` 5,445, `CoreGui` 25, `CoreScripts` 3.

## 5. Script `Source` encodings

### 5.1 Plain text

A `Source` property with the binary string type may contain UTF-8 Luau source.
The APK's avatar models use this; the three core packs use no text sources in
the measured builds. The extractor classifies it as `Source::Text`.

### 5.2 Compiled source

Every script in the three packs has a `Source` value with this shape:

| Offset | Size | Field |
|-------:|-----:|:------|
| 0 | 8 | signature `52 7a 10 4a 5b 32 09 e0` |
| 8 | 1 | Luau bytecode version; `0x0e` (14) in every measured source |
| 9 | 1 | Luau type-encoding version; `0x03` in every measured source |
| 10 | varint | string-table count |
| … | … | for each string: varint length, then that many bytes |
| … | 1 + … | user-data type mapping: repeated `u8 index` + `varint name_index`, terminated by `index = 0` |
| … | varint | function count |
| … | … | for each function: varint byte length, then that many function bytes |
| … | varint | main-function index |
| … | 24 | opaque trailer |

The signature is a fixed eight-byte value. The byte after it is the start of a
standard Luau serialization header, not part of the signature: version 14 is
followed by type version 3, which is why the two bytes `0e 03` appear at
offset 8 in every compiled source.

The 24 trailing bytes are not part of the Luau container. They are unique per
script (4,430 distinct trailers for 4,820 UniversalApp scripts), have high
entropy, and their purpose is not established. `Bytecode::payload` preserves
them and `Bytecode::container()` excludes them.

**Confirmed:** all 4,820 UniversalApp, 41,762 InExperience and 1,691
CrossExpVoiceDataModelPatch sources parse at exactly 24 trailing bytes.

**High confidence:** the container is a Luau serialized chunk. The field order
and the varint encoding match the public Luau writer; the version/type bytes
are inside Luau's documented range.

**High confidence, negative result:** the instruction stream is not directly
loadable by stock Luau 0.748. Loading the extracted container with a stock
Luau build reaches the loader's instruction-rewrite pass and trips an
out-of-range auxiliary-constant assertion. The client therefore uses a
client-specific opcode encoding or an additional instruction transform; the
extracted bytes are preserved unchanged rather than guessed at.

### 5.3 A second engine encoding

The desktop and Android clients also recognise a non-signature binary source
that carries a zstd frame at offset 8 of the property bytes. The format was not
observed in the three core packs. It is recorded as an open question below and
is rejected by `rbx-clientpack` as an unrecognized encoding.

## 6. Relation to the client executable

| Platform | Binary | Version string | Pack inside binary? |
|:---------|:-------|:---------------|:--------------------|
| macOS | Mach-O x86-64, 127,835,808 bytes | `0.750.0.7502041` | no |
| Windows | PE32+ x86-64, 148,552,656 bytes | `0.750.0.7502041` | no |
| Android | ELF x86-64 `libroblox.so`, 118,268,784 bytes | `2.748.0.1527` | no; the APK carries the models |

The eight-byte compiled-source signature occurs in all three binaries as the
format-detection constant (a read-only constant, or an instruction immediate on
some builds); none of the occurrences is followed by a serialized chunk. The engines also
contain the name `LuauForgeChunks` and the `rbxasset://models/UniversalApp/
UniversalApp.rbxm` and `rbxasset://models/InExperience/InExperience.rbxm` asset
references, confirming that the models are normal `ExtraContent` content.

A runtime host therefore finds the Lua by locating the installed client's
content package, not by carving the executable. The precedence implemented by
`player corescripts` is:

1. an explicit `--packages` path (model, directory or
   `extracontent-models.zip`);
2. an `ExtraContent/models` directory or `extracontent-models.zip` next to the
   input (including the macOS `Contents/Resources` sibling);
3. `rbx-corescripts-cache/<version>/dl/extracontent-models.zip` relative to the
   working directory or one of its ancestors.

This mirrors the owner's runtime-source precedence: a user-supplied content
root, a detected install, the gitignored cache, then (elsewhere) the CDN.

## 7. Extraction tool

`rbx-clientpack` is pure parsing. `extract(&[u8])` sniffs a model, ZIP/APK,
Mach-O, PE or ELF input and returns:

- `format`: the outer container;
- `version`: the client version found in the bytes;
- `packs`: every `PatchRoot` model (the raw model is returned even when it is
  not a patch);
- `embedded_client`: for an archive such as `RobloxApp.zip`, the format of an
  embedded executable.

`player corescripts list --from <path>` prints the pack counts and the
top-level destination tree. `player corescripts extract --from <path>` writes:

```
<out>/manifest.json
<out>/<pack>/<destination path>/<name>.<class>.luau      (text)
<out>/<pack>/<destination path>/<name>.<class>.luau.bc   (compiled)
```

The default output root is `rbx-corescripts-cache/<version>/tree`. The
manifest records, per destination path: class, source kind, bytecode version,
byte count, output file, raw model path and whether attributes were present.
Compiled files are the bytes after the eight-byte signature (version and type
version are the first two bytes; the 24-byte trailer is included).

## 8. Test vectors

A minimal synthetic compiled source, built only from the layout above (not
from Roblox bytes):

| Byte | Value |
|-----:|:------|
| 0-7 | `52 7a 10 4a 5b 32 09 e0` |
| 8 | `0e` (version 14) |
| 9 | `03` (type version 3) |
| 10 | `01` (one string) |
| 11 | `04` (string length) |
| 12-15 | `6d 6f 64` (`mod`) |
| 16 | `00` (end of user-data map) |
| 17 | `01` (one function) |
| 18 | `02` (function length) |
| 19-20 | `00 00` (function bytes; opaque in this synthetic vector) |
| 21 | `00` (main index) |
| 22-45 | 24 opaque trailer bytes |

Expected: version 14, type version 3, string table `["mod"]`, one function,
trailer length 24. A model whose root is `PatchRoot` with a child
`ModuleScript` carrying this value flattens to `CoreScripts/Name`; a model with
root `PatchRoot/CoreScripts` produces raw path
`PatchRoot/CoreScripts/Name`.

## 9. Confidence labels

| Label | Meaning |
|:------|:--------|
| **Confirmed** | Reproduced by more than one independent observation or consistent across every measured file |
| **High confidence** | Strongly supported, but a different client build could plausibly differ |
| **Medium confidence** | Observed once or inferred from a public format without an independent check |
| **Low confidence** | A hypothesis recorded so the next investigator can test it |
| **Open** | Not established |

| Claim | Confidence |
|:------|:-----------|
| Desktop executables do not embed the pack; it is `ExtraContent/models` content | Confirmed |
| Android embeds the same models in `base.apk` | Confirmed |
| The pack root is `PatchRoot` with `CoreScripts` and `DataModelInstances` | Confirmed |
| `PatchRoot/DataModelInstances` maps to the DataModel root | High confidence |
| All core-pack scripts are `ModuleScript`s with compiled `Source` | Confirmed |
| Compiled source = 8-byte signature + Luau v14/type-3 container + 24-byte trailer | Confirmed |
| The 24-byte trailer is an integrity tag or key material | Low confidence; purpose open |
| Stock Luau cannot execute the instruction stream directly | High confidence (one probe on stock 0.748) |
| The 0.750 and Android packs contain the same packages | High confidence; counts differ, exact package set not diffed |
| A zstd-at-offset-8 source encoding exists | Medium confidence; not observed in the packs |

## 10. Open questions

1. What are the 24 trailing bytes? A signature, a MAC, a decryption key or a
   client-specific checksum would all fit the observation. Until this is
   answered, do not strip or alter them.
2. What instruction transform does the client apply? The container is standard
   Luau serialization, but the instructions are not stock Luau 0.714/0.748
   opcodes. A runtime host that wants to execute these chunks needs the
   client's opcode mapping (a separate, carefully reviewed task).
3. Is the zstd-at-offset-8 encoding used for any CoreScripts delivered outside
   the measured packages? It is accepted by the engine's source reader but was
   not present in 0.750 or 2.748.
4. Does `PatchRoot/CoreScripts` map to `CoreGui` verbatim, or does the engine
   rename/merge entries before the scripts are installed? The pack paths are
   clear; the final DataModel names for the registry are inferred from the
   `CoreScriptSyncService` surface and not observed live.
5. Do the 0.750 and Android packages include identical module versions? The
   counts and sizes differ, which is expected for different client versions;
   a module-level diff was not performed.
