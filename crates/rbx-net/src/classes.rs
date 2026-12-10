//! Class facts and reflection lookups for replication.
//!
//! Replica trees are ordinary reflection-backed [`rbx_dom::Dom`] values: the
//! client creates replicas with `Dom::create_for_load` and applies their state
//! with `Instance::load_property`. This module keeps the class, property and
//! service questions the replication layer asks the compiled-in reflection
//! database.

use rbx_reflection::{PropertyDescriptor, PropertyTag, ReflectionDatabase};

/// Whether `class` is `base` or inherits from it.
pub(crate) fn is_a(class: &str, base: &str) -> bool {
    class == base || base == "Instance" || base == "Object" || {
        let database = rbx_reflection::database();
        database.class(class).is_some() && database.is_a(class, base)
    }
}

/// Whether `class` is a data-model service.
pub(crate) fn is_service(class: &str) -> bool {
    rbx_reflection::database().is_service(class)
}

/// Whether the class is tagged `NotReplicated`.
pub(crate) fn class_not_replicated(class: &str) -> bool {
    rbx_reflection::database()
        .class(class)
        .is_some_and(|descriptor| descriptor.has_tag(rbx_reflection::ClassTag::NotReplicated))
}

/// The reflection descriptor of a property on a concrete class.
pub(crate) fn property(class: &str, name: &str) -> Option<&'static PropertyDescriptor> {
    rbx_reflection::database().property(class, name)
}

/// Whether a property is excluded from the ordinary replication path.
pub(crate) fn property_not_replicated(class: &str, name: &str) -> bool {
    property(class, name).is_none_or(|descriptor| descriptor.has_tag(PropertyTag::NotReplicated))
}

/// The declared value type of a property, when reflection maps it.
pub(crate) fn property_value_type(class: &str, name: &str) -> Option<rbx_variant::VariantType> {
    match &property(class, name)?.value_type {
        rbx_reflection::PropertyValueType::Variant(value) => Some(*value),
        rbx_reflection::PropertyValueType::Unsupported(_) => None,
    }
}

/// The enumeration name of an enum-typed property.
pub(crate) fn property_enum_name(class: &str, name: &str) -> Option<&'static str> {
    property(class, name)?.enum_name.as_deref()
}

/// The ordinary replicated property names of a class, excluding `Parent`,
/// `ClassName` and every property tagged `NotReplicated`.
pub(crate) fn ordinary_property_names(class: &str) -> Vec<&'static str> {
    let database: &'static ReflectionDatabase = rbx_reflection::database();
    let mut names = Vec::new();
    for descriptor in database.inheritance_chain(class) {
        for property in &descriptor.properties {
            let name = property.name.as_str();
            if matches!(name, "Parent" | "ClassName") || names.contains(&name) {
                continue;
            }
            if property.has_tag(PropertyTag::NotReplicated) {
                continue;
            }
            names.push(name);
        }
    }
    names
}

/// Whether a class is one of the remote-event classes.
pub(crate) fn is_remote_event(class: &str) -> bool {
    matches!(class, "RemoteEvent" | "UnreliableRemoteEvent")
}

/// Whether a class is `RemoteFunction`.
pub(crate) fn is_remote_function(class: &str) -> bool {
    class == "RemoteFunction"
}

/// Whether a class is `BasePart` or a subclass.
pub(crate) fn is_base_part(class: &str) -> bool {
    is_a(class, "BasePart")
}

/// Whether a class is `Player`.
pub(crate) fn is_player(class: &str) -> bool {
    class == "Player"
}

/// Whether a class is a player-scoped container.
pub(crate) fn is_player_container(class: &str) -> bool {
    matches!(class, "PlayerGui" | "Backpack")
}

/// Whether a class is `Model` or a subclass.
pub(crate) fn is_model(class: &str) -> bool {
    is_a(class, "Model")
}

/// Whether a class is `Workspace` or a subclass (there are none).
pub(crate) fn is_workspace(class: &str) -> bool {
    class == "Workspace"
}
