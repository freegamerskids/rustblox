//! The network schema that gives class ids, local property indices and enum
//! ids their meaning.
//!
//! The layout is the Profile B schema body of
//! `docs/spec/net-application-roblox.md` section 5.4: the decompressed payload
//! of `0x97` (or another ordered schema carrier) begins with a format version,
//! two reserved little-endian words, the enum table, the class table with
//! local property and event lists, and the content-prefix and optimised-string
//! tables.
//!
//! A class's position in the class table is its wire class id. A property's
//! position in its class list is its local property index (one byte in a
//! creation record). The global property table is the concatenation of those
//! class-local lists in class order: every declaration gets its own
//! [`GlobalProperty`] entry with the declaring class's wire id and that
//! class's wire type. A class's local property `i` therefore has global index
//! `class_offset + i`; the parent sentinel of section 7.3 is one past the
//! last entry. Keying the table by declaration rather than by name keeps two
//! classes free to declare the same name with different types (`Color` as
//! `Color3` versus `Color3uint8`, `Shape` as different enums).
//!
//! The name table ([`JoinSchema::global_property_index`]) is kept as a
//! compatibility lookup: it returns the first entry for a name in flattened
//! class order. A schema decoded from a peer that used the older
//! first-name-occurrence flattening is accepted, and re-encoding it keeps
//! that layout, because the declared global count selects the layout.
//!
//! [`JoinSchema::from_reflection`] builds a deterministic schema for a set of
//! classes. It includes superclasses, skips `NotReplicated` properties and
//! skips value types that have no wire encoding in this crate. The choice is
//! local policy; a peer that has its own schema should build the same class
//! and property lists and send them.
//!
//! [`JoinSchema::from_reflection_with_specialized`] is the additive variant
//! for the specialised property channels of `net-replication.md` section
//! 3.6.1. It keeps the named properties in the class and global tables even
//! when they are `NotReplicated`, so a `0x03` property update can address them
//! by global index. Creation records still omit them: section 7.2 forbids a
//! `NotReplicated` property in a creation set and [`JoinData::from_tree`]
//! enforces that. Use it when the peer implements the visual, physics-owner or
//! sleeping channels that the application spec describes.
//!
//! [`JoinData::from_tree`]: super::JoinData::from_tree

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use rbx_raknet::wire::{Reader, Writer};
use rbx_reflection::{PropertyValueType, ReflectionDatabase};
use rbx_variant::VariantType;

use super::value::{WireType, wire_type_for_variant};
use super::{JoinError, NetValueLimits};

/// The Profile B schema format version this crate writes.
pub const SCHEMA_VERSION: u8 = 3;

/// One enum-table entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaEnum {
    name: String,
    bit_size: u8,
}

impl SchemaEnum {
    /// Builds an enum entry.
    pub fn new(name: impl Into<String>, bit_size: u8) -> Self {
        Self {
            name: name.into(),
            bit_size,
        }
    }

    /// The enum's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The declared bit size.
    pub fn bit_size(&self) -> u8 {
        self.bit_size
    }
}

/// One property declaration in a class's local list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaProperty {
    name: String,
    wire_type: WireType,
    enum_id: Option<u16>,
    subtype: Option<u8>,
}

impl SchemaProperty {
    /// Builds a declaration for `name` with wire type `wire_type`.
    pub fn new(name: impl Into<String>, wire_type: WireType) -> Self {
        Self {
            name: name.into(),
            wire_type,
            enum_id: None,
            subtype: None,
        }
    }

    /// Attaches the schema enum id that an `Enum` declaration uses.
    pub fn with_enum_id(mut self, enum_id: u16) -> Self {
        self.enum_id = Some(enum_id);
        self
    }

    /// Attaches the schema-only subtype byte of tag `0x3C`.
    pub fn with_subtype(mut self, subtype: u8) -> Self {
        self.subtype = Some(subtype);
        self
    }

    /// The property name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The declared wire type.
    pub fn wire_type(&self) -> WireType {
        self.wire_type
    }

    /// The schema enum id, for `Enum` declarations.
    pub fn enum_id(&self) -> Option<u16> {
        self.enum_id
    }

    /// The schema-only subtype, for tag `0x3C`.
    pub fn subtype(&self) -> Option<u8> {
        self.subtype
    }
}

/// One entry of the flattened global property table.
///
/// The entry pairs a wire class id with the declaration that class makes. It
/// is the class-relative identity of a property: two classes may declare the
/// same name with different wire types, and each declaration has its own
/// entry (and therefore its own `0x03` global index).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalProperty {
    class: u16,
    property: SchemaProperty,
}

impl GlobalProperty {
    fn new(class: u16, property: SchemaProperty) -> Self {
        Self { class, property }
    }

    /// The wire id of the class that declares this property.
    pub fn class_id(&self) -> u16 {
        self.class
    }

    /// The property name.
    pub fn name(&self) -> &str {
        &self.property.name
    }

    /// The declared wire type of this class's declaration.
    pub fn wire_type(&self) -> WireType {
        self.property.wire_type
    }

    /// The schema enum id, for `Enum` declarations.
    pub fn enum_id(&self) -> Option<u16> {
        self.property.enum_id
    }

    /// The schema-only subtype, for tag `0x3C`.
    pub fn subtype(&self) -> Option<u8> {
        self.property.subtype
    }

    /// The class's declaration.
    pub fn property(&self) -> &SchemaProperty {
        &self.property
    }
}

impl fmt::Display for GlobalProperty {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "class {}: {}:{}",
            self.class, self.property.name, self.property.wire_type
        )
    }
}

/// One event argument declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaEventArg {
    /// The argument's wire type.
    pub wire_type: WireType,
    /// The schema enum id, meaningful when the type is `Enum`.
    pub enum_id: u16,
}

impl SchemaEventArg {
    /// Builds an argument declaration.
    pub fn new(wire_type: WireType, enum_id: u16) -> Self {
        Self { wire_type, enum_id }
    }
}

/// One event declaration in a class's local list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaEvent {
    name: String,
    arguments: Vec<SchemaEventArg>,
}

impl SchemaEvent {
    /// Builds an event declaration.
    pub fn new(name: impl Into<String>, arguments: Vec<SchemaEventArg>) -> Self {
        Self {
            name: name.into(),
            arguments,
        }
    }

    /// The event name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The argument declarations.
    pub fn arguments(&self) -> &[SchemaEventArg] {
        &self.arguments
    }
}

/// One class declaration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SchemaClass {
    name: String,
    properties: Vec<SchemaProperty>,
    events: Vec<SchemaEvent>,
    unknown: u16,
}

impl SchemaClass {
    /// Builds an empty class declaration.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            properties: Vec::new(),
            events: Vec::new(),
            unknown: 0,
        }
    }

    /// Appends one property declaration.
    pub fn with_property(mut self, property: SchemaProperty) -> Self {
        self.properties.push(property);
        self
    }

    /// Replaces the property list.
    pub fn with_properties(mut self, properties: Vec<SchemaProperty>) -> Self {
        self.properties = properties;
        self
    }

    /// Appends one event declaration.
    pub fn with_event(mut self, event: SchemaEvent) -> Self {
        self.events.push(event);
        self
    }

    /// Replaces the event list.
    pub fn with_events(mut self, events: Vec<SchemaEvent>) -> Self {
        self.events = events;
        self
    }

    /// Sets the uninterpreted `u16` that follows the property list.
    pub fn with_unknown(mut self, unknown: u16) -> Self {
        self.unknown = unknown;
        self
    }

    /// The class name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The local property list, in local-index order.
    pub fn properties(&self) -> &[SchemaProperty] {
        &self.properties
    }

    /// The local event list.
    pub fn events(&self) -> &[SchemaEvent] {
        &self.events
    }

    /// The uninterpreted trailing `u16`.
    pub fn unknown(&self) -> u16 {
        self.unknown
    }

    /// The local index of `name`.
    pub fn local_property_index(&self, name: &str) -> Option<u8> {
        self.properties
            .iter()
            .position(|property| property.name == name)
            .map(|index| index as u8)
    }

    /// The property at a local index.
    pub fn property_by_local_index(&self, index: u8) -> Option<&SchemaProperty> {
        self.properties.get(usize::from(index))
    }

    /// The property declaration called `name`.
    pub fn property(&self, name: &str) -> Option<&SchemaProperty> {
        self.properties
            .iter()
            .find(|property| property.name == name)
    }
}

/// How the global property table is flattened.
///
/// The current writer uses [`GlobalPropertyLayout::PerClass`]. A schema
/// decoded from a peer that flattened by first property name is kept in
/// [`GlobalPropertyLayout::ByName`] so that re-encoding it produces the same
/// wire form and `0x03` indices keep the meaning that peer used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum GlobalPropertyLayout {
    /// Concatenate every class property list in class order (one entry per
    /// declaration).
    #[default]
    PerClass,
    /// Keep the first declaration of each property name, in class order.
    ByName,
}

/// A complete network schema.
///
/// Construct one with [`JoinSchema::new`] and the `with_*` builders, with
/// [`JoinSchema::from_reflection`], or by decoding the bytes a peer sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinSchema {
    version: u8,
    reserved: [u32; 2],
    enums: Vec<SchemaEnum>,
    classes: Vec<SchemaClass>,
    global_properties: Vec<GlobalProperty>,
    global_events: Vec<SchemaEvent>,
    content_prefixes: Vec<String>,
    optimized_strings: Vec<String>,
    class_index: HashMap<String, u16>,
    global_property_index: HashMap<String, u16>,
    global_event_index: HashMap<String, u16>,
    class_global_offsets: Vec<u16>,
    global_layout: GlobalPropertyLayout,
}

impl Default for JoinSchema {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            reserved: [0, 0],
            enums: Vec::new(),
            classes: Vec::new(),
            global_properties: Vec::new(),
            global_events: Vec::new(),
            content_prefixes: Vec::new(),
            optimized_strings: Vec::new(),
            class_index: HashMap::new(),
            global_property_index: HashMap::new(),
            global_event_index: HashMap::new(),
            class_global_offsets: Vec::new(),
            global_layout: GlobalPropertyLayout::PerClass,
        }
    }
}

impl JoinSchema {
    /// Builds and validates a schema from class declarations.
    ///
    /// # Errors
    ///
    /// Returns a [`JoinError::Schema`] error for duplicate names, too many
    /// classes or local properties, an enum id out of range, or a declaration
    /// that contradicts its wire type.
    pub fn new(classes: Vec<SchemaClass>) -> Result<Self, JoinError> {
        Self::build(
            SCHEMA_VERSION,
            [0, 0],
            Vec::new(),
            classes,
            Vec::new(),
            Vec::new(),
        )
    }

    /// Replaces the enum table.
    pub fn with_enums(mut self, enums: Vec<SchemaEnum>) -> Result<Self, JoinError> {
        self.enums = enums;
        self.rebuild()
    }

    /// Replaces the class table.
    pub fn with_classes(mut self, classes: Vec<SchemaClass>) -> Result<Self, JoinError> {
        self.classes = classes;
        self.rebuild()
    }

    /// Replaces the content-prefix table.
    pub fn with_content_prefixes(mut self, prefixes: Vec<String>) -> Result<Self, JoinError> {
        self.content_prefixes = prefixes;
        self.rebuild()
    }

    /// Replaces the optimised-string table.
    pub fn with_optimized_strings(mut self, strings: Vec<String>) -> Result<Self, JoinError> {
        self.optimized_strings = strings;
        self.rebuild()
    }

    /// Builds a deterministic schema from the compiled-in reflection database.
    ///
    /// Every requested class and all of its superclasses are included, sorted
    /// by name. A class's local property list runs from the root of its
    /// inheritance chain to the class itself; within one class the database's
    /// name order is kept. `NotReplicated` properties and value types without
    /// a wire encoding are omitted. Enum ids follow the sorted names of the
    /// enums the included properties reference. Event lists are empty.
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::UnknownClass`] for a requested name the database
    /// does not know, and the same structural errors as [`JoinSchema::new`].
    pub fn from_reflection(
        database: &ReflectionDatabase,
        classes: &[&str],
    ) -> Result<Self, JoinError> {
        Self::from_reflection_filtered(database, classes, &[])
    }

    /// Builds a schema that also carries named specialised properties.
    ///
    /// This is [`JoinSchema::from_reflection`] plus the property names in
    /// `specialized`. A named property is kept in its class's local list and
    /// in the global property list even when it is tagged `NotReplicated`,
    /// so a `0x03` property update can address it by global index. A named
    /// property whose declared type has no `rbx_variant` representation but
    /// has a documented wire body (currently only `SystemAddress`) is kept
    /// too. Creation records never include these properties; section 7.2
    /// forbids that and [`JoinData::from_tree`] keeps them out.
    ///
    /// Use this for the visual (`BasePart.Size`, `BasePart.Color`,
    /// `Part.Shape`) and network-state (`BasePart.NetworkIsSleeping`,
    /// `BasePart.NetworkOwnerV3`) channels. A peer that does not enable those
    /// channels must build the plain [`JoinSchema::from_reflection`] schema.
    ///
    /// [`JoinData::from_tree`]: super::JoinData::from_tree
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::UnknownClass`] for a requested name the database
    /// does not know, and the same structural errors as [`JoinSchema::new`].
    pub fn from_reflection_with_specialized(
        database: &ReflectionDatabase,
        classes: &[&str],
        specialized: &[&str],
    ) -> Result<Self, JoinError> {
        Self::from_reflection_filtered(database, classes, specialized)
    }

    fn from_reflection_filtered(
        database: &ReflectionDatabase,
        classes: &[&str],
        specialized: &[&str],
    ) -> Result<Self, JoinError> {
        let is_specialized = |property: &rbx_reflection::PropertyDescriptor| {
            specialized.contains(&property.name.as_str())
        };
        let mut names = BTreeSet::new();
        for class in classes {
            if database.class(class).is_none() {
                return Err(JoinError::UnknownClass((*class).to_owned()));
            }
            for descriptor in database.inheritance_chain(class) {
                names.insert(descriptor.name.clone());
            }
        }
        let names: Vec<String> = names.into_iter().collect();

        let mut enum_names = BTreeSet::new();
        for name in &names {
            for descriptor in database.inheritance_chain(name) {
                for property in &descriptor.properties {
                    if property.has_tag(rbx_reflection::PropertyTag::NotReplicated)
                        && !is_specialized(property)
                    {
                        continue;
                    }
                    if let PropertyValueType::Variant(VariantType::Enum) = property.value_type
                        && let Some(enum_name) = &property.enum_name
                    {
                        enum_names.insert(enum_name.clone());
                    }
                }
            }
        }
        let enums: Vec<SchemaEnum> = enum_names
            .into_iter()
            .map(|name| {
                let bit_size = database
                    .enum_by_name(&name)
                    .and_then(|enumeration| enumeration.items.iter().map(|item| item.value).max())
                    .map(|max| (32 - max.leading_zeros()).clamp(1, 32) as u8)
                    .unwrap_or(1);
                SchemaEnum::new(name, bit_size)
            })
            .collect();
        let enum_ids: HashMap<&str, u16> = enums
            .iter()
            .enumerate()
            .map(|(index, enumeration)| (enumeration.name.as_str(), index as u16))
            .collect();

        let mut class_declarations = Vec::with_capacity(names.len());
        for name in &names {
            let mut levels = Vec::new();
            let mut seen = HashSet::new();
            for descriptor in database.inheritance_chain(name) {
                let mut level = Vec::new();
                for property in &descriptor.properties {
                    let specialized_property = is_specialized(property);
                    if property.has_tag(rbx_reflection::PropertyTag::NotReplicated)
                        && !specialized_property
                    {
                        continue;
                    }
                    if !seen.insert(property.name.clone()) {
                        continue;
                    }
                    let wire_type = match &property.value_type {
                        PropertyValueType::Variant(ty) => {
                            let Some(wire_type) = wire_type_for_variant(*ty) else {
                                continue;
                            };
                            wire_type
                        }
                        // `NetworkOwnerV3` is declared as `SystemAddress`,
                        // which has a wire tag (34) but no `Variant`. The
                        // specialised channel carries the peer id directly.
                        PropertyValueType::Unsupported(unsupported)
                            if specialized_property
                                && unsupported.category == "DataType"
                                && unsupported.name == "SystemAddress" =>
                        {
                            WireType::SYSTEM_ADDRESS
                        }
                        PropertyValueType::Unsupported(_) => continue,
                    };
                    let mut declaration = SchemaProperty::new(property.name.clone(), wire_type);
                    if wire_type == WireType::ENUM {
                        let Some(enum_name) = &property.enum_name else {
                            continue;
                        };
                        let Some(&enum_id) = enum_ids.get(enum_name.as_str()) else {
                            return Err(JoinError::Schema("enum property has no table entry"));
                        };
                        declaration = declaration.with_enum_id(enum_id);
                    }
                    level.push(declaration);
                }
                levels.push(level);
            }
            // Local property indices run from the root of the inheritance
            // chain to the class itself, keeping the database's name order
            // within one declaration level.
            let mut properties = Vec::new();
            for level in levels.into_iter().rev() {
                properties.extend(level);
            }
            class_declarations.push(
                SchemaClass::new(name.clone())
                    .with_properties(properties)
                    .with_events(Vec::new()),
            );
        }

        Self::build(
            SCHEMA_VERSION,
            [0, 0],
            enums,
            class_declarations,
            Vec::new(),
            Vec::new(),
        )
    }

    fn build(
        version: u8,
        reserved: [u32; 2],
        enums: Vec<SchemaEnum>,
        classes: Vec<SchemaClass>,
        content_prefixes: Vec<String>,
        optimized_strings: Vec<String>,
    ) -> Result<Self, JoinError> {
        Self::build_with_layout(
            version,
            reserved,
            enums,
            classes,
            content_prefixes,
            optimized_strings,
            GlobalPropertyLayout::PerClass,
        )
    }

    fn build_with_layout(
        version: u8,
        reserved: [u32; 2],
        enums: Vec<SchemaEnum>,
        classes: Vec<SchemaClass>,
        content_prefixes: Vec<String>,
        optimized_strings: Vec<String>,
        global_layout: GlobalPropertyLayout,
    ) -> Result<Self, JoinError> {
        let schema = Self {
            version,
            reserved,
            enums,
            classes,
            global_properties: Vec::new(),
            global_events: Vec::new(),
            content_prefixes,
            optimized_strings,
            class_index: HashMap::new(),
            global_property_index: HashMap::new(),
            global_event_index: HashMap::new(),
            class_global_offsets: Vec::new(),
            global_layout,
        };
        schema.rebuild()
    }

    fn rebuild(mut self) -> Result<Self, JoinError> {
        if self.classes.len() > usize::from(u16::MAX) + 1 {
            return Err(JoinError::limit(
                "schema classes",
                usize::from(u16::MAX) + 1,
            ));
        }
        if self.enums.len() > usize::from(u16::MAX) + 1 {
            return Err(JoinError::limit("schema enums", usize::from(u16::MAX) + 1));
        }
        let mut enum_names = HashSet::with_capacity(self.enums.len());
        for enumeration in &self.enums {
            if enumeration.name.is_empty() {
                return Err(JoinError::Schema("empty enum name"));
            }
            if !enum_names.insert(enumeration.name.clone()) {
                return Err(JoinError::Schema("duplicate enum name"));
            }
        }

        let mut class_names = HashSet::with_capacity(self.classes.len());
        let mut class_index = HashMap::with_capacity(self.classes.len());
        for (index, class) in self.classes.iter().enumerate() {
            if class.name.is_empty() {
                return Err(JoinError::Schema("empty class name"));
            }
            if !class_names.insert(class.name.clone()) {
                return Err(JoinError::Schema("duplicate class name"));
            }
            class_index.insert(class.name.clone(), index as u16);
            if class.properties.len() > 255 {
                return Err(JoinError::limit("class local properties", 255));
            }
            let mut property_names = HashSet::with_capacity(class.properties.len());
            for property in &class.properties {
                if property.name.is_empty() {
                    return Err(JoinError::Schema("empty property name"));
                }
                if !property_names.insert(property.name.clone()) {
                    return Err(JoinError::Schema("duplicate property name in class"));
                }
                match property.wire_type {
                    WireType::ENUM => {
                        let Some(enum_id) = property.enum_id else {
                            return Err(JoinError::Schema("enum property has no enum id"));
                        };
                        if usize::from(enum_id) >= self.enums.len() {
                            return Err(JoinError::UnknownEnumId(enum_id));
                        }
                    }
                    WireType::SCHEMA_SUBTYPE => {
                        if property.subtype.is_none() {
                            return Err(JoinError::Schema("subtype property has no subtype"));
                        }
                    }
                    _ => {
                        if property.enum_id.is_some() {
                            return Err(JoinError::Schema("non-enum property has an enum id"));
                        }
                        if property.subtype.is_some() {
                            return Err(JoinError::Schema("non-subtype property has a subtype"));
                        }
                    }
                }
            }
            let mut event_names = HashSet::with_capacity(class.events.len());
            for event in &class.events {
                if event.name.is_empty() {
                    return Err(JoinError::Schema("empty event name"));
                }
                if !event_names.insert(event.name.clone()) {
                    return Err(JoinError::Schema("duplicate event name in class"));
                }
                for argument in &event.arguments {
                    if argument.wire_type == WireType::ENUM
                        && usize::from(argument.enum_id) >= self.enums.len()
                    {
                        return Err(JoinError::UnknownEnumId(argument.enum_id));
                    }
                }
            }
        }

        let mut global_properties: Vec<GlobalProperty> = Vec::new();
        let mut global_property_index = HashMap::new();
        let mut class_global_offsets = Vec::with_capacity(self.classes.len());
        for (class_id, class) in self.classes.iter().enumerate() {
            let offset = u16::try_from(global_properties.len())
                .map_err(|_| JoinError::limit("global properties", usize::from(u16::MAX)))?;
            class_global_offsets.push(offset);
            for property in &class.properties {
                let first_of_name = !global_property_index.contains_key(&property.name);
                if self.global_layout == GlobalPropertyLayout::ByName && !first_of_name {
                    continue;
                }
                // The parent sentinel is the total, so the total itself must
                // fit in the `u16` global index space.
                if global_properties.len() >= usize::from(u16::MAX) {
                    return Err(JoinError::limit("global properties", usize::from(u16::MAX)));
                }
                if first_of_name {
                    global_property_index
                        .insert(property.name.clone(), global_properties.len() as u16);
                }
                global_properties.push(GlobalProperty::new(class_id as u16, property.clone()));
            }
        }

        let mut global_events: Vec<SchemaEvent> = Vec::new();
        let mut global_event_index = HashMap::new();
        for class in &self.classes {
            for event in &class.events {
                if global_event_index.contains_key(&event.name) {
                    continue;
                }
                global_event_index.insert(event.name.clone(), global_events.len() as u16);
                global_events.push(event.clone());
            }
        }

        self.global_properties = global_properties;
        self.global_events = global_events;
        self.class_index = class_index;
        self.global_property_index = global_property_index;
        self.global_event_index = global_event_index;
        self.class_global_offsets = class_global_offsets;
        Ok(self)
    }

    /// The schema format version.
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The two reserved words after the version.
    pub fn reserved(&self) -> [u32; 2] {
        self.reserved
    }

    /// The enum table.
    pub fn enums(&self) -> &[SchemaEnum] {
        &self.enums
    }

    /// The enum at `id`.
    pub fn enum_by_id(&self, id: u16) -> Option<&SchemaEnum> {
        self.enums.get(usize::from(id))
    }

    /// The id of the enum called `name`.
    pub fn enum_id(&self, name: &str) -> Option<u16> {
        self.enums
            .iter()
            .position(|enumeration| enumeration.name == name)
            .map(|index| index as u16)
    }

    /// The class table, in wire class-id order.
    pub fn classes(&self) -> &[SchemaClass] {
        &self.classes
    }

    /// The class at a wire id.
    pub fn class_by_id(&self, id: u16) -> Option<&SchemaClass> {
        self.classes.get(usize::from(id))
    }

    /// The class called `name`.
    pub fn class(&self, name: &str) -> Option<&SchemaClass> {
        self.class_index
            .get(name)
            .and_then(|index| self.classes.get(usize::from(*index)))
    }

    /// The wire id of the class called `name`.
    pub fn class_id(&self, name: &str) -> Option<u16> {
        self.class_index.get(name).copied()
    }

    /// The declaration of a property on a class.
    pub fn property(&self, class: &str, name: &str) -> Option<&SchemaProperty> {
        self.class(class)?.property(name)
    }

    /// The flattened global property table.
    ///
    /// The writer concatenates the class property lists in class order. After
    /// decoding a schema produced by the older first-name layout, this list
    /// holds one entry per distinct name instead. The layout is preserved
    /// from the decoded body, so re-encoding keeps the peer's form.
    pub fn global_properties(&self) -> &[GlobalProperty] {
        &self.global_properties
    }

    /// The global entry at `index`.
    pub fn global_property(&self, index: u16) -> Option<&GlobalProperty> {
        self.global_properties.get(usize::from(index))
    }

    /// The first global index of `name`, in flattened class order.
    ///
    /// This is the name-table lookup kept for compatibility. Use
    /// [`Self::global_property_index_for_class`] to address the declaration
    /// a particular class makes, which is the index a `0x03` update must
    /// carry.
    pub fn global_property_index(&self, name: &str) -> Option<u16> {
        self.global_property_index.get(name).copied()
    }

    /// The global index of `name` as declared by `class`.
    ///
    /// The class must declare the property. Two classes that declare the
    /// same name with different wire types get different indices (and for a
    /// schema decoded from the older name-keyed layout, both resolve through
    /// the same first entry).
    pub fn global_property_index_for_class(&self, class: &str, name: &str) -> Option<u16> {
        let class_id = self.class_id(class)?;
        let local = self.class_by_id(class_id)?.local_property_index(name)?;
        match self.global_layout {
            GlobalPropertyLayout::PerClass => self
                .class_global_offsets
                .get(usize::from(class_id))?
                .checked_add(u16::from(local)),
            GlobalPropertyLayout::ByName => self.global_property_index.get(name).copied(),
        }
    }

    /// The global entry `class`'s `name` declaration resolves to.
    ///
    /// For the per-class layout this is the class's own entry. For a schema
    /// decoded from the older name-keyed layout it is the first entry with
    /// that name, which is the entry that peer used.
    pub fn global_property_for_class(&self, class: &str, name: &str) -> Option<&GlobalProperty> {
        let index = self.global_property_index_for_class(class, name)?;
        let entry = self.global_property(index)?;
        (entry.name() == name).then_some(entry)
    }

    /// The `Parent` sentinel: one past the last global property index.
    pub fn parent_global_property_index(&self) -> u16 {
        self.global_properties.len() as u16
    }

    /// The flattened, first-occurrence global event list.
    pub fn global_events(&self) -> &[SchemaEvent] {
        &self.global_events
    }

    /// The global index of an event name.
    pub fn global_event_index(&self, name: &str) -> Option<u16> {
        self.global_event_index.get(name).copied()
    }

    /// The content-prefix table.
    pub fn content_prefixes(&self) -> &[String] {
        &self.content_prefixes
    }

    /// The optimised-string table.
    pub fn optimized_strings(&self) -> &[String] {
        &self.optimized_strings
    }

    /// Encodes the Profile B schema body.
    ///
    /// # Errors
    ///
    /// Returns a limit, string or structural schema error.
    pub fn encode(&self, limits: &NetValueLimits) -> Result<Vec<u8>, JoinError> {
        let mut writer = Writer::new();
        writer
            .u8(self.version)
            .u32_le(self.reserved[0])
            .u32_le(self.reserved[1]);
        if self.enums.len() > limits.max_container_elements {
            return Err(JoinError::limit(
                "schema enums",
                limits.max_container_elements,
            ));
        }
        writer.var_uint(self.enums.len() as u64);
        for enumeration in &self.enums {
            write_string(&mut writer, &enumeration.name, limits)?;
            writer.u8(enumeration.bit_size);
        }
        if self.classes.len() > limits.max_container_elements {
            return Err(JoinError::limit(
                "schema classes",
                limits.max_container_elements,
            ));
        }
        writer
            .var_uint(self.classes.len() as u64)
            .var_uint(self.global_properties.len() as u64)
            .var_uint(self.global_events.len() as u64);
        for class in &self.classes {
            write_string(&mut writer, &class.name, limits)?;
            writer.var_uint(class.properties.len() as u64);
            for property in &class.properties {
                write_string(&mut writer, &property.name, limits)?;
                writer.u8(property.wire_type.tag());
                if property.wire_type == WireType::ENUM {
                    writer.u16_be(property.enum_id.expect("validated enum id"));
                } else if property.wire_type == WireType::SCHEMA_SUBTYPE {
                    writer.u8(property.subtype.expect("validated subtype"));
                }
            }
            writer.u16_be(class.unknown);
            writer.var_uint(class.events.len() as u64);
            for event in &class.events {
                write_string(&mut writer, &event.name, limits)?;
                writer.var_uint(event.arguments.len() as u64);
                for argument in &event.arguments {
                    writer.u8(argument.wire_type.tag()).u16_be(argument.enum_id);
                }
            }
        }
        write_table(&mut writer, &self.content_prefixes, limits)?;
        write_table(&mut writer, &self.optimized_strings, limits)?;
        if writer.len() > limits.max_schema_bytes {
            return Err(JoinError::limit("schema body", limits.max_schema_bytes));
        }
        Ok(writer.into_inner())
    }

    /// Decodes a Profile B schema body.
    ///
    /// # Errors
    ///
    /// Returns a typed error for truncation, an unknown field, a limit breach
    /// or an internally inconsistent table. The declared global property
    /// count must equal either the per-class flattening this writer emits or
    /// the older first-name flattening, so both forms stay readable.
    pub fn decode(bytes: &[u8], limits: &NetValueLimits) -> Result<Self, JoinError> {
        if bytes.len() > limits.max_schema_bytes {
            return Err(JoinError::limit("schema body", limits.max_schema_bytes));
        }
        let mut reader = Reader::new(bytes);
        let version = reader.u8()?;
        if version < SCHEMA_VERSION {
            return Err(JoinError::Schema("schema format version is below 3"));
        }
        let reserved = [reader.u32_le()?, reader.u32_le()?];
        let enum_count = bounded_count(&mut reader, limits)?;
        let mut enums = Vec::with_capacity(enum_count.min(64));
        for _ in 0..enum_count {
            let name = read_string(&mut reader, limits)?;
            let bit_size = reader.u8()?;
            enums.push(SchemaEnum::new(name, bit_size));
        }
        let class_count = bounded_count(&mut reader, limits)?;
        let declared_global_properties = bounded_count(&mut reader, limits)?;
        let declared_global_events = bounded_count(&mut reader, limits)?;
        let mut classes = Vec::with_capacity(class_count.min(64));
        for _ in 0..class_count {
            let name = read_string(&mut reader, limits)?;
            let property_count = bounded_count(&mut reader, limits)?;
            if property_count > 255 {
                return Err(JoinError::limit("class local properties", 255));
            }
            let mut properties = Vec::with_capacity(property_count);
            for _ in 0..property_count {
                let name = read_string(&mut reader, limits)?;
                let tag = WireType::new(reader.u8()?);
                if !tag.is_known() {
                    return Err(JoinError::UnknownWireType(tag.tag()));
                }
                let mut property = SchemaProperty::new(name, tag);
                if tag == WireType::ENUM {
                    property = property.with_enum_id(reader.u16_be()?);
                } else if tag == WireType::SCHEMA_SUBTYPE {
                    property = property.with_subtype(reader.u8()?);
                }
                properties.push(property);
            }
            let unknown = reader.u16_be()?;
            let event_count = bounded_count(&mut reader, limits)?;
            let mut events = Vec::with_capacity(event_count.min(64));
            for _ in 0..event_count {
                let name = read_string(&mut reader, limits)?;
                let argument_count = bounded_count(&mut reader, limits)?;
                let mut arguments = Vec::with_capacity(argument_count.min(64));
                for _ in 0..argument_count {
                    let wire_type = WireType::new(reader.u8()?);
                    let enum_id = reader.u16_be()?;
                    if wire_type == WireType::ENUM && usize::from(enum_id) >= enums.len() {
                        return Err(JoinError::UnknownEnumId(enum_id));
                    }
                    arguments.push(SchemaEventArg::new(wire_type, enum_id));
                }
                events.push(SchemaEvent::new(name, arguments));
            }
            classes.push(
                SchemaClass::new(name)
                    .with_properties(properties)
                    .with_events(events)
                    .with_unknown(unknown),
            );
        }
        let content_prefixes = read_table(&mut reader, limits)?;
        let optimized_strings = read_table(&mut reader, limits)?;
        if !reader.is_empty() {
            return Err(JoinError::TrailingBytes {
                remaining: reader.remaining(),
            });
        }
        let per_class_count: usize = classes.iter().map(|class| class.properties.len()).sum();
        let by_name_count = {
            let mut names = HashSet::new();
            for class in &classes {
                for property in &class.properties {
                    names.insert(property.name.as_str());
                }
            }
            names.len()
        };
        let global_layout = if declared_global_properties == per_class_count {
            GlobalPropertyLayout::PerClass
        } else if declared_global_properties == by_name_count {
            GlobalPropertyLayout::ByName
        } else {
            return Err(JoinError::Schema(
                "declared global property count is inconsistent",
            ));
        };
        let schema = Self::build_with_layout(
            version,
            reserved,
            enums,
            classes,
            content_prefixes,
            optimized_strings,
            global_layout,
        )?;
        if schema.global_properties.len() != declared_global_properties {
            return Err(JoinError::Schema(
                "declared global property count is inconsistent",
            ));
        }
        if schema.global_events.len() != declared_global_events {
            return Err(JoinError::Schema(
                "declared global event count is inconsistent",
            ));
        }
        Ok(schema)
    }
}

impl fmt::Display for SchemaProperty {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.name, self.wire_type)
    }
}

fn bounded_count(reader: &mut Reader<'_>, limits: &NetValueLimits) -> Result<usize, JoinError> {
    let count = reader.var_uint_usize(limits.max_container_elements)?;
    // Every element needs at least one byte, so a count above the remaining
    // input cannot be honest. This also bounds the vector capacity.
    if count > reader.remaining().saturating_add(1) {
        return Err(JoinError::InvalidField("schema count exceeds the body"));
    }
    Ok(count)
}

fn write_string(
    writer: &mut Writer,
    value: &str,
    limits: &NetValueLimits,
) -> Result<(), JoinError> {
    if value.len() > limits.max_string_bytes {
        return Err(JoinError::limit("schema string", limits.max_string_bytes));
    }
    writer.var_string(value.as_bytes());
    Ok(())
}

fn read_string(reader: &mut Reader<'_>, limits: &NetValueLimits) -> Result<String, JoinError> {
    let bytes = reader.var_string(limits.max_string_bytes)?;
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| JoinError::InvalidUtf8)
}

fn write_table(
    writer: &mut Writer,
    table: &[String],
    limits: &NetValueLimits,
) -> Result<(), JoinError> {
    if table.len() > limits.max_container_elements {
        return Err(JoinError::limit(
            "schema table",
            limits.max_container_elements,
        ));
    }
    writer.var_uint(table.len() as u64);
    for entry in table {
        write_string(writer, entry, limits)?;
    }
    Ok(())
}

fn read_table(reader: &mut Reader<'_>, limits: &NetValueLimits) -> Result<Vec<String>, JoinError> {
    let count = bounded_count(reader, limits)?;
    let mut table = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        table.push(read_string(reader, limits)?);
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> JoinSchema {
        JoinSchema::default()
            .with_enums(vec![SchemaEnum::new("PartType", 3)])
            .unwrap()
            .with_classes(vec![
                SchemaClass::new("Instance").with_properties(vec![
                    SchemaProperty::new("Name", WireType::STRING),
                    SchemaProperty::new("Tags", WireType::SHARED_STRING),
                ]),
                SchemaClass::new("Folder"),
                SchemaClass::new("Part").with_properties(vec![
                    SchemaProperty::new("Anchored", WireType::BOOL),
                    SchemaProperty::new("Name", WireType::STRING),
                    SchemaProperty::new("Shape", WireType::ENUM).with_enum_id(0),
                ]),
            ])
            .unwrap()
            .with_content_prefixes(vec!["rbxassetid://".to_owned()])
            .unwrap()
    }

    #[test]
    fn body_round_trips() {
        let schema = sample();
        let bytes = schema.encode(&NetValueLimits::DEFAULT).unwrap();
        assert_eq!(bytes[0], SCHEMA_VERSION);
        let decoded = JoinSchema::decode(&bytes, &NetValueLimits::DEFAULT).unwrap();
        assert_eq!(decoded, schema);
        assert_eq!(decoded.class_id("Part"), Some(2));
        assert_eq!(
            decoded.property("Part", "Shape").unwrap().enum_id(),
            Some(0)
        );
    }

    #[test]
    fn global_indices_are_per_class_declarations() {
        let schema = JoinSchema::new(vec![
            SchemaClass::new("A").with_properties(vec![
                SchemaProperty::new("X", WireType::BOOL),
                SchemaProperty::new("Y", WireType::BOOL),
            ]),
            SchemaClass::new("B").with_properties(vec![
                SchemaProperty::new("Y", WireType::BOOL),
                SchemaProperty::new("Z", WireType::BOOL),
            ]),
        ])
        .unwrap();
        assert_eq!(
            schema.class("A").unwrap().local_property_index("Y"),
            Some(1)
        );
        assert_eq!(
            schema.class("B").unwrap().local_property_index("Y"),
            Some(0)
        );
        // The name table still reports the first entry for each name.
        assert_eq!(schema.global_property_index("X"), Some(0));
        assert_eq!(schema.global_property_index("Y"), Some(1));
        assert_eq!(schema.global_property_index("Z"), Some(3));
        // The wire index addresses the class's own declaration.
        assert_eq!(schema.global_property_index_for_class("A", "Y"), Some(1));
        assert_eq!(schema.global_property_index_for_class("B", "Y"), Some(2));
        assert_eq!(schema.global_property_index_for_class("B", "Z"), Some(3));
        assert_eq!(schema.parent_global_property_index(), 4);
        assert_eq!(schema.global_properties().len(), 4);
        let entry = schema.global_property(2).unwrap();
        assert_eq!(entry.class_id(), 1);
        assert_eq!(entry.name(), "Y");
        assert_eq!(
            schema
                .global_property_for_class("B", "Y")
                .map(|e| e.class_id()),
            Some(1)
        );
    }

    fn colliding() -> JoinSchema {
        JoinSchema::default()
            .with_enums(vec![
                SchemaEnum::new("PartType", 3),
                SchemaEnum::new("OtherShape", 2),
            ])
            .unwrap()
            .with_classes(vec![
                SchemaClass::new("Other").with_properties(vec![
                    SchemaProperty::new("Color", WireType::BRICK_COLOR),
                    SchemaProperty::new("Shape", WireType::ENUM).with_enum_id(1),
                ]),
                SchemaClass::new("Part").with_properties(vec![
                    SchemaProperty::new("Color", WireType::COLOR3),
                    SchemaProperty::new("Shape", WireType::ENUM).with_enum_id(0),
                ]),
            ])
            .unwrap()
    }

    #[test]
    fn same_name_with_different_types_gets_distinct_entries() {
        let schema = colliding();
        let bytes = schema.encode(&NetValueLimits::DEFAULT).unwrap();
        let decoded = JoinSchema::decode(&bytes, &NetValueLimits::DEFAULT).unwrap();
        assert_eq!(decoded, schema);
        assert_eq!(decoded.global_property_index("Color"), Some(0));
        assert_eq!(
            decoded.global_property_index_for_class("Other", "Color"),
            Some(0)
        );
        assert_eq!(
            decoded.global_property_index_for_class("Part", "Color"),
            Some(2)
        );
        assert_eq!(
            decoded.global_property_index_for_class("Part", "Shape"),
            Some(3)
        );
        let other_color = decoded.global_property(0).unwrap();
        assert_eq!(other_color.class_id(), 0);
        assert_eq!(other_color.wire_type(), WireType::BRICK_COLOR);
        let part_color = decoded.global_property(2).unwrap();
        assert_eq!(part_color.class_id(), 1);
        assert_eq!(part_color.wire_type(), WireType::COLOR3);
        let part_shape = decoded.global_property(3).unwrap();
        assert_eq!(part_shape.wire_type(), WireType::ENUM);
        assert_eq!(part_shape.enum_id(), Some(0));
        assert_eq!(
            decoded.property("Part", "Color").unwrap().wire_type(),
            WireType::COLOR3
        );
    }

    #[test]
    fn name_keyed_global_count_still_decodes_and_reencodes() {
        let schema = colliding();
        let legacy = JoinSchema::build_with_layout(
            SCHEMA_VERSION,
            [0, 0],
            schema.enums().to_vec(),
            schema.classes().to_vec(),
            Vec::new(),
            Vec::new(),
            GlobalPropertyLayout::ByName,
        )
        .unwrap();
        let legacy_bytes = legacy.encode(&NetValueLimits::DEFAULT).unwrap();
        let decoded = JoinSchema::decode(&legacy_bytes, &NetValueLimits::DEFAULT).unwrap();
        assert_eq!(decoded, legacy);
        assert_eq!(decoded.global_properties().len(), 2);
        // The old layout keeps one name slot; a class with a different type
        // resolves through that slot, exactly as the old peer did.
        assert_eq!(
            decoded.global_property_index_for_class("Part", "Color"),
            Some(0)
        );
        assert_eq!(
            decoded.encode(&NetValueLimits::DEFAULT).unwrap(),
            legacy_bytes
        );
    }

    #[test]
    fn reflection_collisions_keep_each_class_declaration() {
        let schema = JoinSchema::from_reflection_with_specialized(
            rbx_reflection::database(),
            &["Part", "AlignOrientation", "AudioTremolo"],
            &[
                "Size",
                "Color",
                "Shape",
                "NetworkIsSleeping",
                "NetworkOwnerV3",
            ],
        )
        .unwrap();
        let part_color = schema.global_property_for_class("Part", "Color").unwrap();
        assert_eq!(part_color.wire_type(), WireType::COLOR3);
        let constraint_color = schema
            .global_property_for_class("AlignOrientation", "Color")
            .unwrap();
        assert_eq!(constraint_color.wire_type(), WireType::BRICK_COLOR);
        assert_ne!(
            schema.global_property_index_for_class("Part", "Color"),
            schema.global_property_index_for_class("AlignOrientation", "Color")
        );

        let part_shape = schema.global_property_for_class("Part", "Shape").unwrap();
        assert_eq!(part_shape.wire_type(), WireType::ENUM);
        assert_eq!(part_shape.enum_id(), schema.enum_id("PartType"));
        let audio_shape = schema
            .global_property_for_class("AudioTremolo", "Shape")
            .unwrap();
        assert_eq!(audio_shape.wire_type(), WireType::FLOAT);
        assert_ne!(
            schema.global_property_index_for_class("Part", "Shape"),
            schema.global_property_index_for_class("AudioTremolo", "Shape")
        );

        let bytes = schema.encode(&NetValueLimits::DEFAULT).unwrap();
        let decoded = JoinSchema::decode(&bytes, &NetValueLimits::DEFAULT).unwrap();
        assert_eq!(decoded, schema);
        assert_eq!(
            decoded
                .global_property_for_class("Part", "Color")
                .map(|property| property.wire_type()),
            Some(WireType::COLOR3)
        );
        assert_eq!(
            decoded
                .global_property_for_class("Part", "Shape")
                .map(|property| property.wire_type()),
            Some(WireType::ENUM)
        );
    }

    #[test]
    fn truncation_sweep_is_typed() {
        let schema = sample();
        let bytes = schema.encode(&NetValueLimits::DEFAULT).unwrap();
        for length in 0..bytes.len() {
            assert!(JoinSchema::decode(&bytes[..length], &NetValueLimits::DEFAULT).is_err());
        }
        assert!(JoinSchema::decode(&bytes, &NetValueLimits::DEFAULT).is_ok());
    }
}
