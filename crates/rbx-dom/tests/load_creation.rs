//! Loader creation: concrete `NotCreatable` classes and services.

use rbx_dom::{Dom, DomError, PermissiveClasses};

#[test]
fn creates_engine_owned_concrete_classes() {
    let dom = Dom::with_reflection();
    for class in ["Terrain", "PlayerGui", "Player", "Workspace"] {
        let instance = dom
            .create_for_load(class)
            .unwrap_or_else(|error| panic!("create_for_load({class}): {error}"));
        assert_eq!(instance.class_name(), class);
        assert_eq!(instance.name(), class);
        assert_eq!(instance.parent(), None, "{class} starts detached");
    }
}

#[test]
fn rejects_unknown_and_abstract_classes() {
    let dom = Dom::with_reflection();
    assert_eq!(
        dom.create_for_load("NoSuchClass")
            .expect_err("unknown class"),
        DomError::UnknownClass("NoSuchClass".to_owned())
    );
    for class in [
        "BasePart",
        "Instance",
        "PVInstance",
        "WorldRoot",
        "BaseScript",
        "DataModel",
    ] {
        assert_eq!(
            dom.create_for_load(class)
                .expect_err("abstract or structural class"),
            DomError::NotCreatable(class.to_owned()),
            "{class}"
        );
    }
}

#[test]
fn script_facing_creation_stays_strict() {
    let dom = Dom::with_reflection();
    for class in ["Terrain", "PlayerGui", "Workspace", "BasePart"] {
        assert_eq!(
            dom.new_instance(class)
                .expect_err("script-facing constructor refuses the class"),
            DomError::NotCreatable(class.to_owned()),
            "{class}"
        );
    }
    assert!(dom.new_instance("Part").is_ok());
}

#[test]
fn load_created_services_can_be_parented() {
    let dom = Dom::with_reflection();
    let workspace = dom
        .create_for_load("Workspace")
        .expect("Workspace is a loadable service");
    assert_eq!(workspace.parent(), None);
    workspace
        .set_parent(Some(&dom.root()))
        .expect("parenting a load-created service");
    assert_eq!(
        dom.root().find_service("Workspace").expect("known class"),
        Some(workspace)
    );
}

#[test]
fn permissive_registry_uses_the_creatable_rule() {
    let dom = Dom::new(PermissiveClasses);
    let instance = dom
        .create_for_load("Anything")
        .expect("permissive creation");
    assert_eq!(instance.class_name(), "Anything");
    assert_eq!(
        dom.create_for_load("DataModel").expect_err("root class"),
        DomError::NotCreatable("DataModel".to_owned())
    );
}
