//! Conversion between the serialized [`Tree`] and a live [`rbx_dom`] tree.
//!
//! [`tree_to_dom`] materializes a serialized forest under an existing parent
//! instance or as detached roots. [`dom_to_tree`] serializes selected root
//! instances with their `Archivable` descendants. Values are transferred
//! directly between the two representations; no intermediate format tree is
//! built.
//!
//! # Serialized names
//!
//! Place and model files key properties by *serialized* name, while the live
//! tree keys them by *canonical* name. The reflection database supplies the
//! aliases:
//!
//! - On import, a serialized alias such as `size` or `Color3uint8` is resolved
//!   through [`ReflectionDatabase::serialized_form`] to its canonical target
//!   (`Size`, `Color`) and the declared conversion is applied. A serialized
//!   name that is itself a canonical, loadable property is kept. Aliases take
//!   precedence over a canonical row for the same target, so a file that
//!   contains both forms resolves to the write form.
//! - On export, a canonical property is written under the one serialization
//!   form whose target is that property and whose `can_save` flag is set. When
//!   no such form exists, the canonical name is written if it is savable; a
//!   property with no savable form is omitted. A stored value that does not
//!   match the save form's declared type is omitted rather than written under
//!   an encoding that cannot represent it.
//!
//! `Name` is always written and is read by name. `Parent` and `ClassName` are
//! structural and are never read from or written as property rows. The
//! `Archivable` flag is applied on import and filters the export, although the
//! generated reflection data marks it non-serializable: it is a live tree
//! property, not a file row in this bridge's output.
//!
//! # Attributes and tags
//!
//! Attributes and tags are serialized as the blob-valued `AttributesSerialize`
//! and `Tags` properties. Their layouts are specified in
//! `docs/spec/formats-attributes.md`. The input may already be decoded as
//! [`Variant::Attributes`] or [`Variant::Tags`]; raw `BinaryString`,
//! `SharedString` and `String` values are accepted as well.
//!
//! A blob that cannot be decoded completely, or whose values the live tree
//! cannot store, is kept as a raw property through
//! [`Instance::load_property`]. Loader writes accept the `NotScriptable`
//! `Tags` and `AttributesSerialize` rows, and the bytes are normalised to the
//! reflection-declared carrier (`SharedString` or `BinaryString`) when the
//! original variant is rejected; the bytes themselves are unchanged. A
//! [`ImportNote::MalformedBlob`] records the decision. A successful import
//! replaces the live set: entries not named by the blob are removed, which
//! matters only for an instance obtained from `GetService` rather than created
//! by the import. A successful decode also clears the stored blob with
//! [`Instance::clear_property_for_load`], so only a malformed or host-written
//! raw value can reach export. On export, a non-empty raw property wins over
//! the live map; otherwise non-empty attributes are written as `BinaryString`
//! and non-empty tags as `SharedString`. A stored blob that carries no
//! entries is not serialized data and is ignored, so the empty blobs that a
//! reflection-backed tree materialises at creation cannot shadow the live
//! set.
//!
//! # String-family carriers
//!
//! The binary container stores `String`, `ProtectedString`, `ContentId` and
//! `BinaryString` values under one wire type (or, for binary data, a UTF-8
//! validity decision), so `binary::read` cannot tell them apart. Before a
//! loader write, the bridge rewraps a value whose declared property type
//! belongs to the same text family: `String` becomes the declared
//! `ProtectedString`, `ContentId` or `BinaryString`, and text carriers may
//! become `String`. A non-UTF-8 `BinaryString` cannot become a text carrier
//! and is left for the instance tree to reject.
//!
//! # References
//!
//! Instance references are arena-local [`Ref`] values, so both directions
//! rewrite them. A [`Variant::Ref`] or a [`rbx_variant::Content::Object`] that
//! points outside the imported or exported set becomes nil. [`Variant::Content`]
//! object references follow the same rule.
//!
//! # Events
//!
//! Import mutates the live tree through its public API, so every parent,
//! property, attribute and tag change appends the usual ordered events to the
//! [`Dom`] queue. The caller drains them like any other change. Export only
//! reads the tree. A subtree discarded because it could not be attached is
//! destroyed, which emits its `Destroying` events.
//!
//! # Unknown data
//!
//! On import, a known class skips and reports a property that reflection does
//! not expose as loadable. An unknown class (one missing from the database)
//! keeps every property except the structural and special names above; the
//! instance tree's own class registry decides whether the class can be
//! created, and [`rbx_dom::PermissiveClasses`] is required to keep it. If an
//! instance cannot be created, its whole subtree is skipped and reported. On
//! export, a known class applies the save-form policy above; an unknown class
//! writes every stored property verbatim. Duplicate children, missing items
//! and cycles are reported and never panic.
//!
//! With [`rbx_dom::ReflectionClasses`] the tree also validates loader writes:
//! the property must exist, its value must match the reflected type, enum
//! items must exist and reference classes must be compatible, but `ReadOnly`
//! and `NotScriptable` do not refuse the write. A value that fails validation
//! is reported as [`ImportNote::PropertyRejected`].
//!
//! # Deliberate limitations
//!
//! - Roots from different instance trees are rejected with
//!   [`ExportError::MixedTrees`].
//! - The reflection database's `Name` default is the class name; service names
//!   that differ from their class name are not in the database.
//! - Attribute `Int32` and `Float32` values load as `Float64` numbers, the only
//!   numeric type the live attribute map stores.
//! - Attribute CFrame matrices are preserved exactly, but [`rbx_math::Rect`]
//!   normalizes its corners and [`rbx_math::NumberRange`] rejects inverted
//!   endpoints; a blob that violates those rules is preserved raw.
//! - A `Color3uint8` round trip goes through floating-point channels and
//!   rounds back with `round()`, so out-of-range channels clamp.
//! - The live tree clips `Name` to 100 scalar values; a longer serialized name
//!   does not round-trip.
//! - A `DataModel` cannot be imported as an item. Export accepts any instance,
//!   but a place save normally passes the `DataModel`'s children so the file
//!   roots are services, not the model container.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;

use rbx_dom::{Dom, DomError, Instance};
use rbx_reflection::{
    PropertyDescriptor, PropertyValueType, ReflectionDatabase, SerializedConversion, SerializedForm,
};
use rbx_variant::{
    Attributes, Content, ContentId, ProtectedString, Ref, SharedString, Variant, VariantType,
};

use crate::{Item, Tree};

mod attributes;
mod rotations;

#[cfg(test)]
mod tests;

/// What an import did with the serialized forest.
///
/// Import never fails as a whole: a malformed item is skipped and recorded so
/// the remaining forest still loads.
#[derive(Debug, Default, Clone)]
pub struct ImportReport {
    /// Root instances that were created and, when a parent was supplied,
    /// attached to it, in the tree's root order.
    pub roots: Vec<Instance>,
    /// Every live imported instance in breadth-first creation order.
    pub imported: Vec<Instance>,
    /// Items, and where relevant their subtrees, that were not imported.
    pub skipped: Vec<ImportSkip>,
    /// Non-fatal property-level decisions.
    pub notes: Vec<ImportNote>,
}

/// Why an item was not imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportSkip {
    /// A root or child referent has no item in the tree.
    MissingItem {
        /// The referent that could not be resolved.
        referent: Ref,
    },
    /// The referent was reached more than once; only the first occurrence is
    /// imported, or the resolved service instance was already claimed.
    Duplicate {
        /// The repeated referent.
        referent: Ref,
    },
    /// The class registry refused to create the class, so its subtree is not
    /// imported.
    Class {
        /// The item's referent.
        referent: Ref,
        /// The rejected class name.
        class: String,
        /// The registry's error.
        error: DomError,
    },
    /// The created instance could not be parented, so its subtree was
    /// discarded.
    Parent {
        /// The item's referent.
        referent: Ref,
        /// The instance's class name.
        class: String,
        /// The parenting error.
        error: DomError,
    },
}

/// A non-fatal decision made while importing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportNote {
    /// A known class has a property name that reflection does not expose as
    /// loadable, so the property was skipped.
    UnknownProperty {
        /// The item's referent.
        referent: Ref,
        /// The item's class name.
        class: String,
        /// The serialized property name.
        property: String,
    },
    /// The instance tree rejected a property write.
    PropertyRejected {
        /// The item's referent.
        referent: Ref,
        /// The item's class name.
        class: String,
        /// The canonical or serialized property name that was written.
        property: String,
        /// The instance tree's error.
        error: DomError,
    },
    /// A serialized value could not be converted to its canonical type, so the
    /// property was skipped.
    ConversionFailed {
        /// The item's referent.
        referent: Ref,
        /// The serialized property name.
        property: String,
    },
    /// The supplied parent belongs to another [`Dom`]. The roots were imported
    /// detached instead.
    ForeignParent {
        /// The referent of the rejected parent.
        parent: Ref,
    },
    /// An attribute or tag blob could not be decoded into live values. The
    /// original bytes were kept as a raw property, rewrapped in the reflected
    /// carrier when the tree validates property types.
    MalformedBlob {
        /// The item's referent.
        referent: Ref,
        /// `Tags` or `AttributesSerialize`.
        property: String,
    },
}

/// Why exporting a live forest failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportError {
    /// The supplied roots belong to different instance trees.
    MixedTrees {
        /// The opaque tree identity of the first root.
        first: u64,
        /// The opaque tree identity of the root that did not match.
        second: u64,
    },
}

impl fmt::Display for ExportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MixedTrees { .. } => {
                formatter.write_str("the exported roots belong to different instance trees")
            }
        }
    }
}

impl std::error::Error for ExportError {}

/// Materializes `tree` in `dom`, under `parent` when one is supplied.
///
/// Roots are created in [`Tree::roots`] order and children in each item's
/// [`Item::children`] order. Every created instance receives its `Name`,
/// canonical properties, attributes and tags before it is attached to its
/// parent, so observers of the parent never see a half-initialized child.
///
/// The forest structure is authoritative: [`Item::parent`] is not consulted.
/// A referent reached twice is imported at its first position. A root whose
/// class is rejected, whose item is missing, or that cannot be attached is
/// recorded in [`ImportReport::skipped`] and its subtree is not imported.
///
/// File metadata has no home in a live tree and is not imported; a root whose
/// tree closes over a file's roots receives that file's root instances only.
/// A `parent` that belongs to another [`Dom`] is rejected (no foreign tree is
/// mutated) and the roots are imported detached.
///
/// This function is total: malformed trees produce an [`ImportReport`], never
/// a panic.
pub fn tree_to_dom(tree: &Tree, dom: &Dom, parent: Option<&Instance>) -> ImportReport {
    tree_to_dom_with_refs(tree, dom, parent).0
}

/// Imports a serialized tree and returns the referent mapping the importer
/// produced.
///
/// The first element is the same [`ImportReport`] [`tree_to_dom`] returns.
/// The second maps every serialized [`Tree`] referent to the live instance
/// that materialized it. Referents whose class, item or attachment was
/// rejected are absent: a skipped subtree contributes no entries. The mapping
/// is the authoritative translation for a referent-carrying property or a
/// wire protocol that speaks in serialized ids; it is not necessarily the
/// identity map, because the live tree allocates its own references.
///
/// The map is sorted by the serialized referent. Its keys may collide
/// numerically with live references (including the `DataModel` root) without
/// affecting the mapping.
pub fn tree_to_dom_with_refs(
    tree: &Tree,
    dom: &Dom,
    parent: Option<&Instance>,
) -> (ImportReport, BTreeMap<Ref, Ref>) {
    let mut report = ImportReport::default();
    let parent = match parent {
        Some(parent) if !parent.is_same_tree(&dom.root()) => {
            report.notes.push(ImportNote::ForeignParent {
                parent: parent.referent(),
            });
            None
        }
        parent => parent,
    };
    let mut importer = Importer {
        tree,
        dom,
        parent,
        created: HashMap::new(),
        assigned: HashSet::new(),
        order: Vec::new(),
        seen: HashSet::new(),
        report,
    };
    importer.run();
    let refs = importer
        .created
        .iter()
        .map(|(serialized, instance)| (*serialized, instance.referent()))
        .collect();
    (importer.report, refs)
}

/// Serializes `roots` and their `Archivable` descendants into a [`Tree`].
///
/// Roots keep the caller's order. Child order is the live tree's child order.
/// A non-`Archivable` root, or a non-`Archivable` descendant, is omitted with
/// its whole subtree. If an instance is reachable from more than one supplied
/// root, its first (outermost) position wins.
///
/// Referents are assigned from one in preorder. Instance references that point
/// outside the exported set become nil. The tree has no metadata; use
/// [`dom_to_tree_with_metadata`] to carry metadata from the source file.
///
/// # Errors
///
/// Returns [`ExportError::MixedTrees`] when the supplied roots belong to
/// different instance trees.
pub fn dom_to_tree<'a>(roots: impl IntoIterator<Item = &'a Instance>) -> Result<Tree, ExportError> {
    dom_to_tree_with_metadata(roots, BTreeMap::new())
}

/// Serializes `roots` and their `Archivable` descendants, carrying `metadata`.
///
/// The file-level metadata has no home in a live [`Dom`], so a caller that
/// loads and re-saves a model passes the original map here.
///
/// # Errors
///
/// Returns [`ExportError::MixedTrees`] when the supplied roots belong to
/// different instance trees.
pub fn dom_to_tree_with_metadata<'a>(
    roots: impl IntoIterator<Item = &'a Instance>,
    metadata: BTreeMap<String, String>,
) -> Result<Tree, ExportError> {
    let roots: Vec<Instance> = roots.into_iter().cloned().collect();
    if let Some(first) = roots.first() {
        for root in &roots[1..] {
            if !first.is_same_tree(root) {
                return Err(ExportError::MixedTrees {
                    first: first.dom_identity(),
                    second: root.dom_identity(),
                });
            }
        }
    }
    let mut stack: Vec<(Instance, Option<Ref>)> = Vec::with_capacity(roots.len());
    for root in roots.into_iter().rev() {
        stack.push((root, None));
    }
    let mut seen = HashSet::new();
    let mut collected: Vec<(Instance, Option<Ref>)> = Vec::new();

    while let Some((instance, parent)) = stack.pop() {
        if !seen.insert(instance.referent()) {
            continue;
        }
        if !instance.archivable() {
            continue;
        }
        let children = instance.children();
        for child in children.iter().rev() {
            stack.push((child.clone(), Some(instance.referent())));
        }
        collected.push((instance, parent));
    }

    let mut referents = HashMap::with_capacity(collected.len());
    for (index, (instance, _)) in collected.iter().enumerate() {
        let referent = Ref::new(index as u64 + 1).expect("a forest referent is never zero");
        referents.insert(instance.referent(), referent);
    }

    let mut tree = Tree {
        roots: Vec::with_capacity(collected.len()),
        items: HashMap::with_capacity(collected.len()),
        metadata,
    };
    for (instance, parent) in &collected {
        let referent = referents[&instance.referent()];
        let parent = parent.and_then(|parent| referents.get(&parent).copied());
        if parent.is_none() {
            tree.roots.push(referent);
        }
        let children = instance
            .children()
            .into_iter()
            .filter_map(|child| referents.get(&child.referent()).copied())
            .collect();
        let properties = export_properties(instance, &referents);
        tree.items.insert(
            referent,
            Item {
                referent,
                class: instance.class_name().to_owned(),
                properties,
                children,
                parent,
            },
        );
    }
    Ok(tree)
}

/// Import state for one forest.
struct Importer<'a> {
    tree: &'a Tree,
    dom: &'a Dom,
    parent: Option<&'a Instance>,
    /// Items already imported, by serialized referent.
    created: HashMap<Ref, Instance>,
    /// Live instance identifiers already claimed by an item.
    assigned: HashSet<Ref>,
    /// Creation order paired with the serialized parent referent.
    order: Vec<(Ref, Option<Ref>)>,
    /// Serialized referents visited, including skipped ones.
    seen: HashSet<Ref>,
    report: ImportReport,
}

impl<'a> Importer<'a> {
    fn run(&mut self) {
        self.create_all();
        let referents = self.reference_map();
        self.populate(&referents);
        self.attach();
    }

    /// Creates every reachable instance without writing any property.
    ///
    /// Every instance exists before any property is written, so a reference
    /// may point forwards and a reflection-backed tree can validate it.
    fn create_all(&mut self) {
        let tree = self.tree;
        let mut queue = VecDeque::new();
        for root in &tree.roots {
            queue.push_back((*root, None));
        }

        while let Some((referent, parent_referent)) = queue.pop_front() {
            if self.seen.contains(&referent) {
                self.report.skipped.push(ImportSkip::Duplicate { referent });
                continue;
            }
            if let Some(parent_referent) = parent_referent
                && !self.created.contains_key(&parent_referent)
            {
                continue;
            }
            self.seen.insert(referent);
            let Some(item) = tree.items.get(&referent) else {
                self.report
                    .skipped
                    .push(ImportSkip::MissingItem { referent });
                continue;
            };
            let instance = match self.create_instance(&item.class, parent_referent.is_none()) {
                Ok(instance) => instance,
                Err(error) => {
                    self.report.skipped.push(ImportSkip::Class {
                        referent,
                        class: item.class.clone(),
                        error,
                    });
                    continue;
                }
            };
            if !self.assigned.insert(instance.referent()) {
                self.report.skipped.push(ImportSkip::Duplicate { referent });
                continue;
            }
            self.created.insert(referent, instance);
            self.order.push((referent, parent_referent));
            for child in &item.children {
                queue.push_back((*child, Some(referent)));
            }
        }
    }

    /// The serialized-to-live referent mapping for every created item.
    fn reference_map(&self) -> HashMap<Ref, Ref> {
        self.created
            .iter()
            .map(|(referent, instance)| (*referent, instance.referent()))
            .collect()
    }

    /// Writes properties, tags and attributes once every instance exists.
    fn populate(&mut self, referents: &HashMap<Ref, Ref>) {
        let tree = self.tree;
        for index in 0..self.order.len() {
            let referent = self.order[index].0;
            let Some(item) = tree.items.get(&referent) else {
                continue;
            };
            let Some(instance) = self.created.get(&referent).cloned() else {
                continue;
            };
            self.apply_properties(referent, item, &instance, referents);
        }
    }

    /// Creates the instance, preferring a service when the destination is the
    /// `DataModel`.
    fn create_instance(&self, class: &str, is_root: bool) -> Result<Instance, DomError> {
        if is_root
            && let Some(parent) = self
                .parent
                .filter(|parent| parent.class_name() == "DataModel")
            && let Ok(Some(service)) = parent.get_service(class)
        {
            return Ok(service);
        }
        self.dom.new_instance(class)
    }

    /// Applies `Name`, ordinary properties, aliases, tags and attributes.
    fn apply_properties(
        &mut self,
        referent: Ref,
        item: &Item,
        instance: &Instance,
        referents: &HashMap<Ref, Ref>,
    ) {
        if let Some(value) = item.properties.get("Name")
            && let Err(error) = instance.load_property("Name", value.clone())
        {
            self.reject(referent, item, "Name", error);
        }
        if let Some(value) = item.properties.get("Archivable")
            && let Err(error) = instance.load_property("Archivable", value.clone())
        {
            self.reject(referent, item, "Archivable", error);
        }
        self.apply_tags(referent, item, instance);
        self.apply_attributes(referent, item, instance);
        self.apply_ordinary_properties(referent, item, instance, referents);
    }

    /// Writes canonical properties, then serialized aliases.
    fn apply_ordinary_properties(
        &mut self,
        referent: Ref,
        item: &Item,
        instance: &Instance,
        referents: &HashMap<Ref, Ref>,
    ) {
        let database = rbx_reflection::database();
        let known_class = database.class(&item.class).is_some();
        let mut aliases = Vec::new();

        for (name, value) in &item.properties {
            if is_structural_or_blob(name) {
                continue;
            }
            if !known_class {
                let value = resolve_import_value(value, referents);
                if let Err(error) = instance.load_property(name, value) {
                    self.reject(referent, item, name, error);
                }
                continue;
            }
            if let Some(form) = database.serialized_form(&item.class, name) {
                aliases.push((form, value));
                continue;
            }
            match database.property(&item.class, name) {
                Some(descriptor) if descriptor.can_load => {
                    let value = resolve_import_value(value, referents);
                    let value = normalize_property_value(descriptor, value);
                    if let Err(error) = instance.load_property(name, value) {
                        self.reject(referent, item, name, error);
                    }
                }
                _ => self.unknown_property(referent, item, name),
            }
        }

        for (form, value) in aliases {
            if !form.can_load {
                self.unknown_property(referent, item, &form.name);
                continue;
            }
            let Some(converted) = self.convert_for_import(referent, form, value) else {
                continue;
            };
            let value = resolve_import_value(&converted, referents);
            let value = match database.property(&item.class, &form.target) {
                Some(descriptor) => normalize_property_value(descriptor, value),
                None => value,
            };
            if let Err(error) = instance.load_property(&form.target, value) {
                self.reject(referent, item, &form.target, error);
            }
        }
    }

    /// Converts one stored value to the canonical property's type.
    fn convert_for_import(
        &mut self,
        referent: Ref,
        form: &SerializedForm,
        value: &Variant,
    ) -> Option<Variant> {
        match form.conversion {
            SerializedConversion::Identity => Some(value.clone()),
            SerializedConversion::Color3uint8ToColor3 => match value {
                Variant::Color3uint8(color) => Some(Variant::Color3(color3_from_packed(*color))),
                _ => {
                    self.report.notes.push(ImportNote::ConversionFailed {
                        referent,
                        property: form.name.clone(),
                    });
                    None
                }
            },
        }
    }

    /// Turns the `Tags` blob into live tags, or preserves it verbatim.
    fn apply_tags(&mut self, referent: Ref, item: &Item, instance: &Instance) {
        let Some(value) = item.properties.get("Tags") else {
            return;
        };
        let decoded = match value {
            Variant::Tags(tags) => Ok(tags.0.clone()),
            Variant::SharedString(bytes) => attributes::decode_tags(bytes.as_bytes()),
            Variant::BinaryString(bytes) => attributes::decode_tags(bytes),
            Variant::String(text) => attributes::decode_tags(text.as_bytes()),
            _ => Err(attributes::AttributeError::UnsupportedValue),
        };
        let Ok(tags) = decoded else {
            self.preserve_blob(referent, item, "Tags", value, instance);
            return;
        };

        let before = instance.tags();
        if tags.iter().any(|tag| instance.add_tag(tag).is_err()) {
            for tag in instance.tags() {
                if !before.contains(&tag) {
                    let _ = instance.remove_tag(&tag);
                }
            }
            self.preserve_blob(referent, item, "Tags", value, instance);
            return;
        }
        for tag in &before {
            if !tags.contains(tag) {
                let _ = instance.remove_tag(tag);
            }
        }
        // A successful load makes the live set authoritative; discard any
        // previously restored raw blob so it cannot shadow the set on export.
        let _ = instance.clear_property_for_load("Tags");
    }

    /// Turns the `AttributesSerialize` blob into live attributes, or preserves
    /// it verbatim when any record cannot be stored.
    fn apply_attributes(&mut self, referent: Ref, item: &Item, instance: &Instance) {
        let Some(blob) = item.properties.get("AttributesSerialize") else {
            return;
        };
        let decoded = match blob {
            Variant::Attributes(attributes) => Ok(attributes.clone()),
            Variant::BinaryString(bytes) => attributes::decode_attributes(bytes),
            Variant::String(text) => attributes::decode_attributes(text.as_bytes()),
            _ => Err(attributes::AttributeError::UnsupportedValue),
        };
        let Ok(decoded) = decoded else {
            self.preserve_blob(referent, item, "AttributesSerialize", blob, instance);
            return;
        };

        let before = instance.attributes();
        for (name, value) in &decoded {
            if instance.set_attribute(name, value.clone()).is_err() {
                restore_attributes(instance, &before);
                self.preserve_blob(referent, item, "AttributesSerialize", blob, instance);
                return;
            }
        }
        for name in before.keys() {
            if !decoded.contains_key(name) {
                let _ = instance.remove_attribute(name);
            }
        }
        // See `apply_tags`: the live map now owns the serialized value.
        let _ = instance.clear_property_for_load("AttributesSerialize");
    }

    /// Keeps a malformed blob as an ordinary stored property.
    fn preserve_blob(
        &mut self,
        referent: Ref,
        item: &Item,
        property: &str,
        value: &Variant,
        instance: &Instance,
    ) {
        self.report.notes.push(ImportNote::MalformedBlob {
            referent,
            property: property.to_owned(),
        });
        if let Err(error) = instance.load_property(property, value.clone()) {
            if let Some(normalized) = normalized_blob(property, value)
                && instance.load_property(property, normalized).is_ok()
            {
                return;
            }
            self.reject(referent, item, property, error);
        }
    }

    fn unknown_property(&mut self, referent: Ref, item: &Item, property: &str) {
        self.report.notes.push(ImportNote::UnknownProperty {
            referent,
            class: item.class.clone(),
            property: property.to_owned(),
        });
    }

    fn reject(&mut self, referent: Ref, item: &Item, property: &str, error: DomError) {
        self.report.notes.push(ImportNote::PropertyRejected {
            referent,
            class: item.class.clone(),
            property: property.to_owned(),
            error,
        });
    }

    /// Attaches created instances in creation order.
    ///
    /// A parent is always attached before its children, so a failure discards
    /// a still-detached subtree without touching the rest of the tree.
    fn attach(&mut self) {
        let mut live: HashSet<Ref> = self.created.keys().copied().collect();
        for (referent, parent_referent) in &self.order {
            if !live.contains(referent) {
                continue;
            }
            let Some(instance) = self.created.get(referent) else {
                continue;
            };
            let target = match parent_referent {
                Some(parent_referent) => match self.created.get(parent_referent) {
                    Some(parent) if live.contains(parent_referent) => parent,
                    _ => {
                        let _ = instance.destroy();
                        live.remove(referent);
                        continue;
                    }
                },
                None => match self.parent {
                    Some(parent) => parent,
                    None => continue,
                },
            };
            if instance.parent().as_ref() == Some(target) {
                continue;
            }
            if let Err(error) = instance.set_parent(Some(target)) {
                self.report.skipped.push(ImportSkip::Parent {
                    referent: *referent,
                    class: instance.class_name().to_owned(),
                    error,
                });
                let _ = instance.destroy();
                live.remove(referent);
            }
        }

        for (referent, parent_referent) in &self.order {
            if !live.contains(referent) {
                continue;
            }
            let Some(instance) = self.created.get(referent) else {
                continue;
            };
            self.report.imported.push(instance.clone());
            if parent_referent.is_none() {
                self.report.roots.push(instance.clone());
            }
        }
    }
}

/// Names handled outside ordinary reflection lookup.
fn is_structural_or_blob(name: &str) -> bool {
    matches!(
        name,
        "Name" | "Archivable" | "Tags" | "AttributesSerialize" | "Parent" | "ClassName"
    )
}

/// Rewraps a string-family value in the property's declared carrier.
///
/// The binary container gives `String`, `ProtectedString`, `ContentId` and
/// `BinaryString` one wire encoding and the reader picks `String` for valid
/// UTF-8, so the declared property type decides which carrier the live tree
/// must receive. A carrier that cannot represent the bytes is left unchanged
/// and is rejected by the instance tree's own type check.
fn normalize_property_value(descriptor: &PropertyDescriptor, value: Variant) -> Variant {
    let expected = match &descriptor.value_type {
        PropertyValueType::Variant(ty) => *ty,
        PropertyValueType::Unsupported(_) => return value,
    };
    match (expected, value) {
        (VariantType::ProtectedString, Variant::String(text)) => {
            Variant::ProtectedString(ProtectedString(text))
        }
        (VariantType::ContentId, Variant::String(text)) => Variant::ContentId(ContentId(text)),
        (VariantType::BinaryString, Variant::String(text)) => {
            Variant::BinaryString(text.into_bytes())
        }
        (VariantType::String, Variant::ProtectedString(text)) => Variant::String(text.0),
        (VariantType::String, Variant::ContentId(text)) => Variant::String(text.0),
        (VariantType::BinaryString, Variant::ProtectedString(text)) => {
            Variant::BinaryString(text.0.into_bytes())
        }
        (VariantType::BinaryString, Variant::ContentId(text)) => {
            Variant::BinaryString(text.0.into_bytes())
        }
        (VariantType::ProtectedString, Variant::BinaryString(bytes)) => {
            match String::from_utf8(bytes) {
                Ok(text) => Variant::ProtectedString(ProtectedString(text)),
                Err(error) => Variant::BinaryString(error.into_bytes()),
            }
        }
        (VariantType::ContentId, Variant::BinaryString(bytes)) => match String::from_utf8(bytes) {
            Ok(text) => Variant::ContentId(ContentId(text)),
            Err(error) => Variant::BinaryString(error.into_bytes()),
        },
        (VariantType::String, Variant::BinaryString(bytes)) => match String::from_utf8(bytes) {
            Ok(text) => Variant::String(text),
            Err(error) => Variant::BinaryString(error.into_bytes()),
        },
        (_, other) => other,
    }
}

/// Rewrites a raw blob into the reflection-declared stored type.
///
/// A malformed `Tags` blob read from XML is a `BinaryString`, but reflection
/// declares the property as `SharedString`; a reflection-backed loader write
/// accepts only the declared type. The bytes are unchanged, only their carrier
/// variant is normalised.
fn normalized_blob(property: &str, value: &Variant) -> Option<Variant> {
    match (property, value) {
        ("Tags", Variant::Tags(tags)) => Some(Variant::SharedString(SharedString::new(
            attributes::encode_tags(&tags.0),
        ))),
        ("Tags", Variant::BinaryString(bytes)) => {
            Some(Variant::SharedString(SharedString::new(bytes.clone())))
        }
        ("Tags", Variant::String(text)) => Some(Variant::SharedString(SharedString::new(
            text.as_bytes().to_vec(),
        ))),
        ("AttributesSerialize", Variant::Attributes(attributes)) => {
            attributes::encode_attributes(attributes)
                .ok()
                .map(Variant::BinaryString)
        }
        ("AttributesSerialize", Variant::String(text)) => {
            Some(Variant::BinaryString(text.as_bytes().to_vec()))
        }
        ("AttributesSerialize", Variant::SharedString(bytes)) => {
            Some(Variant::BinaryString(bytes.as_bytes().to_vec()))
        }
        _ => None,
    }
}

/// Whether a stored blob carries no entries.
///
/// A reflection-backed tree stores an empty `SharedString` or `BinaryString`
/// for both properties at creation. Any empty carrier (including a decoded
/// semantic map or list) is treated as absent and must not shadow the live
/// set.
fn is_empty_blob(property: &str, value: &Variant) -> bool {
    match (property, value) {
        ("Tags", Variant::SharedString(bytes)) => bytes.as_bytes().is_empty(),
        ("Tags", Variant::BinaryString(bytes)) => bytes.is_empty(),
        ("Tags", Variant::String(text)) => text.is_empty(),
        ("Tags", Variant::Tags(tags)) => tags.0.is_empty(),
        ("AttributesSerialize", Variant::BinaryString(bytes)) => bytes.is_empty(),
        ("AttributesSerialize", Variant::SharedString(bytes)) => bytes.as_bytes().is_empty(),
        ("AttributesSerialize", Variant::String(text)) => text.is_empty(),
        ("AttributesSerialize", Variant::Attributes(attributes)) => attributes.is_empty(),
        _ => false,
    }
}

/// Rewrites references in a value about to be written, if it has any.
fn resolve_import_value(value: &Variant, referents: &HashMap<Ref, Ref>) -> Variant {
    remap_imported_value(value, referents).unwrap_or_else(|| value.clone())
}

/// Restores the attribute map that existed before a failed blob application.
fn restore_attributes(instance: &Instance, before: &Attributes) {
    let now = instance.attributes();
    for name in now.keys() {
        if !before.contains_key(name) {
            let _ = instance.remove_attribute(name);
        }
    }
    for (name, value) in before {
        let _ = instance.set_attribute(name, value.clone());
    }
}

/// Converts packed colour bytes to a floating-point colour.
fn color3_from_packed(color: rbx_variant::Color3uint8) -> rbx_variant::Color3 {
    rbx_variant::Color3::from_rgb(f32::from(color.r), f32::from(color.g), f32::from(color.b))
}

/// Converts a floating-point colour to packed bytes.
fn packed_from_color3(color: rbx_variant::Color3) -> rbx_variant::Color3uint8 {
    fn channel(value: f32) -> u8 {
        if value.is_nan() {
            0
        } else {
            (value * 255.0).round().clamp(0.0, 255.0) as u8
        }
    }
    rbx_variant::Color3uint8 {
        r: channel(color.r),
        g: channel(color.g),
        b: channel(color.b),
    }
}

/// The save form for a canonical property, nearest class first.
fn save_form<'a>(
    database: &'a ReflectionDatabase,
    class: &str,
    canonical: &str,
) -> Option<&'a SerializedForm> {
    database.inheritance_chain(class).find_map(|descriptor| {
        descriptor
            .serialized_forms
            .iter()
            .find(|form| form.target == canonical && form.can_save)
    })
}

/// Converts a canonical value to its save form's stored representation.
fn convert_for_export(form: &SerializedForm, value: &Variant) -> Option<Variant> {
    match form.conversion {
        SerializedConversion::Identity => Some(value.clone()),
        SerializedConversion::Color3uint8ToColor3 => match value {
            Variant::Color3(color) => Some(Variant::Color3uint8(packed_from_color3(*color))),
            _ => None,
        },
    }
}

/// Builds the serialized property map for one exported instance.
fn export_properties(
    instance: &Instance,
    referents: &HashMap<Ref, Ref>,
) -> BTreeMap<String, Variant> {
    let class = instance.class_name();
    let database = rbx_reflection::database();
    let known_class = database.class(class).is_some();
    let stored = instance.properties();
    let mut properties = BTreeMap::new();
    properties.insert("Name".to_owned(), Variant::String(instance.name()));

    match stored.get("Tags") {
        Some(raw) if !is_empty_blob("Tags", raw) => {
            properties.insert("Tags".to_owned(), raw.clone());
        }
        _ => {
            let tags = instance.tags();
            if !tags.is_empty() {
                let bytes = attributes::encode_tags(&tags);
                properties.insert(
                    "Tags".to_owned(),
                    Variant::SharedString(SharedString::new(bytes)),
                );
            }
        }
    }
    match stored.get("AttributesSerialize") {
        Some(raw) if !is_empty_blob("AttributesSerialize", raw) => {
            properties.insert("AttributesSerialize".to_owned(), raw.clone());
        }
        _ => {
            let attributes = instance.attributes();
            if !attributes.is_empty() {
                let value = match attributes::encode_attributes(&attributes) {
                    Ok(bytes) => Variant::BinaryString(bytes),
                    Err(_) => Variant::Attributes(attributes),
                };
                properties.insert("AttributesSerialize".to_owned(), value);
            }
        }
    }

    for (name, value) in &stored {
        if is_structural_or_blob(name) {
            continue;
        }
        let (serialized_name, converted) = if known_class {
            if let Some(form) = save_form(database, class, name) {
                let Some(converted) = convert_for_export(form, value) else {
                    continue;
                };
                (form.name.clone(), converted)
            } else {
                match database.property(class, name) {
                    Some(descriptor) if descriptor.can_save => (name.clone(), value.clone()),
                    _ => continue,
                }
            }
        } else {
            (name.clone(), value.clone())
        };
        properties.insert(serialized_name, remap_exported_value(&converted, referents));
    }
    properties
}

/// Rewrites references so they name the exported tree's referents.
fn remap_exported_value(value: &Variant, referents: &HashMap<Ref, Ref>) -> Variant {
    match value {
        Variant::Ref(referent) => {
            Variant::Ref(referent.and_then(|referent| referents.get(&referent).copied()))
        }
        Variant::Content(Content::Object(referent)) => {
            Variant::Content(match referents.get(referent) {
                Some(referent) => Content::Object(*referent),
                None => Content::None,
            })
        }
        other => other.clone(),
    }
}

/// Rewrites references in one imported property, when the value is a
/// reference at all.
fn remap_imported_value(value: &Variant, referents: &HashMap<Ref, Ref>) -> Option<Variant> {
    match value {
        Variant::Ref(Some(referent)) => {
            let mapped = referents.get(referent).copied();
            (mapped != Some(*referent)).then_some(Variant::Ref(mapped))
        }
        Variant::Ref(None) => None,
        Variant::Content(Content::Object(referent)) => {
            let mapped = referents.get(referent).copied();
            if mapped == Some(*referent) {
                None
            } else {
                Some(Variant::Content(match mapped {
                    Some(referent) => Content::Object(referent),
                    None => Content::None,
                }))
            }
        }
        _ => None,
    }
}
