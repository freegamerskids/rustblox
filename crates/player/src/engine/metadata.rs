//! Reflection-backed metadata for the script host and the XML reader.
//!
//! `rbx-script` cannot depend on `rbx-reflection`, so the integration layer
//! supplies [`ScriptMetadata`]. This module also implements the XML reader's
//! [`PropertyTypes`] provider, so a place file decodes property values with
//! the types the reflection database declares instead of guessing from the
//! element tag.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use rbx_dom::{ClassRegistry, PropertyRegistry, ReflectionClasses};
use rbx_formats::xml::PropertyType;
use rbx_reflection::{
    ClassDescriptor, PropertyTag, PropertyValueType, ReflectionDatabase, Security,
};
use rbx_script::{MemberSecurity, PropertySpec, ScriptMetadata};
use rbx_variant::{Variant, VariantType};

/// Class and enum metadata answered from the compiled-in reflection database.
///
/// The adapter forwards every class fact to [`ReflectionClasses`], so a tree
/// built with it keeps reflection-backed property defaults and write
/// validation. [`ScriptMetadata`] additionally answers the host with property
/// types, enum declarations and member presence.
#[derive(Debug, Clone)]
pub struct ReflectionMetadata {
    classes: ReflectionClasses,
    aliases: Arc<MemberAliases>,
}

impl Default for ReflectionMetadata {
    fn default() -> Self {
        Self::new(rbx_reflection::database())
    }
}

impl ReflectionMetadata {
    /// Wraps a reflection database.
    pub fn new(database: &'static ReflectionDatabase) -> Self {
        Self {
            classes: ReflectionClasses::new(database),
            aliases: alias_table(database),
        }
    }

    /// The database this adapter answers from.
    pub fn database(&self) -> &'static ReflectionDatabase {
        self.classes.database()
    }
}

/// The member namespace a legacy spelling can alias within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberKind {
    Property,
    Function,
    Callback,
    Event,
}

/// Documented legacy spellings that are not capitalisation variants of the
/// member they name.
///
/// The pinned API dump declares each one `Deprecated` beside its canonical
/// function on the same class. The Creator Hub documents the replacements:
/// `Instance:children` → `GetChildren`, `Model:move` → `MoveTo`,
/// `BodyMover:lastForce` → `GetLastForce`, `Players:players` /
/// `Players:playerFromCharacter` → `GetPlayers` / `GetPlayerFromCharacter`,
/// and `ServiceProvider:service` → `GetService`.
const LEGACY_ALIASES: [(&str, &str); 6] = [
    ("children", "GetChildren"),
    ("lastForce", "GetLastForce"),
    ("move", "MoveTo"),
    ("playerFromCharacter", "GetPlayerFromCharacter"),
    ("players", "GetPlayers"),
    ("service", "GetService"),
];

/// A database's precomputed legacy-spelling index.
///
/// The index answers the canonical member a declared legacy spelling names. It
/// is built once per decoded database, so a script member lookup is a single
/// hash-map hit that neither walks the inheritance chain nor allocates.
#[derive(Debug)]
struct MemberAliases {
    /// Class name → declared alias spelling → canonical member name.
    classes: HashMap<&'static str, HashMap<&'static str, &'static str>>,
}

impl MemberAliases {
    /// Builds the index for one database.
    ///
    /// Only members a class declares *itself* can alias each other; a spelling
    /// a subclass declares itself shadows the inherited alias instead of
    /// resolving through it, so two different members are never merged. The
    /// resulting per-class map therefore folds every inherited declaration
    /// pair into one lookup, nearest declaration first.
    fn build(database: &'static ReflectionDatabase) -> Self {
        let mut declared: HashMap<&'static str, HashMap<&'static str, &'static str>> =
            HashMap::new();
        for class in database.classes() {
            let aliases = declared_aliases(class);
            if !aliases.is_empty() {
                declared.insert(class.name.as_str(), aliases);
            }
        }
        let mut classes = HashMap::new();
        for class in database.classes() {
            let mut aliases: HashMap<&'static str, &'static str> = HashMap::new();
            let mut shadowed: HashSet<&'static str> = HashSet::new();
            for descriptor in database.inheritance_chain(&class.name) {
                if let Some(map) = declared.get(descriptor.name.as_str()) {
                    for (alias, canonical) in map {
                        if !shadowed.contains(alias) {
                            aliases.insert(*alias, *canonical);
                        }
                    }
                }
                shadowed.extend(
                    descriptor
                        .properties
                        .iter()
                        .map(|property| property.name.as_str()),
                );
                shadowed.extend(descriptor.events.iter().map(|event| event.name.as_str()));
                shadowed.extend(
                    descriptor
                        .functions
                        .iter()
                        .map(|function| function.name.as_str()),
                );
                shadowed.extend(
                    descriptor
                        .callbacks
                        .iter()
                        .map(|callback| callback.name.as_str()),
                );
            }
            if !aliases.is_empty() {
                classes.insert(class.name.as_str(), aliases);
            }
        }
        Self { classes }
    }
}

/// The alias entries one class declares itself.
fn declared_aliases(class: &'static ClassDescriptor) -> HashMap<&'static str, &'static str> {
    let mut aliases = HashMap::new();
    let mut groups: HashMap<String, Vec<(MemberKind, &'static str)>> = HashMap::new();
    for (kind, name) in class
        .properties
        .iter()
        .map(|property| (MemberKind::Property, property.name.as_str()))
        .chain(
            class
                .events
                .iter()
                .map(|event| (MemberKind::Event, event.name.as_str())),
        )
        .chain(
            class
                .functions
                .iter()
                .map(|function| (MemberKind::Function, function.name.as_str())),
        )
        .chain(
            class
                .callbacks
                .iter()
                .map(|callback| (MemberKind::Callback, callback.name.as_str())),
        )
    {
        groups
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push((kind, name));
    }
    for group in groups.values() {
        let Some(canonical) = case_alias_target(group) else {
            continue;
        };
        for (_, name) in group {
            if *name != canonical {
                aliases.insert(*name, canonical);
            }
        }
    }
    for (alias, canonical) in LEGACY_ALIASES {
        let declared_function = |name: &str| {
            class
                .functions
                .iter()
                .find(|function| function.name == name)
                .map(|function| function.name.as_str())
        };
        if let (Some(alias), Some(canonical)) =
            (declared_function(alias), declared_function(canonical))
        {
            aliases.insert(alias, canonical);
        }
    }
    aliases
}

/// The canonical spelling of one class's capitalisation-only member group.
///
/// Every entry must be one member kind, and every spelling must be identical
/// apart from the first letter's case. Exactly one entry must start with an
/// uppercase letter (the canonical capitalisation); a group with no such entry
/// or with more than one is left unresolved, so two different members are
/// never silently merged.
fn case_alias_target(group: &[(MemberKind, &'static str)]) -> Option<&'static str> {
    let kind = group[0].0;
    if group.iter().any(|(other, _)| *other != kind) {
        return None;
    }
    let mut canonical = None;
    for (_, name) in group {
        let mut characters = name.chars();
        let first = characters.next()?;
        let rest = characters.as_str();
        let capitalisation_only = group.iter().all(|(_, other)| {
            let mut other_characters = other.chars();
            let other_first = other_characters.next().unwrap_or('\0');
            other_first.eq_ignore_ascii_case(&first) && other_characters.as_str() == rest
        });
        if !capitalisation_only {
            return None;
        }
        if first.is_ascii_uppercase() {
            if canonical.is_some() {
                return None;
            }
            canonical = Some(*name);
        }
    }
    canonical
}

/// The alias tables already built, keyed by database address.
static ALIAS_TABLES: LazyLock<Mutex<HashMap<usize, Arc<MemberAliases>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The precomputed alias table for `database`, built on first use.
///
/// One database decodes once per process, so the cache holds one index per
/// database; the index borrows the database's member names, which live for the
/// process because the database reference is `'static`.
fn alias_table(database: &'static ReflectionDatabase) -> Arc<MemberAliases> {
    let key = std::ptr::from_ref(database) as usize;
    let mut tables = ALIAS_TABLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(table) = tables.get(&key) {
        return Arc::clone(table);
    }
    let table = Arc::new(MemberAliases::build(database));
    tables.insert(key, Arc::clone(&table));
    table
}

impl ClassRegistry for ReflectionMetadata {
    fn is_known(&self, class: &str) -> bool {
        self.classes.is_known(class)
    }

    fn inherits(&self, class: &str, base: &str) -> bool {
        self.classes.inherits(class, base)
    }

    fn is_creatable(&self, class: &str) -> bool {
        self.classes.is_creatable(class)
    }

    fn is_service(&self, class: &str) -> bool {
        self.classes.is_service(class)
    }

    fn default_name(&self, class: &str) -> String {
        self.classes.default_name(class)
    }

    fn property_registry(&self) -> Option<&dyn PropertyRegistry> {
        self.classes.property_registry()
    }
}

impl ScriptMetadata for ReflectionMetadata {
    fn default_property(&self, class: &str, property: &str) -> Option<Variant> {
        self.database().default_value(class, property)
    }

    fn enum_names(&self) -> Vec<String> {
        self.database()
            .enums()
            .iter()
            .map(|enumeration| enumeration.name.clone())
            .collect()
    }

    fn enum_items(&self, enumeration: &str) -> Option<Vec<(String, u32)>> {
        self.database()
            .enum_by_name(enumeration)
            .map(|enumeration| {
                enumeration
                    .items
                    .iter()
                    .map(|item| (item.name.clone(), item.value))
                    .collect()
            })
    }

    fn property_type(&self, class: &str, property: &str) -> Option<VariantType> {
        match self.database().property(class, property)?.value_type {
            PropertyValueType::Variant(value_type) => Some(value_type),
            PropertyValueType::Unsupported(_) => None,
        }
    }

    fn property_spec(&self, class: &str, property: &str) -> Option<PropertySpec> {
        let descriptor = self.database().property(class, property)?;
        let not_scriptable = descriptor.has_tag(PropertyTag::NotScriptable);
        Some(PropertySpec {
            readable: !not_scriptable && !descriptor.has_tag(PropertyTag::WriteOnly),
            writable: !not_scriptable && !descriptor.has_tag(PropertyTag::ReadOnly),
            not_scriptable,
            value_type: match descriptor.value_type {
                PropertyValueType::Variant(value_type) => Some(value_type),
                PropertyValueType::Unsupported(_) => None,
            },
        })
    }

    fn property_class(&self, class: &str, property: &str) -> Option<String> {
        self.database()
            .property(class, property)?
            .class_name
            .clone()
    }

    fn property_enum(&self, class: &str, property: &str) -> Option<String> {
        self.database().property(class, property)?.enum_name.clone()
    }

    fn has_event(&self, class: &str, event: &str) -> bool {
        self.database().event(class, event).is_some()
    }

    fn has_function(&self, class: &str, function: &str) -> bool {
        self.database().function(class, function).is_some()
    }

    fn has_callback(&self, class: &str, callback: &str) -> bool {
        self.database().callback(class, callback).is_some()
    }

    fn canonical_member(&self, class: &str, name: &str) -> Option<&'static str> {
        self.aliases
            .classes
            .get(class)
            .and_then(|members| members.get(name).copied())
    }

    fn property_security(
        &self,
        class: &str,
        property: &str,
    ) -> Option<(MemberSecurity, MemberSecurity)> {
        let descriptor = self.database().property(class, property)?;
        Some((
            security(descriptor.read_security),
            security(descriptor.write_security),
        ))
    }

    fn function_security(&self, class: &str, function: &str) -> Option<MemberSecurity> {
        self.database()
            .function(class, function)
            .map(|descriptor| security(descriptor.security))
    }

    fn event_security(&self, class: &str, event: &str) -> Option<MemberSecurity> {
        self.database()
            .event(class, event)
            .map(|descriptor| security(descriptor.security))
    }

    fn callback_security(&self, class: &str, callback: &str) -> Option<MemberSecurity> {
        self.database()
            .callback(class, callback)
            .map(|descriptor| security(descriptor.security))
    }

    fn version(&self) -> Option<String> {
        Some(self.database().provenance().client_version.clone())
    }
}

fn security(label: Security) -> MemberSecurity {
    match label {
        Security::None => MemberSecurity::None,
        Security::Plugin => MemberSecurity::Plugin,
        Security::LocalUser => MemberSecurity::LocalUser,
        Security::RobloxScript => MemberSecurity::RobloxScript,
        Security::RobloxEngine => MemberSecurity::RobloxEngine,
        Security::NotAccessible => MemberSecurity::NotAccessible,
    }
}

impl rbx_formats::xml::PropertyTypes for ReflectionMetadata {
    fn knows_class(&self, class: &str) -> bool {
        self.classes.is_known(class)
    }

    fn property_type(&self, class: &str, property: &str) -> Option<PropertyType> {
        // Structural and blob properties are handled by the loader rather than
        // by ordinary reflection rows, but the XML reader still has to decode
        // their payloads.
        match property {
            "Name" => return Some(PropertyType::String),
            "Archivable" => return Some(PropertyType::Bool),
            // The XML container carries both blobs as Base64 BinaryString
            // values even though `Tags` is declared as a shared string.
            "Tags" | "AttributesSerialize" => return Some(PropertyType::BinaryString),
            _ => {}
        }
        let database = self.database();
        if let Some(form) = database.serialized_form(class, property) {
            return xml_property_type(&form.value_type);
        }
        let descriptor = database.property(class, property)?;
        if !descriptor.can_load {
            return None;
        }
        xml_property_type(&descriptor.value_type)
    }
}

/// Maps a reflection value type to its XML wire type.
///
/// Types without an XML representation return `None`; the reader then skips
/// the property with a diagnostic, which matches the format's deliberate
/// omissions (`Region3` and the runtime-only semantic blobs).
fn xml_property_type(value_type: &PropertyValueType) -> Option<PropertyType> {
    let PropertyValueType::Variant(value_type) = value_type else {
        return None;
    };
    Some(match value_type {
        VariantType::Bool => PropertyType::Bool,
        VariantType::Int32 => PropertyType::Int32,
        VariantType::Int64 => PropertyType::Int64,
        VariantType::Float32 => PropertyType::Float32,
        VariantType::Float64 => PropertyType::Float64,
        VariantType::String => PropertyType::String,
        VariantType::BinaryString => PropertyType::BinaryString,
        VariantType::ProtectedString => PropertyType::ProtectedString,
        VariantType::Content => PropertyType::Content,
        VariantType::ContentId => PropertyType::ContentId,
        VariantType::Axes => PropertyType::Axes,
        VariantType::Faces => PropertyType::Faces,
        VariantType::BrickColor => PropertyType::BrickColor,
        VariantType::CFrame => PropertyType::CFrame,
        VariantType::OptionalCFrame => PropertyType::OptionalCFrame,
        VariantType::Color3 => PropertyType::Color3,
        VariantType::Color3uint8 => PropertyType::Color3uint8,
        VariantType::ColorSequence => PropertyType::ColorSequence,
        VariantType::NumberSequence => PropertyType::NumberSequence,
        VariantType::NumberRange => PropertyType::NumberRange,
        VariantType::Enum => PropertyType::Enum,
        VariantType::Font => PropertyType::Font,
        VariantType::PhysicalProperties => PropertyType::PhysicalProperties,
        VariantType::Ray => PropertyType::Ray,
        VariantType::Rect => PropertyType::Rect,
        VariantType::Ref => PropertyType::Ref,
        VariantType::SharedString => PropertyType::SharedString,
        VariantType::NetAssetRef => PropertyType::NetAssetRef,
        VariantType::AssetContentMap => PropertyType::AssetContentMap,
        VariantType::UDim => PropertyType::UDim,
        VariantType::UDim2 => PropertyType::UDim2,
        VariantType::UniqueId => PropertyType::UniqueId,
        VariantType::Vector2 => PropertyType::Vector2,
        VariantType::Vector2int16 => PropertyType::Vector2int16,
        VariantType::Vector3 => PropertyType::Vector3,
        VariantType::Vector3int16 => PropertyType::Vector3int16,
        VariantType::SecurityCapabilities => PropertyType::SecurityCapabilities,
        // No XML wire form: these are runtime-only or blob-carried values.
        VariantType::Region3 | VariantType::Region3int16 => return None,
        VariantType::Tags | VariantType::Attributes => return None,
        // Future value types have no known XML wire form yet.
        _ => return None,
    })
}
