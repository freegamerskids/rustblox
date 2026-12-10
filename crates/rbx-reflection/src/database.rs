//! The immutable, compiled-in reflection database and its lookups.

use std::collections::{HashMap, HashSet};
use std::fmt;

use rbx_variant::Variant;
use serde::{Deserialize, Serialize};

use crate::types::{
    CallbackDescriptor, ClassDescriptor, DefaultKind, DefaultOverride, DefaultSource, DefaultValue,
    EnumDescriptor, EnumItem, EventDescriptor, FORMAT_VERSION, FunctionDescriptor,
    PropertyDescriptor, Provenance, SerializedForm, has_zero, zero_variant,
};

/// A failure while building, decoding or encoding the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatabaseError {
    /// The bytes are not a valid database.
    Decode(String),
    /// The database could not be serialized.
    Encode(String),
    /// The database was written with a different format version.
    UnsupportedFormat(u16),
    /// Two classes share a name.
    DuplicateClass(String),
    /// Two enumerations share a name.
    DuplicateEnum(String),
    /// Two members of one class share a name.
    DuplicateMember {
        /// Owning class.
        class: String,
        /// Repeated member name.
        name: String,
    },
    /// A class names a superclass that is not present.
    MissingSuperclass {
        /// Class declaring the superclass.
        class: String,
        /// Missing superclass name.
        superclass: String,
    },
    /// The superclass chain contains a cycle.
    InheritanceCycle(String),
    /// Two serialized forms of one class share a name.
    DuplicateSerializedForm {
        /// Owning class.
        class: String,
        /// Repeated form name.
        name: String,
    },
    /// A serialized form targets a property that does not resolve.
    UnknownSerializedTarget {
        /// Owning class.
        class: String,
        /// Form name.
        form: String,
        /// Property the form targets.
        target: String,
    },
    /// A default names a property that does not resolve.
    UnknownDefaultProperty {
        /// Class declaring the default.
        class: String,
        /// Property name.
        property: String,
    },
    /// A default names an enumeration that does not exist.
    UnknownDefaultEnum {
        /// Class declaring the default.
        class: String,
        /// Property name.
        property: String,
        /// Enumeration name.
        enumeration: String,
    },
    /// A default names an enumeration item that does not exist.
    UnknownDefaultEnumItem {
        /// Class declaring the default.
        class: String,
        /// Property name.
        property: String,
        /// Enumeration name.
        enumeration: String,
        /// Item name.
        item: String,
    },
    /// A default's stored numeric value does not match its enumeration item.
    DefaultEnumValueMismatch {
        /// Class declaring the default.
        class: String,
        /// Property name.
        property: String,
        /// Enumeration name.
        enumeration: String,
        /// Item name.
        item: String,
        /// Value stored with the item.
        expected: u32,
        /// Value stored with the default.
        actual: u32,
    },
    /// A default names an enumeration item of a different enumeration than the
    /// property's declared type.
    DefaultEnumMismatch {
        /// Class declaring the default.
        class: String,
        /// Property name.
        property: String,
        /// Enumeration named by the property type.
        expected: String,
        /// Enumeration named by the default.
        actual: String,
    },
    /// A default's value type does not match the property's declared type.
    DefaultTypeMismatch {
        /// Class declaring the default.
        class: String,
        /// Property name.
        property: String,
        /// Property value type.
        expected: String,
        /// Default value kind.
        actual: String,
    },
    /// Two items of one enumeration share a name.
    DuplicateEnumItemName {
        /// Enumeration name.
        enumeration: String,
        /// Repeated item name.
        item: String,
    },
    /// Two items of one enumeration share a numeric value.
    DuplicateEnumValue {
        /// Enumeration name.
        enumeration: String,
        /// Repeated numeric value.
        value: u32,
    },
}

impl fmt::Display for DatabaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(message) => write!(f, "could not decode reflection database: {message}"),
            Self::Encode(message) => write!(f, "could not encode reflection database: {message}"),
            Self::UnsupportedFormat(version) => {
                write!(
                    f,
                    "unsupported reflection database format version {version}"
                )
            }
            Self::DuplicateClass(name) => write!(f, "duplicate class {name:?}"),
            Self::DuplicateEnum(name) => write!(f, "duplicate enum {name:?}"),
            Self::DuplicateMember { class, name } => {
                write!(f, "class {class:?} declares member {name:?} more than once")
            }
            Self::MissingSuperclass { class, superclass } => {
                write!(f, "class {class:?} names missing superclass {superclass:?}")
            }
            Self::InheritanceCycle(class) => {
                write!(f, "superclass chain of {class:?} contains a cycle")
            }
            Self::DuplicateSerializedForm { class, name } => {
                write!(f, "class {class:?} declares serialized form {name:?} twice")
            }
            Self::UnknownSerializedTarget {
                class,
                form,
                target,
            } => write!(
                f,
                "serialized form {form:?} of class {class:?} targets missing property {target:?}"
            ),
            Self::UnknownDefaultProperty { class, property } => {
                write!(
                    f,
                    "class {class:?} has a default for missing property {property:?}"
                )
            }
            Self::UnknownDefaultEnum {
                class,
                property,
                enumeration,
            } => write!(
                f,
                "default of {class}.{property} names missing enum {enumeration:?}"
            ),
            Self::UnknownDefaultEnumItem {
                class,
                property,
                enumeration,
                item,
            } => write!(
                f,
                "default of {class}.{property} names missing item {enumeration}.{item}"
            ),
            Self::DefaultEnumValueMismatch {
                class,
                property,
                enumeration,
                item,
                expected,
                actual,
            } => write!(
                f,
                "default of {class}.{property} stores {actual} for {enumeration}.{item}, expected {expected}"
            ),
            Self::DefaultEnumMismatch {
                class,
                property,
                expected,
                actual,
            } => write!(
                f,
                "default of {class}.{property} names enum {actual:?}, but the property type is {expected:?}"
            ),
            Self::DefaultTypeMismatch {
                class,
                property,
                expected,
                actual,
            } => write!(
                f,
                "default of {class}.{property} has type {actual}, but the property type is {expected}"
            ),
            Self::DuplicateEnumItemName { enumeration, item } => {
                write!(f, "enum {enumeration:?} declares item {item:?} twice")
            }
            Self::DuplicateEnumValue { enumeration, value } => {
                write!(f, "enum {enumeration:?} declares value {value} twice")
            }
        }
    }
}

impl std::error::Error for DatabaseError {}

#[derive(Serialize, Deserialize)]
struct DatabaseData {
    provenance: Provenance,
    classes: Vec<ClassDescriptor>,
    enums: Vec<EnumDescriptor>,
}

#[derive(Serialize)]
struct DatabaseDataRef<'a> {
    provenance: &'a Provenance,
    classes: &'a [ClassDescriptor],
    enums: &'a [EnumDescriptor],
}

/// The immutable class and enum metadata compiled into the engine.
///
/// Build one with [`ReflectionDatabase::from_parts`] or
/// [`ReflectionDatabase::decode`]; the engine entry point is
/// [`crate::database`], which lazily decodes the embedded database once.
#[derive(Debug)]
pub struct ReflectionDatabase {
    provenance: Provenance,
    classes: Vec<ClassDescriptor>,
    class_index: HashMap<String, u32>,
    enums: Vec<EnumDescriptor>,
    enum_index: HashMap<String, u32>,
}

impl ReflectionDatabase {
    /// Builds a database from its parts.
    ///
    /// The constructor normalises ordering so that encoding is deterministic:
    /// classes and enums are sorted by name, members and serialized forms by
    /// name, defaults by property name, and enum items by value then name.
    /// It then rejects duplicate names, missing or cyclic superclasses,
    /// duplicate serialized names, defaults that do not resolve, and duplicate
    /// enum items.
    pub fn from_parts(
        provenance: Provenance,
        classes: Vec<ClassDescriptor>,
        enums: Vec<EnumDescriptor>,
    ) -> Result<Self, DatabaseError> {
        if provenance.format_version != FORMAT_VERSION {
            return Err(DatabaseError::UnsupportedFormat(provenance.format_version));
        }

        let mut classes = classes;
        for class in &mut classes {
            class.properties.sort_by(|a, b| a.name.cmp(&b.name));
            class.events.sort_by(|a, b| a.name.cmp(&b.name));
            class.functions.sort_by(|a, b| a.name.cmp(&b.name));
            class.callbacks.sort_by(|a, b| a.name.cmp(&b.name));
            class.serialized_forms.sort_by(|a, b| a.name.cmp(&b.name));
            class.defaults.sort_by(|a, b| a.property.cmp(&b.property));
            class.tags.sort();
            class.tags.dedup();
            for property in &mut class.properties {
                property.tags.sort();
                property.tags.dedup();
            }
            for event in &mut class.events {
                event.tags.sort();
                event.tags.dedup();
            }
            for function in &mut class.functions {
                function.tags.sort();
                function.tags.dedup();
            }
            for callback in &mut class.callbacks {
                callback.tags.sort();
                callback.tags.dedup();
            }
        }
        classes.sort_by(|a, b| a.name.cmp(&b.name));

        let mut class_index = HashMap::with_capacity(classes.len());
        let mut class_names = HashSet::with_capacity(classes.len());
        for (index, class) in classes.iter().enumerate() {
            if !class_names.insert(class.name.clone()) {
                return Err(DatabaseError::DuplicateClass(class.name.clone()));
            }
            class_index.insert(class.name.clone(), index as u32);
        }

        let mut enums = enums;
        for enumeration in &mut enums {
            enumeration
                .items
                .sort_by(|a, b| a.value.cmp(&b.value).then_with(|| a.name.cmp(&b.name)));
            enumeration.tags.sort();
            enumeration.tags.dedup();
            for item in &mut enumeration.items {
                item.tags.sort();
                item.tags.dedup();
            }
        }
        enums.sort_by(|a, b| a.name.cmp(&b.name));

        let mut enum_index = HashMap::with_capacity(enums.len());
        let mut enum_names = HashSet::with_capacity(enums.len());
        for (index, enumeration) in enums.iter().enumerate() {
            if !enum_names.insert(enumeration.name.clone()) {
                return Err(DatabaseError::DuplicateEnum(enumeration.name.clone()));
            }
            enum_index.insert(enumeration.name.clone(), index as u32);
        }

        let database = Self {
            provenance,
            classes,
            class_index,
            enums,
            enum_index,
        };
        database.validate_members()?;
        database.validate_hierarchy()?;
        database.validate_serialized_forms()?;
        database.validate_defaults()?;
        database.validate_enum_items()?;
        Ok(database)
    }

    /// Decodes a database produced by [`ReflectionDatabase::encode`].
    pub fn decode(bytes: &[u8]) -> Result<Self, DatabaseError> {
        let data: DatabaseData = postcard::from_bytes(bytes)
            .map_err(|error| DatabaseError::Decode(error.to_string()))?;
        Self::from_parts(data.provenance, data.classes, data.enums)
    }

    /// Encodes the database in the committed on-disk format.
    pub fn encode(&self) -> Result<Vec<u8>, DatabaseError> {
        let data = DatabaseDataRef {
            provenance: &self.provenance,
            classes: &self.classes,
            enums: &self.enums,
        };
        postcard::to_stdvec(&data).map_err(|error| DatabaseError::Encode(error.to_string()))
    }

    /// Provenance recorded when the database was generated.
    pub fn provenance(&self) -> &Provenance {
        &self.provenance
    }

    /// All classes, sorted by name.
    pub fn classes(&self) -> &[ClassDescriptor] {
        &self.classes
    }

    /// All enumerations, sorted by name.
    pub fn enums(&self) -> &[EnumDescriptor] {
        &self.enums
    }

    /// Looks up a class by exact name.
    pub fn class(&self, name: &str) -> Option<&ClassDescriptor> {
        self.class_index
            .get(name)
            .map(|index| &self.classes[*index as usize])
    }

    /// Iterates the class and its superclasses, nearest first.
    ///
    /// The iterator is empty when `class` does not exist. A valid database
    /// always terminates at the hierarchy root.
    pub fn inheritance_chain(&self, class: &str) -> ClassChain<'_> {
        ClassChain {
            database: self,
            next: self.class(class),
        }
    }

    /// Whether `class` is `ancestor` or descends from it.
    ///
    /// Returns `false` when either name is unknown.
    pub fn is_a(&self, class: &str, ancestor: &str) -> bool {
        self.inheritance_chain(class)
            .any(|descriptor| descriptor.name == ancestor)
    }

    /// Looks up a property declared on `class` or inherited from a superclass.
    ///
    /// The nearest declaration wins. Serialized-name aliases are not
    /// properties; use [`ReflectionDatabase::serialized_form`] for those.
    pub fn property(&self, class: &str, name: &str) -> Option<&PropertyDescriptor> {
        self.inheritance_chain(class)
            .find_map(|descriptor| descriptor.property(name))
    }

    /// Looks up an event declared on `class` or inherited from a superclass.
    pub fn event(&self, class: &str, name: &str) -> Option<&EventDescriptor> {
        self.inheritance_chain(class)
            .find_map(|descriptor| descriptor.event(name))
    }

    /// Looks up a function declared on `class` or inherited from a superclass.
    pub fn function(&self, class: &str, name: &str) -> Option<&FunctionDescriptor> {
        self.inheritance_chain(class)
            .find_map(|descriptor| descriptor.function(name))
    }

    /// Looks up a callback declared on `class` or inherited from a superclass.
    pub fn callback(&self, class: &str, name: &str) -> Option<&CallbackDescriptor> {
        self.inheritance_chain(class)
            .find_map(|descriptor| descriptor.callback(name))
    }

    /// Looks up a serialized-name alias on `class` or a superclass.
    pub fn serialized_form(&self, class: &str, name: &str) -> Option<&SerializedForm> {
        self.inheritance_chain(class).find_map(|descriptor| {
            descriptor
                .serialized_forms
                .iter()
                .find(|form| form.name == name)
        })
    }

    /// Looks up the effective default override of a property.
    ///
    /// The nearest class in the inheritance chain that declares an override
    /// wins. `None` means no class publishes an explicit value, so
    /// [`ReflectionDatabase::default_value`] falls back to its built-in rules.
    pub fn default_override(&self, class: &str, property: &str) -> Option<&DefaultOverride> {
        self.inheritance_chain(class)
            .find_map(|descriptor| descriptor.declared_override(property))
    }

    /// Looks up where the effective default of a property came from.
    ///
    /// This is the source of the explicit override returned by
    /// [`ReflectionDatabase::default_override`], not of the `Name` or
    /// type-zero fallbacks, which have no per-property source.
    pub fn default_source(&self, class: &str, property: &str) -> Option<&DefaultSource> {
        self.default_override(class, property)
            .map(|default| &default.source)
    }

    /// Classifies how the effective default of a property is resolved.
    ///
    /// Returns `None` when the class or property does not exist, or when the
    /// property has no override and its type has no defined zero value (for
    /// example an enum without a default). This lets a consumer distinguish a
    /// value that came from the dump or the curated layer from a type-zero
    /// placeholder that may not match the engine's documented default.
    pub fn default_kind(&self, class: &str, property: &str) -> Option<DefaultKind> {
        let descriptor = self.property(class, property)?;
        if let Some(default) = self.default_override(class, property) {
            return Some(match default.source {
                DefaultSource::Dump => DefaultKind::Dump,
                DefaultSource::CreatorDocs { .. } | DefaultSource::Fixture { .. } => {
                    DefaultKind::Curated
                }
            });
        }
        if property == "Name" {
            return Some(DefaultKind::Name);
        }
        match &descriptor.value_type {
            crate::PropertyValueType::Variant(ty) => {
                has_zero(*ty).then_some(DefaultKind::ZeroFallback)
            }
            crate::PropertyValueType::Unsupported(_) => None,
        }
    }

    /// Resolves the effective default of a property.
    ///
    /// The search walks from `class` to the root and returns the first class
    /// that declares an override. When no class does, `Instance.Name`
    /// defaults to the queried class name, and other properties fall back to
    /// their type's zero value where one is defined. Enumerations have no
    /// implicit zero, so an enum property without an override returns `None`.
    pub fn default_value(&self, class: &str, property: &str) -> Option<Variant> {
        let descriptor = self.property(class, property)?;
        if let Some(default) = self.default_override(class, property) {
            return default.value.to_variant();
        }
        if property == "Name" {
            return Some(Variant::String(class.to_owned()));
        }
        match &descriptor.value_type {
            crate::PropertyValueType::Variant(ty) => zero_variant(*ty),
            crate::PropertyValueType::Unsupported(_) => None,
        }
    }

    /// Whether scripts may construct the class through the instance constructor.
    ///
    /// True only for an existing class that descends from `Instance`, is not
    /// tagged `NotCreatable` and is not a service.
    pub fn is_creatable(&self, class: &str) -> bool {
        let Some(descriptor) = self.class(class) else {
            return false;
        };
        !descriptor.has_tag(crate::ClassTag::NotCreatable)
            && !descriptor.has_tag(crate::ClassTag::Service)
            && self.is_a(class, "Instance")
    }

    /// Whether the class is tagged as a data-model service.
    pub fn is_service(&self, class: &str) -> bool {
        self.class(class)
            .is_some_and(|descriptor| descriptor.has_tag(crate::ClassTag::Service))
    }

    /// Looks up an enumeration by exact name.
    pub fn enum_by_name(&self, name: &str) -> Option<&EnumDescriptor> {
        self.enum_index
            .get(name)
            .map(|index| &self.enums[*index as usize])
    }

    /// Looks up an enumeration item by enumeration and item name.
    pub fn enum_item(&self, enumeration: &str, item: &str) -> Option<&EnumItem> {
        self.enum_by_name(enumeration)
            .and_then(|enumeration| enumeration.item(item))
    }

    /// Looks up an enumeration item by enumeration name and numeric value.
    pub fn enum_item_by_value(&self, enumeration: &str, value: u32) -> Option<&EnumItem> {
        self.enum_by_name(enumeration)
            .and_then(|enumeration| enumeration.item_by_value(value))
    }

    fn validate_members(&self) -> Result<(), DatabaseError> {
        for class in &self.classes {
            let mut names = Vec::with_capacity(
                class.properties.len()
                    + class.events.len()
                    + class.functions.len()
                    + class.callbacks.len(),
            );
            names.extend(class.properties.iter().map(|member| member.name.as_str()));
            names.extend(class.events.iter().map(|member| member.name.as_str()));
            names.extend(class.functions.iter().map(|member| member.name.as_str()));
            names.extend(class.callbacks.iter().map(|member| member.name.as_str()));
            names.sort_unstable();
            for pair in names.windows(2) {
                if pair[0] == pair[1] {
                    return Err(DatabaseError::DuplicateMember {
                        class: class.name.clone(),
                        name: pair[0].to_owned(),
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_hierarchy(&self) -> Result<(), DatabaseError> {
        // 0 = unvisited, 1 = on the current path, 2 = known to terminate.
        let mut state = vec![0u8; self.classes.len()];
        for start in 0..self.classes.len() {
            if state[start] == 2 {
                continue;
            }
            let mut path = Vec::new();
            let mut current = Some(start);
            while let Some(index) = current {
                match state[index] {
                    0 => {
                        state[index] = 1;
                        path.push(index);
                        current = match &self.classes[index].superclass {
                            Some(name) => match self.class_index.get(name) {
                                Some(next) => Some(*next as usize),
                                None => {
                                    return Err(DatabaseError::MissingSuperclass {
                                        class: self.classes[index].name.clone(),
                                        superclass: name.clone(),
                                    });
                                }
                            },
                            None => None,
                        };
                    }
                    _ => {
                        if state[index] == 1 {
                            return Err(DatabaseError::InheritanceCycle(
                                self.classes[index].name.clone(),
                            ));
                        }
                        break;
                    }
                }
            }
            for index in path {
                state[index] = 2;
            }
        }
        Ok(())
    }

    fn validate_serialized_forms(&self) -> Result<(), DatabaseError> {
        for class in &self.classes {
            let mut names = HashSet::with_capacity(class.serialized_forms.len());
            for form in &class.serialized_forms {
                if !names.insert(form.name.as_str()) {
                    return Err(DatabaseError::DuplicateSerializedForm {
                        class: class.name.clone(),
                        name: form.name.clone(),
                    });
                }
                if self.property(&class.name, &form.target).is_none() {
                    return Err(DatabaseError::UnknownSerializedTarget {
                        class: class.name.clone(),
                        form: form.name.clone(),
                        target: form.target.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_defaults(&self) -> Result<(), DatabaseError> {
        for class in &self.classes {
            for default in &class.defaults {
                let property_name = &default.property;
                let value = &default.value;
                let Some(property) = self.property(&class.name, property_name) else {
                    return Err(DatabaseError::UnknownDefaultProperty {
                        class: class.name.clone(),
                        property: property_name.clone(),
                    });
                };
                match &property.value_type {
                    crate::PropertyValueType::Variant(ty) => {
                        let actual = value.ty();
                        if *ty != actual {
                            return Err(DatabaseError::DefaultTypeMismatch {
                                class: class.name.clone(),
                                property: property_name.clone(),
                                expected: format!("{ty:?}"),
                                actual: format!("{actual:?}"),
                            });
                        }
                    }
                    crate::PropertyValueType::Unsupported(_) => {
                        return Err(DatabaseError::DefaultTypeMismatch {
                            class: class.name.clone(),
                            property: property_name.clone(),
                            expected: String::from("Unsupported"),
                            actual: format!("{:?}", value.ty()),
                        });
                    }
                }
                if let DefaultValue::Enum {
                    enumeration,
                    item,
                    value,
                } = value
                {
                    let Some(enumeration_descriptor) = self.enum_by_name(enumeration) else {
                        return Err(DatabaseError::UnknownDefaultEnum {
                            class: class.name.clone(),
                            property: property_name.clone(),
                            enumeration: enumeration.clone(),
                        });
                    };
                    let Some(found) = enumeration_descriptor.item(item) else {
                        return Err(DatabaseError::UnknownDefaultEnumItem {
                            class: class.name.clone(),
                            property: property_name.clone(),
                            enumeration: enumeration.clone(),
                            item: item.clone(),
                        });
                    };
                    if found.value != *value {
                        return Err(DatabaseError::DefaultEnumValueMismatch {
                            class: class.name.clone(),
                            property: property_name.clone(),
                            enumeration: enumeration.clone(),
                            item: item.clone(),
                            expected: found.value,
                            actual: *value,
                        });
                    }
                    if property.enum_name.as_deref() != Some(enumeration.as_str()) {
                        return Err(DatabaseError::DefaultEnumMismatch {
                            class: class.name.clone(),
                            property: property_name.clone(),
                            expected: property
                                .enum_name
                                .clone()
                                .unwrap_or_else(|| String::from("<none>")),
                            actual: enumeration.clone(),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_enum_items(&self) -> Result<(), DatabaseError> {
        for enumeration in &self.enums {
            let mut names = HashSet::with_capacity(enumeration.items.len());
            for item in &enumeration.items {
                if !names.insert(item.name.as_str()) {
                    return Err(DatabaseError::DuplicateEnumItemName {
                        enumeration: enumeration.name.clone(),
                        item: item.name.clone(),
                    });
                }
            }
            for pair in enumeration.items.windows(2) {
                if pair[0].value == pair[1].value {
                    return Err(DatabaseError::DuplicateEnumValue {
                        enumeration: enumeration.name.clone(),
                        value: pair[0].value,
                    });
                }
            }
        }
        Ok(())
    }
}

/// Iterator over a class and its superclasses, nearest first.
#[derive(Debug)]
pub struct ClassChain<'a> {
    database: &'a ReflectionDatabase,
    next: Option<&'a ClassDescriptor>,
}

impl<'a> Iterator for ClassChain<'a> {
    type Item = &'a ClassDescriptor;

    fn next(&mut self) -> Option<Self::Item> {
        let current = self.next?;
        self.next = current
            .superclass
            .as_deref()
            .and_then(|name| self.database.class(name));
        Some(current)
    }
}
