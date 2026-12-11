//! Turns the parsed dump into the committed reflection database.

use std::collections::{HashMap, HashSet};

use rbx_reflection::{
    CallbackDescriptor, ClassDescriptor, ClassTag, DefaultOverride, DefaultSource, DefaultValue,
    EnumDescriptor, EnumItem, EnumItemTag, EnumTag, EventDescriptor, FunctionDescriptor, MemberTag,
    Parameter, PropertyDescriptor, PropertyTag, PropertyValueType, Provenance, ReflectionDatabase,
    Security, SerializedConversion, SerializedForm, TypeRef, UnsupportedType,
};
use rbx_variant::VariantType;
use serde::Deserialize;

use crate::GenError;
use crate::dump::{
    Dump, DumpClass, DumpEnum, DumpMember, DumpMemberType, DumpReturnType, DumpSecurity, DumpType,
};

/// The committed curated default-override file.
#[derive(Debug, Deserialize)]
pub struct CuratedDefaults {
    /// Format version of the curated file; must be `1`.
    pub version: u16,
    /// Entries; order does not matter.
    pub entries: Vec<CuratedEntry>,
}

/// One curated default override with its public source.
#[derive(Debug, Deserialize)]
pub struct CuratedEntry {
    /// Class that owns the override.
    pub class: String,
    /// Canonical property name.
    pub property: String,
    /// Typed value.
    pub value: DefaultValue,
    /// Public source of the value.
    pub source: DefaultSource,
}

/// Counts describing what the generator wrote.
#[derive(Debug, Default)]
pub struct Stats {
    /// Number of classes.
    pub classes: usize,
    /// Number of enumerations.
    pub enums: usize,
    /// Number of canonical properties.
    pub properties: usize,
    /// Number of events.
    pub events: usize,
    /// Number of functions.
    pub functions: usize,
    /// Number of callbacks.
    pub callbacks: usize,
    /// Number of serialized-name aliases.
    pub serialized_forms: usize,
    /// Number of explicit default overrides.
    pub defaults: usize,
    /// Number of curated default overrides applied or replaced.
    pub curated_defaults: usize,
    /// Number of alias-shaped properties left unpaired because no canonical
    /// property matched.
    pub unpaired_aliases: usize,
    /// Number of explicit defaults whose source type has no parser.
    pub skipped_defaults: usize,
}

/// A finished database and its statistics.
#[derive(Debug)]
pub struct Built {
    /// The database ready to encode.
    pub database: ReflectionDatabase,
    /// Statistics for the generator's report.
    pub stats: Stats,
}

/// Builds the database from a complete dump and the curated overrides.
pub fn build(
    dump: &Dump,
    curated: &CuratedDefaults,
    provenance: Provenance,
) -> Result<Built, GenError> {
    if dump.version != 1 {
        return Err(GenError::Invalid(format!(
            "unsupported API dump schema version {}",
            dump.version
        )));
    }
    if curated.version != 1 {
        return Err(GenError::Invalid(format!(
            "unsupported curated defaults format version {}",
            curated.version
        )));
    }

    let mut enum_values = HashMap::new();
    for enumeration in &dump.enums {
        for item in &enumeration.items {
            enum_values.insert((enumeration.name.clone(), item.name.clone()), item.value);
        }
    }

    let mut stats = Stats::default();
    let mut enums = Vec::with_capacity(dump.enums.len());
    for enumeration in &dump.enums {
        enums.push(enum_from(enumeration)?);
    }
    stats.enums = enums.len();

    let mut classes = Vec::with_capacity(dump.classes.len());
    for class in &dump.classes {
        classes.push(class_from(class, &enum_values, &mut stats)?);
    }
    stats.classes = classes.len();
    apply_curated(&mut classes, curated, &mut stats)?;
    stats.defaults = classes.iter().map(|class| class.defaults.len()).sum();

    let database = ReflectionDatabase::from_parts(provenance, classes, enums)?;
    Ok(Built { database, stats })
}

/// Applies the curated overrides over the dump-derived defaults.
///
/// Entries may target inherited properties. A later curated entry replaces an
/// earlier one for the same class/property only after a duplicate is rejected,
/// so the file cannot silently shadow itself.
fn apply_curated(
    classes: &mut [ClassDescriptor],
    curated: &CuratedDefaults,
    stats: &mut Stats,
) -> Result<(), GenError> {
    let class_indices: HashMap<String, usize> = classes
        .iter()
        .enumerate()
        .map(|(index, class)| (class.name.clone(), index))
        .collect();
    let mut seen = HashSet::new();
    for entry in &curated.entries {
        match &entry.source {
            DefaultSource::Dump => {
                return Err(GenError::Invalid(format!(
                    "curated default {}.{} must cite a public source, not the dump",
                    entry.class, entry.property
                )));
            }
            DefaultSource::CreatorDocs { page, revision }
                if page.is_empty() || revision.is_empty() =>
            {
                return Err(GenError::Invalid(format!(
                    "curated default {}.{} has an empty Creator Docs reference",
                    entry.class, entry.property
                )));
            }
            DefaultSource::Fixture { path, revision } if path.is_empty() || revision.is_empty() => {
                return Err(GenError::Invalid(format!(
                    "curated default {}.{} has an empty fixture reference",
                    entry.class, entry.property
                )));
            }
            DefaultSource::CreatorDocs { .. } | DefaultSource::Fixture { .. } => {}
        }
        if !seen.insert((entry.class.as_str(), entry.property.as_str())) {
            return Err(GenError::Invalid(format!(
                "curated defaults declare {}.{} twice",
                entry.class, entry.property
            )));
        }
        let Some(&class_index) = class_indices.get(entry.class.as_str()) else {
            return Err(GenError::Invalid(format!(
                "curated default names missing class {:?}",
                entry.class
            )));
        };
        if !has_property(classes, &class_indices, class_index, &entry.property) {
            return Err(GenError::Invalid(format!(
                "curated default names missing property {}.{}",
                entry.class, entry.property
            )));
        }
        let class = &mut classes[class_index];
        if let Some(existing) = class
            .defaults
            .iter_mut()
            .find(|default| default.property == entry.property)
        {
            existing.value = entry.value.clone();
            existing.source = entry.source.clone();
        } else {
            class.defaults.push(DefaultOverride {
                property: entry.property.clone(),
                value: entry.value.clone(),
                source: entry.source.clone(),
            });
        }
        stats.curated_defaults += 1;
    }
    Ok(())
}

/// Whether a property resolves through the superclass chain of `class_index`.
fn has_property(
    classes: &[ClassDescriptor],
    class_indices: &HashMap<String, usize>,
    class_index: usize,
    name: &str,
) -> bool {
    let mut current = Some(class_index);
    for _ in 0..=classes.len() {
        let Some(index) = current else {
            return false;
        };
        let class = &classes[index];
        if class
            .properties
            .iter()
            .any(|property| property.name == name)
        {
            return true;
        }
        current = class
            .superclass
            .as_deref()
            .and_then(|superclass| class_indices.get(superclass).copied());
    }
    false
}

fn class_from(
    class: &DumpClass,
    enum_values: &HashMap<(String, String), u32>,
    stats: &mut Stats,
) -> Result<ClassDescriptor, GenError> {
    let superclass = match class.superclass.as_deref() {
        None | Some("<<<ROOT>>>") => None,
        Some(name) => Some(name.to_owned()),
    };
    let tags = class_tags(class)?;
    let mut properties = Vec::new();
    let mut events = Vec::new();
    let mut functions = Vec::new();
    let mut callbacks = Vec::new();
    let mut default_texts = HashMap::new();
    for member in &class.members {
        match member.member_type {
            DumpMemberType::Property => {
                let property = property_from(member, &class.name)?;
                if let Some(text) = &member.default {
                    default_texts.insert(property.name.clone(), text.clone());
                }
                properties.push(property);
            }
            DumpMemberType::Event => events.push(event_from(member, &class.name)?),
            DumpMemberType::Function => functions.push(function_from(member, &class.name)?),
            DumpMemberType::Callback => callbacks.push(callback_from(member, &class.name)?),
            DumpMemberType::Unknown => {
                return Err(GenError::Invalid(format!(
                    "class {} has a member of unknown type: {}",
                    class.name, member.name
                )));
            }
        }
    }

    let split = split_aliases(properties);
    stats.unpaired_aliases += split.unpaired;
    stats.serialized_forms += split.forms.len();
    let mut defaults = Vec::new();
    for property in &split.properties {
        let Some(text) = default_texts.get(&property.name) else {
            continue;
        };
        match parse_default(property, text, enum_values)? {
            Some(value) => defaults.push(DefaultOverride {
                property: property.name.clone(),
                value,
                source: DefaultSource::Dump,
            }),
            None => {
                if !text.starts_with("__api_dump_") {
                    stats.skipped_defaults += 1;
                }
            }
        }
    }

    stats.properties += split.properties.len();
    stats.events += events.len();
    stats.functions += functions.len();
    stats.callbacks += callbacks.len();

    Ok(ClassDescriptor {
        name: class.name.clone(),
        superclass,
        tags,
        properties: split.properties,
        events,
        functions,
        callbacks,
        serialized_forms: split.forms,
        defaults,
    })
}

fn enum_from(enumeration: &DumpEnum) -> Result<EnumDescriptor, GenError> {
    let tags = string_tags(&enumeration.tags)
        .map(|tag| match tag {
            "Deprecated" => Ok(EnumTag::Deprecated),
            other => Err(GenError::Invalid(format!(
                "enum {} has unknown tag {other:?}",
                enumeration.name
            ))),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let items = enumeration
        .items
        .iter()
        .map(|item| {
            let tags = string_tags(&item.tags)
                .map(|tag| match tag {
                    "Deprecated" => Ok(EnumItemTag::Deprecated),
                    "NotBrowsable" => Ok(EnumItemTag::NotBrowsable),
                    other => Err(GenError::Invalid(format!(
                        "enum item {}.{} has unknown tag {other:?}",
                        enumeration.name, item.name
                    ))),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(EnumItem {
                name: item.name.clone(),
                value: item.value,
                tags,
            })
        })
        .collect::<Result<Vec<_>, GenError>>()?;
    Ok(EnumDescriptor {
        name: enumeration.name.clone(),
        tags,
        items,
    })
}

fn class_tags(class: &DumpClass) -> Result<Vec<ClassTag>, GenError> {
    string_tags(&class.tags)
        .map(|tag| match tag {
            "NotCreatable" => Ok(ClassTag::NotCreatable),
            "Service" => Ok(ClassTag::Service),
            "NotReplicated" => Ok(ClassTag::NotReplicated),
            "NotBrowsable" => Ok(ClassTag::NotBrowsable),
            "Deprecated" => Ok(ClassTag::Deprecated),
            "PlayerReplicated" => Ok(ClassTag::PlayerReplicated),
            "Settings" => Ok(ClassTag::Settings),
            "UserSettings" => Ok(ClassTag::UserSettings),
            other => Err(GenError::Invalid(format!(
                "class {} has unknown tag {other:?}",
                class.name
            ))),
        })
        .collect()
}

fn property_from(member: &DumpMember, class_name: &str) -> Result<PropertyDescriptor, GenError> {
    let value_type = member.value_type.as_ref().ok_or_else(|| {
        GenError::Invalid(format!(
            "property {class_name}.{} has no value type",
            member.name
        ))
    })?;
    let (value_type, enum_name, class_type) = map_property_type(value_type);
    let (read_security, write_security) = match member.security.as_ref() {
        Some(DumpSecurity::Split { read, write }) => (security(read)?, security(write)?),
        Some(DumpSecurity::Single(_)) => {
            return Err(GenError::Invalid(format!(
                "property {class_name}.{} has a single security label",
                member.name
            )));
        }
        None => {
            return Err(GenError::Invalid(format!(
                "property {class_name}.{} has no security labels",
                member.name
            )));
        }
    };
    let tags = string_tags(&member.tags)
        .map(|tag| match tag {
            "ReadOnly" => Ok(PropertyTag::ReadOnly),
            "WriteOnly" => Ok(PropertyTag::WriteOnly),
            "NotScriptable" => Ok(PropertyTag::NotScriptable),
            "NotReplicated" => Ok(PropertyTag::NotReplicated),
            "Deprecated" => Ok(PropertyTag::Deprecated),
            "Hidden" => Ok(PropertyTag::Hidden),
            "NotBrowsable" => Ok(PropertyTag::NotBrowsable),
            other => Err(GenError::Invalid(format!(
                "property {class_name}.{} has unknown tag {other:?}",
                member.name
            ))),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (can_load, can_save) = member
        .serialization
        .as_ref()
        .map(|serialization| (serialization.can_load, serialization.can_save))
        .unwrap_or((false, false));
    Ok(PropertyDescriptor {
        name: member.name.clone(),
        value_type,
        category: member.category.clone(),
        enum_name,
        class_name: class_type,
        read_security,
        write_security,
        tags,
        can_load,
        can_save,
    })
}

fn map_property_type(dump_type: &DumpType) -> (PropertyValueType, Option<String>, Option<String>) {
    let unsupported = || {
        PropertyValueType::Unsupported(UnsupportedType {
            category: dump_type.category.clone(),
            name: dump_type.name.clone(),
        })
    };
    match dump_type.category.as_str() {
        "Primitive" => {
            let variant = match dump_type.name.as_str() {
                "bool" => Some(VariantType::Bool),
                "int" => Some(VariantType::Int32),
                "int64" => Some(VariantType::Int64),
                "float" => Some(VariantType::Float32),
                "double" => Some(VariantType::Float64),
                "string" => Some(VariantType::String),
                _ => None,
            };
            match variant {
                Some(variant) => (PropertyValueType::Variant(variant), None, None),
                None => (unsupported(), None, None),
            }
        }
        "DataType" => {
            let variant = match dump_type.name.as_str() {
                "AssetContentMap" => Some(VariantType::AssetContentMap),
                "Axes" => Some(VariantType::Axes),
                "BinaryString" => Some(VariantType::BinaryString),
                "BrickColor" => Some(VariantType::BrickColor),
                "CFrame" => Some(VariantType::CFrame),
                "Color3" => Some(VariantType::Color3),
                "Color3uint8" => Some(VariantType::Color3uint8),
                "ColorSequence" => Some(VariantType::ColorSequence),
                "Content" => Some(VariantType::Content),
                "ContentId" => Some(VariantType::ContentId),
                "Faces" => Some(VariantType::Faces),
                "Font" => Some(VariantType::Font),
                "InstanceRef" => Some(VariantType::Ref),
                "NetAssetRef" => Some(VariantType::NetAssetRef),
                "NumberRange" => Some(VariantType::NumberRange),
                "NumberSequence" => Some(VariantType::NumberSequence),
                "OptionalCoordinateFrame" => Some(VariantType::OptionalCFrame),
                "PhysicalProperties" => Some(VariantType::PhysicalProperties),
                "ProtectedString" => Some(VariantType::ProtectedString),
                "Ray" => Some(VariantType::Ray),
                "Rect" => Some(VariantType::Rect),
                "Region3int16" => Some(VariantType::Region3int16),
                "SecurityCapabilities" => Some(VariantType::SecurityCapabilities),
                "SharedString" => Some(VariantType::SharedString),
                "UDim" => Some(VariantType::UDim),
                "UDim2" => Some(VariantType::UDim2),
                "UniqueId" => Some(VariantType::UniqueId),
                "Vector2" => Some(VariantType::Vector2),
                "Vector3" => Some(VariantType::Vector3),
                "Vector3int16" => Some(VariantType::Vector3int16),
                _ => None,
            };
            match variant {
                Some(variant) => (PropertyValueType::Variant(variant), None, None),
                None => (unsupported(), None, None),
            }
        }
        "Enum" => (
            PropertyValueType::Variant(VariantType::Enum),
            Some(dump_type.name.clone()),
            None,
        ),
        "Class" => (
            PropertyValueType::Variant(VariantType::Ref),
            None,
            Some(dump_type.name.clone()),
        ),
        _ => (unsupported(), None, None),
    }
}

fn event_from(member: &DumpMember, class_name: &str) -> Result<EventDescriptor, GenError> {
    Ok(EventDescriptor {
        name: member.name.clone(),
        parameters: parameters_from(&member.parameters, class_name, &member.name)?,
        security: callable_security(member, class_name)?,
        tags: member_tags(member, class_name)?,
    })
}

fn function_from(member: &DumpMember, class_name: &str) -> Result<FunctionDescriptor, GenError> {
    Ok(FunctionDescriptor {
        name: member.name.clone(),
        parameters: parameters_from(&member.parameters, class_name, &member.name)?,
        returns: returns_from(member),
        security: callable_security(member, class_name)?,
        tags: member_tags(member, class_name)?,
    })
}

fn callback_from(member: &DumpMember, class_name: &str) -> Result<CallbackDescriptor, GenError> {
    Ok(CallbackDescriptor {
        name: member.name.clone(),
        parameters: parameters_from(&member.parameters, class_name, &member.name)?,
        returns: returns_from(member),
        security: callable_security(member, class_name)?,
        tags: member_tags(member, class_name)?,
    })
}

fn parameters_from(
    parameters: &[crate::dump::DumpParameter],
    class_name: &str,
    member_name: &str,
) -> Result<Vec<Parameter>, GenError> {
    parameters
        .iter()
        .map(|parameter| {
            Ok(Parameter {
                name: parameter.name.clone(),
                ty: type_ref(&parameter.ty),
                optional: parameter.default.is_some(),
            })
        })
        .collect::<Result<Vec<_>, GenError>>()
        .map_err(|error| match error {
            GenError::Invalid(message) => GenError::Invalid(format!(
                "signature of {class_name}.{member_name}: {message}"
            )),
            other => other,
        })
}

fn returns_from(member: &DumpMember) -> Vec<TypeRef> {
    match &member.return_type {
        Some(DumpReturnType::Single(return_type))
            if return_type.category == "Primitive" && return_type.name == "null" =>
        {
            Vec::new()
        }
        Some(DumpReturnType::Single(return_type)) => vec![type_ref(return_type)],
        Some(DumpReturnType::Multiple(return_types)) => return_types.iter().map(type_ref).collect(),
        None => Vec::new(),
    }
}

fn type_ref(dump_type: &DumpType) -> TypeRef {
    TypeRef {
        category: dump_type.category.clone(),
        name: dump_type.name.clone(),
    }
}

fn callable_security(member: &DumpMember, class_name: &str) -> Result<Security, GenError> {
    match member.security.as_ref() {
        Some(DumpSecurity::Single(label)) => security(label),
        Some(DumpSecurity::Split { .. }) | None => Err(GenError::Invalid(format!(
            "member {class_name}.{} does not have a single security label",
            member.name
        ))),
    }
}

fn member_tags(member: &DumpMember, class_name: &str) -> Result<Vec<MemberTag>, GenError> {
    string_tags(&member.tags)
        .map(|tag| match tag {
            "CanYield" => Ok(MemberTag::CanYield),
            "NoYield" => Ok(MemberTag::NoYield),
            "Yields" => Ok(MemberTag::Yields),
            "CustomLuaState" => Ok(MemberTag::CustomLuaState),
            "Deprecated" => Ok(MemberTag::Deprecated),
            "Hidden" => Ok(MemberTag::Hidden),
            "NotBrowsable" => Ok(MemberTag::NotBrowsable),
            "NotReplicated" => Ok(MemberTag::NotReplicated),
            other => Err(GenError::Invalid(format!(
                "member {class_name}.{} has unknown tag {other:?}",
                member.name
            ))),
        })
        .collect()
}

fn security(label: &str) -> Result<Security, GenError> {
    match label {
        "None" => Ok(Security::None),
        "PluginSecurity" => Ok(Security::Plugin),
        "LocalUserSecurity" => Ok(Security::LocalUser),
        "RobloxScriptSecurity" => Ok(Security::RobloxScript),
        "RobloxSecurity" | "RobloxEngineSecurity" => Ok(Security::RobloxEngine),
        "NotAccessibleSecurity" => Ok(Security::NotAccessible),
        other => Err(GenError::Invalid(format!(
            "unknown security label {other:?}"
        ))),
    }
}

fn string_tags(tags: &Option<Vec<serde_json::Value>>) -> impl Iterator<Item = &str> {
    tags.iter().flatten().filter_map(|tag| tag.as_str())
}

struct SplitAliases {
    properties: Vec<PropertyDescriptor>,
    forms: Vec<SerializedForm>,
    unpaired: usize,
}

fn split_aliases(properties: Vec<PropertyDescriptor>) -> SplitAliases {
    let mut paired: Vec<Option<usize>> = vec![None; properties.len()];
    let mut unpaired = 0;
    for (alias_index, alias) in properties.iter().enumerate() {
        if !is_alias_candidate(alias) {
            continue;
        }
        let mut best: Option<(u8, bool, usize)> = None;
        let mut ambiguous = false;
        for (candidate_index, candidate) in properties.iter().enumerate() {
            if alias_index == candidate_index || is_hidden_not_scriptable(candidate) {
                continue;
            }
            let Some(score) = alias_score(alias, candidate) else {
                continue;
            };
            let deprecated = candidate.has_tag(PropertyTag::Deprecated);
            match best {
                None => {
                    best = Some((score, deprecated, candidate_index));
                    ambiguous = false;
                }
                Some((best_score, best_deprecated, _)) => {
                    if score < best_score || (score == best_score && best_deprecated && !deprecated)
                    {
                        best = Some((score, deprecated, candidate_index));
                        ambiguous = false;
                    } else if score == best_score && deprecated == best_deprecated {
                        ambiguous = true;
                    }
                }
            }
        }
        match best {
            Some((_, _, candidate_index)) if !ambiguous => {
                paired[alias_index] = Some(candidate_index);
            }
            Some(_) | None => unpaired += 1,
        }
    }

    let mut forms = Vec::new();
    for (alias_index, candidate_index) in paired.iter().enumerate() {
        let Some(candidate_index) = candidate_index else {
            continue;
        };
        let alias = &properties[alias_index];
        let canonical = &properties[*candidate_index];
        forms.push(SerializedForm {
            name: alias.name.clone(),
            target: canonical.name.clone(),
            value_type: alias.value_type.clone(),
            can_load: alias.can_load,
            can_save: alias.can_save,
            conversion: if alias.value_type == canonical.value_type {
                SerializedConversion::Identity
            } else {
                SerializedConversion::Color3uint8ToColor3
            },
        });
    }

    let properties = properties
        .into_iter()
        .enumerate()
        .filter_map(|(index, property)| paired[index].is_none().then_some(property))
        .collect();

    SplitAliases {
        properties,
        forms,
        unpaired,
    }
}

fn is_alias_candidate(property: &PropertyDescriptor) -> bool {
    property.has_tag(PropertyTag::Hidden)
        && property.has_tag(PropertyTag::NotScriptable)
        && (property.can_load || property.can_save)
}

fn is_hidden_not_scriptable(property: &PropertyDescriptor) -> bool {
    property.has_tag(PropertyTag::Hidden) && property.has_tag(PropertyTag::NotScriptable)
}

fn alias_score(alias: &PropertyDescriptor, candidate: &PropertyDescriptor) -> Option<u8> {
    let same_type = alias.value_type == candidate.value_type
        && alias.enum_name == candidate.enum_name
        && alias.class_name == candidate.class_name;
    if same_type && alias.name.eq_ignore_ascii_case(&candidate.name) {
        return Some(0);
    }
    if same_type && normalized_alias_name(&alias.name).eq_ignore_ascii_case(&candidate.name) {
        return Some(1);
    }
    let color_alias = alias.name.eq_ignore_ascii_case("Color3uint8")
        && candidate.name.eq_ignore_ascii_case("Color")
        && matches!(
            &alias.value_type,
            PropertyValueType::Variant(VariantType::Color3uint8)
        )
        && matches!(
            &candidate.value_type,
            PropertyValueType::Variant(VariantType::Color3)
        );
    color_alias.then_some(2)
}

/// Strips the historical serialization decorations used by the dump's alias
/// members: `_xml`/`_XML`, `xmlRead_` with an optional `_<number>` suffix, and
/// a trailing `Raw`.
fn normalized_alias_name(name: &str) -> &str {
    let mut name = name;
    if let Some(stripped) = name.strip_suffix("_xml") {
        name = stripped;
    } else if let Some(stripped) = name.strip_suffix("_XML") {
        name = stripped;
    }
    if let Some(rest) = name.strip_prefix("xmlRead_") {
        name = rest;
        if let Some((base, suffix)) = rest.rsplit_once('_')
            && !base.is_empty()
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
        {
            name = base;
        }
    }
    if let Some(stripped) = name.strip_suffix("Raw") {
        name = stripped;
    }
    name
}

fn parse_default(
    property: &PropertyDescriptor,
    text: &str,
    enum_values: &HashMap<(String, String), u32>,
) -> Result<Option<DefaultValue>, GenError> {
    if text.starts_with("__api_dump_") {
        return Ok(None);
    }
    let value = match &property.value_type {
        PropertyValueType::Unsupported(_) => return Ok(None),
        PropertyValueType::Variant(ty) => match *ty {
            VariantType::Bool => match text {
                "true" => DefaultValue::Bool(true),
                "false" => DefaultValue::Bool(false),
                _ => return Err(invalid_default(property, text)),
            },
            VariantType::Int32 => {
                DefaultValue::Int32(text.parse().map_err(|_| invalid_default(property, text))?)
            }
            VariantType::Int64 => {
                DefaultValue::Int64(text.parse().map_err(|_| invalid_default(property, text))?)
            }
            VariantType::Float32 => DefaultValue::Float32(
                text.trim()
                    .parse()
                    .map_err(|_| invalid_default(property, text))?,
            ),
            VariantType::Float64 => DefaultValue::Float64(
                text.trim()
                    .parse()
                    .map_err(|_| invalid_default(property, text))?,
            ),
            VariantType::String => DefaultValue::String(text.to_owned()),
            VariantType::BinaryString => DefaultValue::BinaryString(text.as_bytes().to_vec()),
            VariantType::ProtectedString => DefaultValue::ProtectedString(text.to_owned()),
            VariantType::ContentId => DefaultValue::ContentId(text.to_owned()),
            VariantType::Vector2 => {
                let [x, y] = parse_f32_list::<2>(property, text)?;
                DefaultValue::Vector2(x, y)
            }
            VariantType::Vector3 => {
                let [x, y, z] = parse_f32_list::<3>(property, text)?;
                DefaultValue::Vector3(x, y, z)
            }
            VariantType::Vector3int16 => {
                let [x, y, z] = parse_i16_list::<3>(property, text)?;
                DefaultValue::Vector3int16(x, y, z)
            }
            VariantType::Color3 => {
                let [r, g, b] = parse_f32_list::<3>(property, text)?;
                DefaultValue::Color3(r, g, b)
            }
            VariantType::CFrame => DefaultValue::CFrame(parse_f32_list::<12>(property, text)?),
            VariantType::UDim => {
                let [scale, offset] = parse_f32_list::<2>(property, text)?;
                DefaultValue::UDim { scale, offset }
            }
            VariantType::UDim2 => {
                let [x_scale, x_offset, y_scale, y_offset] =
                    parse_f32_list::<4>(property, &strip_braces(text))?;
                DefaultValue::UDim2 {
                    x_scale,
                    x_offset,
                    y_scale,
                    y_offset,
                }
            }
            VariantType::NumberRange => {
                let values = parse_f32_words(property, text)?;
                let [min, max] = values.as_slice() else {
                    return Err(invalid_default(property, text));
                };
                DefaultValue::NumberRange {
                    min: *min,
                    max: *max,
                }
            }
            VariantType::NumberSequence => {
                let values = parse_f32_words(property, text)?;
                if values.len() < 6 || values.len() % 3 != 0 {
                    return Err(invalid_default(property, text));
                }
                DefaultValue::NumberSequence(values.as_chunks::<3>().0.to_vec())
            }
            VariantType::Rect => {
                let [min_x, min_y, max_x, max_y] = parse_f32_list::<4>(property, text)?;
                DefaultValue::Rect {
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                }
            }
            VariantType::Ray => {
                let [ox, oy, oz, dx, dy, dz] = parse_f32_list::<6>(property, &strip_braces(text))?;
                DefaultValue::Ray {
                    origin: [ox, oy, oz],
                    direction: [dx, dy, dz],
                }
            }
            VariantType::Axes => {
                let mut axes = (false, false, false);
                for part in text.split(',') {
                    match part.trim() {
                        "X" => axes.0 = true,
                        "Y" => axes.1 = true,
                        "Z" => axes.2 = true,
                        _ => return Err(invalid_default(property, text)),
                    }
                }
                DefaultValue::Axes {
                    x: axes.0,
                    y: axes.1,
                    z: axes.2,
                }
            }
            VariantType::Faces => {
                let mut faces = (false, false, false, false, false, false);
                for part in text.split(',') {
                    match part.trim() {
                        "Right" => faces.0 = true,
                        "Top" => faces.1 = true,
                        "Back" => faces.2 = true,
                        "Left" => faces.3 = true,
                        "Bottom" => faces.4 = true,
                        "Front" => faces.5 = true,
                        _ => return Err(invalid_default(property, text)),
                    }
                }
                DefaultValue::Faces {
                    right: faces.0,
                    top: faces.1,
                    back: faces.2,
                    left: faces.3,
                    bottom: faces.4,
                    front: faces.5,
                }
            }
            VariantType::PhysicalProperties => {
                if !text.eq_ignore_ascii_case("default") {
                    return Err(invalid_default(property, text));
                }
                DefaultValue::PhysicalPropertiesDefault
            }
            VariantType::Enum => {
                let Some(enumeration) = &property.enum_name else {
                    return Err(GenError::Invalid(format!(
                        "property {} is enum-typed but has no enum name",
                        property.name
                    )));
                };
                let Some(value) = enum_values.get(&(enumeration.clone(), text.to_owned())) else {
                    return Err(GenError::Invalid(format!(
                        "property {} has default {text:?}, which is not an item of enum {enumeration}",
                        property.name
                    )));
                };
                DefaultValue::Enum {
                    enumeration: enumeration.clone(),
                    item: text.to_owned(),
                    value: *value,
                }
            }
            _ => return Ok(None),
        },
    };
    Ok(Some(value))
}

fn invalid_default(property: &PropertyDescriptor, text: &str) -> GenError {
    GenError::Invalid(format!(
        "property {} has malformed default {text:?}",
        property.name
    ))
}

fn strip_braces(text: &str) -> String {
    text.replace(['{', '}'], " ")
}

fn parse_f32_list<const N: usize>(
    property: &PropertyDescriptor,
    text: &str,
) -> Result<[f32; N], GenError> {
    let mut values = [0.0_f32; N];
    let mut count = 0;
    for part in text.split(',') {
        let Some(slot) = values.get_mut(count) else {
            return Err(invalid_default(property, text));
        };
        *slot = part
            .trim()
            .parse()
            .map_err(|_| invalid_default(property, text))?;
        count += 1;
    }
    if count == N {
        Ok(values)
    } else {
        Err(invalid_default(property, text))
    }
}

fn parse_i16_list<const N: usize>(
    property: &PropertyDescriptor,
    text: &str,
) -> Result<[i16; N], GenError> {
    let mut values = [0_i16; N];
    let mut count = 0;
    for part in text.split(',') {
        let Some(slot) = values.get_mut(count) else {
            return Err(invalid_default(property, text));
        };
        *slot = part
            .trim()
            .parse()
            .map_err(|_| invalid_default(property, text))?;
        count += 1;
    }
    if count == N {
        Ok(values)
    } else {
        Err(invalid_default(property, text))
    }
}

fn parse_f32_words(property: &PropertyDescriptor, text: &str) -> Result<Vec<f32>, GenError> {
    text.split_whitespace()
        .map(|part| part.parse().map_err(|_| invalid_default(property, text)))
        .collect()
}
