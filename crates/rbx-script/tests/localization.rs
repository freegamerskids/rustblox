//! Localization service, table and translator vectors.
//!
//! These use synthetic tables only; the real-data test lives next to them and
//! is ignored by default.

mod support;

use rbx_script::ScriptContextKind;
use rbx_services::localization::{LocalizationEntry, LocalizationTableData};
use support::{context as new_context, make_script, service};

fn core_table(name: &str, entries: Vec<LocalizationEntry>) -> LocalizationTableData {
    LocalizationTableData {
        name: name.to_owned(),
        source_locale: "en-us".to_owned(),
        entries,
    }
}

fn entry(key: &str, source: &str, values: &[(&str, &str)]) -> LocalizationEntry {
    LocalizationEntry {
        key: key.to_owned(),
        source: source.to_owned(),
        values: values
            .iter()
            .map(|(locale, text)| ((*locale).to_owned(), (*text).to_owned()))
            .collect(),
        ..LocalizationEntry::default()
    }
}

#[test]
fn table_translator_formats_falls_back_and_shows_entries() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "Localizer",
        "Script",
        r#"
local LocalizationService = game:GetService("LocalizationService")
local table = Instance.new("LocalizationTable")
table.Name = "Synthetic"
table.SourceLocaleId = "en-us"
table:SetEntries({
    {Key = "CoreScripts.A", Source = "Alpha", Values = {["en-us"] = "Alpha", ["de"] = "Alpha-de"}},
    {Key = "CoreScripts.Count", Source = "{1} items", Values = {["en-us"] = "{1} items", ["de"] = "{1} Dinge"}},
})
local de = table:GetTranslator("de")
print("locale", de.LocaleId)
print("a", de:FormatByKey("CoreScripts.A"))
print("count", de:FormatByKey("CoreScripts.Count", {3}))
print("fallback", table:GetTranslator("fr"):FormatByKey("CoreScripts.A"))
print("missing", de:FormatByKey("Missing"))
print("get", table:GetString("de", "CoreScripts.A"))
print("translate", de:Translate(nil, "Alpha"))
print("entries", #table:GetEntries())
print("contents", #table:GetContents() > 0)
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "locale de",
            "a Alpha-de",
            "count 3 Dinge",
            "fallback Alpha",
            "missing Missing",
            "get Alpha-de",
            "translate Alpha-de",
            "entries 2",
            "contents true",
        ]
    );
}

#[test]
fn service_uses_installed_core_tables_and_the_client_locale() {
    let mut context = new_context(ScriptContextKind::Server);
    context.set_locale("de-de");
    context
        .install_core_localizations(vec![core_table(
            "CoreScriptLocalization",
            vec![entry(
                "CoreScripts.B",
                "Bravo",
                &[("en-us", "Bravo"), ("de", "Bravo-de")],
            )],
        )])
        .expect("install core tables");
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "Localizer",
        "Script",
        r#"
local LocalizationService = game:GetService("LocalizationService")
print("locale", LocalizationService.RobloxLocaleId)
print("system", LocalizationService.SystemLocaleId)
local cores = LocalizationService:GetCorescriptLocalizations()
print("cores", #cores, cores[1].ClassName)
local translator = LocalizationService:GetTranslatorForLocaleAsync("de")
print("core", translator:FormatByKey("CoreScripts.B"))
print("tables", #LocalizationService:GetTableEntries(cores[1]))
"#,
    );
    context.boot();
    assert_eq!(
        context.printed_lines(),
        vec![
            "locale de-de",
            "system de-de",
            "cores 1 LocalizationTable",
            "core Bravo-de",
            "tables 1",
        ]
    );
}

#[test]
fn forced_play_mode_locale_overrides_the_client_locale() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    let script = make_script(
        &mut context,
        &sss,
        "Core",
        "Script",
        r#"
local LocalizationService = game:GetService("LocalizationService")
LocalizationService.RobloxForcePlayModeRobloxLocaleId = "fr"
print("forced", LocalizationService.RobloxLocaleId)
"#,
    );
    context.mark_core_script(&script);
    context.set_locale("de-de");
    context.boot();
    assert_eq!(context.printed_lines(), vec!["forced fr"]);
}

#[test]
fn place_scripts_cannot_set_the_forced_locale() {
    let mut context = new_context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "Place",
        "Script",
        r#"
local LocalizationService = game:GetService("LocalizationService")
local ok, message = pcall(function()
    LocalizationService.RobloxForcePlayModeRobloxLocaleId = "fr"
end)
print("denied", not ok)
"#,
    );
    context.boot();
    assert_eq!(context.printed_lines(), vec!["denied true"]);
}

#[test]
fn player_translator_uses_the_player_locale() {
    let mut context = new_context(ScriptContextKind::Server);
    context
        .install_core_localizations(vec![core_table(
            "CoreScriptLocalization",
            vec![entry(
                "CoreScripts.B",
                "Bravo",
                &[("en-us", "Bravo"), ("de", "Bravo-de")],
            )],
        )])
        .expect("install core tables");
    let players = service(&mut context, "Players");
    let player = context
        .new_instance("Player", Some(&players))
        .expect("player");
    player
        .load_property("LocaleId", rbx_variant::Variant::String("de".to_owned()))
        .expect("player locale");
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "Localizer",
        "Script",
        r#"
local LocalizationService = game:GetService("LocalizationService")
local player = game:GetService("Players"):GetChildren()[1]
local translator = LocalizationService:GetTranslatorForPlayerAsync(player)
print("player", translator.LocaleId, translator:FormatByKey("CoreScripts.B"))
"#,
    );
    context.boot();
    assert_eq!(context.printed_lines(), vec!["player de Bravo-de"]);
}
