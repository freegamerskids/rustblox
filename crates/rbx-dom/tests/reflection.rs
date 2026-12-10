//! Reflection-backed class facts and property semantics.
//!
//! These use the committed reflection database, so the facts are checked
//! against the same data the engine ships.

use rbx_dom::{Dom, DomError, PermissiveClasses, ReflectionClasses};
use rbx_variant::{EnumValue, Ref, Variant, VariantType};

fn dom() -> Dom {
    Dom::with_reflection()
}

#[test]
fn part_creation_uses_reflected_defaults() {
    let dom = dom();
    let part = dom.new_instance("Part").expect("Part is creatable");
    assert_eq!(part.class_name(), "Part");
    assert_eq!(part.name(), "Part");
    assert_eq!(part.get_property("Anchored"), Some(Variant::Bool(false)));
    assert_eq!(
        part.get_property("Shape"),
        Some(Variant::Enum(EnumValue(1)))
    );
    assert_eq!(part.get_property("Archivable"), Some(Variant::Bool(true)));
    assert_eq!(part.get_property("Parent"), Some(Variant::Ref(None)));
}

#[test]
fn wrong_property_value_type_is_rejected() {
    let dom = dom();
    let part = dom.new_instance("Part").expect("Part is creatable");
    let error = part
        .set_property("Anchored", Variant::String("yes".to_owned()))
        .expect_err("a String is not a Bool");
    assert_eq!(
        error,
        DomError::PropertyTypeMismatch {
            property: "Anchored".to_owned(),
            expected: VariantType::Bool,
            actual: VariantType::String,
        }
    );
    assert_eq!(part.get_property("Anchored"), Some(Variant::Bool(false)));
}

#[test]
fn unknown_property_is_rejected() {
    let dom = dom();
    let part = dom.new_instance("Part").expect("Part is creatable");
    let error = part
        .set_property("NotAProperty", Variant::Bool(true))
        .expect_err("Part has no NotAProperty");
    assert_eq!(
        error,
        DomError::UnknownProperty {
            class: "Part".to_owned(),
            property: "NotAProperty".to_owned(),
        }
    );
    assert_eq!(part.get_property("NotAProperty"), None);
}

#[test]
fn abstract_and_service_classes_are_not_creatable() {
    let dom = dom();
    assert_eq!(
        dom.new_instance("BasePart")
            .expect_err("BasePart is abstract"),
        DomError::NotCreatable("BasePart".to_owned())
    );
    assert_eq!(
        dom.new_instance("Workspace")
            .expect_err("Workspace is a service"),
        DomError::NotCreatable("Workspace".to_owned())
    );

    let workspace = dom
        .root()
        .get_service("Workspace")
        .expect("Workspace is a service")
        .expect("GetService creates the service");
    assert_eq!(workspace.class_name(), "Workspace");
    assert_eq!(workspace.parent(), Some(dom.root()));
}

#[test]
fn is_a_walks_the_inheritance_chain() {
    let dom = dom();
    let part = dom.new_instance("Part").expect("Part is creatable");
    assert!(part.is_a("Part"));
    assert!(part.is_a("BasePart"));
    assert!(part.is_a("PVInstance"));
    assert!(part.is_a("Instance"));
    assert!(part.is_a("Object"));
    assert!(!part.is_a("Folder"));
    assert!(!part.is_a("part"));
    assert!(!part.is_a("NoSuchClass"));
}

#[test]
fn documented_numeric_coercions_apply() {
    let dom = dom();
    let part = dom.new_instance("Part").expect("Part is creatable");
    part.set_property("Transparency", Variant::Float64(0.25))
        .expect("Float64 widens into a Float32 property");
    assert_eq!(
        part.get_property("Transparency"),
        Some(Variant::Float32(0.25))
    );
    part.set_property("Transparency", Variant::Int32(1))
        .expect("Int32 widens into a Float32 property");
    assert_eq!(
        part.get_property("Transparency"),
        Some(Variant::Float32(1.0))
    );
    let error = part
        .set_property("Transparency", Variant::String("0.5".to_owned()))
        .expect_err("a String is not numeric");
    assert_eq!(
        error,
        DomError::PropertyTypeMismatch {
            property: "Transparency".to_owned(),
            expected: VariantType::Float32,
            actual: VariantType::String,
        }
    );
}

#[test]
fn enum_writes_must_name_a_declared_item() {
    let dom = dom();
    let part = dom.new_instance("Part").expect("Part is creatable");
    part.set_property("Shape", Variant::Enum(EnumValue(2)))
        .expect("Cylinder is a PartType item");
    assert_eq!(
        part.get_property("Shape"),
        Some(Variant::Enum(EnumValue(2)))
    );
    let error = part
        .set_property("Shape", Variant::Enum(EnumValue(999)))
        .expect_err("999 is not a PartType item");
    assert_eq!(
        error,
        DomError::InvalidEnumValue {
            property: "Shape".to_owned(),
            enumeration: "PartType".to_owned(),
            value: 999,
        }
    );
    assert_eq!(
        part.get_property("Shape"),
        Some(Variant::Enum(EnumValue(2)))
    );
}

#[test]
fn read_only_and_not_scriptable_properties_are_refused() {
    let dom = dom();
    let part = dom.new_instance("Part").expect("Part is creatable");
    assert_eq!(
        part.set_property("ClassName", Variant::String("Folder".to_owned()))
            .expect_err("ClassName is read-only"),
        DomError::ReadOnlyProperty("ClassName".to_owned())
    );

    let model = dom.new_instance("Model").expect("Model is creatable");
    assert_eq!(
        model
            .set_property("Scale", Variant::Float64(2.0))
            .expect_err("Model.Scale is not scriptable"),
        DomError::NotScriptableProperty("Scale".to_owned())
    );
    assert_eq!(model.get_property("Scale"), None);
}

#[test]
fn reference_properties_reject_unknown_referents() {
    let dom = dom();
    let value = dom
        .new_instance("ObjectValue")
        .expect("ObjectValue is creatable");
    let missing = Ref::new(1_000_000).expect("a non-zero reference");
    assert_eq!(
        value
            .set_property("Value", Variant::Ref(Some(missing)))
            .expect_err("the reference names no instance in this tree"),
        DomError::UnknownReferent(missing)
    );
}

#[test]
fn permissive_classes_still_accept_any_property() {
    let dom = Dom::new(PermissiveClasses);
    let instance = dom.new_instance("Anything").expect("permissive creation");
    instance
        .set_property("Whatever", Variant::Bool(true))
        .expect("permissive write");
    assert_eq!(instance.get_property("Whatever"), Some(Variant::Bool(true)));
    assert!(instance.is_a("Instance"));
}

#[test]
fn explicit_registry_is_equivalent_to_with_reflection() {
    let dom = Dom::new(ReflectionClasses::default());
    let part = dom.new_instance("Part").expect("Part is creatable");
    assert_eq!(part.get_property("Anchored"), Some(Variant::Bool(false)));
}
