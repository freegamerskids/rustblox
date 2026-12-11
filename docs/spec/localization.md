# Localization

Status: implemented. This document is the behavioural contract for the
engine-side localization surface: the core translation package, the
`LocalizationService` / `LocalizationTable` / `Translator` API semantics the
core scripts use, the locale fallback chain and the format substitution rules.
It describes what is observable and what a host must do; it contains no Roblox
Lua or translation bytes.

## 1. Scope

In scope:

- the `extracontent-translations.zip` package, its CSV layout and where it
  unpacks;
- the `LocalizationTable.Contents` JSON format and how the core tables attach
  to `LocalizationService`;
- the public `LocalizationService`, `LocalizationTable` and `Translator`
  members the CoreScripts call, and their fallback behaviour;
- the client locale (`--locale`) and the per-player locale;
- format substitution for `{1}`, `{name}`, `{name:int}` and
  `{name:translate}`;
- how the in-experience UI loads its generated `Locales` module tables from
  `CoreGui.RobloxGui.Modules.Common.Locales`.

Out of scope:

- cloud game localization tables, translation scraping/export prompts, the
  auto-translate events and `Prompt*` members (they need Roblox services the
  player does not speak);
- text shaping, fonts and RTL rendering (`docs/spec/gui-layout.md`,
  `docs/spec/client-content.md`);
- the official client's network locale negotiation (`docs/spec/auth-ticket.md`
  records the join fields).

## 2. Sources and confidence

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Setup deploy manifest `https://setup.rbxcdn.com/version-70bb79661b974de9-rbxPkgManifest.txt` | package name, MD5 and sizes |
| S2 | `extracontent-translations.zip` of the pinned deploy, read with the client-package cache | archive entry names, CSV header, row and locale sets |
| S3 | InExperience patch `rbxasset://models/InExperience/InExperience.rbxm` of the pinned deploy, read with `rbx-formats` | `CoreScriptLocalization`/`Trimmed` instances, `Contents` JSON shape, `SourceLocaleId` |
| S4 | Tracker `Full-API-Dump.json` at `4b5c98b994505976bace94f57b458306d223e7f2` (0.750.0.7502041) | member names, parameter lists and security labels |
| S5 | The Studio source tree and the generated `CoreGui.RobloxGui.Modules.Common.Locales` modules in the git-ignored cache | which table the in-experience localization library reads and which keys it contains |
| S6 | CoreScripts call sites (`RobloxTranslator`, `LocalizationProvider`, `GameTranslator`, `ChatLocalization`) | which API and fallback shapes scripts rely on |

Confidence: Observed for the package layout, CSV shape, patch instances and
key sets. High for the API member list (S4) and for the call shapes used by
the scripts (S6). Medium for the exact locale fallback order and the treatment
of empty cells, where the official engine's internals are not observable; the
rules below are what this host implements and what the scripts rely on.

## 3. The translations package

### 3.1 Manifest and unpack layout

The pinned manifest lists:

```text
extracontent-translations.zip
05ad996224bf0ecb21cd232070fbbd2b
610717
1919259
```

It is fetched and MD5-verified by `rbx_assets::ClientPackages` like every other
deploy package and unpacks into `<cache>/<version>/ExtraContent/translations`.
The archive entries are:

| Entry | Bytes | Role |
|:------|------:|:-----|
| `\` | 0 | root marker |
| `CoreScriptLocalization.csv` | 1512425 | full core table |
| `CoreScriptLocalizationTrimmed.csv` | 406834 | trimmed core table |

The archive is also present in the Studio package cache
(`<version>/studio/extracontent-translations.zip`) after
`player corescripts fetch-source`; `ClientPackages` accepts that location as an
offline cache after checking the same manifest MD5 and sizes.

The `translations` path prefix selects the package on demand, like `fonts` or
`LuaPackages`; `load_core_translation_csvs` is the only reader the player uses.

### 3.2 CSV format

Both files are UTF-8 with a byte-order mark and use RFC 4180 quoting (commas,
CR/LF and doubled quotes inside quotes). The header is:

```text
Key,Context,Example,Source,de,en-us,es,es-es,fr,id,it,ja,ko,pt,pt-br,ru,th-th,zh-cn,zh-tw,zh-cjv,pl,vi,tr,ar
```

- `Key` is the lookup key; `Source` is the source-language text and `Example`
  is translator guidance. `Context` distinguishes equal sources.
- Every column after `Example` is a locale identifier. A cell that is absent
  or empty is not a translation; the fallback chain continues.
- Empty keys occur in the published file (for example one `Resume` row). They
  cannot be looked up and are skipped.
- At the pinned version the full file has 1604 data rows and 1230 unique keys:
  340 `CoreScripts.*`, 509 `Feature.*`, 164 `InGame.*` and the remainder in
  package-specific namespaces. It contains no `CoreScripts.InGameMenu.*` key;
  the in-experience menu's keys live in the generated `Locales` modules
  (section 5). The trimmed file has 469 rows.

`rbx_services::localization::entries_from_csv` implements this parser and is
tested with synthetic quoting, CRLF, a BOM, empty cells and empty keys.

### 3.3 `LocalizationTable.Contents`

The patch carries two `LocalizationTable` instances in
`PatchRoot/CoreScripts`: `CoreScriptLocalization` and
`CoreScriptLocalizationTrimmed`. Both have `SourceLocaleId = "en-us"` and a
`Contents` string holding a JSON array:

```json
[
  {
    "key": "CoreScripts.Ads.Label.Teleporting",
    "source": "Teleporting...",
    "values": { "en-us": "Teleporting...", "de": "Teleportiere ..." }
  }
]
```

`context`, `example` and arbitrary locale keys are optional. The same JSON is
what `LocalizationTable:GetContents`/`SetContents` read and write, and what
`scripts::install_core_localizations` writes when the player builds the two
instances from the CSVs. `Contents` is the authoritative per-instance store;
the host also keeps a parsed cache keyed by instance.

## 4. Script API

The reflected members (S4) and their behaviour in this host:

### 4.1 `LocalizationService`

| Member | Behaviour |
|:-------|:----------|
| `RobloxLocaleId` | The client locale, normalized (`en-us`, `de`, `pt-br`). `RobloxForcePlayModeRobloxLocaleId` overrides it when set. |
| `SystemLocaleId` | The system locale. The player sets it to `--locale` as well; a host with an OS locale source may separate them. |
| `RobloxForcePlayModeRobloxLocaleId` | Core-only override, readable/writable by core scripts; empty when unset. Writing it also affects `RobloxLocaleId`. |
| `RobloxForcePlayModeGameLocaleId`, `ForcePlayModeGameLocaleId` | Accepted aliases of the same override. |
| `GameSourceLanguageId` | `en-us`. |
| `GetCorescriptLocalizations()` | Array of the installed `LocalizationTable` instances, in installation order. Empty before the player installs them. |
| `GetTableEntries(table)` | The entry array of one table (same shape as `LocalizationTable:GetEntries`). |
| `GetTranslatorForLocaleAsync(locale)` | Translator over every `LocalizationTable` under the service. |
| `GetTranslatorForLocale(locale)` | Synchronous compatibility spelling of the same lookup. |
| `GetTranslatorForPlayer(player)` / `...Async` | Translator for `player.LocaleId`, falling back to the service locale. |
| `SetRobloxLocaleId(locale)` | Core-only; sets the client locale. |
| `GetIsLoadingInternalTranslations()` | `false`; no cloud table is loaded. |
| `GetCountryRegionForPlayerAsync(player)` | Core-only; empty string (no network). |

### 4.2 `LocalizationTable`

| Member | Behaviour |
|:-------|:----------|
| `SourceLocaleId` | `en-us` by default; normalized on write. |
| `Contents` | JSON as in section 3.3. Reading parses the property; writing parses and caches it. |
| `GetContents()` / `SetContents(contents)` | The same JSON, string form. |
| `GetEntries()` | Array of `{Key, Source, Context?, Example?, Values}`. `Values` maps locale to text. |
| `SetEntries(entries)` | Replaces the entries and rewrites `Contents`. |
| `GetTranslator(locale)` | Translator over this table only. |
| `GetString(targetLocaleId, key)` | Translated text for one key through the fallback chain; the key when absent. |
| `SetEntryValue(key, source, context, localeId, text)` | Updates one locale value (creating the entry when absent) and rewrites `Contents`. |
| `SetEntry(key, targetLocaleId, text)` | Updates the first entry with `key`, creating one with `source = text` when absent. |

Not implemented: the `Prompt*` import/export members, the UGC analytics flag,
text scraping and `Remove*` mutations. They are outside the core UI's path.

### 4.3 `Translator`

A translator is a plain Lua table with:

- `LocaleId`: the normalized locale it was built for.
- `FormatByKey(key, args?)`: looks the key up, applies the fallback chain and
  substitutes the arguments. A missing key (or an entry with no source text)
  returns the key itself, which is what the core scripts' `pcall` wrappers
  expect.
- `Translate(context, text)`: matches an entry by source text (and context
  when given) and returns its localized text; an unmatched text is returned
  unchanged.
- `RobloxOnlyTranslate(context, text)`: same as `Translate`; the reflected
  member is core-only but the table object does not carry security.

### 4.4 Locale source

`--locale <ID>` sets the client locale for every context created by `play`,
`run` and `session`. The default is `en-us`. Identifiers are lowercased and
`_` becomes `-`, so `pt_BR` and `pt-br` are equivalent. The value is also
reported as `SystemLocaleId` unless a host supplies a separate system locale.

## 5. In-experience locale modules

The in-experience localization library
(`CorePackages.Workspace.Packages.InExperienceLocales.Localization`) does not
read `LocalizationService` tables. It requires
`CoreGui.RobloxGui.Modules.Common.Locales/<locale>` module scripts and builds
a `LocalizationContext` from them. The generated modules return a table with a
key-for-key `__index` fallback and contain the in-experience keys (for
example `CoreScripts.InGameMenu.Prompt.ResumeGame` → `Resume`).

The Studio source package contains two different tables:

- `CoreScripts/Modules/Common/Locales/en-us.lua` — the 1230-key engine core
  table (the same key set as the CSV). It omits the in-experience menu keys.
- `CoreGui/RobloxGui/Modules/Common/Locales/*.luau.bc` — pre-extracted
  generated tables with the full key set and every shipped locale.

The compiled InExperience patch also carries the generated tables. When both
representations exist, the generated tables must win:
`rbx_coregui::source::load` replaces the merged
`Modules/Common/Locales` subtree with the compiled patch's tree, or with the
pre-extracted `CoreGui` supplement when the patch is absent. This is what makes
the real menu resolve its labels. A cache with neither source falls back to
the Studio tree; if it has no `Locales` folder at all, `install` creates an
empty English module so the localization library still starts.

`GetCorescriptLocalizations` returns the CSV-backed engine tables, not the
generated `Locales` modules; the two are complementary and must not be
conflated.

Package-local tables are created by the scripts themselves and go through the
ordinary `LocalizationTable` API instead:

- `UIBlox/Translations/Translator.lua` creates `GuiService.UIBloxLocalization`
  from `GeneratedTranslations`, then calls
  `GetTranslator(LocalizationService.RobloxLocaleId)`;
- `Foundation/Utility/Localization/Translator.lua` creates a table under the
  main GUI from `Generated.Translations` and does the same;
- `ChatServiceInstaller` creates `ChatService.ChatLocalization` from
  `DefaultChatLocalization` and `ChatLocalization` calls
  `localizationTable:GetTranslator(LocalizationService.RobloxLocaleId)`.

These tables exercise `SetEntries`, `SourceLocaleId`, `GetTranslator` and
`FormatByKey` on a table instance; they do not read the core CSV tables.

## 6. Fallback and formatting

### 6.1 Locale chain

For a lookup in locale `l` with table source locale `s` (normally `en-us`):

1. the normalized exact locale (`pt-br`);
2. its base language (`pt`);
3. the source locale (`s`);
4. `en-us`, when not already tried;
5. the entry's `source` text;
6. the key (`FormatByKey`) or `nil` (`GetString`/`Translate`).

A locale cell that is empty is treated as absent. Duplicate locales in the
chain are removed. This matches the `getRelevantLanguages` order used by the
in-experience library for its own modules: exact, base language, then
`en-us`.

### 6.2 Substitution

`FormatByKey` replaces tokens of the form `{name}` and `{name:format}`:

| Token | Value |
|:------|:------|
| `{1}`, `{2}`, … | positional argument, 1-based |
| `{name}` | named argument key |
| `{name:int}` | the argument parsed as a number and rounded to an integer (non-numbers stay as text) |
| `{name:translate}` | the argument translated through the same translator (source text match) |

`{RBX_NAME}`-style named arguments are ordinary named arguments. Tokens whose
name is missing from `args` are left verbatim. The core CSVs use only `int`
and `translate` suffixes and named arguments; positional tokens appear in
community and plugin tables and are supported by the same code. No plural
forms occur in the core CSV; the host does not implement pluralisation, so a
table that renders plurals through multiple keys keeps working and an
`:int` suffix formats the count.

## 7. Tests

- `rbx_services::localization` unit tests: CSV quoting/BOM/empty cells, table
  naming, exact/base/source/en-us fallback, `int`/`translate`/named/positional
  substitution, translate-by-source/context, JSON round-trip and service
  bundle lookup.
- `rbx_script::tests::localization`: synthetic `LocalizationTable` and
  `LocalizationService` vectors, `GetTranslatorForPlayerAsync`, the forced
  play-mode locale override and its core-only enforcement.
- `rbx_assets::translations`: package selection, a synthetic verified fetch and
  an ignored real-cache read.
- `rbx_coregui::tests::source_tree`: the generated `Locales` subtree replaces
  the Studio core table.
- `player::tests::localization` (`#[ignore = "needs Roblox CoreScripts in
  rbx-corescripts-cache"]`): boots the real CoreScripts, checks
  `LocalizationService:GetTranslatorForLocaleAsync("en-us")` renders
  `CoreScripts.Ads.Label.Teleporting` as `Teleporting...`, and after Escape
  asserts the menu contains `Resume` and no raw `CoreScripts.InGameMenu.*`
  label.

## 8. Open questions

1. **Exact fallback for empty values.** The official engine may distinguish a
   deliberately empty translation from a missing cell. The published CSVs
   leave missing cells empty, so this host treats empty as missing. If a real
   table needs an intentional empty string, it can be stored through
   `SetEntryValue`.
2. **`ForcePlayModeGameLocaleId` versus `RobloxForcePlayModeRobloxLocaleId`.**
   The reflected surface has both the public-game and Roblox overrides. This
   host routes both to one locale and does not model the official precedence
   between them; the core UI only sets the Roblox one.
3. **`SystemLocaleId`.** The player reports `--locale` for both locale
   properties. A desktop host with an OS locale source should set the system
   one independently; no core UI path observed here depends on the
   distinction.
4. **The `CoreScripts.InGameMenu.Option.ResumeGame` spelling.** Early notes
   named this key. Neither the translation CSV nor the generated `Locales`
   modules of the pinned version contain it: the menu key is
   `CoreScripts.InGameMenu.Prompt.ResumeGame` (verified in the generated en-us
   module and the menu source). The ignored real test asserts the actual key.
5. **Plurals and locale-specific number formatting.** The core CSVs use
   `:int` only. The host rounds and prints ASCII digits; group separators and
   plural categories are not modelled until a core table needs them.
