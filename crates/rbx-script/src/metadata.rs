//! Metadata the script host consults: class defaults and enum declarations.

use rbx_dom::ClassRegistry;
use rbx_variant::Variant;

/// Class and enum facts supplied by the integration layer.
///
/// `rbx-script` cannot depend on `rbx-reflection`, so the host takes this
/// trait. A reflection-backed implementation answers class facts through the
/// inherited [`ClassRegistry`] methods and the rest from the generated
/// database. Every method has a permissive default so a minimal test fixture
/// only needs to implement the class hierarchy.
pub trait ScriptMetadata: ClassRegistry {
    /// The declared default of a property, or `None` when the property does not
    /// exist on `class`.
    fn default_property(&self, _class: &str, _property: &str) -> Option<Variant> {
        None
    }

    /// Every enum declared in the database, in declaration order.
    fn enum_names(&self) -> Vec<String> {
        Vec::new()
    }

    /// The items of `enumeration` in declaration order as `(name, value)`
    /// pairs, or `None` when the enum is unknown.
    fn enum_items(&self, _enumeration: &str) -> Option<Vec<(String, u32)>> {
        None
    }

    /// The declared variant type of a property, used to convert script values.
    ///
    /// The default derives the type from [`Self::default_property`]. A
    /// reflection-backed implementation overrides this from the property
    /// descriptor so properties without a representable default still convert.
    fn property_type(&self, class: &str, property: &str) -> Option<rbx_variant::VariantType> {
        self.default_property(class, property)
            .map(|value| value.ty())
    }

    /// The enum type of a property, used to display stored `Enum` values.
    fn property_enum(&self, _class: &str, _property: &str) -> Option<String> {
        None
    }

    /// Whether `class` declares an event named `event`.
    fn has_event(&self, _class: &str, _event: &str) -> bool {
        false
    }

    /// Whether `class` declares a function named `function`.
    fn has_function(&self, _class: &str, _function: &str) -> bool {
        false
    }
}
