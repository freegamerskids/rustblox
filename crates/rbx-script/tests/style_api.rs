//! `Instance:GetStyled` and styled-property signal vectors.

mod support;

use rbx_script::ScriptContextKind;
use rbx_variant::Variant;
use support::{context as new_context, make_script, service};

/// A fixed style cascade for `Instance:GetStyled` vectors.
struct FakeStyled;

impl rbx_script::StyledValueProvider for FakeStyled {
    fn styled_value(
        &self,
        _instance: &rbx_dom::Instance,
        property: &str,
        selector: Option<&str>,
    ) -> Option<Variant> {
        match (property, selector) {
            ("Rotation", None) => Some(Variant::Float64(30.0)),
            ("Visible", Some("::UICorner")) => Some(Variant::Bool(false)),
            _ => None,
        }
    }
}

#[test]
fn get_styled_reads_the_style_cascade_and_fires_signals() {
    let mut context = new_context(ScriptContextKind::Server);
    let workspace = service(&mut context, "Workspace");
    let frame = context
        .new_instance("Frame", Some(&workspace))
        .expect("frame");
    context.set_styled_value_provider(std::rc::Rc::new(FakeStyled));
    make_script(
        &mut context,
        &workspace,
        "Styled",
        "Script",
        r#"
local frame = workspace:FindFirstChild("Frame")
print("styled", frame:GetStyled("Rotation"))
print("selector", frame:GetStyled("Visible", "::UICorner"))
print("fallback", frame:GetStyled("Name"))
print("same", frame:GetStyledPropertyChangedSignal("Rotation") == frame:GetStyledPropertyChangedSignal("Rotation"))
frame:GetStyledPropertyChangedSignal("Rotation"):Connect(function() print("rotation changed") end)
frame.StyledPropertiesChanged:Connect(function() print("styled changed") end)
"#,
    );
    context.boot();
    context
        .fire_styled_changes(&[(frame.referent(), "Rotation".to_owned())])
        .expect("fire styled changes");
    assert_eq!(
        context.printed_lines(),
        vec![
            "styled 30",
            "selector false",
            "fallback Frame",
            "same true",
            "styled changed",
            "rotation changed",
        ]
    );
}
