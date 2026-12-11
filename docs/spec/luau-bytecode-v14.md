# Luau bytecode v14 compiled sources

Status: behavioural format specification for the compiled Lua the official
client ships in its `ExtraContent` patch models, and for `rbx-bytecode`'s
translation of it to stock Luau. It describes bytes and observable behaviour
only; it contains no Roblox Lua, no decompiled code and no Roblox assets.

## 1. Scope

The client's app shell and core scripts are `ModuleScript`s whose `Source`
property is not text but a **compiled source**: an eight-byte signature, a Luau
serialized chunk, and a 24-byte digest. The same-version Studio tree does not
contain the patch's `CorePackages/Workspace/Packages` (34,817 modules in
`InExperience`: app, chat, flags and shared UI code), so translation is needed
for the in-experience CoreGui as well as for the `UniversalApp` shell. This
document covers:

- where those values appear and what they contain;
- the container layout, including the string table, userdata mapping, function
  blobs and main-function index;
- the opcode encoding that makes the chunk unloadable by stock Luau, with the
  exact transform and the evidence for it;
- the relationship to stock Luau 14, including which compiler settings and
  compiler revisions reproduce it;
- the 24-byte trailer: what is established and what remains unknown;
- the separate `RSB1` wrapper seen in the executable, and why it is not used by
  the content packs;
- how `crates/rbx-bytecode` turns a compiled source into a chunk the vendored
  Luau VM loads, and its limits.

Out of scope: the Luau VM's instruction semantics (public Luau source covers
them), the `rbxm` container that carries the values (see
`docs/spec/formats-binary.md` and `corescripts-pack.md`), and the CoreScript
API surface (`docs/spec/corescripts-runtime.md`, `luaapp.md`).

## 2. Sources and confidence

| Key | Source | Used for |
|:---:|:-------|:---------|
| L1 | Luau `Common/include/Luau/Bytecode.h` and `Common/include/Luau/BytecodeUtils.h`, MIT, at the revision vendored by `mlua-sys 0.14.0` (`luau0-src 0.24.1+luau748`) | version numbers, opcode numbering, `getOpLength`, constant tags, proto flags |
| L2 | Luau `Bytecode/src/BytecodeBuilder.cpp` and `VM/src/lvmload.cpp`, same revision | serialized field order, varints, which opcodes carry an auxiliary word |
| C1 | Public community reference: `PolarisHub/luau-disassembler-decompiler` README, section "Roblox (obfuscated) bytecode" — <https://github.com/PolarisHub/luau-disassembler-decompiler> | the statement that production Roblox bytecode stores `encoded = op * 227 mod 256` and decodes with `203` |
| P1 | `extracontent-models.zip` for client `0.750.0.7502041`: `UniversalApp.rbxm`, `InExperience.rbxm`, `CrossExpVoiceDataModelPatch.rbxm`, read with `rbx-formats` | counts, paths, source bytes and the 24-byte trailer |
| P2 | Same-version Studio `extracontent-scripts.zip` (`CoreScripts/`, `Modules/`, `ServerCoreScripts/`) | source counterparts for differential compilation |
| M1 | Differential compilation performed for this document: the 2,017 patch/Studio module pairs, stock Luau 748 at optimization 0–2 and debug level 1 | opcode transform, compiler equivalence, trailer determinism |
| B1 | `RobloxPlayer` 0.750.0.7502041 (macOS), byte search | `RSB1` marker count and file offsets |

Confidence labels:

- **Observed**: read directly from the pack bytes or from a measured run.
- **High**: observed and reproduced against the stock compiler, or supported by
  two independent sources.
- **Medium**: one observation plus a plausible reading.
- **Inference**: derived from names or community reports.

## 3. Where compiled sources appear

Every `ModuleScript` in the three 0.750 `DataModelPatch` packs has a
`Source` that begins with `52 7a 10 4a 5b 32 09 e0`. Counts are Observed from
P1 (bytes after the signature; the 24-byte trailer included):

| Pack | Scripts | Text sources | Bytecode sources | Source bytes |
|:-----|--------:|-------------:|-----------------:|-------------:|
| `UniversalApp` | 4,820 | 0 | 4,820 | 62,979,892 |
| `InExperience` | 41,762 | 0 | 41,762 | 70,889,548 |
| `CrossExpVoiceDataModelPatch` | 1,691 | 0 | 1,691 | 1,087,790 |

The values are ordinary `Source` properties of class `ModuleScript`; the
engine's loaders do not distinguish them at the property level. The patcher
installs the instances as described in `corescripts-pack.md` §4.

The eight-byte signature is followed by a **stock Luau 14 serialized chunk**.
The version byte (14) and type-encoding byte (3) are inside Luau's documented
range for the vendored compiler, so the container's framing is standard Luau;
only the instruction encoding differs (§5).

## 4. Container layout

All multi-byte integers below are Luau's unsigned 7-bit varints unless stated
otherwise. The field order is exactly `BytecodeBuilder::finalize` from L2.

| Offset | Size | Field |
|-------:|-----:|:------|
| 0 | 8 | signature `52 7a 10 4a 5b 32 09 e0` |
| 8 | 1 | Luau bytecode version; `14` in every measured value |
| 9 | 1 | Luau type-encoding version; `3` in every measured value |
| 10 | varint | string-table count |
| … | … | per string: varint length, then that many bytes |
| … | 1 + varint | userdata type mapping entries: `u8 type index` + `varint string index`, terminated by index `0` |
| … | varint | function count |
| … | … | per function: varint byte length, then that many function bytes |
| … | varint | main-function index |
| … | 24 | trailer (§7) |

Each function blob is a standard Luau proto:

```
maxstacksize:u8 numparams:u8 numupvalues:u8 isvararg:u8 flags:u8
typeinfo_len:varint typeinfo[typeinfo_len]
code_count:varint code[code_count]:u32le
constant_count:varint constants...
proto_count:varint child_proto_indices...
linedefined:varint debugname:varint
lineinfo... locvars... upvalue_names...
```

`rbx-bytecode` only parses as far as `code`: the header, the type-info length,
and the instruction words. That is sufficient to rewrite opcodes; the VM
validates the rest.

**Debug information (High).** The values match a compile at Luau debug level 1:
line information is present, the local-variable name table is empty, and the
string table is the level-1 string set. For `CaptureModeModuleStarterScript`
(the same source compiled from the Studio tree) the string-table counts are 55
at level 0, 57 at level 1 and 64 at level 2; the pack value has 57. Comments,
type annotations and source text are not stored.

## 5. Opcode encoding

**High, and independently documented (C1).** Each 32-bit instruction word is
stock Luau data except that its **opcode byte** is stored as

```
stored = (opcode * 227) mod 256
opcode = (stored * 203) mod 256     // 227 * 203 ≡ 1 (mod 256)
```

Only the low byte of an instruction header is transformed. The upper three
bytes (A/B/C/D operands) are unchanged, and **auxiliary words are not
transformed**: a `GETTABLEKS` auxiliary word holds a small constant index
verbatim, and applying the decode to it would produce a large out-of-range
index.

# Evidence

1. **Whole-instruction equality (Observed, High).** Of the 2,017 patch modules
   that have a same-path Studio source counterpart, compilation with the
   vendored stock compiler reproduces every function's instruction array
   byte-for-byte (after decoding the pack's opcode bytes) for 353 modules at
   optimization level 2 and 349 at level 1, both at debug level 1 (the sets
   overlap; simple modules compile identically at both levels). At level 2,
   4,298 of 14,534 functions match; at level 1, 4,130. This pins the transform
   for the 46 opcodes those modules use.
2. **Structural validity of the whole corpus (Observed, High).** Decoding only
   opcode bytes and walking each function with stock `getOpLength` yields a
   valid instruction stream for all 48,273 measured sources: 9,972,984
   instructions, 79 distinct opcodes, no opcode above 94, no missing auxiliary
   word, and every auxiliary constant index in range. Decoding every word
   instead (including auxiliary words) fails immediately on `GETTABLEKS`
   constants, which is how the opcode-only scope was established.
3. **Loader acceptance and execution (Observed, High).** All 48,273 translated
   chunks load in the vendored Luau VM. Two real modules with same-path Studio
   sources (`Modules/PlayerList/createShallowEqualAndTables` and
   `Modules/Server/getServerArchitectureSuffix`) execute with the same results
   as the stock-compiled source over multiple inputs, including a `pcall` that
   throws. The ignored tests in `crates/rbx-bytecode/tests/real_modules.rs`
   reproduce this against a local content cache.
4. **Auxiliary words (Observed, High).** In `WhatsNew`'s first proto the
   `GETTABLEKS` keys are constant indices 2, 3 and 6; their auxiliary words are
   exactly `00 00 00 02`, `00 00 00 03` and `00 00 00 06`. Multiplying them by
   203 would turn them into 150, 97 and 194, which exceed the proto's seven
   constants. The official loader's rewrite pass asserts the stock range, so
   the auxiliary word is plain data.
5. **`FASTCALL` is one word (Observed, High).** Stock `getOpLength` has no
   `LOP_FASTCALL` case: the instruction carries its skip distance to the
   following `CALL` in `C`, and the word after it is the
   `GETIMPORT`/`MOVE`/`GETUPVAL` it may jump over. Listing 68 as an
   auxiliary-word opcode desynchronizes the walk; the next instruction's
   opcode is then left encoded (`0x0c` stored as `0xa4` for a `GETIMPORT`)
   and the VM executes an unknown opcode. `v14::takes_aux(68)` is therefore
   false, and the structural verifier (below) walks every module with the
   stock `getOpLength` set.
6. **`CAPTURE`'s unused C byte (Observed, High).** Roblox's compiler stores
   `C = 0xFF` for a register capture by reference (`CAPTURE A = 1`, `LCT_REF`),
   `C = 0` for value and upvalue captures. Stock Luau reads only `A` and `B`
   in `LOP_CAPTURE`, so both forms execute identically. The pre-extracted
   supplement zeroed the byte; the translator preserves the pack's byte
   because translation changes only opcode bytes. The two translations differ
   on no other byte.

The public reference C1 describes the same transform and reports that the
decoder brute-forces the multiplier per chunk (`203` for current Roblox, `1`
for plain bytecode). The differential evidence above is what establishes it for
this exact client version; C1 is corroboration, not the source of the bytes.

**Opcodes (Observed).** All 79 opcodes that occur are stock Luau 14 opcodes.
The corpus does not use 16 stock opcodes at all:

| Opcode | Name | Semantics in stock Luau 14 |
|-----:|:-----|:---------------------------|
| 1 | `BREAK` | debugger break |
| 62 | `NATIVECALL` | VM-internal native dispatch pseudo-instruction |
| 66 | `LOADKX` | load a constant with a 24-bit index |
| 67 | `JUMPX` | long jump |
| 69 | `COVERAGE` | coverage hit counter |
| 83 | `GETUDATAKS` | userdata field access, atom fast path |
| 84 | `SETUDATAKS` | userdata field store, atom fast path |
| 85 | `NAMECALLUDATA` | userdata method call, atom fast path |
| 86 | `NEWCLASSMEMBER` | experimental class member |
| 87 | `CALLFB` | call with feedback slot |
| 88 | `CMPPROTO` | closure proto identity check |
| 90 | `NEWCLASS` | experimental class |
| 91 | `CONSTRUCT` | experimental class construction |
| 92 | `FINCONSTRUCT` | experimental class construction fallback |
| 93 | `GETPRIVATEFIELD` | private class field read |
| 94 | `SETPRIVATEFIELD` | private class field write |

The official compiler at this version emits `CALL` (21), not `CALLFB` (87), and
does not emit the class or userdata-atom families. There are no new opcodes and
no opcodes without a stock equivalent in the measured content. Appendix A lists
the observed frequencies.

## 6. Relationship to stock Luau 14

The container is not a fork-specific format:

- **Version fields:** 14 and 3, the same values `luau0-src 0.24.1+luau748`
  compiles to.
- **Container fields:** string table, userdata mapping, function lengths and
  main index match the public writer exactly.
- **Instruction streams:** for 353 modules the decoded streams equal the stock
  compiler's output exactly at one of the standard optimization levels.
- **Constants and debug data:** the constant tables of matched modules have the
  same entries. Where a module does not match, the difference is in the
  compiler's optimization/inlining choices and native type information, not in
  the serialization. For example, `createShallowEqualAndTables` has identical
  instruction arrays for all three functions, while one proto carries a type
  information blob the vendored compiler does not emit and the proto flags
  differ by the `LPF_INLINABLE` bit; `CaptureModeModuleStarterScript` has code
  size differences of one to five instructions.
- **Source revisions:** the Studio tree is a different build's source. Modules
  whose text changed between the client build and the Studio build compile to
  different code even though the format is identical; this accounts for the
  modules that do not match at any optimization level.

**Compiler settings (High).** Debug level 1, and optimization level 1 or 2
depending on the module (the compiler honors per-module `--!optimize`
directives). The Studio compiler used for comparison is the vendored
`luau0-src 0.24.1+luau748`; this is the same code-generation lineage as the
client's, as shown by the exact matches. For some modules the client's compiler
emits native type information and inlining flags that the vendored compiler
does not; `createShallowEqualAndTables` is one (a type-information blob and the
`LPF_INLINABLE` bit), and neither affects the instruction stream. No bytecode
in the corpus is newer than what the vendored VM accepts.

## 7. The 24-byte trailer

Every measured compiled source has exactly 24 bytes after the main-function
index. They are not part of the Luau container: the stock serializer ends at
the main-function index, and the stock loader reads no further fields.

Measured properties (Observed):

| Property | Measurement |
|:---------|:------------|
| Length | 24 bytes on all 48,273 sources |
| Entropy | 7.997 bits/byte over 4,820 UniversalApp trailers |
| Determinism | In `InExperience` and `UniversalApp` there are 25,356 distinct payloads and 25,356 distinct trailers; no trailer is shared by two distinct payloads |
| Cross-pack stability | 4,406 payloads occur in both packs with the identical trailer |
| Duplicates | Repeated payloads (identical chunks at different paths) share the trailer |
| Common hashes | No match for SHA-1, SHA-224/256/384/512, SHA3-224/256/384/512, MD5, BLAKE2b/2s (24-byte digest), or any 24-byte window of BLAKE3/SHA-2/SHA-3 digests of the container (with or without signature) or of the translated chunk |
| Source hashes | No match for the same digest set over the Studio source text of three modules whose instruction streams match exactly |

**High confidence:** the trailer is a deterministic digest-like value of the
compiled script, computed by the official build pipeline (a truncated keyed
hash, MAC or signature is consistent with the evidence). It is not a random
per-file nonce, not path- or pack-dependent, and not needed to execute the
chunk. **Medium:** it is best explained by an integrity signature whose
algorithm and key are not public. **Open:** whether the official VM verifies
it for content loaded from the install's `ExtraContent` (as opposed to scripts
arriving over the network). The vendored VM does not, and the translator drops
it.

A host must not invent a trailer for translated output and must not reject a
source whose trailer is absent when it only needs to execute the chunk. The
translator returns a plain Luau chunk ending at the main-function index.

## 8. The `RSB1` wrapper

The executable contains four `RSB1` markers (B1, file offsets 22,696,494,
22,701,693, 22,702,095 and 105,664,368 in the macOS build). None of the 48,273
content-pack sources uses them; every one starts with the eight-byte signature.

Community reports describe a second in-transit encoding: the ASCII marker
`RSB1`, a `u32` decompressed size, a zstd frame, with the whole blob XORed with
a key derived from an xxHash32 of it
(<https://deepwiki.com/xenoexecutorv1/XenoExecutor/2.3-bytecode-compilation-and-compression-pipeline>).
Confidence: **Inference**; the structure is not observed in this project's
content and is not needed for the LuaApp shell. It is recorded so a later
loader recognizes the marker rather than misparsing it. `rbx-bytecode` does not
implement it; see §11.

## 9. Translation

`crates/rbx-bytecode` implements the inverse transform.

```
compiled Source
  ├─ verify signature 52 7a 10 4a 5b 32 09 e0
  ├─ parse version 14 / type version 3, string table, userdata map,
  │   function lengths and main index
  ├─ for each function: locate the code array, then for each instruction word
  │     op = (word.low_byte * 203) mod 256
  │     reject op > 94; require an auxiliary word when op takes one
  │     write op back into the low byte
  ├─ verify every decoded function (see below)
  └─ re-emit header + functions + main index (trailer dropped)
```

**Structural verification.** The vendored VM trusts bytecode: `LOADK`,
`GETIMPORT`, `NEWCLOSURE`, the jump instructions and register operands are
indexed without bounds checks, so a bad chunk can crash instead of returning a
load error. Translation therefore ends with a verification pass over the
decoded functions. It parses each prototype's header, constants (including
table shapes and closure/class references) and child-prototype list, then
checks:

- the instruction stream is framed by the stock `getOpLength` set, with no
  unknown opcode and no missing auxiliary word;
- every register operand is below `maxstacksize`, including the multi-register
  forms (`CALL`/`RETURN`/`GETVARARGS`/`SETLIST` counts, `CONCAT` ranges, and
  the numeric/generic loop layouts);
- every constant index (immediate, auxiliary, import path and `K` operand) is
  inside the constant table, and `GETIMPORT`/`DUPTABLE`/`DUPCLOSURE` reference
  the right constant kind;
- every upvalue operand is below `numupvalues` and every child prototype or
  closure constant names a function that exists;
- every jump (`JUMP`, `JUMPX`, conditional comparisons, loop edges,
  `LOADB` and the fast-call/`FINCONSTRUCT` skip) lands on an instruction
  boundary and never on an auxiliary word or a closure's `CAPTURE` sequence;
- each `NEWCLOSURE`/`DUPCLOSURE` is followed by exactly its child's number of
  `CAPTURE` instructions, and a `CAPTURE` never appears elsewhere;
- each fast call targets a `CALL`, and `FASTCALL` is followed by one of
  `GETIMPORT`, `MOVE` or `GETUPVAL`.

A failed check is a typed error naming the function and instruction, and the
module is not installed. The full 0.750 corpus passes: 48,273/48,273 modules,
9,972,984 instruction words.

The public API:

| Function | Purpose |
|:---------|:--------|
| `is_compiled_source(&[u8]) -> bool` | signature check |
| `to_loadable(&[u8]) -> Result<Vec<u8>, Error>` | host-facing entry point: compiled `Source` → bytes `mlua` loads as binary; equivalent to `translate_source` |
| `translate_source(&[u8]) -> Result<Vec<u8>, Error>` | explicit form of `to_loadable` |
| `v14::Container::parse(&[u8])` | inspect the container, string table, functions, main index and trailer |
| `v14::Container::translate()` / `encode()` | decode / re-encode one container |
| `v14::Container::verify()` / `v14::verify(&[u8])` | verify a stock chunk's prototypes and instruction streams |
| `v14::decode_opcode` / `encode_opcode` | the transform and its inverse |
| `v14::takes_aux(op)`, `v14::locate_code(blob)` | instruction framing helpers |

`Container::translate()` verifies its own output, so the host-facing
`translate_source`/`to_loadable` never returns a chunk that failed the checks
above. Errors are typed and never guessed: missing signature, truncation,
unsupported version, an opcode above 94, a missing auxiliary word, an operand
outside its table, a jump between instructions, or a malformed prototype are
rejected. Translation does not rewrite constants or debug data; verification
parses them, and the VM loads them unchanged, exactly as it does for a stock
chunk.

**Runtime use.** A script host should:

1. load text `Source` values as before (Studio source trees and rustblox's own
   modules);
2. if `is_compiled_source`, call `to_loadable` (or `translate_source`), then
   pass the result to the Luau loader with the module's chunk name and
   environment;
3. treat a translation error as a script compile error for that module, not as
   fatal client state.

No trailer verification, no re-signing and no source reconstruction is needed.
The translated chunk is plain Luau 14 bytecode and can be cached in memory per
module.

## 10. Tests and evidence artifacts

- `crates/rbx-bytecode/tests/synthetic.rs` (default, no Roblox bytes): compiles
  synthetic sources with the vendored compiler, encodes them with the
  documented transform, appends a synthetic trailer, and requires the
  translator to reproduce the stock chunk byte-for-byte. Sources cover every
  auxiliary-word family and nested prototypes; the dummy implementations of
  `FASTCALL`, conditional jumps, `NEWCLOSURE`, `DUPCLOSURE`, loop registers and
  `SUBRK`/`DIVRK` operands are checked against the compiler. Crafted chunks
  with an unknown opcode, an out-of-range register, constant, prototype or
  jump, a missing auxiliary word, and a broken capture sequence are rejected
  with the matching typed error. A chunk that leaves the instruction after
  `FASTCALL` encoded, the historical crash, is rejected as an unknown opcode.
- `crates/rbx-bytecode/tests/real_modules.rs` (ignored, needs Roblox content):
  compares instruction streams against same-version Studio sources, executes
  two real modules against the Studio-compiled versions, bulk-translates and
  loads every `.luau.bc` under `RBX_BYTECODE_BULK_DIR`, and verifies all 48,273
  sources of the three 0.750 packs.
- Measured locally on the 0.750 content cache: 41,762/41,762 `InExperience`,
  4,820/4,820 `UniversalApp` and 1,691/1,691 `CrossExpVoiceDataModelPatch`
  modules translated and verified; 9,972,984 instructions validated.
- The pre-extracted supplement (`source/CoreGui`) agrees with the translator
  byte-for-byte on 23,090 same-size modules; the remaining 1,665 differ only in
  the unused `CAPTURE` C byte described in §5 evidence 6.
- `docs/spec/corescripts-pack.md` §5.2 records the container's existence and
  its earlier negative load result; this document supplies the missing opcode
  transform. That spec's counts and the 24-byte-trailer observations agree.

## 11. Open questions

1. **Trailer algorithm.** The exact digest/MAC/signature and its key are not
   public. Not blocking: execution does not need it. A future integrity check
   would need either the algorithm or the client's verification path.
2. **VM verification of the trailer.** Whether the official client verifies
   the trailer at load time for local content is not established. Content
   loaded through the standard patch pipeline may be covered by the surrounding
   `rbxm` asset signature instead.
3. **`RSB1`.** The XOR key derivation, zstd frame details and where such
   sources are used are not established here. The content packs do not need
   them; a networking path that receives compiled scripts may.
4. **Per-module optimization.** The exact `--!optimize` directive set used for
   each patch module is not recorded in the pack; the differential matches at
   levels 1 and 2 are the evidence that the compiler is otherwise the same.
   This matters only to byte-identical reproduction, not to execution.
5. **Future versions.** The transform is version-specific by construction (the
   opcode table changes with each Luau bytecode version). `rbx-bytecode`
   deliberately rejects versions other than 14 and type versions other than 3;
   a future client needs the differential procedure repeated, not a heuristic
   multiplier guess.

## Appendix A — observed opcode frequencies

Combined over the three 0.750 packs (48,273 modules, 9,972,984 instructions).
All opcodes are stock Luau 14; the 16 opcodes not listed have frequency zero.

| Opcode | Name | Count | Opcode | Name | Count |
|-----:|:-----|------:|-----:|:-----|------:|
| 0 | `NOP` | 5,539 | 47 | `ANDK` | 11 |
| 2 | `LOADNIL` | 164,403 | 48 | `ORK` | 10,448 |
| 3 | `LOADB` | 143,285 | 49 | `CONCAT` | 10,530 |
| 4 | `LOADN` | 295,156 | 50 | `NOT` | 7,476 |
| 5 | `LOADK` | 623,371 | 51 | `MINUS` | 2,389 |
| 6 | `MOVE` | 591,892 | 52 | `LENGTH` | 13,180 |
| 7 | `GETGLOBAL` | 2,682 | 53 | `NEWTABLE` | 163,576 |
| 8 | `SETGLOBAL` | 1,538 | 54 | `DUPTABLE` | 207,573 |
| 9 | `GETUPVAL` | 946,475 | 55 | `SETLIST` | 38,843 |
| 10 | `SETUPVAL` | 14,825 | 56 | `FORNPREP` | 2,465 |
| 11 | `CLOSEUPVALS` | 7,195 | 57 | `FORNLOOP` | 2,465 |
| 12 | `GETIMPORT` | 479,173 | 58 | `FORGLOOP` | 20,988 |
| 13 | `GETTABLE` | 33,188 | 59 | `FORGPREP_INEXT` | 2,072 |
| 14 | `SETTABLE` | 41,694 | 60 | `FASTCALL3` | 1,959 |
| 15 | `GETTABLEKS` | 1,811,945 | 61 | `FORGPREP_NEXT` | 2,357 |
| 16 | `SETTABLEKS` | 1,102,855 | 63 | `GETVARARGS` | 1,719 |
| 17 | `GETTABLEN` | 5,359 | 64 | `DUPCLOSURE` | 85,863 |
| 18 | `SETTABLEN` | 22,179 | 65 | `PREPVARARGS` | 49,563 |
| 19 | `NEWCLOSURE` | 126,348 | 68 | `FASTCALL` | 5,601 |
| 20 | `NAMECALL` | 162,467 | 70 | `CAPTURE` | 598,789 |
| 21 | `CALL` | 1,049,787 | 71 | `SUBRK` | 1,255 |
| 22 | `RETURN` | 333,214 | 72 | `DIVRK` | 309 |
| 23 | `JUMP` | 130,955 | 73 | `FASTCALL1` | 35,419 |
| 24 | `JUMPBACK` | 4,515 | 74 | `FASTCALL2` | 19,060 |
| 25 | `JUMPIF` | 55,706 | 75 | `FASTCALL2K` | 5,656 |
| 26 | `JUMPIFNOT` | 175,696 | 76 | `FORGPREP` | 16,559 |
| 27 | `JUMPIFEQ` | 18,153 | 77 | `JUMPXEQKNIL` | 118,231 |
| 28 | `JUMPIFLE` | 1,986 | 78 | `JUMPXEQKB` | 5,018 |
| 29 | `JUMPIFLT` | 4,107 | 79 | `JUMPXEQKN` | 23,942 |
| 30 | `JUMPIFNOTEQ` | 35,835 | 80 | `JUMPXEQKS` | 43,854 |
| 31 | `JUMPIFNOTLE` | 5,408 | 81 | `IDIV` | 19 |
| 32 | `JUMPIFNOTLT` | 15,141 | 82 | `IDIVK` | 46 |
| 33 | `ADD` | 13,152 | 89 | `FASTPCALL` | 4,661 |
| 34 | `SUB` | 8,649 | | | |
| 35 | `MUL` | 9,720 | | | |
| 36 | `DIV` | 2,359 | | | |
| 37 | `MOD` | 241 | | | |
| 38 | `POW` | 106 | | | |
| 39 | `ADDK` | 8,913 | | | |
| 40 | `SUBK` | 4,167 | | | |
| 41 | `MULK` | 4,201 | | | |
| 42 | `DIVK` | 3,186 | | | |
| 43 | `MODK` | 505 | | | |
| 44 | `POWK` | 154 | | | |
| 45 | `AND` | 1,385 | | | |
| 46 | `OR` | 2,278 | | | |
