//! Metadata the script host consults: class defaults and enum declarations.

use rbx_dom::ClassRegistry;
use rbx_variant::{Variant, VariantType};

/// How a reflected property may be used through script property syntax.
///
/// The flags are already resolved for the host's script identity: `readable`
/// is false for a `NotScriptable` or `WriteOnly` declaration, and `writable`
/// is false for a `NotScriptable` or `ReadOnly` one. `Hidden` and
/// `NotBrowsable` never change script access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropertySpec {
    /// Whether a script may read the property.
    pub readable: bool,
    /// Whether a script may write the property.
    pub writable: bool,
    /// Whether the declaration carries `NotScriptable`, which hides the
    /// property from property syntax in both directions.
    pub not_scriptable: bool,
    /// The declared value type, or `None` when the declaration has no
    /// `rbx_variant` representation and therefore no script bridge.
    pub value_type: Option<VariantType>,
}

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

    /// The script access rules and declared type of a property.
    ///
    /// `None` means the class does not declare a property with that name, so
    /// the host falls back to its permissive stored-value lookup. The default
    /// treats every property with a representable default as readable and
    /// writable with that default's type, which keeps a minimal fixture
    /// working.
    fn property_spec(&self, class: &str, property: &str) -> Option<PropertySpec> {
        self.default_property(class, property)
            .map(|value| PropertySpec {
                readable: true,
                writable: true,
                not_scriptable: false,
                value_type: Some(value.ty()),
            })
    }

    /// The declared class of a reference property, used to reject a write of
    /// an unrelated instance. `None` when the property is not declared or has
    /// no class restriction.
    fn property_class(&self, _class: &str, _property: &str) -> Option<String> {
        None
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

    /// Whether `class` declares a callback named `callback`.
    ///
    /// A callback is an assignable function-valued member such as
    /// `RemoteFunction.OnServerInvoke`. Scripts see it as a member whose value
    /// is a function.
    fn has_callback(&self, _class: &str, _callback: &str) -> bool {
        false
    }

    /// The engine version reported by the `version()` global.
    ///
    /// The default is the placeholder `"0.0.0"`; a reflection-backed
    /// implementation returns the generated database's client version.
    fn version(&self) -> Option<String> {
        None
    }
}
