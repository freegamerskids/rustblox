//! Errors returned by the instance tree.

use std::error::Error;
use std::fmt;

use rbx_variant::{Ref, VariantType};

/// Why an instance-tree operation failed.
///
/// Failed operations leave the tree unchanged and emit no events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomError {
    /// The class name is not in the class registry.
    UnknownClass(String),
    /// `Instance.new` was asked for a class that cannot be constructed
    /// directly, such as an abstract class, a service or the `DataModel`.
    NotCreatable(String),
    /// `GetService` or `FindService` was called on something that is not the
    /// `DataModel`.
    NotAServiceProvider,
    /// The requested parent is the instance itself or one of its descendants.
    CircularReference,
    /// The instance's `Parent` is fixed: it was destroyed, is a service, is
    /// the `DataModel` root, or is currently the root of an in-progress
    /// reparent operation.
    ParentLocked,
    /// The property cannot be written from the instance tree.
    ReadOnlyProperty(String),
    /// The property is not scriptable and cannot be read or written through
    /// the instance tree.
    NotScriptableProperty(String),
    /// The class does not declare the property.
    UnknownProperty {
        /// The instance's class.
        class: String,
        /// The name that was written.
        property: String,
    },
    /// The property's reflected type has no `rbx_variant` representation, so
    /// the tree cannot accept a value for it.
    UnsupportedPropertyType {
        /// The property that was written.
        property: String,
        /// Source type category, for example `DataType`.
        category: String,
        /// Source type name, for example `TweenInfo`.
        name: String,
    },
    /// The value has the right variant tag but the wrong type for a reflected
    /// property, and no documented coercion applies.
    PropertyTypeMismatch {
        /// The property that was written.
        property: String,
        /// The type reflection declares for the property.
        expected: VariantType,
        /// The type of the rejected value.
        actual: VariantType,
    },
    /// An enum-typed property was written with a value that is not an item of
    /// the property's enumeration.
    InvalidEnumValue {
        /// The property that was written.
        property: String,
        /// The enumeration the property uses.
        enumeration: String,
        /// The rejected numeric value.
        value: u32,
    },
    /// A reference property was written with an instance whose class is not
    /// compatible with the property's reflected class.
    PropertyReferenceClass {
        /// The property that was written.
        property: String,
        /// The class reflection declares for the property.
        expected: String,
        /// The class of the referenced instance.
        actual: String,
    },
    /// The value has the wrong type for a built-in property.
    InvalidPropertyType {
        /// The property that was written.
        property: String,
        /// The expected variant type, in words.
        expected: &'static str,
        /// The type of the rejected value.
        actual: VariantType,
    },
    /// The attribute name does not match the documented grammar.
    InvalidAttributeName(String),
    /// Attributes cannot store this value type.
    UnsupportedAttributeType(VariantType),
    /// A tag contains an embedded NUL.
    InvalidTag(String),
    /// A reference in a property write does not name an instance in this tree.
    UnknownReferent(Ref),
    /// An instance handle belongs to a different tree than the receiver.
    ForeignInstance,
    /// The `DataModel` and services cannot be destroyed.
    NotDestroyable(String),
    /// The `DataModel` and services cannot be cloned.
    NotCloneable(String),
}

impl fmt::Display for DomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownClass(class) => write!(f, "unknown class {class}"),
            Self::NotCreatable(class) => {
                write!(f, "class {class} cannot be created directly")
            }
            Self::NotAServiceProvider => f.write_str("only the DataModel provides services"),
            Self::CircularReference => {
                f.write_str("setting Parent would result in a circular reference")
            }
            Self::ParentLocked => f.write_str("the Parent property is locked"),
            Self::ReadOnlyProperty(property) => write!(f, "property {property} is read-only"),
            Self::NotScriptableProperty(property) => {
                write!(f, "property {property} is not scriptable")
            }
            Self::UnknownProperty { class, property } => {
                write!(f, "class {class} has no property {property}")
            }
            Self::UnsupportedPropertyType {
                property,
                category,
                name,
            } => write!(
                f,
                "property {property} has unsupported {category} type {name}"
            ),
            Self::PropertyTypeMismatch {
                property,
                expected,
                actual,
            } => write!(
                f,
                "property {property} expects {expected:?}, got {actual:?}"
            ),
            Self::InvalidEnumValue {
                property,
                enumeration,
                value,
            } => write!(
                f,
                "property {property} expects an item of {enumeration}, got {value}"
            ),
            Self::PropertyReferenceClass {
                property,
                expected,
                actual,
            } => write!(
                f,
                "property {property} expects a {expected} reference, got {actual}"
            ),
            Self::InvalidPropertyType {
                property,
                expected,
                actual,
            } => write!(f, "property {property} expects {expected}, got {actual:?}"),
            Self::InvalidAttributeName(name) => write!(f, "invalid attribute name {name:?}"),
            Self::UnsupportedAttributeType(ty) => {
                write!(f, "attributes cannot store {ty:?} values")
            }
            Self::InvalidTag(_) => f.write_str("invalid tag"),
            Self::UnknownReferent(referent) => {
                write!(f, "no instance with reference {}", referent.get())
            }
            Self::ForeignInstance => f.write_str("instances belong to different instance trees"),
            Self::NotDestroyable(class) => write!(f, "class {class} cannot be destroyed"),
            Self::NotCloneable(class) => write!(f, "class {class} cannot be cloned"),
        }
    }
}

impl Error for DomError {}
