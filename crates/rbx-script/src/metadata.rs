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

/// The security label a reflected member requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberSecurity {
    /// Any script may access the member.
    None,
    /// Only a plugin may access the member.
    Plugin,
    /// Only a local-user or core script may access the member.
    LocalUser,
    /// Only a core (Roblox) script may access the member.
    RobloxScript,
    /// Only engine code may access the member.
    RobloxEngine,
    /// No script identity may access the member.
    NotAccessible,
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

    /// The canonical member a declared legacy spelling names.
    ///
    /// The pinned API dump declares deprecated lowercase spellings of its
    /// PascalCase members (`findFirstChild` beside `FindFirstChild`) and a
    /// handful of documented legacy aliases (`children`, `move`, `service`).
    /// Only a name the class actually declares may resolve: an undeclared
    /// spelling returns `None` here and keeps raising at the call site. The
    /// implementation precomputes its index when the metadata is built, so a
    /// lookup neither allocates nor walks the inheritance chain.
    ///
    /// The returned name is owned by the metadata and outlives every instance.
    fn canonical_member(&self, _class: &str, _name: &str) -> Option<&'static str> {
        None
    }

    /// The read and write security of a property.
    ///
    /// `None` means the class does not declare the property, in which case the
    /// host keeps its permissive stored-value behaviour.
    fn property_security(
        &self,
        _class: &str,
        _property: &str,
    ) -> Option<(MemberSecurity, MemberSecurity)> {
        None
    }

    /// The security of a function member.
    fn function_security(&self, _class: &str, _function: &str) -> Option<MemberSecurity> {
        None
    }

    /// The security of an event member.
    fn event_security(&self, _class: &str, _event: &str) -> Option<MemberSecurity> {
        None
    }

    /// The security of a callback member.
    fn callback_security(&self, _class: &str, _callback: &str) -> Option<MemberSecurity> {
        None
    }

    /// The engine version reported by the `version()` global.
    ///
    /// The default is the placeholder `"0.0.0"`; a reflection-backed
    /// implementation returns the generated database's client version.
    fn version(&self) -> Option<String> {
        None
    }
}
