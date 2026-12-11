//! Loader writes, property clearing and tree identity.

use rbx_dom::{Dom, DomError, PermissiveClasses};
use rbx_variant::{EnumValue, UniqueId, Variant, VariantType};

fn dom() -> Dom {
    Dom::with_reflection()
}

fn new_part(dom: &Dom) -> rbx_dom::Instance {
    dom.new_instance("Part").expect("Part is creatable")
}

#[test]
fn load_restores_not_scriptable_properties() {
    let dom = dom();
    let part = new_part(&dom);
    let overrides = Variant::BinaryString(vec![1, 2, 3, 4]);
    part.load_property("SerializedOverrides", overrides.clone())
        .expect("a loader may restore SerializedOverrides");
    assert_eq!(
        part.properties().get("SerializedOverrides"),
        Some(&overrides)
    );
    assert_eq!(part.get_property("SerializedOverrides"), None);

    let history = Variant::UniqueId(UniqueId {
        index: 7,
        time: 42,
        random: -3,
    });
    part.load_property("HistoryId", history.clone())
        .expect("a loader may restore HistoryId");
    assert_eq!(part.properties().get("HistoryId"), Some(&history));

    assert_eq!(
        part.set_property("SerializedOverrides", overrides)
            .expect_err("scripts cannot write SerializedOverrides"),
        DomError::NotScriptableProperty("SerializedOverrides".to_owned())
    );
    part.load_property("AttributesSerialize", Variant::BinaryString(Vec::new()))
        .expect("a loader may restore AttributesSerialize");
}

#[test]
fn load_restores_read_only_properties() {
    let dom = dom();
    let part = new_part(&dom);
    assert_eq!(
        part.set_property("AssemblyMass", Variant::Float32(12.5))
            .expect_err("AssemblyMass is read-only"),
        DomError::ReadOnlyProperty("AssemblyMass".to_owned())
    );
    part.load_property("AssemblyMass", Variant::Float64(12.5))
        .expect("a loader may restore a read-only property");
    assert_eq!(
        part.get_property("AssemblyMass"),
        Some(Variant::Float32(12.5))
    );
}

#[test]
fn load_still_checks_existence_and_values() {
    let dom = dom();
    let part = new_part(&dom);
    assert_eq!(
        part.load_property("NotAProperty", Variant::Bool(true))
            .expect_err("Part has no NotAProperty"),
        DomError::UnknownProperty {
            class: "Part".to_owned(),
            property: "NotAProperty".to_owned(),
        }
    );
    assert_eq!(
        part.load_property("AttributesSerialize", Variant::Bool(true))
            .expect_err("AttributesSerialize is a BinaryString"),
        DomError::PropertyTypeMismatch {
            property: "AttributesSerialize".to_owned(),
            expected: VariantType::BinaryString,
            actual: VariantType::Bool,
        }
    );
    assert_eq!(
        part.load_property("Shape", Variant::Enum(EnumValue(999)))
            .expect_err("999 is not a PartType item"),
        DomError::InvalidEnumValue {
            property: "Shape".to_owned(),
            enumeration: "PartType".to_owned(),
            value: 999,
        }
    );
    assert_eq!(
        part.load_property("ClassName", Variant::String("Folder".to_owned()))
            .expect_err("the class is fixed at creation"),
        DomError::ReadOnlyProperty("ClassName".to_owned())
    );
}

#[test]
fn clear_restores_the_reflected_default() {
    let dom = dom();
    let part = new_part(&dom);
    part.set_property("Shape", Variant::Enum(EnumValue(2)))
        .expect("Cylinder is a PartType item");
    part.set_property("Anchored", Variant::Bool(true))
        .expect("Anchored is writable");
    dom.drain_events();

    part.clear_property("Shape").expect("Shape has a default");
    assert_eq!(
        part.get_property("Shape"),
        Some(Variant::Enum(EnumValue(1)))
    );

    part.clear_property("Anchored")
        .expect("Anchored has a default");
    assert_eq!(part.get_property("Anchored"), Some(Variant::Bool(false)));
    let events = dom.drain_events();
    assert!(
        events
            .iter()
            .any(|event| event.signal() == &part.get_property_changed_signal("Anchored")),
        "a clear that changes the value records the property signal"
    );
}

#[test]
fn clear_removes_a_property_without_a_default() {
    let dom = dom();
    let layout = dom
        .new_instance("UIListLayout")
        .expect("UIListLayout is creatable");
    assert_eq!(layout.get_property("FillDirection"), None);
    layout
        .set_property("FillDirection", Variant::Enum(EnumValue(1)))
        .expect("Vertical is a FillDirection item");
    assert_eq!(
        layout.get_property("FillDirection"),
        Some(Variant::Enum(EnumValue(1)))
    );
    layout
        .clear_property("FillDirection")
        .expect("FillDirection has no default");
    assert_eq!(layout.get_property("FillDirection"), None);
    assert!(!layout.properties().contains_key("FillDirection"));
}

#[test]
fn clear_handles_tree_owned_properties() {
    let dom = dom();
    let part = new_part(&dom);
    let other = new_part(&dom);

    part.set_name("Renamed").expect("Name is writable");
    part.clear_property("Name").expect("Name is clearable");
    assert_eq!(part.name(), "Part");

    part.set_archivable(false).expect("Archivable is writable");
    assert_eq!(part.get_property("Archivable"), Some(Variant::Bool(false)));
    part.clear_property("Archivable")
        .expect("Archivable is clearable");
    assert!(part.archivable());
    assert_eq!(part.get_property("Archivable"), Some(Variant::Bool(true)));

    part.set_parent(Some(&other)).expect("parent assignment");
    part.clear_property("Parent").expect("Parent is clearable");
    assert_eq!(part.parent(), None);
    assert!(other.children().is_empty());

    assert_eq!(
        part.clear_property("ClassName")
            .expect_err("ClassName cannot be cleared"),
        DomError::ReadOnlyProperty("ClassName".to_owned())
    );
}

#[test]
fn clear_uses_script_rules_while_load_mode_bypasses_tags() {
    let dom = dom();
    let part = new_part(&dom);
    part.load_property("SerializedOverrides", Variant::BinaryString(vec![1, 2, 3]))
        .expect("loader write");

    assert_eq!(
        part.clear_property("SerializedOverrides")
            .expect_err("scripts cannot clear a not-scriptable property"),
        DomError::NotScriptableProperty("SerializedOverrides".to_owned())
    );
    part.clear_property_for_load("SerializedOverrides")
        .expect("a loader may clear a not-scriptable property");
    assert_eq!(
        part.properties().get("SerializedOverrides"),
        Some(&Variant::BinaryString(Vec::new())),
        "clearing restores the reflected BinaryString default"
    );

    part.load_property("AssemblyMass", Variant::Float32(4.0))
        .expect("loader write");
    assert_eq!(
        part.clear_property("AssemblyMass")
            .expect_err("scripts cannot clear a read-only property"),
        DomError::ReadOnlyProperty("AssemblyMass".to_owned())
    );
    part.clear_property_for_load("AssemblyMass")
        .expect("a loader may clear a read-only property");
    assert_eq!(
        part.get_property("AssemblyMass"),
        Some(Variant::Float32(0.0))
    );

    assert_eq!(
        part.clear_property("NotAProperty")
            .expect_err("Part has no NotAProperty"),
        DomError::UnknownProperty {
            class: "Part".to_owned(),
            property: "NotAProperty".to_owned(),
        }
    );
    assert_eq!(
        part.clear_property_for_load("NotAProperty")
            .expect_err("load mode still checks existence"),
        DomError::UnknownProperty {
            class: "Part".to_owned(),
            property: "NotAProperty".to_owned(),
        }
    );
}

#[test]
fn permissive_clear_removes_the_entry() {
    let dom = Dom::new(PermissiveClasses);
    let instance = dom.new_instance("Anything").expect("permissive creation");
    instance
        .set_property("Whatever", Variant::Bool(true))
        .expect("permissive write");
    instance
        .clear_property("Whatever")
        .expect("permissive clear");
    assert_eq!(instance.get_property("Whatever"), None);
}

#[test]
fn tree_identity_distinguishes_doms() {
    let first = dom();
    let second = Dom::new(PermissiveClasses);
    assert_ne!(first.identity(), second.identity());
    assert_eq!(first.identity(), first.root().dom_identity());

    let part = new_part(&first);
    assert_eq!(part.dom_identity(), first.identity());
    let copy = part
        .clone_instance()
        .expect("Part is clonable")
        .expect("Part is archivable");
    assert!(part.is_same_tree(&copy));
    assert_eq!(part.dom_identity(), copy.dom_identity());

    let foreign = second
        .new_instance("Anything")
        .expect("permissive creation");
    assert!(!part.is_same_tree(&foreign));
    assert_ne!(part.dom_identity(), foreign.dom_identity());
    assert_eq!(foreign.dom_identity(), second.identity());
}
