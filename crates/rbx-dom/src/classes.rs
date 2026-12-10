//! Class metadata the instance tree consults.
//!
//! The tree stores class names but not class hierarchies, creatability or
//! service flags. Those facts belong to `rbx-reflection`; until that crate is
//! available, the tree accepts any implementation of [`ClassRegistry`].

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

    /// Whether `class` is a singleton service.
    fn is_service(&self, _class: &str) -> bool {
        false
    }

    /// The default `Name` a newly created instance of `class` receives.
    fn default_name(&self, class: &str) -> String {
        class.to_owned()
    }
}

/// A [`ClassRegistry`] that knows every class, reports only the universal
/// `Instance`/`Object` hierarchy, and has no services.
///
/// Useful for tests and for hosts that do not install reflection metadata.
/// `IsA` still answers true for `Instance` and `Object`, and `DataModel` is
/// the only class `Instance.new` refuses.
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
