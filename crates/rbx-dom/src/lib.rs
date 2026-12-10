//! Instance tree: creation, parenting, properties, attributes, tags and change
//! signals.
//!
//! A [`Dom`] owns an arena of instances keyed by [`rbx_variant::Ref`]. Every
//! mutating operation appends ordered [`Event`] occurrences to a queue the
//! caller drains; the tree itself never runs handlers, so immediate and
//! deferred signal dispatch are both host decisions.
//!
//! Class facts such as inheritance and creatability are supplied through
//! [`ClassRegistry`]. The tree does not depend on `rbx-reflection`; a
//! reflection-backed registry can be plugged in when that crate is ready.

mod classes;
mod error;
mod event;
mod instance;

pub use classes::{ClassRegistry, PermissiveClasses};
pub use error::DomError;
pub use event::{Event, EventArgs, Signal, SignalKind, SignalTarget, Timing};
pub use instance::{Dom, Instance};
