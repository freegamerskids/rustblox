//! The instance tree, its arena and the public [`Instance`] handle.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use rbx_reflection::{PropertyTag, PropertyValueType};
use rbx_variant::{Attributes, Ref, Variant, VariantType};

use crate::classes::{ClassRegistry, PropertyRegistry, ReflectionClasses};
use crate::error::DomError;
use crate::event::{Event, EventArgs, Signal, SignalKind};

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

/// One instance's stored state. Handles are references into the arena.
struct Slot {
    class: String,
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
            class: class.to_owned(),
            properties,
            parent: None,
            children: Vec::new(),
            attributes: Attributes::new(),
            tags: Vec::new(),
            lock: ParentLock::None,
        }
    }

    fn name(&self) -> &str {
        match self.properties.get("Name") {
            Some(Variant::String(name)) => name,
            _ => "",
        }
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
    /// Instances inside the `DataModel`, in entry order, per tag.
    tag_members: BTreeMap<String, Vec<Ref>>,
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
            tag_members: BTreeMap::new(),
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
        let defaults = reflected_defaults(&*self.classes, class);
        let id = self.alloc_ref();
        let mut slot = Slot::new(class, name);
        for (property, value) in defaults {
            slot.properties.insert(property, value);
        }
        self.slots.insert(id, slot);
        id
    }

    fn emit_on(&mut self, id: Ref, kind: SignalKind, args: EventArgs) {
        let signal = Signal::on_instance(self.arena, id, kind);
        self.events.push(Event::new(signal, args));
    }

    fn emit_tag(&mut self, kind: SignalKind, args: EventArgs) {
        let signal = Signal::on_collection_service(self.arena, kind);
        self.events.push(Event::new(signal, args));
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
        slot.class == class || self.classes.inherits(&slot.class, class)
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

    fn set_parent(&mut self, id: Ref, new_parent: Option<Ref>) -> Result<(), DomError> {
        let lock = self.slot(id).lock;
        if lock != ParentLock::None {
            return Err(DomError::ParentLocked);
        }
        if let Some(parent) = new_parent
            && (parent == id || self.has_ancestor(parent, id))
        {
            return Err(DomError::CircularReference);
        }
        if self.slot(id).parent == new_parent {
            return Ok(());
        }
        self.reparent(id, new_parent);
        Ok(())
    }

    /// The canonical reparent algorithm from the specification.
    fn reparent(&mut self, id: Ref, new_parent: Option<Ref>) {
        let old_parent = self.slot(id).parent;
        if old_parent == new_parent {
            return;
        }

        let subtree = self.level_order(id);
        let old_inside = old_parent.is_some_and(|parent| self.in_tree(parent));
        let new_inside = new_parent.is_some_and(|parent| self.in_tree(parent));

        if let Some(old) = old_parent {
            let ancestors = self.ancestor_chain(old);
            for node in &subtree {
                for ancestor in &ancestors {
                    self.emit_on(
                        *ancestor,
                        SignalKind::DescendantRemoving,
                        EventArgs::Instance(*node),
                    );
                }
            }
            self.slot_mut(old).children.retain(|child| *child != id);
            self.emit_on(old, SignalKind::ChildRemoved, EventArgs::Instance(id));
        }

        self.slot_mut(id).parent = new_parent;

        if let Some(new) = new_parent {
            self.slot_mut(new).children.push(id);
            self.emit_on(new, SignalKind::ChildAdded, EventArgs::Instance(id));
            let ancestors = self.ancestor_chain(new);
            for node in &subtree {
                for ancestor in &ancestors {
                    self.emit_on(
                        *ancestor,
                        SignalKind::DescendantAdded,
                        EventArgs::Instance(*node),
                    );
                }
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

        if old_inside != new_inside {
            for node in &subtree {
                let tags = self.slot(*node).tags.clone();
                for tag in tags {
                    if new_inside {
                        self.tag_entered(*node, &tag);
                    } else {
                        self.tag_left(*node, &tag);
                    }
                }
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

    fn set_name(&mut self, id: Ref, name: &str) {
        let clipped = clip_name(name);
        if self.slot(id).name() == clipped.as_str() {
            return;
        }
        self.slot_mut(id)
            .properties
            .insert("Name".to_owned(), Variant::String(clipped));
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

    fn store_property(&mut self, id: Ref, name: &str, value: Variant) {
        if self.slot(id).properties.get(name) == Some(&value) {
            return;
        }
        self.slot_mut(id).properties.insert(name.to_owned(), value);
        self.emit_on(id, SignalKind::Changed, EventArgs::Changed(name.to_owned()));
        self.emit_on(
            id,
            SignalKind::PropertyChanged(name.to_owned()),
            EventArgs::None,
        );
    }

    fn remove_property(&mut self, id: Ref, name: &str) {
        if self.slot_mut(id).properties.remove(name).is_none() {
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
        &mut self,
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
                    && !self.slots.contains_key(&referent)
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
                if self.slot(id).archivable() == archivable {
                    return Ok(());
                }
                self.slot_mut(id)
                    .properties
                    .insert("Archivable".to_owned(), Variant::Bool(archivable));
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

        let class = self.slot(id).class.clone();
        let (value, expected_reference_class) =
            if let Some(registry) = self.classes.property_registry() {
                check_property_value(registry, &class, name, value, access)?
            } else {
                (value, None)
            };
        if let Some(expected) = expected_reference_class
            && let Variant::Ref(Some(referent)) = &value
        {
            let Some(target) = self.slots.get(referent) else {
                return Err(DomError::UnknownReferent(*referent));
            };
            if !self.classes.inherits(&target.class, &expected) {
                return Err(DomError::PropertyReferenceClass {
                    property: name.to_owned(),
                    expected,
                    actual: target.class.clone(),
                });
            }
        }

        self.store_property(id, name, value);
        Ok(())
    }

    fn clear_property(
        &mut self,
        id: Ref,
        name: &str,
        access: PropertyAccess,
    ) -> Result<(), DomError> {
        match name {
            "ClassName" => return Err(DomError::ReadOnlyProperty(name.to_owned())),
            "Parent" => return self.set_parent(id, None),
            "Name" => {
                let class = self.slot(id).class.clone();
                let default = clip_name(&self.classes.default_name(&class));
                self.set_name(id, &default);
                return Ok(());
            }
            "Archivable" => {
                let previous = self.slot(id).archivable();
                self.slot_mut(id).properties.remove("Archivable");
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

        let class = self.slot(id).class.clone();
        let default = if let Some(registry) = self.classes.property_registry() {
            let property =
                registry
                    .property(&class, name)
                    .ok_or_else(|| DomError::UnknownProperty {
                        class: class.clone(),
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
            registry.default_value(&class, name)
        } else {
            None
        };
        match default {
            Some(value) => self.store_property(id, name, value),
            None => self.remove_property(id, name),
        }
        Ok(())
    }

    fn get_property(&self, id: Ref, name: &str) -> Option<Variant> {
        match name {
            "ClassName" => Some(Variant::String(self.slot(id).class.clone())),
            "Parent" => Some(Variant::Ref(self.slot(id).parent)),
            "Archivable" => Some(Variant::Bool(self.slot(id).archivable())),
            _ => {
                if let Some(registry) = self.classes.property_registry() {
                    let class = self.slot(id).class.as_str();
                    let property = registry.property(class, name)?;
                    if property.has_tag(PropertyTag::NotScriptable)
                        || property.has_tag(PropertyTag::WriteOnly)
                    {
                        return None;
                    }
                }
                self.slot(id).properties.get(name).cloned()
            }
        }
    }

    fn set_attribute(
        &mut self,
        id: Ref,
        name: &str,
        value: Option<Variant>,
    ) -> Result<(), DomError> {
        validate_attribute_name(name)?;
        if let Some(value_ref) = &value
            && !is_attribute_value(value_ref)
        {
            return Err(DomError::UnsupportedAttributeType(value_ref.ty()));
        }
        if self.slot(id).attributes.get(name) == value.as_ref() {
            return Ok(());
        }
        match value {
            Some(value) => {
                self.slot_mut(id).attributes.insert(name.to_owned(), value);
            }
            None => {
                self.slot_mut(id).attributes.remove(name);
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

    fn tag_entered(&mut self, id: Ref, tag: &str) {
        let first = {
            let members = self.tag_members.entry(tag.to_owned()).or_default();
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

    fn tag_left(&mut self, id: Ref, tag: &str) {
        let last = {
            let Some(members) = self.tag_members.get_mut(tag) else {
                return;
            };
            let Some(position) = members.iter().position(|member| *member == id) else {
                return;
            };
            members.remove(position);
            members.is_empty()
        };
        if last {
            self.tag_members.remove(tag);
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

    fn add_tag(&mut self, id: Ref, tag: &str) -> Result<(), DomError> {
        validate_tag(tag)?;
        {
            let slot = self.slot_mut(id);
            if slot.tags.iter().any(|existing| existing == tag) {
                return Ok(());
            }
            slot.tags.push(tag.to_owned());
        }
        if self.has_ancestor(id, self.root) {
            self.tag_entered(id, tag);
        }
        Ok(())
    }

    fn remove_tag(&mut self, id: Ref, tag: &str) -> Result<(), DomError> {
        validate_tag(tag)?;
        let removed = {
            let slot = self.slot_mut(id);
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
        if self.has_ancestor(id, self.root) {
            self.tag_left(id, tag);
        }
        Ok(())
    }

    fn destroy(&mut self, id: Ref) -> Result<(), DomError> {
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            let lock = self.slot(current).lock;
            match lock {
                ParentLock::Destroyed => continue,
                ParentLock::DataModel | ParentLock::Service => {
                    return Err(DomError::NotDestroyable(self.slot(current).class.clone()));
                }
                ParentLock::None => {}
            }

            self.emit_on(current, SignalKind::Destroying, EventArgs::None);
            if self.slot(current).parent.is_some() {
                self.reparent(current, None);
            }
            self.slot_mut(current).lock = ParentLock::Destroyed;
            let children = self.slot(current).children.clone();
            stack.extend(children.into_iter().rev());
        }
        Ok(())
    }

    fn clear_all_children(&mut self, id: Ref) -> Result<(), DomError> {
        let children = self.slot(id).children.clone();
        for child in children {
            self.destroy(child)?;
        }
        Ok(())
    }

    fn duplicate_slot(&mut self, source: Ref) -> Ref {
        let slot = {
            let source = self.slot(source);
            Slot {
                class: source.class.clone(),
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
        let class = self.slot(id).class.clone();
        if class == "DataModel" || self.classes.is_service(&class) {
            return Err(DomError::NotCloneable(class));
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
        let class = self.slot(id).class.clone();
        if class == "DataModel" || self.classes.is_service(&class) {
            return Err(DomError::NotCloneable(class));
        }
        Ok(self.duplicate_slot(id))
    }

    fn get_service(&mut self, provider: Ref, class: &str) -> Result<Option<Ref>, DomError> {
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
        if let Some(existing) = children
            .into_iter()
            .find(|child| self.slot(*child).class.as_str() == class)
        {
            return Ok(Some(existing));
        }
        let name = clip_name(&self.classes.default_name(class));
        let service = self.insert_slot(class, name);
        self.slot_mut(service).lock = ParentLock::Service;
        self.reparent(service, Some(provider));
        self.emit_on(
            provider,
            SignalKind::ServiceAdded,
            EventArgs::Instance(service),
        );
        Ok(Some(service))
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
            .find(|child| self.slot(*child).class.as_str() == class))
    }
}

/// An instance tree: one `DataModel` root and every instance reachable from it
/// or from a detached root.
///
/// Clones of an [`Instance`] share this tree. All mutation goes through the
/// tree's state, and every mutation appends ordered occurrences to the event
/// queue.
pub struct Dom {
    inner: Rc<RefCell<Inner>>,
    root: Ref,
    arena: u64,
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
        Self { inner, root, arena }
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
        let mut inner = self.inner.borrow_mut();
        let id = inner.create(class)?;
        if let Some(parent) = parent {
            inner.set_parent(id, Some(parent))?;
        }
        drop(inner);
        Ok(self.make_instance(id))
    }

    /// Removes and returns every occurrence recorded since the last drain.
    pub fn drain_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.inner.borrow_mut().events)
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
    id: Ref,
    arena: u64,
}

impl Instance {
    /// The identity of this instance, as stored in the arena and in
    /// reference-valued properties.
    pub fn referent(&self) -> Ref {
        self.id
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
    pub fn class_name(&self) -> String {
        self.inner.borrow().slot(self.id).class.clone()
    }

    /// The current `Name`.
    pub fn name(&self) -> String {
        self.inner.borrow().slot(self.id).name().to_owned()
    }

    /// Writes `Name`, clipping it to 100 scalar values.
    pub fn set_name(&self, name: &str) -> Result<(), DomError> {
        self.inner.borrow_mut().set_name(self.id, name);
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
        self.inner
            .borrow_mut()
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
        self.inner
            .borrow_mut()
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
        self.inner
            .borrow_mut()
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
        self.inner
            .borrow_mut()
            .clear_property(self.id, name, PropertyAccess::Script)
    }

    /// Load-mode counterpart of [`Instance::clear_property`].
    ///
    /// Property existence is still checked when the registry supplies
    /// metadata, but `ReadOnly` and `NotScriptable` do not refuse the removal.
    /// This lets a deserializer discard a restored hidden value so it falls
    /// back to the reflected default or becomes absent.
    pub fn clear_property_for_load(&self, name: &str) -> Result<(), DomError> {
        self.inner
            .borrow_mut()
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
        self.inner
            .borrow_mut()
            .set_attribute(self.id, name, Some(value))
    }

    /// Removes an attribute; removing an absent attribute is a no-op.
    pub fn remove_attribute(&self, name: &str) -> Result<(), DomError> {
        self.inner.borrow_mut().set_attribute(self.id, name, None)
    }

    /// The stored tags in insertion order.
    pub fn tags(&self) -> Vec<String> {
        self.inner.borrow().slot(self.id).tags.clone()
    }

    /// Adds a tag; adding an existing tag is a no-op.
    pub fn add_tag(&self, tag: &str) -> Result<(), DomError> {
        self.inner.borrow_mut().add_tag(self.id, tag)
    }

    /// Removes a tag; removing an absent tag is a no-op.
    pub fn remove_tag(&self, tag: &str) -> Result<(), DomError> {
        self.inner.borrow_mut().remove_tag(self.id, tag)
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
        self.inner.borrow_mut().destroy(self.id)
    }

    /// Destroys every child, leaving this instance itself untouched.
    pub fn clear_all_children(&self) -> Result<(), DomError> {
        self.inner.borrow_mut().clear_all_children(self.id)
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
        let service = self.inner.borrow_mut().get_service(self.id, class)?;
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
            id,
            arena: self.arena,
        }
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
