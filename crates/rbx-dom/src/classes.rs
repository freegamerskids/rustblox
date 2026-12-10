//! Class and property metadata the instance tree consults.
//!
//! The tree stores class names but not class hierarchies, creatability or
//! service flags. Those facts belong to `rbx-reflection`; the tree accepts any
//! implementation of [`ClassRegistry`], and [`ReflectionClasses`] answers them
//! from the compiled-in reflection database.
//!
//! Property validation is opt-in through [`ClassRegistry::property_registry`].
//! A registry that does not provide property metadata keeps the permissive
//! behaviour: any property may be written with any value. A registry that does
//! provide it gets creation defaults, write validation and read filtering.

use rbx_reflection::{ClassTag, PropertyDescriptor, ReflectionDatabase};
use rbx_variant::Variant;

/// The class facts the instance tree needs.
///
/// Implementations provided by `rbx-reflection` will answer from the
/// generated database. The default implementations are permissive so tests
/// can use a minimal registry.
pub trait ClassRegistry {
    /// Whether `class` names a class in the database.
    fn is_known(&self, _class: &str) -> bool {
        true
    }

    /// Whether `class` is `base` or inherits from it.
    ///
    /// This is the only required method. It is consulted by `IsA` and by the
    /// `WhichIsA` lookup family after `is_known` has accepted the base name.
    fn inherits(&self, class: &str, base: &str) -> bool;

    /// Whether `Instance.new` may create an instance of `class`.
    fn is_creatable(&self, _class: &str) -> bool {
        true
    }

    /// Whether [`Dom::create_for_load`](crate::Dom::create_for_load) may
    /// materialise `class`.
    ///
    /// This is the deserialization counterpart of [`Self::is_creatable`]. It
    /// accepts concrete classes that scripts may not construct, such as
    /// engine-created `NotCreatable` classes and services, while still
    /// refusing abstract classes. It never accepts `DataModel`, which is the
    /// tree's root and is created by the tree itself.
    ///
    /// The default follows [`Self::is_creatable`], so a registry without
    /// reflection metadata keeps the script-facing rule.
    fn is_loadable(&self, class: &str) -> bool {
        self.is_creatable(class)
    }

    /// Whether `class` is a singleton service.
    fn is_service(&self, _class: &str) -> bool {
        false
    }

    /// The default `Name` a newly created instance of `class` receives.
    fn default_name(&self, class: &str) -> String {
        class.to_owned()
    }

    /// Property metadata for this registry, when the registry has any.
    ///
    /// Returning `None` (the default) disables reflection-backed property
    /// semantics: creation does not materialise defaults, writes accept any
    /// property name and value, and reads return whatever was stored. A
    /// registry that returns metadata gets the behaviour described on
    /// [`PropertyRegistry`].
    fn property_registry(&self) -> Option<&dyn PropertyRegistry> {
        None
    }
}

/// Property facts the instance tree needs for validation and defaults.
///
/// The tree consults this only through [`ClassRegistry::property_registry`].
/// Implementations must resolve inherited declarations: [`Self::property`]
/// for a concrete class returns the nearest declaration in its inheritance
/// chain, and [`Self::property_names`] lists every applicable name once.
pub trait PropertyRegistry {
    /// The effective declaration of `name` on `class`, or `None` when the
    /// class or the property does not exist.
    fn property(&self, class: &str, name: &str) -> Option<&PropertyDescriptor>;

    /// Every property name applicable to `class`, nearest declaration first
    /// and without duplicates. This includes read-only and not-scriptable
    /// properties; the tree filters those when reading and writing.
    fn property_names(&self, class: &str) -> Vec<&str>;

    /// The effective default of `name` on `class`.
    ///
    /// `None` means the property has no representable default; the tree leaves
    /// it unset on creation.
    fn default_value(&self, class: &str, name: &str) -> Option<Variant>;

    /// Whether `value` is a declared item of enumeration `name`.
    ///
    /// Used to reject enum-typed property writes whose numeric value is not in
    /// the property's enumeration.
    fn enum_has_item(&self, name: &str, value: u32) -> bool;
}

/// A [`ClassRegistry`] backed by an `rbx-reflection` database.
///
/// This is the opt-in bridge to reflection metadata: pass it to
/// [`Dom::new`](crate::Dom::new) or use
/// [`Dom::with_reflection`](crate::Dom::with_reflection) for the compiled-in
/// database.
///
/// Classes, inheritance, creatability, service flags and the default `Name`
/// all come from the database. The registry also supplies
/// [`PropertyRegistry`] metadata, so instances created through it start with
/// their reflected defaults and property writes are validated.
///
/// The default value uses the embedded database. [`ReflectionClasses::new`]
/// accepts any database with a `'static` lifetime, for example one leaked from
/// [`ReflectionDatabase::decode`].
#[derive(Debug, Clone, Copy)]
pub struct ReflectionClasses {
    database: &'static ReflectionDatabase,
}

impl ReflectionClasses {
    /// Wraps a reflection database.
    pub fn new(database: &'static ReflectionDatabase) -> Self {
        Self { database }
    }

    /// The database this registry answers from.
    pub fn database(&self) -> &'static ReflectionDatabase {
        self.database
    }

    /// Whether `class` has a subclass that is creatable or is a service.
    ///
    /// Such a class is a structural base of an instantiable class, so it is
    /// treated as abstract by the loadability rule.
    fn has_instantiable_subclass(&self, class: &str) -> bool {
        self.database.classes().iter().any(|candidate| {
            candidate.name != class
                && self.database.is_a(&candidate.name, class)
                && (self.database.is_creatable(&candidate.name)
                    || self.database.is_service(&candidate.name))
        })
    }
}

impl Default for ReflectionClasses {
    fn default() -> Self {
        Self::new(rbx_reflection::database())
    }
}

impl ClassRegistry for ReflectionClasses {
    fn is_known(&self, class: &str) -> bool {
        self.database.class(class).is_some()
    }

    fn inherits(&self, class: &str, base: &str) -> bool {
        self.database.is_a(class, base)
    }

    fn is_creatable(&self, class: &str) -> bool {
        self.database.is_creatable(class)
    }

    fn is_loadable(&self, class: &str) -> bool {
        if class == "DataModel" {
            return false;
        }
        let Some(descriptor) = self.database.class(class) else {
            return false;
        };
        if self.database.is_creatable(class) || self.database.is_service(class) {
            return true;
        }
        // The database has no explicit "abstract" tag. `NotBrowsable` marks
        // most interfaces, and a class with a creatable or service subclass is
        // a base of an instantiable class. Both are approximations; see
        // docs/spec/dom-instance.md section 16.
        !descriptor.has_tag(ClassTag::NotBrowsable) && !self.has_instantiable_subclass(class)
    }

    fn is_service(&self, class: &str) -> bool {
        self.database.is_service(class)
    }

    fn default_name(&self, class: &str) -> String {
        match self.database.default_value(class, "Name") {
            Some(Variant::String(name)) => name,
            _ => class.to_owned(),
        }
    }

    fn property_registry(&self) -> Option<&dyn PropertyRegistry> {
        Some(self)
    }
}

impl PropertyRegistry for ReflectionClasses {
    fn property(&self, class: &str, name: &str) -> Option<&PropertyDescriptor> {
        self.database.property(class, name)
    }

    fn property_names(&self, class: &str) -> Vec<&str> {
        let mut names = Vec::new();
        for descriptor in self.database.inheritance_chain(class) {
            for property in &descriptor.properties {
                let name = property.name.as_str();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }

    fn default_value(&self, class: &str, name: &str) -> Option<Variant> {
        self.database.default_value(class, name)
    }

    fn enum_has_item(&self, name: &str, value: u32) -> bool {
        self.database.enum_item_by_value(name, value).is_some()
    }
}

/// A [`ClassRegistry`] that knows every class, reports only the universal
/// `Instance`/`Object` hierarchy, and has no services.
///
/// Useful for tests and for hosts that do not install reflection metadata.
/// `IsA` still answers true for `Instance` and `Object`, and `DataModel` is
/// the only class `Instance.new` refuses. It does not supply property
/// metadata, so property writes stay permissive.
#[derive(Debug, Clone, Copy, Default)]
pub struct PermissiveClasses;

impl ClassRegistry for PermissiveClasses {
    fn inherits(&self, class: &str, base: &str) -> bool {
        class == base || base == "Instance" || base == "Object"
    }

    fn is_creatable(&self, class: &str) -> bool {
        class != "DataModel"
    }
}
