//! The instance tree, its arena and the public [`Instance`] handle.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use rbx_reflection::{PropertyTag, PropertyValueType};
use rbx_variant::{Attributes, Ref, Variant, VariantType};

use crate::classes::{ClassRegistry, PropertyRegistry, ReflectionClasses};
use crate::error::DomError;
use crate::event::{Event, EventArgs, EventObserver, Signal, SignalKind};

/// The registered emission observer and its suspension state.
///
/// This lives beside the arena rather than inside it so that an observer can
/// be called while no arena borrow is held and may therefore re-enter the
/// tree.
#[derive(Default)]
struct EventHub {
    observer: RefCell<Option<EventObserver>>,
    suspended: Cell<u32>,
}

impl EventHub {
    fn observer(&self) -> Option<EventObserver> {
        if self.suspended.get() > 0 {
            None
        } else {
            self.observer.borrow().clone()
        }
    }

    fn replace(&self, observer: Option<EventObserver>) -> Option<EventObserver> {
        std::mem::replace(&mut *self.observer.borrow_mut(), observer)
    }
}

/// Restores the suspension counter when a suppressed scope ends.
struct Suspension<'a> {
    hub: &'a EventHub,
}

impl Drop for Suspension<'_> {
    fn drop(&mut self) {
        self.hub
            .suspended
            .set(self.hub.suspended.get().saturating_sub(1));
    }
}

/// Distinguishes equal [`Ref`]s that belong to different trees.
static NEXT_ARENA: AtomicU64 = AtomicU64::new(1);

/// The longest `Name` the tree stores, in Unicode scalar values.
const MAX_NAME_CHARS: usize = 100;
/// The longest attribute name the tree accepts, in ASCII bytes.
const MAX_ATTRIBUTE_NAME_CHARS: usize = 100;

/// Clips `name` to the first [`MAX_NAME_CHARS`] scalar values.
fn clip_name(name: &str) -> String {
    if name.chars().nth(MAX_NAME_CHARS).is_none() {
        name.to_owned()
    } else {
        name.chars().take(MAX_NAME_CHARS).collect()
    }
}

/// Checks the documented attribute-name grammar.
fn validate_attribute_name(name: &str) -> Result<(), DomError> {
    let bytes = name.as_bytes();
    let valid_characters = bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'/' | b'_'));
    if bytes.is_empty()
        || bytes.len() > MAX_ATTRIBUTE_NAME_CHARS
        || name.starts_with("RBX")
        || !valid_characters
    {
        Err(DomError::InvalidAttributeName(name.to_owned()))
    } else {
        Ok(())
    }
}

/// Whether a variant is one of the documented attribute value types.
fn is_attribute_value(value: &Variant) -> bool {
    matches!(
        value,
        Variant::Bool(_)
            | Variant::Float64(_)
            | Variant::String(_)
            | Variant::UDim(_)
            | Variant::UDim2(_)
            | Variant::BrickColor(_)
            | Variant::Color3(_)
            | Variant::Vector2(_)
            | Variant::Vector3(_)
            | Variant::CFrame(_)
            | Variant::NumberSequence(_)
            | Variant::ColorSequence(_)
            | Variant::NumberRange(_)
            | Variant::Rect(_)
            | Variant::Font(_)
    )
}

/// Checks the canonical tag rule: no embedded NUL.
fn validate_tag(tag: &str) -> Result<(), DomError> {
    if tag.contains('\0') {
        Err(DomError::InvalidTag(tag.to_owned()))
    } else {
        Ok(())
    }
}

/// The reflected defaults of `class`, excluding the properties the tree
/// synthesizes and owns itself.
///
/// `Name`, `Parent`, `ClassName` and `Archivable` have tree-level semantics
/// that are more precise than a type-zero fallback, so creation supplies them
/// itself. Every other property with a representable default is materialised.
fn reflected_defaults(classes: &dyn ClassRegistry, class: &str) -> Vec<(String, Variant)> {
    let Some(registry) = classes.property_registry() else {
        return Vec::new();
    };
    registry
        .property_names(class)
        .into_iter()
        .filter(|name| !matches!(*name, "Name" | "Parent" | "ClassName" | "Archivable"))
        .filter_map(|name| {
            registry
                .default_value(class, name)
                .map(|value| (name.to_owned(), value))
        })
        .collect()
}

/// Which rule set a property write follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropertyAccess {
    /// A script-facing write: `ReadOnly` and `NotScriptable` declarations
    /// refuse it.
    Script,
    /// A deserialization write: the declaration still validates existence,
    /// type and enum items, but access tags do not refuse it.
    Load,
}

/// Validates a write against the reflected property declaration and coerces
/// documented cross-type assignments.
///
/// The returned class name, when present, is the declared class of a
/// reference property; the caller checks the referent against it.
fn check_property_value(
    registry: &dyn PropertyRegistry,
    class: &str,
    name: &str,
    value: Variant,
    access: PropertyAccess,
) -> Result<(Variant, Option<String>), DomError> {
    let property = registry
        .property(class, name)
        .ok_or_else(|| DomError::UnknownProperty {
            class: class.to_owned(),
            property: name.to_owned(),
        })?;
    if access == PropertyAccess::Script {
        if property.has_tag(PropertyTag::ReadOnly) {
            return Err(DomError::ReadOnlyProperty(name.to_owned()));
        }
        if property.has_tag(PropertyTag::NotScriptable) {
            return Err(DomError::NotScriptableProperty(name.to_owned()));
        }
    }
    let expected = match &property.value_type {
        PropertyValueType::Variant(ty) => *ty,
        PropertyValueType::Unsupported(unsupported) => {
            return Err(DomError::UnsupportedPropertyType {
                property: name.to_owned(),
                category: unsupported.category.clone(),
                name: unsupported.name.clone(),
            });
        }
    };
    let value = coerce_property_value(
        name,
        expected,
        value,
        property.enum_name.as_deref(),
        registry,
    )?;
    Ok((value, property.class_name.clone()))
}

/// Applies the documented property coercions.
///
/// Accepted conversions are `Float64`/`Int32`/`Int64` into a `Float32`
/// property, `Float32`/`Int32`/`Int64` into a `Float64` property, `Int32`
/// into an `Int64` property, and `Int64` into an `Int32` property only while
/// the value fits. Every other mismatch is rejected. Enum values must be
/// declared items of the property's enumeration.
fn coerce_property_value(
    property: &str,
    expected: VariantType,
    value: Variant,
    enumeration: Option<&str>,
    registry: &dyn PropertyRegistry,
) -> Result<Variant, DomError> {
    let actual = value.ty();
    if actual == expected {
        if let (Some(enumeration), Variant::Enum(enum_value)) = (enumeration, &value)
            && !registry.enum_has_item(enumeration, enum_value.0)
        {
            return Err(DomError::InvalidEnumValue {
                property: property.to_owned(),
                enumeration: enumeration.to_owned(),
                value: enum_value.0,
            });
        }
        return Ok(value);
    }
    let mismatch = || DomError::PropertyTypeMismatch {
        property: property.to_owned(),
        expected,
        actual,
    };
    match (expected, &value) {
        (VariantType::Float32, Variant::Float64(value)) => Ok(Variant::Float32(*value as f32)),
        (VariantType::Float32, Variant::Int32(value)) => Ok(Variant::Float32(*value as f32)),
        (VariantType::Float32, Variant::Int64(value)) => Ok(Variant::Float32(*value as f32)),
        (VariantType::Float64, Variant::Float32(value)) => Ok(Variant::Float64(f64::from(*value))),
        (VariantType::Float64, Variant::Int32(value)) => Ok(Variant::Float64(f64::from(*value))),
        (VariantType::Float64, Variant::Int64(value)) => Ok(Variant::Float64(*value as f64)),
        (VariantType::Int64, Variant::Int32(value)) => Ok(Variant::Int64(i64::from(*value))),
        (VariantType::Int32, Variant::Int64(value)) => i32::try_from(*value)
            .map(Variant::Int32)
            .map_err(|_| mismatch()),
        _ => Err(mismatch()),
    }
}

/// Why an instance's `Parent` cannot be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParentLock {
    /// Writable.
    None,
    /// Destroyed: every write raises.
    Destroyed,
    /// The `DataModel` root: fixed at `nil`.
    DataModel,
    /// A service: fixed at the `DataModel`.
    Service,
}

/// The reflected interfaces whose change tags the engine exposes.
///
/// A class carries an interface when it is the interface itself or inherits
/// it; the mask is computed once per class.
const INTERFACES: [&str; 8] = [
    "BasePart",
    "GuiObject",
    "UIComponent",
    "LayerCollector",
    "Attachment",
    "JointInstance",
    "Constraint",
    "Terrain",
];

fn interface_index(name: &str) -> Option<usize> {
    INTERFACES.iter().position(|interface| *interface == name)
}

/// An interned class name.
///
/// Class names are process-wide constants of the engine: a given name is
/// allocated once and shared by every instance that uses it. Making the class
/// a `&'static str` removes the allocation and copy from every
/// [`Instance::class_name`] call, which sits on the render and GUI hot paths.
fn intern_class(class: &str) -> &'static str {
    use std::sync::{Mutex, OnceLock};
    static CLASSES: OnceLock<Mutex<std::collections::HashSet<&'static str>>> = OnceLock::new();
    let mut classes = CLASSES
        .get_or_init(|| Mutex::new(std::collections::HashSet::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(existing) = classes.get(class) {
        return existing;
    }
    let leaked: &'static str = Box::leak(class.to_owned().into_boxed_str());
    classes.insert(leaked);
    leaked
}

/// One instance's stored state. Handles are references into the arena.
struct Slot {
    class: &'static str,
    /// The current `Name`, mirroring the property of the same name.
    ///
    /// Child lookups compare names on every visited child, so the mirror
    /// keeps that comparison out of the property map.
    name: String,
    /// The change epoch of the last occurrence targeting this instance.
    last_epoch: u64,
    /// Serialized property names, including `Name`, as variants.
    properties: BTreeMap<String, Variant>,
    parent: Option<Ref>,
    children: Vec<Ref>,
    attributes: Attributes,
    tags: Vec<String>,
    lock: ParentLock,
}

impl Slot {
    fn new(class: &str, name: String) -> Self {
        let mut properties = BTreeMap::new();
        properties.insert("Name".to_owned(), Variant::String(name));
        Self {
            class: intern_class(class),
            name: match properties.get("Name") {
                Some(Variant::String(name)) => name.clone(),
                _ => String::new(),
            },
            last_epoch: 0,
            properties,
            parent: None,
            children: Vec::new(),
            attributes: Attributes::new(),
            tags: Vec::new(),
            lock: ParentLock::None,
        }
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn archivable(&self) -> bool {
        match self.properties.get("Archivable") {
            Some(Variant::Bool(value)) => *value,
            _ => true,
        }
    }
}

/// The arena shared by a [`Dom`] and every [`Instance`] in it.
struct Inner {
    classes: Rc<dyn ClassRegistry>,
    slots: HashMap<Ref, Slot>,
    next_ref: u64,
    events: Vec<Event>,
    /// Counts every recorded occurrence; hosts use it as a cheap change tag.
    change_epoch: u64,
    /// Counts parenting changes: the tag a subtree walk uses to know whether
    /// the set of reachable instances changed.
    structure_epoch: u64,
    /// Counts tag lifetime changes, which are collection-service signals and
    /// therefore not attributed to an instance class.
    tags_epoch: u64,
    /// Per-class tags: the last change epoch of any instance of the class.
    class_epochs: HashMap<&'static str, u64>,
    /// Per-class mask of the reflected interfaces the class carries.
    class_interfaces: HashMap<&'static str, u8>,
    /// Per-interface change tags, indexed like [`INTERFACES`].
    interface_epochs: [u64; INTERFACES.len()],
    /// Per-class declared property names and the subset a script read hides.
    property_access: HashMap<&'static str, (HashSet<String>, HashSet<String>)>,
    /// Per-class reflected default properties, materialized on first use.
    default_properties: HashMap<&'static str, BTreeMap<String, Variant>>,

    /// Instances inside the `DataModel`, in entry order, per tag.
    tag_members: BTreeMap<String, Vec<Ref>>,
    /// Roots of reparent operations whose structural changes are in progress.
    transit: HashSet<Ref>,
    /// Nodes whose own `Destroy` step is currently emitting or detaching.
    destroying_now: HashSet<Ref>,
    root: Ref,
    arena: u64,
}

impl Inner {
    fn new(classes: Rc<dyn ClassRegistry>, arena: u64) -> Self {
        let root = Ref::new(1).expect("one is a valid instance reference");
        let name = clip_name(&classes.default_name("DataModel"));
        let defaults = reflected_defaults(&*classes, "DataModel");
        let mut slot = Slot::new("DataModel", name);
        slot.lock = ParentLock::DataModel;
        for (property, value) in defaults {
            slot.properties.insert(property, value);
        }
        let mut slots = HashMap::new();
        slots.insert(root, slot);
        Self {
            classes,
            slots,
            next_ref: 2,
            events: Vec::new(),
            change_epoch: 0,
            structure_epoch: 0,
            tags_epoch: 0,
            class_epochs: HashMap::new(),
            class_interfaces: HashMap::new(),
            interface_epochs: [0; INTERFACES.len()],
            property_access: HashMap::new(),
            default_properties: HashMap::new(),
            tag_members: BTreeMap::new(),
            transit: HashSet::new(),
            destroying_now: HashSet::new(),
            root,
            arena,
        }
    }

    fn slot(&self, id: Ref) -> &Slot {
        self.slots
            .get(&id)
            .expect("instance handles are never removed")
    }

    fn slot_mut(&mut self, id: Ref) -> &mut Slot {
        self.slots
            .get_mut(&id)
            .expect("instance handles are never removed")
    }

    fn alloc_ref(&mut self) -> Ref {
        let id = Ref::new(self.next_ref).expect("instance reference counters are non-zero");
        self.next_ref += 1;
        id
    }

    fn insert_slot(&mut self, class: &str, name: String) -> Ref {
        self.ensure_class_interfaces(class);
        self.ensure_property_access(class);
        let id = self.alloc_ref();
        let mut properties = self.default_properties_for(class).clone();
        properties.insert("Name".to_owned(), Variant::String(name.clone()));
        let slot = Slot {
            class: intern_class(class),
            name: name.clone(),
            last_epoch: 0,
            properties,
            parent: None,
            children: Vec::new(),
            attributes: Attributes::new(),
            tags: Vec::new(),
            lock: ParentLock::None,
        };
        self.slots.insert(id, slot);
        id
    }

    /// The reflected defaults of `class`, cached for later instances.
    fn default_properties_for(&mut self, class: &str) -> &BTreeMap<String, Variant> {
        let interned = intern_class(class);
        self.default_properties.entry(interned).or_insert_with(|| {
            reflected_defaults(&*self.classes, class)
                .into_iter()
                .collect()
        })
    }

    /// Records the interface mask of `class`.
    fn ensure_class_interfaces(&mut self, class: &str) {
        let interned = intern_class(class);
        if self.class_interfaces.contains_key(interned) {
            return;
        }
        let mut mask = 0u8;
        for (index, interface) in INTERFACES.iter().enumerate() {
            if class == *interface || self.classes.inherits(class, interface) {
                mask |= 1 << index;
            }
        }
        self.class_interfaces.insert(interned, mask);
    }

    /// Records the declared and script-hidden property names of `class`.
    ///
    /// The access tags are static reflection facts, so one set per class
    /// replaces a reflection lookup on every property read.
    fn ensure_property_access(&mut self, class: &str) {
        let interned = intern_class(class);
        if self.property_access.contains_key(interned) {
            return;
        }
        let Some(registry) = self.classes.property_registry() else {
            return;
        };
        let mut declared = HashSet::new();
        let mut hidden = HashSet::new();
        for name in registry.property_names(class) {
            declared.insert(name.to_owned());
            let Some(descriptor) = registry.property(class, name) else {
                continue;
            };
            if descriptor.has_tag(PropertyTag::NotScriptable)
                || descriptor.has_tag(PropertyTag::WriteOnly)
            {
                hidden.insert(name.to_owned());
            }
        }
        self.property_access.insert(interned, (declared, hidden));
    }

    fn ancestor_chain(&self, start: Ref) -> Vec<Ref> {
        let mut chain = Vec::new();
        let mut current = Some(start);
        while let Some(id) = current {
            chain.push(id);
            current = self.slot(id).parent;
        }
        chain
    }

    /// Whether `node` has `ancestor` strictly above it.
    fn has_ancestor(&self, node: Ref, ancestor: Ref) -> bool {
        let mut current = self.slot(node).parent;
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.slot(id).parent;
        }
        false
    }

    /// Whether `id` is the root or a descendant of it.
    fn in_tree(&self, id: Ref) -> bool {
        id == self.root || self.has_ancestor(id, self.root)
    }

    /// The moved subtree in level order, the root first.
    ///
    /// Reparent notifications use level order because test vector V6 pins the
    /// order `A, B, C, D` for an `A` with children `B` and `C` and a
    /// grandchild `D`; see the clarification in `docs/spec/dom-instance.md`.
    fn level_order(&self, root: Ref) -> Vec<Ref> {
        let mut order = Vec::new();
        let mut queue = VecDeque::new();
        queue.push_back(root);
        while let Some(id) = queue.pop_front() {
            order.push(id);
            queue.extend(self.slot(id).children.iter().copied());
        }
        order
    }

    /// The subtree in preorder, the root first.
    fn preorder(&self, root: Ref) -> Vec<Ref> {
        let mut order = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            order.push(id);
            stack.extend(self.slot(id).children.iter().rev().copied());
        }
        order
    }

    fn is_a(&self, id: Ref, class: &str) -> bool {
        if !self.classes.is_known(class) {
            return false;
        }
        let slot = self.slot(id);
        slot.class == class || self.classes.inherits(slot.class, class)
    }

    fn create(&mut self, class: &str) -> Result<Ref, DomError> {
        if !self.classes.is_known(class) {
            return Err(DomError::UnknownClass(class.to_owned()));
        }
        if class == "DataModel"
            || self.classes.is_service(class)
            || !self.classes.is_creatable(class)
        {
            return Err(DomError::NotCreatable(class.to_owned()));
        }
        let name = clip_name(&self.classes.default_name(class));
        Ok(self.insert_slot(class, name))
    }

    fn create_for_load(&mut self, class: &str) -> Result<Ref, DomError> {
        if !self.classes.is_known(class) {
            return Err(DomError::UnknownClass(class.to_owned()));
        }
        if class == "DataModel" || !self.classes.is_loadable(class) {
            return Err(DomError::NotCreatable(class.to_owned()));
        }
        let name = clip_name(&self.classes.default_name(class));
        Ok(self.insert_slot(class, name))
    }

    fn get_property(&self, id: Ref, name: &str) -> Option<Variant> {
        match name {
            "ClassName" => Some(Variant::String(self.slot(id).class.to_owned())),
            "Parent" => Some(Variant::Ref(self.slot(id).parent)),
            "Archivable" => Some(Variant::Bool(self.slot(id).archivable())),
            _ => {
                let slot = self.slot(id);
                if let Some((declared, hidden)) = self.property_access.get(slot.class)
                    && (!declared.contains(name) || hidden.contains(name))
                {
                    return None;
                }
                slot.properties.get(name).cloned()
            }
        }
    }

    fn get_property_for_load(&self, id: Ref, name: &str) -> Option<Variant> {
        match name {
            "ClassName" => Some(Variant::String(self.slot(id).class.to_owned())),
            "Parent" => Some(Variant::Ref(self.slot(id).parent)),
            "Archivable" => Some(Variant::Bool(self.slot(id).archivable())),
            _ => self.slot(id).properties.get(name).cloned(),
        }
    }

    fn duplicate_slot(&mut self, source: Ref) -> Ref {
        let slot = {
            let source = self.slot(source);
            Slot {
                class: source.class,
                name: source.name.clone(),
                last_epoch: 0,
                properties: source.properties.clone(),
                parent: None,
                children: Vec::new(),
                attributes: source.attributes.clone(),
                tags: source.tags.clone(),
                lock: ParentLock::None,
            }
        };
        let id = self.alloc_ref();
        self.slots.insert(id, slot);
        id
    }

    fn copy_descendants(&mut self, source: Ref, copy: Ref, map: &mut HashMap<Ref, Ref>) {
        let mut stack = vec![(source, copy)];
        while let Some((source, copy)) = stack.pop() {
            let children = self.slot(source).children.clone();
            for child in children {
                if !self.slot(child).archivable() {
                    continue;
                }
                let child_copy = self.duplicate_slot(child);
                self.slot_mut(child_copy).parent = Some(copy);
                self.slot_mut(copy).children.push(child_copy);
                map.insert(child, child_copy);
                stack.push((child, child_copy));
            }
        }
    }

    fn remap_references(&mut self, map: &HashMap<Ref, Ref>) {
        let copies: Vec<Ref> = map.values().copied().collect();
        for copy in copies {
            for value in self.slot_mut(copy).properties.values_mut() {
                if let Variant::Ref(Some(reference)) = value
                    && let Some(new_reference) = map.get(reference)
                {
                    *reference = *new_reference;
                }
            }
        }
    }

    fn clone_instance(&mut self, id: Ref) -> Result<Option<Ref>, DomError> {
        let class = self.slot(id).class;
        if class == "DataModel" || self.classes.is_service(class) {
            return Err(DomError::NotCloneable(class.to_owned()));
        }
        if !self.slot(id).archivable() {
            return Ok(None);
        }
        let mut map = HashMap::new();
        let copy = self.duplicate_slot(id);
        map.insert(id, copy);
        self.copy_descendants(id, copy, &mut map);
        self.remap_references(&map);
        Ok(Some(copy))
    }

    fn copy_without_descendants(&mut self, id: Ref) -> Result<Ref, DomError> {
        let class = self.slot(id).class;
        if class == "DataModel" || self.classes.is_service(class) {
            return Err(DomError::NotCloneable(class.to_owned()));
        }
        Ok(self.duplicate_slot(id))
    }

    fn find_service(&self, provider: Ref, class: &str) -> Result<Option<Ref>, DomError> {
        if self.slot(provider).class != "DataModel" {
            return Err(DomError::NotAServiceProvider);
        }
        if !self.classes.is_known(class) {
            return Err(DomError::UnknownClass(class.to_owned()));
        }
        if !self.classes.is_service(class) {
            return Ok(None);
        }
        let children = self.slot(provider).children.clone();
        Ok(children
            .into_iter()
            .find(|child| self.slot(*child).class == class))
    }
}

/// Removes a root from the reparent-in-progress set when dropped.
struct TransitGuard {
    inner: Rc<RefCell<Inner>>,
    id: Ref,
}

impl Drop for TransitGuard {
    fn drop(&mut self) {
        self.inner.borrow_mut().transit.remove(&self.id);
    }
}

/// Removes a node from the per-node destroy set when dropped.
struct DestroyingGuard {
    inner: Rc<RefCell<Inner>>,
    id: Ref,
}

impl Drop for DestroyingGuard {
    fn drop(&mut self) {
        self.inner.borrow_mut().destroying_now.remove(&self.id);
    }
}

/// Emission-aware driver for tree mutations.
///
/// Each step takes the shortest possible arena borrow, records its occurrence
/// and then calls the registered observer after releasing the borrow. An
/// observer is therefore free to re-enter the tree; the operation re-reads the
/// state it needs between steps and never writes stale structure back into the
/// arena.
struct Ops {
    inner: Rc<RefCell<Inner>>,
    hub: Rc<EventHub>,
    arena: u64,
}

impl Ops {
    fn new(inner: &Rc<RefCell<Inner>>, hub: &Rc<EventHub>) -> Self {
        let arena = inner.borrow().arena;
        Self {
            inner: Rc::clone(inner),
            hub: Rc::clone(hub),
            arena,
        }
    }

    /// Records an occurrence and calls the observer at its emission point.
    ///
    /// The queue receives the occurrence before the observer runs, so an
    /// observer that inspects or drains the queue sees the canonical order
    /// even when a handler produces nested occurrences.
    fn emit(&self, event: Event) {
        let observer = {
            let mut inner = self.inner.borrow_mut();
            let epoch = inner.change_epoch.wrapping_add(1);
            match event.signal().target() {
                crate::event::SignalTarget::Instance { referent, .. } => {
                    if let Some(slot) = inner.slots.get_mut(referent) {
                        slot.last_epoch = epoch;
                        let class = slot.class;
                        inner.class_epochs.insert(class, epoch);
                        let mask = inner.class_interfaces.get(class).copied().unwrap_or(0);
                        for (index, tag) in inner.interface_epochs.iter_mut().enumerate() {
                            if mask & (1 << index) != 0 {
                                *tag = epoch;
                            }
                        }
                    }
                }
                crate::event::SignalTarget::CollectionService { .. } => {
                    if matches!(
                        event.signal().kind(),
                        crate::event::SignalKind::TagAdded(_)
                            | crate::event::SignalKind::TagRemoved(_)
                    ) {
                        inner.tags_epoch = epoch;
                    }
                }
            }
            inner.events.push(event.clone());
            inner.change_epoch = epoch;
            self.hub.observer()
        };
        if let Some(observer) = observer {
            observer(&event);
        }
    }

    fn emit_on(&self, id: Ref, kind: SignalKind, args: EventArgs) {
        self.emit(Event::new(Signal::on_instance(self.arena, id, kind), args));
    }

    fn emit_tag(&self, kind: SignalKind, args: EventArgs) {
        self.emit(Event::new(
            Signal::on_collection_service(self.arena, kind),
            args,
        ));
    }

    fn set_parent(&self, id: Ref, new_parent: Option<Ref>) -> Result<(), DomError> {
        let (lock, current) = {
            let inner = self.inner.borrow();
            let slot = inner.slot(id);
            (slot.lock, slot.parent)
        };
        if lock != ParentLock::None {
            return Err(DomError::ParentLocked);
        }
        if let Some(parent) = new_parent {
            let circular = {
                let inner = self.inner.borrow();
                parent == id || inner.has_ancestor(parent, id)
            };
            if circular {
                return Err(DomError::CircularReference);
            }
        }
        if current == new_parent {
            return Ok(());
        }
        if self.inner.borrow().transit.contains(&id) {
            return Err(DomError::ParentLocked);
        }
        self.reparent(id, new_parent, false);
        Ok(())
    }

    /// The canonical reparent algorithm from the specification.
    ///
    /// `hold_transit` keeps the node's structural lock in place through the
    /// final property occurrences. `Destroy` uses it so that a late handler
    /// cannot reattach the node between the detach and the lock step.
    fn reparent(&self, id: Ref, new_parent: Option<Ref>, hold_transit: bool) {
        let (old_parent, subtree, old_ancestors, new_ancestors) = {
            let inner = self.inner.borrow();
            let old_parent = inner.slot(id).parent;
            if old_parent == new_parent {
                return;
            }
            let subtree = inner.level_order(id);
            let old_ancestors =
                old_parent.map_or_else(Vec::new, |parent| inner.ancestor_chain(parent));
            let new_ancestors =
                new_parent.map_or_else(Vec::new, |parent| inner.ancestor_chain(parent));
            (old_parent, subtree, old_ancestors, new_ancestors)
        };
        {
            let mut inner = self.inner.borrow_mut();
            inner.structure_epoch = inner.change_epoch.wrapping_add(1);
            inner.change_epoch = inner.structure_epoch;
        }
        self.inner.borrow_mut().transit.insert(id);
        let transit = TransitGuard {
            inner: Rc::clone(&self.inner),
            id,
        };

        if let Some(old) = old_parent {
            for node in &subtree {
                for ancestor in &old_ancestors {
                    self.emit_on(
                        *ancestor,
                        SignalKind::DescendantRemoving,
                        EventArgs::Instance(*node),
                    );
                }
            }
            {
                let mut inner = self.inner.borrow_mut();
                if let Some(slot) = inner.slots.get_mut(&old) {
                    slot.children.retain(|child| *child != id);
                }
            }
            self.emit_on(old, SignalKind::ChildRemoved, EventArgs::Instance(id));
        }

        {
            let mut inner = self.inner.borrow_mut();
            if let Some(slot) = inner.slots.get_mut(&id) {
                slot.parent = new_parent;
            }
            if let Some(new) = new_parent {
                let slot = inner.slot_mut(new);
                if !slot.children.contains(&id) {
                    slot.children.push(id);
                }
            }
        }

        if let Some(new) = new_parent {
            self.emit_on(new, SignalKind::ChildAdded, EventArgs::Instance(id));
        }

        if !hold_transit {
            drop(transit);
        }

        for node in &subtree {
            for ancestor in &new_ancestors {
                self.emit_on(
                    *ancestor,
                    SignalKind::DescendantAdded,
                    EventArgs::Instance(*node),
                );
            }
        }

        for node in &subtree {
            self.emit_on(
                *node,
                SignalKind::AncestryChanged,
                EventArgs::Ancestry {
                    child: id,
                    parent: new_parent,
                },
            );
        }

        for node in &subtree {
            let tags = self.inner.borrow().slot(*node).tags.clone();
            for tag in tags {
                self.sync_tag_membership(*node, &tag);
            }
        }

        self.emit_on(
            id,
            SignalKind::Changed,
            EventArgs::Changed("Parent".to_owned()),
        );
        self.emit_on(
            id,
            SignalKind::PropertyChanged("Parent".to_owned()),
            EventArgs::None,
        );
    }

    fn set_name(&self, id: Ref, name: &str) {
        let clipped = clip_name(name);
        {
            let mut inner = self.inner.borrow_mut();
            if inner.slot(id).name() == clipped.as_str() {
                return;
            }
            let slot = inner.slot_mut(id);
            slot.name = clipped.clone();
            slot.properties
                .insert("Name".to_owned(), Variant::String(clipped));
        }
        self.emit_on(
            id,
            SignalKind::Changed,
            EventArgs::Changed("Name".to_owned()),
        );
        self.emit_on(
            id,
            SignalKind::PropertyChanged("Name".to_owned()),
            EventArgs::None,
        );
    }

    fn store_property(&self, id: Ref, name: &str, value: Variant) {
        {
            let mut inner = self.inner.borrow_mut();
            if inner.slot(id).properties.get(name) == Some(&value) {
                return;
            }
            inner.slot_mut(id).properties.insert(name.to_owned(), value);
        }
        self.emit_on(id, SignalKind::Changed, EventArgs::Changed(name.to_owned()));
        self.emit_on(
            id,
            SignalKind::PropertyChanged(name.to_owned()),
            EventArgs::None,
        );
    }

    fn remove_property(&self, id: Ref, name: &str) {
        if self
            .inner
            .borrow_mut()
            .slot_mut(id)
            .properties
            .remove(name)
            .is_none()
        {
            return;
        }
        self.emit_on(id, SignalKind::Changed, EventArgs::Changed(name.to_owned()));
        self.emit_on(
            id,
            SignalKind::PropertyChanged(name.to_owned()),
            EventArgs::None,
        );
    }

    fn set_property(
        &self,
        id: Ref,
        name: &str,
        value: Variant,
        access: PropertyAccess,
    ) -> Result<(), DomError> {
        match name {
            "ClassName" => return Err(DomError::ReadOnlyProperty(name.to_owned())),
            "Parent" => {
                let referent = match value {
                    Variant::Ref(referent) => referent,
                    other => {
                        return Err(DomError::InvalidPropertyType {
                            property: name.to_owned(),
                            expected: "a Ref",
                            actual: other.ty(),
                        });
                    }
                };
                if let Some(referent) = referent
                    && !self.inner.borrow().slots.contains_key(&referent)
                {
                    return Err(DomError::UnknownReferent(referent));
                }
                return self.set_parent(id, referent);
            }
            "Name" => {
                let text = match value {
                    Variant::String(text) => text,
                    other => {
                        return Err(DomError::InvalidPropertyType {
                            property: name.to_owned(),
                            expected: "String",
                            actual: other.ty(),
                        });
                    }
                };
                self.set_name(id, &text);
                return Ok(());
            }
            "Archivable" => {
                let archivable = match value {
                    Variant::Bool(archivable) => archivable,
                    other => {
                        return Err(DomError::InvalidPropertyType {
                            property: name.to_owned(),
                            expected: "Bool",
                            actual: other.ty(),
                        });
                    }
                };
                {
                    let mut inner = self.inner.borrow_mut();
                    if inner.slot(id).archivable() == archivable {
                        return Ok(());
                    }
                    inner
                        .slot_mut(id)
                        .properties
                        .insert("Archivable".to_owned(), Variant::Bool(archivable));
                }
                self.emit_on(id, SignalKind::Changed, EventArgs::Changed(name.to_owned()));
                self.emit_on(
                    id,
                    SignalKind::PropertyChanged(name.to_owned()),
                    EventArgs::None,
                );
                return Ok(());
            }
            _ => {}
        }

        let class = self.inner.borrow().slot(id).class;
        let (value, expected_reference_class) = {
            let inner = self.inner.borrow();
            if let Some(registry) = inner.classes.property_registry() {
                check_property_value(registry, class, name, value, access)?
            } else {
                (value, None)
            }
        };
        if let Some(expected) = expected_reference_class
            && let Variant::Ref(Some(referent)) = &value
        {
            let target_class = {
                let inner = self.inner.borrow();
                match inner.slots.get(referent) {
                    Some(target) => target.class,
                    None => return Err(DomError::UnknownReferent(*referent)),
                }
            };
            let inherits = self
                .inner
                .borrow()
                .classes
                .inherits(target_class, &expected);
            if !inherits {
                return Err(DomError::PropertyReferenceClass {
                    property: name.to_owned(),
                    expected,
                    actual: target_class.to_owned(),
                });
            }
        }

        self.store_property(id, name, value);
        Ok(())
    }

    fn clear_property(&self, id: Ref, name: &str, access: PropertyAccess) -> Result<(), DomError> {
        match name {
            "ClassName" => return Err(DomError::ReadOnlyProperty(name.to_owned())),
            "Parent" => return self.set_parent(id, None),
            "Name" => {
                let default = {
                    let inner = self.inner.borrow();
                    let class = inner.slot(id).class;
                    clip_name(&inner.classes.default_name(class))
                };
                self.set_name(id, &default);
                return Ok(());
            }
            "Archivable" => {
                let previous = {
                    let mut inner = self.inner.borrow_mut();
                    let previous = inner.slot(id).archivable();
                    inner.slot_mut(id).properties.remove("Archivable");
                    previous
                };
                if !previous {
                    self.emit_on(id, SignalKind::Changed, EventArgs::Changed(name.to_owned()));
                    self.emit_on(
                        id,
                        SignalKind::PropertyChanged(name.to_owned()),
                        EventArgs::None,
                    );
                }
                return Ok(());
            }
            _ => {}
        }

        let default = {
            let inner = self.inner.borrow();
            let class = inner.slot(id).class;
            if let Some(registry) = inner.classes.property_registry() {
                let property =
                    registry
                        .property(class, name)
                        .ok_or_else(|| DomError::UnknownProperty {
                            class: class.to_owned(),
                            property: name.to_owned(),
                        })?;
                if access == PropertyAccess::Script {
                    if property.has_tag(PropertyTag::ReadOnly) {
                        return Err(DomError::ReadOnlyProperty(name.to_owned()));
                    }
                    if property.has_tag(PropertyTag::NotScriptable) {
                        return Err(DomError::NotScriptableProperty(name.to_owned()));
                    }
                }
                registry.default_value(class, name)
            } else {
                None
            }
        };
        match default {
            Some(value) => self.store_property(id, name, value),
            None => self.remove_property(id, name),
        }
        Ok(())
    }

    fn set_attribute(&self, id: Ref, name: &str, value: Option<Variant>) -> Result<(), DomError> {
        validate_attribute_name(name)?;
        if let Some(value_ref) = &value
            && !is_attribute_value(value_ref)
        {
            return Err(DomError::UnsupportedAttributeType(value_ref.ty()));
        }
        {
            let mut inner = self.inner.borrow_mut();
            if inner.slot(id).attributes.get(name) == value.as_ref() {
                return Ok(());
            }
            match value {
                Some(value) => {
                    inner.slot_mut(id).attributes.insert(name.to_owned(), value);
                }
                None => {
                    inner.slot_mut(id).attributes.remove(name);
                }
            }
        }
        self.emit_on(
            id,
            SignalKind::AttributeChanged,
            EventArgs::AttributeChanged(name.to_owned()),
        );
        self.emit_on(
            id,
            SignalKind::AttributeChangedSignal(name.to_owned()),
            EventArgs::None,
        );
        Ok(())
    }

    fn sync_tag_membership(&self, id: Ref, tag: &str) {
        let (inside, member) = {
            let inner = self.inner.borrow();
            (
                inner.in_tree(id),
                inner
                    .tag_members
                    .get(tag)
                    .is_some_and(|members| members.contains(&id)),
            )
        };
        if inside && !member {
            self.tag_entered(id, tag);
        } else if !inside && member {
            self.tag_left(id, tag);
        }
    }

    fn tag_entered(&self, id: Ref, tag: &str) {
        let first = {
            let mut inner = self.inner.borrow_mut();
            let members = inner.tag_members.entry(tag.to_owned()).or_default();
            if members.contains(&id) {
                return;
            }
            members.push(id);
            members.len() == 1
        };
        self.emit_tag(
            SignalKind::TagInstanceAdded(tag.to_owned()),
            EventArgs::Instance(id),
        );
        if first {
            self.emit_tag(
                SignalKind::TagAdded(tag.to_owned()),
                EventArgs::Tag(tag.to_owned()),
            );
        }
    }

    fn tag_left(&self, id: Ref, tag: &str) {
        let last = {
            let mut inner = self.inner.borrow_mut();
            let Some(members) = inner.tag_members.get_mut(tag) else {
                return;
            };
            let Some(position) = members.iter().position(|member| *member == id) else {
                return;
            };
            members.remove(position);
            members.is_empty()
        };
        if last {
            self.inner.borrow_mut().tag_members.remove(tag);
        }
        self.emit_tag(
            SignalKind::TagInstanceRemoved(tag.to_owned()),
            EventArgs::Instance(id),
        );
        if last {
            self.emit_tag(
                SignalKind::TagRemoved(tag.to_owned()),
                EventArgs::Tag(tag.to_owned()),
            );
        }
    }

    fn add_tag(&self, id: Ref, tag: &str) -> Result<(), DomError> {
        validate_tag(tag)?;
        {
            let mut inner = self.inner.borrow_mut();
            let slot = inner.slot_mut(id);
            if slot.tags.iter().any(|existing| existing == tag) {
                return Ok(());
            }
            slot.tags.push(tag.to_owned());
        }
        let inside = {
            let inner = self.inner.borrow();
            inner.has_ancestor(id, inner.root)
        };
        if inside {
            self.tag_entered(id, tag);
        }
        Ok(())
    }

    fn remove_tag(&self, id: Ref, tag: &str) -> Result<(), DomError> {
        validate_tag(tag)?;
        let removed = {
            let mut inner = self.inner.borrow_mut();
            let slot = inner.slot_mut(id);
            match slot.tags.iter().position(|existing| existing == tag) {
                Some(position) => {
                    slot.tags.remove(position);
                    true
                }
                None => false,
            }
        };
        if !removed {
            return Ok(());
        }
        let inside = {
            let inner = self.inner.borrow();
            inner.has_ancestor(id, inner.root)
        };
        if inside {
            self.tag_left(id, tag);
        }
        Ok(())
    }

    fn destroy(&self, id: Ref) -> Result<(), DomError> {
        let (lock, transit, destroying_now) = {
            let inner = self.inner.borrow();
            let lock = inner.slot(id).lock;
            (
                lock,
                inner.transit.contains(&id),
                inner.destroying_now.contains(&id),
            )
        };
        match lock {
            ParentLock::Destroyed => return Ok(()),
            ParentLock::DataModel | ParentLock::Service => {
                let class = self.inner.borrow().slot(id).class;
                return Err(DomError::NotDestroyable(class.to_owned()));
            }
            ParentLock::None => {}
        }
        if destroying_now {
            return Ok(());
        }
        if transit {
            return Err(DomError::ParentLocked);
        }

        let subtree = self.inner.borrow().preorder(id);
        for current in subtree {
            let (lock, transit, destroying_now) = {
                let inner = self.inner.borrow();
                let slot = inner.slot(current);
                (
                    slot.lock,
                    inner.transit.contains(&current),
                    inner.destroying_now.contains(&current),
                )
            };
            match lock {
                ParentLock::Destroyed => continue,
                ParentLock::DataModel | ParentLock::Service => {
                    let class = self.inner.borrow().slot(current).class;
                    return Err(DomError::NotDestroyable(class.to_owned()));
                }
                ParentLock::None => {}
            }
            if transit || destroying_now {
                continue;
            }
            self.inner.borrow_mut().destroying_now.insert(current);
            let _guard = DestroyingGuard {
                inner: Rc::clone(&self.inner),
                id: current,
            };

            self.emit_on(current, SignalKind::Destroying, EventArgs::None);
            let parented = self.inner.borrow().slot(current).parent.is_some();
            if parented {
                self.reparent(current, None, true);
            }
            self.inner.borrow_mut().slot_mut(current).lock = ParentLock::Destroyed;
        }
        Ok(())
    }

    fn clear_all_children(&self, id: Ref) -> Result<(), DomError> {
        let children = self.inner.borrow().slot(id).children.clone();
        for child in children {
            self.destroy(child)?;
        }
        Ok(())
    }

    fn get_service(&self, provider: Ref, class: &str) -> Result<Option<Ref>, DomError> {
        {
            let inner = self.inner.borrow();
            if inner.slot(provider).class != "DataModel" {
                return Err(DomError::NotAServiceProvider);
            }
            if !inner.classes.is_known(class) {
                return Err(DomError::UnknownClass(class.to_owned()));
            }
            if !inner.classes.is_service(class) {
                return Ok(None);
            }
            let children = inner.slot(provider).children.clone();
            if let Some(existing) = children
                .into_iter()
                .find(|child| inner.slot(*child).class == class)
            {
                return Ok(Some(existing));
            }
        }
        let name = {
            let inner = self.inner.borrow();
            clip_name(&inner.classes.default_name(class))
        };
        let service = {
            let mut inner = self.inner.borrow_mut();
            let service = inner.insert_slot(class, name);
            inner.slot_mut(service).lock = ParentLock::Service;
            service
        };
        self.reparent(service, Some(provider), false);
        self.emit_on(
            provider,
            SignalKind::ServiceAdded,
            EventArgs::Instance(service),
        );
        Ok(Some(service))
    }
}

/// An instance tree: one `DataModel` root and every instance reachable from it
/// or from a detached root.
///
/// Clones of an [`Instance`] share this tree. All mutation goes through the
/// tree's state, and every mutation appends ordered occurrences to the event
/// queue. Cloning a [`Dom`] itself creates another handle to the same tree
/// (see the [`Clone`] implementation), not a copy.
pub struct Dom {
    inner: Rc<RefCell<Inner>>,
    hub: Rc<EventHub>,
    root: Ref,
    arena: u64,
}

impl Clone for Dom {
    /// Creates another handle to the same instance tree.
    ///
    /// Every [`Instance`] from either handle belongs to the same tree, so
    /// properties, parenting and occurrences are shared. The clone is a
    /// handle, not a copy of the tree.
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
            hub: Rc::clone(&self.hub),
            root: self.root,
            arena: self.arena,
        }
    }
}

impl Dom {
    /// Creates a tree with an unparented `DataModel` root and no other
    /// instances.
    ///
    /// Pass [`ReflectionClasses`] to enable reflection-backed class and
    /// property metadata.
    pub fn new<C: ClassRegistry + 'static>(classes: C) -> Self {
        let arena = NEXT_ARENA.fetch_add(1, Ordering::Relaxed);
        let classes: Rc<dyn ClassRegistry> = Rc::new(classes);
        let inner = Rc::new(RefCell::new(Inner::new(classes, arena)));
        let root = inner.borrow().root;
        Self {
            inner,
            hub: Rc::new(EventHub::default()),
            root,
            arena,
        }
    }

    /// Creates a tree backed by the compiled-in reflection database.
    ///
    /// This is the opt-in constructor for property semantics: instances start
    /// with their reflected defaults, writes are checked against the class's
    /// property declarations, and unknown or invalid writes return typed
    /// errors. Equivalent to `Dom::new(ReflectionClasses::default())`.
    pub fn with_reflection() -> Self {
        Self::new(ReflectionClasses::default())
    }

    /// An opaque identity for this tree.
    ///
    /// Values are unique within a process: two `Dom` values report equal
    /// identities exactly when they are the same tree, and every instance
    /// created by this tree reports the same value from
    /// [`Instance::dom_identity`]. The number has no other meaning and must be
    /// compared for equality only.
    pub fn identity(&self) -> u64 {
        self.arena
    }

    /// The `DataModel` root of this tree.
    pub fn root(&self) -> Instance {
        self.make_instance(self.root)
    }

    /// The change tag of `class`: the last epoch of any change to an
    /// instance of exactly that class.
    ///
    /// Zero means no instance of the class has changed.
    pub fn class_change_epoch(&self, class: &str) -> u64 {
        self.inner
            .borrow()
            .class_epochs
            .get(class)
            .copied()
            .unwrap_or(0)
    }

    /// The change tag of a reflected interface, such as `"BasePart"`.
    ///
    /// The tag follows every change to an instance of a class that carries
    /// the interface (itself or through inheritance). Unknown names return
    /// zero.
    pub fn interface_change_epoch(&self, interface: &str) -> u64 {
        let Some(index) = interface_index(interface) else {
            return 0;
        };
        self.inner.borrow().interface_epochs[index]
    }

    /// The tag of the last parenting change.
    ///
    /// A subtree walk whose result depends on which instances are reachable
    /// may be skipped while this tag is unchanged.
    pub fn structure_epoch(&self) -> u64 {
        self.inner.borrow().structure_epoch
    }

    /// The tag of the last tag-lifetime change.
    pub fn tags_epoch(&self) -> u64 {
        self.inner.borrow().tags_epoch
    }

    /// A monotonically increasing tag that changes with every occurrence.
    ///
    /// Every successful property write, parenting change, attribute or tag
    /// update, creation and destruction records an occurrence, so a host can
    /// compare two reads to learn whether anything observable changed. The
    /// value wraps and must be compared for equality only.
    pub fn change_epoch(&self) -> u64 {
        self.inner.borrow().change_epoch
    }

    /// Resolves a reference recorded in an [`Event`] or in a property.
    pub fn instance(&self, referent: Ref) -> Option<Instance> {
        if self.inner.borrow().slots.contains_key(&referent) {
            Some(self.make_instance(referent))
        } else {
            None
        }
    }

    /// Creates a detached instance of a creatable class.
    pub fn new_instance(&self, class: &str) -> Result<Instance, DomError> {
        let id = self.inner.borrow_mut().create(class)?;
        Ok(self.make_instance(id))
    }

    /// Creates a detached instance for deserialization or replication.
    ///
    /// Unlike [`Dom::new_instance`], this also accepts known concrete classes
    /// that the script-facing constructor refuses: services and engine-created
    /// `NotCreatable` classes such as `Terrain`, `PlayerGui` and `Player`. The
    /// instance is detached and unlocked, like any other newly created
    /// instance; the loader parents it afterwards.
    ///
    /// Unknown classes still return `UnknownClass` and abstract classes still
    /// return `NotCreatable`. `DataModel` is never created because the tree
    /// already owns its root. Reflection-backed registries distinguish
    /// concrete from abstract `NotCreatable` classes heuristically; see
    /// `docs/spec/dom-instance.md` section 16.
    pub fn create_for_load(&self, class: &str) -> Result<Instance, DomError> {
        let id = self.inner.borrow_mut().create_for_load(class)?;
        Ok(self.make_instance(id))
    }

    /// Creates an instance and immediately parents it, like the optional
    /// second argument of `Instance.new`.
    ///
    /// The parenting step emits the addition phase of a normal `Parent`
    /// assignment.
    pub fn new_instance_with_parent(
        &self,
        class: &str,
        parent: Option<&Instance>,
    ) -> Result<Instance, DomError> {
        let parent = match parent {
            Some(parent) => {
                if !Rc::ptr_eq(&self.inner, &parent.inner) {
                    return Err(DomError::ForeignInstance);
                }
                Some(parent.id)
            }
            None => None,
        };
        let id = self.inner.borrow_mut().create(class)?;
        if let Some(parent) = parent {
            Ops::new(&self.inner, &self.hub).set_parent(id, Some(parent))?;
        }
        Ok(self.make_instance(id))
    }

    /// Removes and returns every occurrence recorded since the last drain.
    ///
    /// The queue is independent of the emission observer: every occurrence is
    /// recorded whether or not an observer is registered, in the canonical
    /// order. With an observer installed, the queue also contains the nested
    /// occurrences that handlers produced; an observer-driven host normally
    /// discards the drained records because it already dispatched them.
    pub fn drain_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.inner.borrow_mut().events)
    }

    /// Registers or clears the synchronous emission observer.
    ///
    /// The observer is called with each occurrence at its emission point,
    /// while the triggering operation is still in progress and before its next
    /// state change. It may re-enter the tree. The occurrence is recorded in
    /// the drain queue before the observer runs.
    ///
    /// Returns the previously registered observer.
    pub fn set_event_observer(&self, observer: Option<EventObserver>) -> Option<EventObserver> {
        self.hub.replace(observer)
    }

    /// The currently registered emission observer, if any.
    pub fn event_observer(&self) -> Option<EventObserver> {
        self.hub.observer()
    }

    /// Runs `f` with the emission observer suppressed.
    ///
    /// Occurrences are still recorded in the drain queue; the observer is not
    /// called for them. This lets a host replace a tree-level occurrence with
    /// its own canonical sequence without dispatching both.
    pub fn without_event_observer<R>(&self, f: impl FnOnce() -> R) -> R {
        self.hub
            .suspended
            .set(self.hub.suspended.get().saturating_add(1));
        let _suspension = Suspension { hub: &self.hub };
        f()
    }

    /// Instances that currently carry `tag` and are descendants of the
    /// `DataModel`, in the order they entered.
    pub fn get_tagged(&self, tag: &str) -> Vec<Instance> {
        let inner = self.inner.borrow();
        match inner.tag_members.get(tag) {
            Some(members) => members
                .iter()
                .map(|referent| self.make_instance(*referent))
                .collect(),
            None => Vec::new(),
        }
    }

    /// Every tag currently carried by at least one `DataModel` descendant, in
    /// sorted order.
    pub fn get_all_tags(&self) -> Vec<String> {
        self.inner.borrow().tag_members.keys().cloned().collect()
    }

    /// `CollectionService:GetInstanceAddedSignal(tag)`.
    pub fn get_instance_added_signal(&self, tag: &str) -> Signal {
        Signal::on_collection_service(self.arena, SignalKind::TagInstanceAdded(tag.to_owned()))
    }

    /// `CollectionService:GetInstanceRemovedSignal(tag)`.
    pub fn get_instance_removed_signal(&self, tag: &str) -> Signal {
        Signal::on_collection_service(self.arena, SignalKind::TagInstanceRemoved(tag.to_owned()))
    }

    /// `CollectionService.TagAdded(tag)`.
    pub fn tag_added_signal(&self, tag: &str) -> Signal {
        Signal::on_collection_service(self.arena, SignalKind::TagAdded(tag.to_owned()))
    }

    /// `CollectionService.TagRemoved(tag)`.
    pub fn tag_removed_signal(&self, tag: &str) -> Signal {
        Signal::on_collection_service(self.arena, SignalKind::TagRemoved(tag.to_owned()))
    }

    fn make_instance(&self, id: Ref) -> Instance {
        Instance {
            inner: Rc::clone(&self.inner),
            hub: Rc::clone(&self.hub),
            id,
            arena: self.arena,
        }
    }
}

impl fmt::Debug for Dom {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Dom")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// A handle to one instance in a [`Dom`].
///
/// Handles are cheap to clone and always name the same identity: a clone and
/// its source compare unequal even when their names and classes match.
#[derive(Clone)]
pub struct Instance {
    inner: Rc<RefCell<Inner>>,
    hub: Rc<EventHub>,
    id: Ref,
    arena: u64,
}

impl Instance {
    /// The identity of this instance, as stored in the arena and in
    /// reference-valued properties.
    pub fn referent(&self) -> Ref {
        self.id
    }

    /// The change epoch of the last occurrence targeting this instance.
    pub fn last_change_epoch(&self) -> u64 {
        self.inner.borrow().slot(self.id).last_epoch
    }

    /// The opaque identity of the [`Dom`] this instance belongs to.
    ///
    /// Compare it with [`Dom::identity`] or with another instance's value to
    /// tell which tree an instance came from. The number has no other meaning
    /// and must be compared for equality only.
    pub fn dom_identity(&self) -> u64 {
        self.arena
    }

    /// Whether `other` belongs to the same [`Dom`] as this instance.
    ///
    /// This is true for a clone and its source, and false for two instances
    /// that merely share a [`Ref`] across different trees.
    pub fn is_same_tree(&self, other: &Instance) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// The fixed class name.
    /// The reflected class name.
    ///
    /// Class names are process-wide interned strings, so this borrows no tree
    /// state and allocates nothing.
    pub fn class_name(&self) -> &'static str {
        self.inner.borrow().slot(self.id).class
    }

    /// The current `Name`.
    pub fn name(&self) -> String {
        self.inner.borrow().slot(self.id).name().to_owned()
    }

    /// Writes `Name`, clipping it to 100 scalar values.
    pub fn set_name(&self, name: &str) -> Result<(), DomError> {
        self.ops().set_name(self.id, name);
        Ok(())
    }

    /// The current parent, or `None` when detached.
    pub fn parent(&self) -> Option<Instance> {
        let inner = self.inner.borrow();
        inner
            .slot(self.id)
            .parent
            .map(|parent| self.make_instance(parent))
    }

    /// Writes `Parent`, applying the cycle, lock and service rules.
    pub fn set_parent(&self, parent: Option<&Instance>) -> Result<(), DomError> {
        if let Some(parent) = parent
            && !Rc::ptr_eq(&self.inner, &parent.inner)
        {
            return Err(DomError::ForeignInstance);
        }
        self.ops()
            .set_parent(self.id, parent.map(|parent| parent.id))
    }

    /// The immediate children, in canonical child order.
    pub fn children(&self) -> Vec<Instance> {
        let inner = self.inner.borrow();
        inner
            .slot(self.id)
            .children
            .iter()
            .map(|child| self.make_instance(*child))
            .collect()
    }

    /// Every node below this instance, in preorder depth-first order.
    pub fn descendants(&self) -> Vec<Instance> {
        let inner = self.inner.borrow();
        inner
            .preorder(self.id)
            .into_iter()
            .skip(1)
            .map(|child| self.make_instance(child))
            .collect()
    }

    /// Reads a property variant by name.
    ///
    /// `ClassName` and `Parent` are synthesized; `Archivable` reports its
    /// default of `true` when it was never written. With a registry that
    /// supplies property metadata, unknown, not-scriptable and write-only
    /// properties return `None`.
    pub fn get_property(&self, name: &str) -> Option<Variant> {
        self.inner.borrow().get_property(self.id, name)
    }

    /// Reads a stored property without the script-access filter.
    ///
    /// This is the read counterpart of [`Instance::load_property`]. It
    /// synthesizes `ClassName`, `Parent` and `Archivable` like
    /// [`Instance::get_property`], but it returns the stored value of a
    /// property tagged `NotScriptable` or `WriteOnly` instead of `None`.
    /// Engine host code uses it to observe values the native controllers own,
    /// such as `Humanoid.RotationType` and
    /// `Humanoid.NetworkHumanoidState`, without weakening the script-facing
    /// read rules.
    pub fn get_property_for_load(&self, name: &str) -> Option<Variant> {
        self.inner.borrow().get_property_for_load(self.id, name)
    }

    /// Writes a property variant by name.
    ///
    /// Built-in names are validated: `Name` clips, `Parent` accepts only a
    /// `Ref`, `Archivable` accepts only a `Bool`, and `ClassName` is
    /// read-only. With a registry that supplies property metadata, other
    /// writes must name a declared property and carry a value its reflected
    /// type accepts; the documented coercions are listed on
    /// [`PropertyRegistry`]. Properties tagged `ReadOnly` or `NotScriptable`
    /// are refused.
    ///
    /// Use [`Instance::load_property`] to restore serialized values of those
    /// properties.
    pub fn set_property(&self, name: &str, value: Variant) -> Result<(), DomError> {
        self.ops()
            .set_property(self.id, name, value, PropertyAccess::Script)
    }

    /// Writes a property as a deserializer rather than as a script.
    ///
    /// This is the load-mode counterpart of [`Instance::set_property`]: the
    /// property must still exist when the registry supplies metadata, and its
    /// value is still checked, coerced and enum-validated like a script
    /// write, but the `ReadOnly` and `NotScriptable` tags do not refuse it.
    /// This is how serialized values such as `SerializedOverrides`,
    /// `HistoryId`, `Tags` and `AttributesSerialize` can be restored.
    ///
    /// `ClassName` remains immutable in both modes because the class is fixed
    /// when the instance is created. Change signals are recorded exactly as a
    /// script write records them; a host that loads before exposing the tree
    /// therefore has no connections to notify.
    pub fn load_property(&self, name: &str, value: Variant) -> Result<(), DomError> {
        self.ops()
            .set_property(self.id, name, value, PropertyAccess::Load)
    }

    /// Removes a stored property value, reverting it to its reflected default.
    ///
    /// When the registry supplies property metadata, a property with a
    /// representable default (reflection §4.5) has that default stored again;
    /// a property with no default becomes absent and reads as `None`. Without
    /// metadata the stored value is simply removed.
    ///
    /// The tree-owned properties behave as their creation defaults: clearing
    /// `Name` restores the registry's default name, clearing `Parent` detaches
    /// the instance, and clearing `Archivable` restores `true`. `ClassName`
    /// cannot be cleared. Script-mode clearing refuses `ReadOnly` and
    /// `NotScriptable` properties; use [`Instance::clear_property_for_load`]
    /// while deserializing.
    ///
    /// A clear that changes the script-visible value records `Changed` and
    /// `GetPropertyChangedSignal` exactly like a write.
    pub fn clear_property(&self, name: &str) -> Result<(), DomError> {
        self.ops()
            .clear_property(self.id, name, PropertyAccess::Script)
    }

    /// Load-mode counterpart of [`Instance::clear_property`].
    ///
    /// Property existence is still checked when the registry supplies
    /// metadata, but `ReadOnly` and `NotScriptable` do not refuse the removal.
    /// This lets a deserializer discard a restored hidden value so it falls
    /// back to the reflected default or becomes absent.
    pub fn clear_property_for_load(&self, name: &str) -> Result<(), DomError> {
        self.ops()
            .clear_property(self.id, name, PropertyAccess::Load)
    }

    /// The stored property map, without the synthesized `ClassName` and
    /// `Parent` entries.
    ///
    /// A reflection-backed tree materialises the class's defaults at creation,
    /// so this includes those defaults.
    pub fn properties(&self) -> BTreeMap<String, Variant> {
        self.inner.borrow().slot(self.id).properties.clone()
    }

    /// Whether the instance is included in saves and clones. Defaults to
    /// `true`.
    pub fn archivable(&self) -> bool {
        self.inner.borrow().slot(self.id).archivable()
    }

    /// Writes `Archivable`.
    pub fn set_archivable(&self, archivable: bool) -> Result<(), DomError> {
        self.set_property("Archivable", Variant::Bool(archivable))
    }

    /// The stored attribute map.
    pub fn attributes(&self) -> Attributes {
        self.inner.borrow().slot(self.id).attributes.clone()
    }

    /// Reads one attribute. Names that do not exist return `None`.
    pub fn get_attribute(&self, name: &str) -> Option<Variant> {
        self.inner
            .borrow()
            .slot(self.id)
            .attributes
            .get(name)
            .cloned()
    }

    /// Creates or replaces an attribute.
    ///
    /// The name must match the documented grammar and the value must be one
    /// of the documented attribute types.
    pub fn set_attribute(&self, name: &str, value: Variant) -> Result<(), DomError> {
        self.ops().set_attribute(self.id, name, Some(value))
    }

    /// Removes an attribute; removing an absent attribute is a no-op.
    pub fn remove_attribute(&self, name: &str) -> Result<(), DomError> {
        self.ops().set_attribute(self.id, name, None)
    }

    /// The stored tags in insertion order.
    pub fn tags(&self) -> Vec<String> {
        self.inner.borrow().slot(self.id).tags.clone()
    }

    /// Adds a tag; adding an existing tag is a no-op.
    pub fn add_tag(&self, tag: &str) -> Result<(), DomError> {
        self.ops().add_tag(self.id, tag)
    }

    /// Removes a tag; removing an absent tag is a no-op.
    pub fn remove_tag(&self, tag: &str) -> Result<(), DomError> {
        self.ops().remove_tag(self.id, tag)
    }

    /// Whether the instance carries `tag`.
    pub fn has_tag(&self, tag: &str) -> bool {
        self.inner
            .borrow()
            .slot(self.id)
            .tags
            .iter()
            .any(|existing| existing == tag)
    }

    /// Tests class membership, including inheritance.
    ///
    /// An unknown class name returns `false`.
    pub fn is_a(&self, class: &str) -> bool {
        self.inner.borrow().is_a(self.id, class)
    }

    /// The first direct child with exactly this name.
    ///
    /// With `recursive`, the search is breadth-first over descendants, so
    /// children of the receiver come before grandchildren.
    pub fn find_first_child(&self, name: &str, recursive: bool) -> Option<Instance> {
        let inner = self.inner.borrow();
        if recursive {
            inner
                .level_order(self.id)
                .into_iter()
                .skip(1)
                .find(|child| inner.slot(*child).name() == name)
                .map(|child| self.make_instance(child))
        } else {
            inner
                .slot(self.id)
                .children
                .iter()
                .copied()
                .find(|child| inner.slot(*child).name() == name)
                .map(|child| self.make_instance(child))
        }
    }

    /// The first direct child whose class is exactly `class`.
    pub fn find_first_child_of_class(&self, class: &str) -> Option<Instance> {
        let inner = self.inner.borrow();
        inner
            .slot(self.id)
            .children
            .iter()
            .copied()
            .find(|child| inner.slot(*child).class == class)
            .map(|child| self.make_instance(child))
    }

    /// The first child for which `IsA(class)` holds.
    ///
    /// With `recursive`, the search is breadth-first over descendants.
    pub fn find_first_child_which_is_a(&self, class: &str, recursive: bool) -> Option<Instance> {
        let inner = self.inner.borrow();
        if recursive {
            inner
                .level_order(self.id)
                .into_iter()
                .skip(1)
                .find(|child| inner.is_a(*child, class))
                .map(|child| self.make_instance(child))
        } else {
            inner
                .slot(self.id)
                .children
                .iter()
                .copied()
                .find(|child| inner.is_a(*child, class))
                .map(|child| self.make_instance(child))
        }
    }

    /// The nearest ancestor with exactly this name.
    pub fn find_first_ancestor(&self, name: &str) -> Option<Instance> {
        let inner = self.inner.borrow();
        let mut current = inner.slot(self.id).parent;
        while let Some(id) = current {
            if inner.slot(id).name() == name {
                return Some(self.make_instance(id));
            }
            current = inner.slot(id).parent;
        }
        None
    }

    /// The nearest ancestor whose class is exactly `class`.
    pub fn find_first_ancestor_of_class(&self, class: &str) -> Option<Instance> {
        let inner = self.inner.borrow();
        let mut current = inner.slot(self.id).parent;
        while let Some(id) = current {
            if inner.slot(id).class == class {
                return Some(self.make_instance(id));
            }
            current = inner.slot(id).parent;
        }
        None
    }

    /// The nearest ancestor for which `IsA(class)` holds.
    pub fn find_first_ancestor_which_is_a(&self, class: &str) -> Option<Instance> {
        let inner = self.inner.borrow();
        let mut current = inner.slot(self.id).parent;
        while let Some(id) = current {
            if inner.is_a(id, class) {
                return Some(self.make_instance(id));
            }
            current = inner.slot(id).parent;
        }
        None
    }

    /// Whether `ancestor` is strictly above this instance.
    pub fn is_descendant_of(&self, ancestor: &Instance) -> bool {
        if !Rc::ptr_eq(&self.inner, &ancestor.inner) {
            return false;
        }
        self.inner.borrow().has_ancestor(self.id, ancestor.id)
    }

    /// Whether `descendant` is strictly below this instance.
    pub fn is_ancestor_of(&self, descendant: &Instance) -> bool {
        descendant.is_descendant_of(self)
    }

    /// The dot-joined names from the topmost named ancestor down to this
    /// instance; the `DataModel` itself is omitted.
    pub fn get_full_name(&self) -> String {
        let inner = self.inner.borrow();
        let mut names = vec![inner.slot(self.id).name().to_owned()];
        let mut current = inner.slot(self.id).parent;
        while let Some(id) = current {
            if inner.slot(id).class != "DataModel" {
                names.push(inner.slot(id).name().to_owned());
            }
            current = inner.slot(id).parent;
        }
        names.reverse();
        names.join(".")
    }

    /// Destroys this instance and its descendants, detaching and locking each
    /// of them.
    ///
    /// Destroying an already destroyed instance is a no-op. The `DataModel`
    /// and services cannot be destroyed.
    pub fn destroy(&self) -> Result<(), DomError> {
        self.ops().destroy(self.id)
    }

    /// Destroys every child, leaving this instance itself untouched.
    pub fn clear_all_children(&self) -> Result<(), DomError> {
        self.ops().clear_all_children(self.id)
    }

    /// Deep-copies this instance and its archivable descendants, returning
    /// `None` when this instance's own `Archivable` is `false`.
    ///
    /// The copy is detached and no tree events are emitted for it.
    pub fn clone_instance(&self) -> Result<Option<Instance>, DomError> {
        let copy = self.inner.borrow_mut().clone_instance(self.id)?;
        Ok(copy.map(|copy| self.make_instance(copy)))
    }

    /// Copies this instance's class and properties into a new detached
    /// instance without copying any descendants.
    ///
    /// This is the tree-level equivalent of `Instance.fromExisting`; it does
    /// not consult `Archivable`.
    pub fn copy_without_descendants(&self) -> Result<Instance, DomError> {
        let copy = self.inner.borrow_mut().copy_without_descendants(self.id)?;
        Ok(self.make_instance(copy))
    }

    /// `DataModel:GetService(className)`.
    ///
    /// Returns `None` when `class` names a known class that is not a service,
    /// and an error when it is unknown.
    pub fn get_service(&self, class: &str) -> Result<Option<Instance>, DomError> {
        let service = self.ops().get_service(self.id, class)?;
        Ok(service.map(|service| self.make_instance(service)))
    }

    /// `DataModel:FindService(className)`.
    ///
    /// Unlike [`Instance::get_service`], this never creates a service.
    pub fn find_service(&self, class: &str) -> Result<Option<Instance>, DomError> {
        let service = self.inner.borrow().find_service(self.id, class)?;
        Ok(service.map(|service| self.make_instance(service)))
    }

    /// The `ChildAdded` signal object supplied by the host.
    pub fn child_added_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::ChildAdded)
    }

    /// The `ChildRemoved` signal object supplied by the host.
    pub fn child_removed_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::ChildRemoved)
    }

    /// The `DescendantAdded` signal object supplied by the host.
    pub fn descendant_added_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::DescendantAdded)
    }

    /// The `DescendantRemoving` signal object supplied by the host.
    pub fn descendant_removing_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::DescendantRemoving)
    }

    /// The `AncestryChanged` signal object supplied by the host.
    pub fn ancestry_changed_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::AncestryChanged)
    }

    /// The general `Changed` signal object supplied by the host.
    pub fn changed_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::Changed)
    }

    /// `GetPropertyChangedSignal(property)`.
    pub fn get_property_changed_signal(&self, property: &str) -> Signal {
        Signal::on_instance(
            self.arena,
            self.id,
            SignalKind::PropertyChanged(property.to_owned()),
        )
    }

    /// The general `AttributeChanged` signal object supplied by the host.
    pub fn attribute_changed_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::AttributeChanged)
    }

    /// `GetAttributeChangedSignal(name)`.
    pub fn get_attribute_changed_signal(&self, name: &str) -> Signal {
        Signal::on_instance(
            self.arena,
            self.id,
            SignalKind::AttributeChangedSignal(name.to_owned()),
        )
    }

    /// The `Destroying` signal object supplied by the host.
    pub fn destroying_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::Destroying)
    }

    /// The `ServiceProvider.ServiceAdded` signal object supplied by the host.
    ///
    /// Only meaningful on the `DataModel`.
    pub fn service_added_signal(&self) -> Signal {
        Signal::on_instance(self.arena, self.id, SignalKind::ServiceAdded)
    }

    fn make_instance(&self, id: Ref) -> Instance {
        Instance {
            inner: Rc::clone(&self.inner),
            hub: Rc::clone(&self.hub),
            id,
            arena: self.arena,
        }
    }

    fn ops(&self) -> Ops {
        Ops::new(&self.inner, &self.hub)
    }
}

impl PartialEq for Instance {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && Rc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for Instance {}

impl fmt::Debug for Instance {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Instance").field(&self.id).finish()
    }
}
