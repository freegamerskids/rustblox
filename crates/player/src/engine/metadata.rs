//! Reflection-backed metadata for the script host and the XML reader.
//!
//! `rbx-script` cannot depend on `rbx-reflection`, so the integration layer
//! supplies [`ScriptMetadata`]. This module also implements the XML reader's
//! [`PropertyTypes`] provider, so a place file decodes property values with
//! the types the reflection database declares instead of guessing from the
//! element tag.

use rbx_dom::{ClassRegistry, PropertyRegistry, ReflectionClasses};
use rbx_formats::xml::PropertyType;
use rbx_reflection::{PropertyTag, PropertyValueType, ReflectionDatabase, Security};
use rbx_script::{MemberSecurity, PropertySpec, ScriptMetadata};
use rbx_variant::{Variant, VariantType};

/// Class and enum metadata answered from the compiled-in reflection database.
///
/// The adapter forwards every class fact to [`ReflectionClasses`], so a tree
/// built with it keeps reflection-backed property defaults and write
/// validation. [`ScriptMetadata`] additionally answers the host with property
/// types, enum declarations and member presence.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReflectionMetadata {
    classes: ReflectionClasses,
}

impl ReflectionMetadata {
    /// Wraps a reflection database.
    pub fn new(database: &'static ReflectionDatabase) -> Self {
        Self {
            classes: ReflectionClasses::new(database),
        }
    }

    /// The database this adapter answers from.
    pub fn database(&self) -> &'static ReflectionDatabase {
        self.classes.database()
    }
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
