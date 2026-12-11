//! Fast flags, engine features and the `settings()` lookup table.
//!
//! Core scripts define their own Lua defaults with `DefineFastFlag` and read
//! them back with `GetFastFlag`, while the engine may answer a value from the
//! local client settings, an experiment layer or the command line. The store
//! keeps every source apart and resolves them in one documented order, so a
//! definition never overwrites a value supplied by a higher-precedence source.
//!
//! The value sources, their precedence and the on-disk cache are specified in
//! `docs/spec/client-flags.md`.

use std::collections::{HashMap, HashSet};

use rbx_variant::Variant;

/// A typed fast-flag value.
#[derive(Debug, Clone, PartialEq)]
pub enum FlagValue {
    /// `FFlag<Name>`.
    Bool(bool),
    /// `FInt<Name>`.
    Int(i64),
    /// `FString<Name>`.
    String(String),
}

impl FlagValue {
    /// Converts from a reflected property value, ignoring other types.
    pub fn from_variant(value: &Variant) -> Option<Self> {
        match value {
            Variant::Bool(value) => Some(Self::Bool(*value)),
            Variant::Int32(value) => Some(Self::Int(i64::from(*value))),
            Variant::Int64(value) => Some(Self::Int(*value)),
            Variant::Float32(value) => Some(Self::Int(*value as i64)),
            Variant::Float64(value) => Some(Self::Int(*value as i64)),
            Variant::String(value) => Some(Self::String(value.clone())),
            _ => None,
        }
    }
}

/// Where a supplied flag value came from.
///
/// The declaration order is the precedence order: a later source overrides an
/// earlier one. Lua definitions are not a source in this sense; they are the
/// fallback when no source supplies a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FlagSource {
    /// An engine default installed by the host at context creation.
    EngineDefault,
    /// An `F*` application setting fetched from the client settings service.
    Settings,
    /// A `DF*` dynamic application setting; it overrides its `F*` twin.
    DynamicSettings,
    /// An Internet-Experiments (`_IXP`) linked value.
    Ixp,
    /// A local `ClientAppSettings.json` entry.
    LocalFile,
    /// A `--fflag Name=Value` command-line override.
    CommandLine,
}

/// The typed prefix of a client-settings key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlagFamily {
    FFlag,
    DFFlag,
    FInt,
    DFInt,
    FString,
    DFString,
    FLog,
    DFLog,
    SFFlag,
}

/// The Lua value type a flag family carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlagKind {
    Bool,
    Int,
    String,
}

impl FlagFamily {
    /// Splits `key` into its family and the bare flag name.
    ///
    /// The longest matching prefix wins, so `DFFlagX` is dynamic rather than a
    /// bare name starting with `D`. The empty name is rejected.
    pub(crate) fn parse(key: &str) -> Option<(Self, &str)> {
        const PREFIXES: &[(&str, FlagFamily)] = &[
            ("DFFlag", FlagFamily::DFFlag),
            ("DFInt", FlagFamily::DFInt),
            ("DFString", FlagFamily::DFString),
            ("DFLog", FlagFamily::DFLog),
            ("SFFlag", FlagFamily::SFFlag),
            ("FFlag", FlagFamily::FFlag),
            ("FInt", FlagFamily::FInt),
            ("FString", FlagFamily::FString),
            ("FLog", FlagFamily::FLog),
        ];
        for (prefix, family) in PREFIXES {
            if let Some(name) = key.strip_prefix(prefix)
                && !name.is_empty()
            {
                return Some((*family, name));
            }
        }
        None
    }

    /// The value type this family carries.
    pub(crate) fn kind(self) -> FlagKind {
        match self {
            Self::FFlag | Self::DFFlag | Self::FLog | Self::DFLog | Self::SFFlag => FlagKind::Bool,
            Self::FInt | Self::DFInt => FlagKind::Int,
            Self::FString | Self::DFString => FlagKind::String,
        }
    }

    /// Whether this is a dynamic (`DF*`) family.
    pub(crate) fn is_dynamic(self) -> bool {
        matches!(
            self,
            Self::DFFlag | Self::DFInt | Self::DFString | Self::DFLog
        )
    }

    /// Parses the textual value the settings service returns.
    pub(crate) fn parse_value(self, text: &str) -> Option<FlagValue> {
        match self.kind() {
            FlagKind::Bool => parse_bool(text).map(FlagValue::Bool),
            FlagKind::Int => parse_int(text).map(FlagValue::Int),
            FlagKind::String => Some(FlagValue::String(text.to_owned())),
        }
    }
}

/// Parses a boolean flag value.
///
/// The settings service spells booleans `True`/`False`; command lines and IXP
/// records use `1`/`0`. Both spellings, plus `on`/`off`, are accepted case
/// insensitively.
pub(crate) fn parse_bool(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" => Some(true),
        "false" | "0" | "off" | "no" => Some(false),
        _ => None,
    }
}

/// Parses an integer flag value.
pub(crate) fn parse_int(text: &str) -> Option<i64> {
    text.trim().parse::<i64>().ok()
}

/// Interprets one command-line override for a flag.
///
/// When the flag already has a typed value, the text is parsed as that type;
/// an unparseable override is ignored. A flag with no known type accepts a
/// boolean, then an integer, and otherwise becomes a string.
pub(crate) fn parse_override(raw: &str, hint: Option<&FlagValue>) -> Option<FlagValue> {
    match hint {
        Some(FlagValue::Bool(_)) => parse_bool(raw).map(FlagValue::Bool),
        Some(FlagValue::Int(_)) => parse_int(raw).map(FlagValue::Int),
        Some(FlagValue::String(_)) => Some(FlagValue::String(raw.to_owned())),
        None => {
            if let Some(value) = parse_bool(raw) {
                Some(FlagValue::Bool(value))
            } else if let Some(value) = parse_int(raw) {
                Some(FlagValue::Int(value))
            } else {
                Some(FlagValue::String(raw.to_owned()))
            }
        }
    }
}

#[derive(Debug)]
struct SuppliedFlag {
    value: FlagValue,
    source: FlagSource,
}

/// The process-local flag and engine-feature table of one script context.
#[derive(Debug, Default)]
pub(crate) struct FastFlags {
    defined: HashMap<String, FlagValue>,
    supplied: HashMap<String, SuppliedFlag>,
    command_line: HashMap<String, String>,
    features: HashSet<String>,
    loaded: bool,
    reported: HashSet<String>,
}

impl FastFlags {
    /// Stores a Lua definition without replacing a supplied value.
    pub(crate) fn define(&mut self, name: String, default: FlagValue) -> FlagValue {
        self.defined
            .entry(name.clone())
            .or_insert_with(|| default.clone());
        self.effective(&name).unwrap_or(default)
    }

    /// Returns the value a script should observe.
    pub(crate) fn effective(&self, name: &str) -> Option<FlagValue> {
        let hint = self
            .supplied
            .get(name)
            .map(|flag| &flag.value)
            .or_else(|| self.defined.get(name));
        if let Some(raw) = self.command_line.get(name)
            && let Some(value) = parse_override(raw, hint)
        {
            return Some(value);
        }
        if let Some(flag) = self.supplied.get(name) {
            return Some(flag.value.clone());
        }
        self.defined.get(name).cloned()
    }

    /// The source that currently supplies `name`, for tests.
    #[cfg(test)]
    pub(crate) fn source(&self, name: &str) -> Option<FlagSource> {
        if self.command_line.contains_key(name) {
            return Some(FlagSource::CommandLine);
        }
        self.supplied.get(name).map(|flag| flag.source)
    }

    /// Installs an engine-default value unless a higher source already has one.
    pub(crate) fn set_override(&mut self, name: String, value: FlagValue) {
        self.set_supplied(name, value, FlagSource::EngineDefault);
    }

    /// Installs a value from `source`, keeping a higher-precedence value.
    pub(crate) fn set_supplied(&mut self, name: String, value: FlagValue, source: FlagSource) {
        if let Some(existing) = self.supplied.get(&name)
            && existing.source > source
        {
            return;
        }
        self.supplied.insert(name, SuppliedFlag { value, source });
    }

    /// Installs a raw `--fflag Name=Value` override.
    ///
    /// A leading flag-family prefix is accepted and stripped, so
    /// `--fflag FFlagEnableInGameMenuChrome=True` and
    /// `--fflag EnableInGameMenuChrome=True` name the same flag.
    pub(crate) fn set_command_line(&mut self, name: &str, value: &str) {
        let name = FlagFamily::parse(name).map_or(name, |(_, bare)| bare);
        if !name.is_empty() {
            self.command_line.insert(name.to_owned(), value.to_owned());
        }
    }

    /// Answers one engine feature.
    pub(crate) fn engine_feature(&self, name: &str) -> bool {
        self.features.contains(name)
    }

    /// Sets an engine feature.
    pub(crate) fn set_engine_feature(&mut self, name: String, enabled: bool) {
        if enabled {
            self.features.insert(name);
        } else {
            self.features.remove(&name);
        }
    }

    /// Whether the local settings were applied.
    pub(crate) fn loaded(&self) -> bool {
        self.loaded
    }

    /// Marks the local settings as applied.
    pub(crate) fn set_loaded(&mut self, loaded: bool) {
        self.loaded = loaded;
    }

    /// Records the first read of an undefined flag and returns the
    /// diagnostic text, if this read is the first.
    pub(crate) fn report_missing(&mut self, name: &str) -> Option<String> {
        if self.defined.contains_key(name)
            || self.supplied.contains_key(name)
            || self.command_line.contains_key(name)
        {
            return None;
        }
        if self.reported.insert(name.to_owned()) {
            Some(format!(
                "Fast flag {name} was referenced from Lua but is not defined"
            ))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FastFlags, FlagFamily, FlagSource, FlagValue, parse_bool, parse_override};

    #[test]
    fn definitions_keep_a_supplied_engine_value() {
        let mut flags = FastFlags::default();
        flags.set_override("Chrome".to_owned(), FlagValue::Bool(true));
        assert_eq!(
            flags.define("Chrome".to_owned(), FlagValue::Bool(false)),
            FlagValue::Bool(true)
        );
        assert_eq!(flags.source("Chrome"), Some(FlagSource::EngineDefault));
    }

    #[test]
    fn settings_beat_defaults_and_are_beaten_by_experiments_and_local_files() {
        let mut flags = FastFlags::default();
        flags.define("TopBarRefactor2".to_owned(), FlagValue::Bool(false));
        flags.set_supplied(
            "TopBarRefactor2".to_owned(),
            FlagValue::Bool(true),
            FlagSource::Settings,
        );
        assert_eq!(
            flags.effective("TopBarRefactor2"),
            Some(FlagValue::Bool(true))
        );
        flags.set_supplied(
            "TopBarRefactor2".to_owned(),
            FlagValue::Bool(false),
            FlagSource::Ixp,
        );
        assert_eq!(
            flags.effective("TopBarRefactor2"),
            Some(FlagValue::Bool(false))
        );
        flags.set_supplied(
            "TopBarRefactor2".to_owned(),
            FlagValue::Bool(true),
            FlagSource::LocalFile,
        );
        assert_eq!(flags.source("TopBarRefactor2"), Some(FlagSource::LocalFile));
    }

    #[test]
    fn a_dynamic_setting_beats_its_static_twin_regardless_of_order() {
        let mut flags = FastFlags::default();
        flags.set_supplied(
            "Feature".to_owned(),
            FlagValue::Bool(true),
            FlagSource::Settings,
        );
        flags.set_supplied(
            "Feature".to_owned(),
            FlagValue::Bool(false),
            FlagSource::DynamicSettings,
        );
        // A late static write must not replace the dynamic value.
        flags.set_supplied(
            "Feature".to_owned(),
            FlagValue::Bool(true),
            FlagSource::Settings,
        );
        assert_eq!(flags.effective("Feature"), Some(FlagValue::Bool(false)));
    }

    #[test]
    fn command_line_wins_and_casts_to_the_declared_type() {
        let mut flags = FastFlags::default();
        flags.define("Count".to_owned(), FlagValue::Int(2));
        flags.set_supplied("Count".to_owned(), FlagValue::Int(4), FlagSource::Settings);
        flags.set_command_line("FIntCount", "17");
        assert_eq!(flags.effective("Count"), Some(FlagValue::Int(17)));
        assert_eq!(flags.source("Count"), Some(FlagSource::CommandLine));

        flags.set_command_line("Count", "not-a-number");
        assert_eq!(flags.effective("Count"), Some(FlagValue::Int(4)));

        let mut strings = FastFlags::default();
        strings.define("Label".to_owned(), FlagValue::String("a".to_owned()));
        strings.set_command_line("Label", "true");
        assert_eq!(
            strings.effective("Label"),
            Some(FlagValue::String("true".to_owned()))
        );

        let mut unknown = FastFlags::default();
        unknown.set_command_line("Unknown", "true");
        assert_eq!(unknown.effective("Unknown"), Some(FlagValue::Bool(true)));
        assert!(unknown.report_missing("Unknown").is_none());
    }

    #[test]
    fn flag_families_parse_the_longest_prefix() {
        assert_eq!(
            FlagFamily::parse("DFFlagAvatarUseBatchedRaycasts2"),
            Some((FlagFamily::DFFlag, "AvatarUseBatchedRaycasts2"))
        );
        assert_eq!(
            FlagFamily::parse("FFlagEnableInGameMenuChrome"),
            Some((FlagFamily::FFlag, "EnableInGameMenuChrome"))
        );
        assert_eq!(
            FlagFamily::parse("FStringLuaAppExperienceMenuLayer"),
            Some((FlagFamily::FString, "LuaAppExperienceMenuLayer"))
        );
        assert_eq!(
            FlagFamily::parse("SFFlagAnimGraphValueNodes2"),
            Some((FlagFamily::SFFlag, "AnimGraphValueNodes2"))
        );
        assert_eq!(FlagFamily::parse("FFlag"), None);
        assert_eq!(FlagFamily::parse("NotAFlag"), None);
        assert!(FlagFamily::DFInt.is_dynamic());
        assert!(!FlagFamily::FInt.is_dynamic());
    }

    #[test]
    fn boolean_grammar_accepts_both_service_and_command_line_spellings() {
        for text in ["True", "true", "1", "on", "YES"] {
            assert_eq!(parse_bool(text), Some(true), "{text}");
        }
        for text in ["False", "false", "0", "off", "No"] {
            assert_eq!(parse_bool(text), Some(false), "{text}");
        }
        assert_eq!(parse_bool("maybe"), None);
    }

    #[test]
    fn override_parsing_uses_the_hint_when_present() {
        assert_eq!(
            parse_override("1", Some(&FlagValue::Bool(false))),
            Some(FlagValue::Bool(true))
        );
        assert_eq!(
            parse_override("-3", Some(&FlagValue::Int(0))),
            Some(FlagValue::Int(-3))
        );
        assert_eq!(
            parse_override("1", Some(&FlagValue::String(String::new()))),
            Some(FlagValue::String("1".to_owned()))
        );
        assert_eq!(parse_override("7", None), Some(FlagValue::Int(7)));
        assert_eq!(
            parse_override("hello", None),
            Some(FlagValue::String("hello".to_owned()))
        );
    }
}
