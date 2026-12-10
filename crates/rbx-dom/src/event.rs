//! Ordered occurrence records for the instance tree's change signals.
//!
//! The tree never calls handlers itself. Each successful operation appends
//! [`Event`]s to a queue the caller drains with
//! [`Dom::drain_events`](crate::Dom::drain_events), and optionally calls a
//! registered [`EventObserver`] synchronously at each emission point. A
//! scripting host decides whether to dispatch them immediately or defer them
//! to a resumption point.

use std::rc::Rc;

use rbx_variant::Ref;

/// A callback invoked synchronously at an occurrence's emission point.
///
/// The tree calls the observer while the triggering operation is still in
/// progress, in the canonical occurrence order, before the operation's next
/// state change. The observer may re-enter the tree through any
/// [`Dom`](crate::Dom) or [`Instance`](crate::Instance) handle; structural
/// writes that would corrupt the operation in progress return [`DomError::ParentLocked`](crate::DomError::ParentLocked).
/// The occurrence is also appended to the drained queue exactly as it would be
/// without an observer.
///
/// Register one with
/// [`Dom::set_event_observer`](crate::Dom::set_event_observer).
pub type EventObserver = Rc<dyn Fn(&Event)>;

/// When an occurrence should be delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timing {
    /// The signal is delivered inside the operation that caused it.
    Immediate,
    /// The signal is delivered at the next resumption point.
    Deferred,
}

/// The owner of a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalTarget {
    /// A signal on one instance in one tree.
    Instance {
        /// The tree's identity, which keeps equal `Ref`s in different trees
        /// from sharing a signal.
        arena: u64,
        /// The instance.
        referent: Ref,
    },
    /// A signal on the `CollectionService` singleton of one tree.
    CollectionService {
        /// The tree's identity.
        arena: u64,
    },
}

/// Which signal an [`Event`] belongs to.
///
/// The payload is in [`Event::args`]; this tag plus the target identifies the
/// signal object, so two calls that ask for the same signal compare equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalKind {
    /// A direct child was attached.
    ChildAdded,
    /// A direct child was detached.
    ChildRemoved,
    /// An ancestor gained a descendant.
    DescendantAdded,
    /// An ancestor is about to lose a descendant.
    DescendantRemoving,
    /// A node's parent, or one of its ancestors, changed.
    AncestryChanged,
    /// `Changed`, the general property signal.
    Changed,
    /// `GetPropertyChangedSignal(name)`.
    PropertyChanged(String),
    /// `AttributeChanged`, the general attribute signal.
    AttributeChanged,
    /// `GetAttributeChangedSignal(name)`.
    AttributeChangedSignal(String),
    /// The instance is about to be destroyed.
    Destroying,
    /// An instance carrying a tag entered the `DataModel`, or gained the tag
    /// while inside it.
    TagInstanceAdded(String),
    /// An instance carrying a tag left the `DataModel`, or lost the tag while
    /// inside it.
    TagInstanceRemoved(String),
    /// The first instance carrying a tag entered the `DataModel`; deferred.
    TagAdded(String),
    /// The last instance carrying a tag left the `DataModel`; deferred.
    TagRemoved(String),
    /// `ServiceProvider.ServiceAdded`.
    ServiceAdded,
}

/// A stable identity for one signal.
///
/// Two [`Signal`] values compare equal exactly when they name the same signal
/// on the same target, which is what "returns the same signal object" means in
/// the specification's value API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    target: SignalTarget,
    kind: SignalKind,
}

impl Signal {
    pub(crate) fn new(target: SignalTarget, kind: SignalKind) -> Self {
        Self { target, kind }
    }

    pub(crate) fn on_instance(arena: u64, referent: Ref, kind: SignalKind) -> Self {
        Self::new(SignalTarget::Instance { arena, referent }, kind)
    }

    pub(crate) fn on_collection_service(arena: u64, kind: SignalKind) -> Self {
        Self::new(SignalTarget::CollectionService { arena }, kind)
    }

    /// The instance or service that owns this signal.
    pub fn target(&self) -> &SignalTarget {
        &self.target
    }

    /// Which signal this is.
    pub fn kind(&self) -> &SignalKind {
        &self.kind
    }
}

/// The arguments of an occurrence.
///
/// Instance arguments are references; resolve them with
/// [`Dom::instance`](crate::Dom::instance).
#[derive(Debug, Clone, PartialEq)]
pub enum EventArgs {
    /// The signal carries no arguments.
    None,
    /// A child, descendant or service, depending on the signal.
    Instance(Ref),
    /// An `AncestryChanged` invocation. `child` is always the moved subtree's
    /// root, not the node whose signal this is.
    Ancestry {
        /// The moved subtree's root.
        child: Ref,
        /// The new parent, or `None`.
        parent: Option<Ref>,
    },
    /// The property name passed to `Changed`.
    Changed(String),
    /// The attribute name passed to `AttributeChanged`.
    AttributeChanged(String),
    /// A tag lifetime change.
    Tag(String),
}

/// One recorded signal occurrence.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    signal: Signal,
    args: EventArgs,
}

impl Event {
    pub(crate) fn new(signal: Signal, args: EventArgs) -> Self {
        Self { signal, args }
    }

    /// The signal that occurred.
    pub fn signal(&self) -> &Signal {
        &self.signal
    }

    /// The arguments the signal would receive.
    pub fn args(&self) -> &EventArgs {
        &self.args
    }

    /// Whether the host should deliver this occurrence immediately or defer
    /// it to its next resumption point.
    pub fn timing(&self) -> Timing {
        match self.signal.kind {
            SignalKind::TagAdded(_) | SignalKind::TagRemoved(_) => Timing::Deferred,
            _ => Timing::Immediate,
        }
    }
}
