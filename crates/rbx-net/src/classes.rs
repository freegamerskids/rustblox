//! Class facts shared by the compatible protocol layers.
//!
//! A replica tree is an ordinary reflection-backed [`rbx_dom::Dom`]. The
//! protocol layers need only the inheritance questions a property channel
//! asks; everything else lives in `rbx-reflection` and `rbx-dom`.

/// Whether `class` is `base` or inherits from it.
pub(crate) fn is_a(class: &str, base: &str) -> bool {
    class == base || base == "Instance" || base == "Object" || {
        let database = rbx_reflection::database();
        database.class(class).is_some() && database.is_a(class, base)
    }
}
