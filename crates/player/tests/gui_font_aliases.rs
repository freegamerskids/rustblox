//! The deprecated `FontSize`/`Font` properties are views of `TextSize` and
//! `FontFace`: script writes update the authoritative property, and old files
//! that only carry the legacy properties are resolved at import.

use player::engine::{Engine, PlaceClasses, load_place};
use rbx_dom::{Dom, Instance};
use rbx_script::ScriptContextKind;
use rbx_variant::{EnumValue, Font, FontStyle, ProtectedString, Variant};

const DT: f64 = 1.0 / 60.0;

fn set(instance: &Instance, property: &str, value: Variant) {
    instance
        .load_property(property, value)
        .unwrap_or_else(|error| panic!("set {property}: {error}"));
}

fn make(dom: &Dom, class: &str, parent: &Instance, name: &str) -> Instance {
    let instance = dom
        .new_instance_with_parent(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {class} {name}: {error}"));
    instance.set_name(name).expect("name");
    instance
}

#[test]
fn font_aliases_write_the_authoritative_properties() {
    let dom = Dom::new(PlaceClasses::default());
    let root = dom.root();
    let starter_gui = root
        .get_service("StarterGui")
        .expect("create StarterGui")
        .expect("StarterGui service");
    let screen = make(&dom, "ScreenGui", &starter_gui, "Screen");
    let _label = make(&dom, "TextLabel", &screen, "Caption");
    let player_scripts = dom
        .create_for_load("PlayerScripts")
        .expect("PlayerScripts loadable");
    player_scripts
        .set_parent(Some(&root))
        .expect("PlayerScripts parentable");
    let script = make(&dom, "LocalScript", &player_scripts, "Client");
    set(
        &script,
        "Source",
        Variant::ProtectedString(ProtectedString(
            r#"
task.wait()
local label = game:GetService("StarterGui"):FindFirstChild("Screen").Caption
label.FontSize = Enum.FontSize.Size18
print("fontsize", label.TextSize, label.FontSize == Enum.FontSize.Size18)
label.TextSize = 20
print("floor", label.FontSize == Enum.FontSize.Size18)
label.Font = Enum.Font.SourceSansBold
print("font", label.FontFace.Family,
    label.FontFace.Weight == Enum.FontWeight.Bold,
    label.FontFace.Style == Enum.FontStyle.Normal)
label.FontFace = Font.new("Builder Sans", Enum.FontWeight.Medium, Enum.FontStyle.Normal)
print("face", label.Font == Enum.Font.BuilderSansMedium)
"#
            .to_owned(),
        )),
    );

    let mut engine = Engine::new(dom, ScriptContextKind::Client).expect("client engine");
    engine.boot();
    engine
        .set_client_size(rbx_math::Vector2::new(1280.0, 720.0))
        .expect("size");
    for _ in 0..4 {
        engine.advance(DT);
    }
    assert!(engine.errors().is_empty(), "{:?}", engine.errors());
    let output: Vec<String> = engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect();
    assert!(
        output.iter().any(|line| line == "fontsize 18 true"),
        "{output:?}"
    );
    assert!(output.iter().any(|line| line == "floor true"), "{output:?}");
    assert!(
        output
            .iter()
            .any(|line| line == "font Source Sans Pro true true"),
        "{output:?}"
    );
    assert!(output.iter().any(|line| line == "face true"), "{output:?}");

    // The tree now carries the authoritative values the GUI layout reads.
    let dom = engine.context().dom();
    let label = dom
        .root()
        .descendants()
        .into_iter()
        .find(|instance| instance.name() == "Caption")
        .expect("caption instance");
    match label.get_property("FontFace") {
        Some(Variant::Font(font)) => {
            assert_eq!(font.family, "Builder Sans");
            assert_eq!(font.weight, 500);
            assert_eq!(font.style, FontStyle::Normal);
        }
        other => panic!("font face: {other:?}"),
    }
}

fn legacy_file() -> Vec<u8> {
    br#"<roblox version="4">
  <Item class="StarterGui" referent="RBX1">
    <Properties><string name="Name">StarterGui</string></Properties>
    <Item class="ScreenGui" referent="RBX2">
      <Properties><string name="Name">Screen</string></Properties>
      <Item class="TextLabel" referent="RBX3">
        <Properties>
          <string name="Name">Legacy</string>
          <token name="FontSize">6</token>
          <token name="Font">4</token>
        </Properties>
      </Item>
    </Item>
  </Item>
</roblox>"#
        .to_vec()
}

#[test]
fn legacy_file_font_properties_fill_the_modern_ones() {
    let loaded = load_place(&legacy_file()).expect("legacy place loads");
    let dom = &loaded.dom;
    let label = dom
        .root()
        .descendants()
        .into_iter()
        .find(|instance| instance.name() == "Legacy")
        .expect("legacy label imported");
    assert_eq!(label.get_property("TextSize"), Some(Variant::Float32(18.0)));
    match label.get_property("FontFace") {
        Some(Variant::Font(Font {
            family,
            weight,
            style,
            ..
        })) => {
            assert_eq!(family, "Source Sans Pro");
            assert_eq!(weight, 700);
            assert_eq!(style, FontStyle::Normal);
        }
        other => panic!("font face: {other:?}"),
    }
    assert_eq!(
        label.get_property("FontSize"),
        Some(Variant::Enum(EnumValue(6)))
    );
}
