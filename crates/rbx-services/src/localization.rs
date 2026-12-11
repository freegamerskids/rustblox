//! Localization tables: parsing, locale fallback and format substitution.
//!
//! This module is the dom-independent half of `docs/spec/localization.md`.
//! It parses the official core translation CSVs and the `Contents` JSON used
//! by `LocalizationTable`, selects a value through the documented fallback
//! chain and substitutes `Translator:FormatByKey` arguments.
//!
//! The types here are also the public bridge the player uses to install the
//! core tables into a script host: [`core_tables_from_csv`] produces
//! [`LocalizationTableData`], which the host turns into `LocalizationTable`
//! instances under `LocalizationService`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One localization entry.
///
/// `key` and `source` are the source-language key and text; `values` maps a
/// locale identifier such as `de` or `pt-br` to its translated text. The
/// `Contents` property of a `LocalizationTable` stores the same fields with
/// lowercase names, so the serde aliases accept both that form and the
/// PascalCase form scripts pass to `SetEntries`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizationEntry {
    /// The translation key.
    #[serde(default, alias = "Key")]
    pub key: String,
    /// The source-language text.
    #[serde(default, alias = "Source")]
    pub source: String,
    /// The optional context that distinguishes equal sources.
    #[serde(default, alias = "Context", skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The optional example text shown to translators.
    #[serde(default, alias = "Example", skip_serializing_if = "Option::is_none")]
    pub example: Option<String>,
    /// Translations by locale identifier.
    #[serde(default, alias = "Values")]
    pub values: BTreeMap<String, String>,
}

/// One localization table: a source locale and its entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalizationTableData {
    /// The instance name, e.g. `CoreScriptLocalization`.
    pub name: String,
    /// The locale of `LocalizationEntry::source`, normally `en-us`.
    pub source_locale: String,
    /// The table entries in file order.
    pub entries: Vec<LocalizationEntry>,
}

/// A failure while parsing a core translation CSV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvError {
    /// A quoted field is not closed before the end of the input.
    UnterminatedQuote,
    /// A record has fewer fields than the header.
    MissingColumn(&'static str),
    /// A row has a different field count from the header.
    RecordLength {
        /// The one-based input record number.
        record: usize,
        /// The header field count.
        expected: usize,
        /// The row field count.
        actual: usize,
    },
    /// The header has no `Key` or `Source` column.
    Header(String),
}

impl std::fmt::Display for CsvError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnterminatedQuote => write!(formatter, "unterminated quoted CSV field"),
            Self::MissingColumn(name) => write!(formatter, "translation CSV has no {name} column"),
            Self::RecordLength {
                record,
                expected,
                actual,
            } => write!(
                formatter,
                "translation CSV record {record} has {actual} fields, expected {expected}"
            ),
            Self::Header(detail) => write!(formatter, "translation CSV header: {detail}"),
        }
    }
}

impl std::error::Error for CsvError {}

/// Parses the two core translation CSVs into the tables the engine installs.
///
/// `full` is `CoreScriptLocalization.csv`; `trimmed` is
/// `CoreScriptLocalizationTrimmed.csv`, which may be empty. The returned
/// tables are `CoreScriptLocalization` and, when the trimmed file has rows,
/// `CoreScriptLocalizationTrimmed`, both with source locale `en-us`.
pub fn core_tables_from_csv(
    full: &str,
    trimmed: &str,
) -> Result<Vec<LocalizationTableData>, CsvError> {
    let mut tables = Vec::new();
    let full_entries = entries_from_csv(full)?;
    if !full_entries.is_empty() || !full.is_empty() {
        tables.push(LocalizationTableData {
            name: "CoreScriptLocalization".to_owned(),
            source_locale: "en-us".to_owned(),
            entries: full_entries,
        });
    }
    if !trimmed.trim().is_empty() {
        let entries = entries_from_csv(trimmed)?;
        tables.push(LocalizationTableData {
            name: "CoreScriptLocalizationTrimmed".to_owned(),
            source_locale: "en-us".to_owned(),
            entries,
        });
    }
    Ok(tables)
}

/// Parses one `CoreScriptLocalization.csv` into entries.
///
/// The header is `Key,Context,Example,Source,<locale>...`. Empty keys and
/// empty translation cells are skipped; a leading UTF-8 byte-order mark is
/// accepted.
pub fn entries_from_csv(text: &str) -> Result<Vec<LocalizationEntry>, CsvError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = parse_csv(text)?;
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let header = records.remove(0);
    let column = |name: &str| {
        header
            .iter()
            .position(|field| field.trim().eq_ignore_ascii_case(name))
    };
    let key_index = column("Key").ok_or(CsvError::MissingColumn("Key"))?;
    let source_index = column("Source").ok_or(CsvError::MissingColumn("Source"))?;
    let context_index = column("Context");
    let example_index = column("Example");
    let locale_columns: Vec<(usize, String)> = header
        .iter()
        .enumerate()
        .skip(4)
        .filter(|(_, name)| !name.trim().is_empty())
        .map(|(index, name)| (index, normalize_locale(name)))
        .collect();

    let mut entries = Vec::new();
    for (record_index, record) in records.into_iter().enumerate() {
        if record.len() < header.len() {
            return Err(CsvError::RecordLength {
                record: record_index + 2,
                expected: header.len(),
                actual: record.len(),
            });
        }
        let key = record[key_index].trim();
        if key.is_empty() {
            continue;
        }
        let mut values = BTreeMap::new();
        for (index, locale) in &locale_columns {
            let value = &record[*index];
            if !value.is_empty() {
                values.insert(locale.clone(), value.clone());
            }
        }
        entries.push(LocalizationEntry {
            key: key.to_owned(),
            source: record[source_index].clone(),
            context: context_index
                .map(|index| record[index].clone())
                .filter(|value| !value.is_empty()),
            example: example_index
                .map(|index| record[index].clone())
                .filter(|value| !value.is_empty()),
            values,
        });
    }
    Ok(entries)
}

/// Parses CSV text into records.
///
/// Quoted fields may contain commas, CR/LF and doubled quotes. Unquoted fields
/// end at a comma or line break. A trailing empty record is ignored.
fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, CsvError> {
    let bytes = text.as_bytes();
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = Vec::new();
    let mut quoted = false;
    let mut index = 0;
    let mut field_started = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if quoted {
            match byte {
                b'"' => {
                    if bytes.get(index + 1) == Some(&b'"') {
                        field.push(b'"');
                        index += 1;
                    } else {
                        quoted = false;
                    }
                }
                _ => field.push(byte),
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' if field.is_empty() && !field_started => {
                quoted = true;
                field_started = true;
            }
            b',' => {
                record.push(String::from_utf8_lossy(&field).into_owned());
                field.clear();
                field_started = false;
            }
            b'\n' => {
                record.push(String::from_utf8_lossy(&field).into_owned());
                field.clear();
                field_started = false;
                records.push(std::mem::take(&mut record));
            }
            b'\r' => {}
            _ => {
                field.push(byte);
                field_started = true;
            }
        }
        index += 1;
    }
    if quoted {
        return Err(CsvError::UnterminatedQuote);
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(String::from_utf8_lossy(&field).into_owned());
        records.push(record);
    }
    Ok(records)
}

/// Normalizes a locale identifier for lookup: lowercase, underscores become
/// hyphens.
pub fn normalize_locale(locale: &str) -> String {
    locale.trim().to_ascii_lowercase().replace('_', "-")
}

/// The locales a lookup consults, in order: the exact locale, its base
/// language, the source locale and `en-us`, without duplicates.
fn locale_chain(locale: &str, source_locale: &str) -> Vec<String> {
    let canonical = normalize_locale(locale);
    let mut chain = vec![canonical.clone()];
    if let Some((base, _)) = canonical.split_once('-') {
        chain.push(base.to_owned());
    }
    let source = normalize_locale(source_locale);
    if !chain.contains(&source) {
        chain.push(source);
    }
    if !chain.iter().any(|candidate| candidate == "en-us") {
        chain.push("en-us".to_owned());
    }
    chain
}

/// Looks up one entry's text for `locale`.
fn entry_text(entry: &LocalizationEntry, locale: &str, source_locale: &str) -> Option<String> {
    let chain = locale_chain(locale, source_locale);
    for candidate in chain {
        if let Some(value) = entry.values.get(&candidate) {
            return Some(value.clone());
        }
    }
    if !entry.source.is_empty() {
        Some(entry.source.clone())
    } else {
        None
    }
}

/// The arguments of one `FormatByKey` call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormatArgs {
    /// Positional arguments; index 0 is `{1}`.
    pub positional: Vec<String>,
    /// Named arguments; `{name}`.
    pub named: BTreeMap<String, String>,
}

impl FormatArgs {
    /// An empty argument list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends positional arguments.
    pub fn with_positional(mut self, values: impl IntoIterator<Item = String>) -> Self {
        self.positional.extend(values);
        self
    }

    /// Adds one named argument.
    pub fn with_named(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.named.insert(name.into(), value.into());
        self
    }

    fn get(&self, name: &str) -> Option<&str> {
        if let Ok(index) = name.parse::<usize>() {
            return index
                .checked_sub(1)
                .and_then(|index| self.positional.get(index))
                .map(String::as_str);
        }
        self.named.get(name).map(String::as_str)
    }
}

/// A snapshot of a locale's translations.
///
/// The script host builds this from a table or the service's core tables and
/// exposes `LocaleId`, `FormatByKey` and `Translate` to Luau.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Translator {
    locale: String,
    source_locale: String,
    entries: Vec<LocalizationEntry>,
}

impl Translator {
    /// Builds a translator over `entries` for `locale`.
    pub fn new(
        locale: impl Into<String>,
        source_locale: impl Into<String>,
        entries: Vec<LocalizationEntry>,
    ) -> Self {
        Self {
            locale: normalize_locale(&locale.into()),
            source_locale: normalize_locale(&source_locale.into()),
            entries,
        }
    }

    /// The translator's locale identifier.
    pub fn locale_id(&self) -> &str {
        &self.locale
    }

    /// The source locale used by the entries.
    pub fn source_locale(&self) -> &str {
        &self.source_locale
    }

    /// Looks up a key and substitutes `args`. A missing key returns the key.
    pub fn format_by_key(&self, key: &str, args: &FormatArgs) -> String {
        let Some(entry) = self.find_by_key(key) else {
            return key.to_owned();
        };
        let Some(text) = entry_text(entry, &self.locale, &self.source_locale) else {
            return key.to_owned();
        };
        self.substitute(&text, args)
    }

    /// Translates a source text by matching its source and context.
    ///
    /// A text with no matching entry is returned unchanged.
    pub fn translate(&self, context: Option<&str>, text: &str) -> String {
        let entry = self
            .entries
            .iter()
            .find(|entry| {
                entry.source == text && context_matches(entry.context.as_deref(), context)
            })
            .or_else(|| self.entries.iter().find(|entry| entry.source == text));
        match entry.and_then(|entry| entry_text(entry, &self.locale, &self.source_locale)) {
            Some(value) => value,
            None => text.to_owned(),
        }
    }

    /// The entries behind the translator.
    pub fn entries(&self) -> &[LocalizationEntry] {
        &self.entries
    }

    fn find_by_key(&self, key: &str) -> Option<&LocalizationEntry> {
        self.entries
            .iter()
            .find(|entry| entry.key == key && entry.context.is_none())
            .or_else(|| self.entries.iter().find(|entry| entry.key == key))
    }

    fn substitute(&self, text: &str, args: &FormatArgs) -> String {
        let mut result = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            result.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                result.push_str(&rest[open..]);
                return result;
            };
            let token = &after[..close];
            match self.format_token(token, args) {
                Some(value) => result.push_str(&value),
                None => {
                    result.push('{');
                    result.push_str(token);
                    result.push('}');
                }
            }
            rest = &after[close + 1..];
        }
        result.push_str(rest);
        result
    }

    fn format_token(&self, token: &str, args: &FormatArgs) -> Option<String> {
        let (name, format) = match token.split_once(':') {
            Some((name, format)) => (name, Some(format)),
            None => (token, None),
        };
        let value = args.get(name)?;
        match format {
            Some("int") => Some(format_integer(value)),
            Some("translate") => Some(self.translate(None, value)),
            Some(_) | None => Some(value.to_owned()),
        }
    }
}

/// Formats one `:int` argument.
fn format_integer(value: &str) -> String {
    match value.trim().parse::<f64>() {
        Ok(number) if number.is_finite() => format!("{}", number.round() as i64),
        _ => value.to_owned(),
    }
}

fn context_matches(entry_context: Option<&str>, context: Option<&str>) -> bool {
    match (entry_context, context) {
        (None, None) => true,
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// Parses a `LocalizationTable.Contents` payload.
pub fn entries_from_contents(contents: &str) -> Result<Vec<LocalizationEntry>, serde_json::Error> {
    if contents.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(contents)
}

/// Serializes entries into the `LocalizationTable.Contents` format.
pub fn contents_from_entries(entries: &[LocalizationEntry]) -> String {
    serde_json::to_string(entries).expect("localization entries always serialize")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_parses_quotes_newlines_and_a_bom() {
        let text = "\u{feff}Key,Context,Example,Source,en-us,de\r\n\
                    CoreScripts.A,ctx,\"example, quoted\",\"Hello, world\",\"Hello, world\",Hallo\r\n\
                    CoreScripts.B,,,\"Line one\nLine two\",\"Line one\nLine two\",\"Zeile eins\nZeile zwei\"\r\n\
                    CoreScripts.C,,,\"A \"\"quote\"\"\",\"A \"\"quote\"\"\",\"Ein \"\"Zitat\"\"\"\r\n";
        let entries = entries_from_csv(text).expect("parse");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].key, "CoreScripts.A");
        assert_eq!(entries[0].source, "Hello, world");
        assert_eq!(entries[0].context.as_deref(), Some("ctx"));
        assert_eq!(entries[0].example.as_deref(), Some("example, quoted"));
        assert_eq!(
            entries[0].values.get("de").map(String::as_str),
            Some("Hallo")
        );
        assert_eq!(entries[1].source, "Line one\nLine two");
        assert_eq!(entries[2].source, "A \"quote\"");
        assert_eq!(
            entries[2].values.get("de").map(String::as_str),
            Some("Ein \"Zitat\"")
        );
    }

    #[test]
    fn csv_skips_empty_keys_and_translations() {
        let text = "Key,Context,Example,Source,en-us,de\n\
                    ,,,Resume,Resume,Fortsetzen\n\
                    CoreScripts.A,,,A,A,\n";
        let entries = entries_from_csv(text).expect("parse");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].key, "CoreScripts.A");
        assert!(!entries[0].values.contains_key("de"));
    }

    #[test]
    fn core_tables_have_the_documented_names() {
        let tables = core_tables_from_csv(
            "Key,Context,Example,Source,en-us\nCoreScripts.A,,,A,A\n",
            "Key,Context,Example,Source,en-us\nCoreScripts.B,,,B,B\n",
        )
        .expect("tables");
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].name, "CoreScriptLocalization");
        assert_eq!(tables[1].name, "CoreScriptLocalizationTrimmed");
        assert_eq!(tables[0].source_locale, "en-us");
    }

    fn sample_entry() -> LocalizationEntry {
        let mut values = BTreeMap::new();
        values.insert("de".to_owned(), "Hallo {1}".to_owned());
        values.insert("en-us".to_owned(), "Hello {1}".to_owned());
        values.insert("pt-br".to_owned(), "Ola {name}".to_owned());
        LocalizationEntry {
            key: "CoreScripts.Greeting".to_owned(),
            source: "Hello".to_owned(),
            values,
            ..LocalizationEntry::default()
        }
    }

    #[test]
    fn fallback_chain_is_exact_then_language_then_source_then_en_us() {
        let entry = LocalizationEntry {
            key: "K".to_owned(),
            source: "Source".to_owned(),
            values: BTreeMap::from([
                ("en-us".to_owned(), "English".to_owned()),
                ("pt".to_owned(), "Portugues".to_owned()),
            ]),
            ..LocalizationEntry::default()
        };
        let exact = Translator::new("pt-br", "en-us", vec![entry.clone()]);
        assert_eq!(exact.format_by_key("K", &FormatArgs::new()), "Portugues");
        let base = Translator::new(
            "pt-br",
            "en-us",
            vec![LocalizationEntry {
                values: BTreeMap::from([("pt".to_owned(), "Portugues".to_owned())]),
                ..entry.clone()
            }],
        );
        assert_eq!(base.format_by_key("K", &FormatArgs::new()), "Portugues");
        let source = Translator::new(
            "fr",
            "en-us",
            vec![LocalizationEntry {
                source: "Source".to_owned(),
                ..LocalizationEntry::default()
            }],
        );
        assert_eq!(source.format_by_key("K", &FormatArgs::new()), "K");
        let english = Translator::new("fr", "en-us", vec![entry]);
        assert_eq!(english.format_by_key("K", &FormatArgs::new()), "English");
    }

    #[test]
    fn missing_key_and_source_fall_back_to_the_key() {
        let translator = Translator::new("en-us", "en-us", vec![sample_entry()]);
        assert_eq!(
            translator.format_by_key("CoreScripts.Missing", &FormatArgs::new()),
            "CoreScripts.Missing"
        );
        let empty = LocalizationEntry {
            key: "Empty".to_owned(),
            ..LocalizationEntry::default()
        };
        let translator = Translator::new("en-us", "en-us", vec![empty]);
        assert_eq!(
            translator.format_by_key("Empty", &FormatArgs::new()),
            "Empty"
        );
    }

    #[test]
    fn format_substitutes_positional_and_named_arguments() {
        let translator = Translator::new("de", "en-us", vec![sample_entry()]);
        let args = FormatArgs::new()
            .with_positional(vec!["Welt".to_owned()])
            .with_named("name", "Welt");
        assert_eq!(
            translator.format_by_key("CoreScripts.Greeting", &args),
            "Hallo Welt"
        );
        assert_eq!(
            translator.format_by_key("CoreScripts.Greeting", &args),
            "Hallo Welt"
        );
    }

    #[test]
    fn format_handles_int_and_translate_suffixes() {
        let mut entry = LocalizationEntry {
            key: "K".to_owned(),
            source: "{count:int} {label:translate}".to_owned(),
            ..LocalizationEntry::default()
        };
        entry.values.insert(
            "en-us".to_owned(),
            "{count:int} {label:translate}".to_owned(),
        );
        let translated = LocalizationEntry {
            key: "Label".to_owned(),
            source: "Label".to_owned(),
            values: BTreeMap::from([("en-us".to_owned(), "Translated".to_owned())]),
            ..LocalizationEntry::default()
        };
        let translator = Translator::new("en-us", "en-us", vec![entry, translated]);
        let args = FormatArgs::new()
            .with_named("count", "1.6")
            .with_named("label", "Label");
        assert_eq!(translator.format_by_key("K", &args), "2 Translated");
    }

    #[test]
    fn translate_matches_context_and_source() {
        let mut translated = LocalizationEntry {
            key: "K".to_owned(),
            source: "Play".to_owned(),
            context: Some("button".to_owned()),
            ..LocalizationEntry::default()
        };
        translated
            .values
            .insert("de".to_owned(), "Spielen".to_owned());
        let translator = Translator::new("de", "en-us", vec![translated]);
        assert_eq!(translator.translate(Some("button"), "Play"), "Spielen");
        assert_eq!(translator.translate(Some("other"), "Play"), "Spielen");
        assert_eq!(translator.translate(None, "Unknown"), "Unknown");
    }

    #[test]
    fn contents_round_trip_both_field_spellings() {
        let json = r#"[
            {"key":"A","source":"Alpha","values":{"en-us":"Alpha"}},
            {"Key":"B","Source":"Beta","Context":"ctx","Example":"eg","Values":{"de":"Beta"}}
        ]"#;
        let entries = entries_from_contents(json).expect("contents");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].key, "B");
        assert_eq!(entries[1].context.as_deref(), Some("ctx"));
        let encoded = contents_from_entries(&entries);
        let decoded = entries_from_contents(&encoded).expect("round trip");
        assert_eq!(decoded, entries);
    }
}
