//! Instance tree: creation, parenting, properties, attributes, tags and change
//! signals.
//!
//! A [`Dom`] owns an arena of instances keyed by [`rbx_variant::Ref`]. Every
//! mutating operation appends ordered [`Event`] occurrences to a queue the
//! caller drains and, when one is registered, calls an [`EventObserver`]
//! synchronously at each emission point; the tree itself never runs handlers,
//! so immediate and deferred signal dispatch are both host decisions.
//!
//! Class facts such as inheritance and creatability are supplied through
//! [`ClassRegistry`]. [`ReflectionClasses`] answers them from `rbx-reflection`
//! and adds reflection-backed property semantics: creation materialises the
//! class defaults, writes are validated against the reflected declaration, and
//! unsupported names or values return typed [`DomError`]s. A registry that
//! does not expose property metadata keeps the permissive behaviour used by
//! [`PermissiveClasses`].
//!
//! Deserializers restore hidden serialized values with
//! [`Instance::load_property`] and discard them with
//! [`Instance::clear_property_for_load`]; script-facing writes keep their
//! access checks. [`Dom::identity`] and [`Instance::dom_identity`] tell whether
//! handles belong to the same tree.

mod classes;
mod error;
mod event;
mod instance;

pub use classes::{ClassRegistry, PermissiveClasses, PropertyRegistry, ReflectionClasses};
pub use error::DomError;
pub use event::{Event, EventArgs, EventObserver, Signal, SignalKind, SignalTarget, Timing};
pub use instance::{Dom, Instance};
