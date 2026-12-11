//! `StyleRule` property maps and the style-sheet class methods.

mod support;

use rbx_script::ScriptContextKind;
use rbx_variant::Variant;

use support::{context, make_script, service};

#[test]
fn style_rule_property_maps_round_trip() {
    let mut context = context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "StyleAuthor",
        "Script",
        r#"
local sheet = Instance.new("StyleSheet")
sheet.Name = "Design"
local rule = Instance.new("StyleRule")
rule.Selector = ".Button"
rule.Priority = 7
rule:SetProperty("BackgroundColor3", Color3.new(0.1, 0.2, 0.3))
rule:SetProperties({
    Size = "$SizeToken",
    Transparency = 0.5,
    Kind = Enum.Material.Plastic,
})
local properties = rule:GetProperties()
assert(properties.Size == "$SizeToken", "string token round trip")
assert(typeof(properties.BackgroundColor3) == "Color3", "color datatype round trip")
assert(properties.Transparency == 0.5, "number round trip")
assert(properties.Kind == Enum.Material.Plastic, "enum round trip")
assert(rule:GetProperty("Transparency") == 0.5, "single property read")
rule:SetProperty("Transparency", nil)
assert(rule:GetProperty("Transparency") == nil, "nil removes a property")
rule.Parent = sheet
assert(#sheet:GetStyleRules() == 1, "the rule is a sheet child")
local link = Instance.new("StyleLink")
link.StyleSheet = sheet
assert(link.StyleSheet == sheet, "link round trip")
"#,
    );
    context.boot();
    context.advance(0.0);
    let errors = context.errors();
    assert!(errors.is_empty(), "style bindings raised: {errors:?}");
    assert!(context.output().is_empty(), "unexpected output");
}

#[test]
fn style_sheet_derives_and_query_conditions() {
    let mut context = context(ScriptContextKind::Server);
    let sss = service(&mut context, "ServerScriptService");
    make_script(
        &mut context,
        &sss,
        "StyleAuthor",
        "Script",
        r#"
local tokens = Instance.new("StyleSheet")
tokens.Name = "Tokens"
tokens:SetAttribute("Gold", Color3.new(1, 0.8, 0))
local theme = Instance.new("StyleSheet")
theme.Name = "Theme"
theme:SetDerives({ tokens })
local derives = theme:GetDerives()
assert(#derives == 1 and derives[1] == tokens, "derive list")
local query = Instance.new("StyleQuery")
query.Name = "Wide"
query:SetCondition("MinSize", Vector2.new(400, 0))
local conditions = query:GetConditions()
assert(conditions.MinSize == Vector2.new(400, 0), "condition round trip")
assert(query:GetCondition("MinSize") == Vector2.new(400, 0), "single condition")
local tokens = Instance.new("StyleSheet")
tokens.Parent = script.Parent
tokens:SetAttribute("Gold", Color3.new(1, 0.8, 0))
local theme = Instance.new("StyleSheet")
theme.Parent = script.Parent
theme:SetDerives({ tokens })
theme:SetAttribute("Surface", "$Gold")
local rule = Instance.new("StyleRule")
rule:SetProperty("BackgroundColor3", "$Surface")
rule.Parent = theme
assert(rule:GetProperty("BackgroundColor3") == "$Surface", "raw property is a token")
local resolved = rule:GetPropertyResolved("BackgroundColor3")
assert(resolved == Color3.new(1, 0.8, 0), "resolved property follows the derive chain")
assert(rule:GetPropertiesResolved().BackgroundColor3 == Color3.new(1, 0.8, 0))
"#,
    );
    context.boot();
    context.advance(0.0);
    let errors = context.errors();
    assert!(errors.is_empty(), "style bindings raised: {errors:?}");
}

#[test]
fn rule_property_codec_is_engine_private() {
    let mut properties = std::collections::BTreeMap::new();
    properties.insert("Size".to_owned(), Variant::Float64(1.0));
    let bytes = rbx_script::encode_rule_properties(&properties).expect("encode");
    assert_eq!(rbx_script::decode_rule_properties(&bytes), properties);
    assert!(rbx_script::decode_rule_properties(b"garbage").is_empty());
}
