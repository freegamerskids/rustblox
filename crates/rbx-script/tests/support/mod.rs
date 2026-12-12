//! Shared fixture metadata and helpers for the script-host tests.

use std::rc::Rc;

use rbx_dom::{ClassRegistry, Instance};
use rbx_script::{ScriptContext, ScriptContextKind, ScriptMetadata};
use rbx_variant::{CFrame, EnumValue, ProtectedString, Variant, Vector3};

/// Metadata for the script-host fixture: the classes and enums the vectors use.
#[derive(Debug, Clone, Copy, Default)]
pub struct FixtureMetadata;

const SERVICES: &[&str] = &[
    "Workspace",
    "ServerScriptService",
    "ReplicatedFirst",
    "ReplicatedStorage",
    "ServerStorage",
    "ScriptContext",
    "CoreGui",
    "RunService",
    "Players",
    "CollectionService",
    "LocalizationService",
    "LinkingService",
    "AudioFocusService",
    "PolicyService",
    "MemStorageService",
    "SessionService",
    "MessageBusService",
    "AvatarChatService",
    "TextService",
    "HttpService",
    "AppStorageService",
    "Players",
];

impl ClassRegistry for FixtureMetadata {
    fn is_known(&self, _class: &str) -> bool {
        true
    }

    fn inherits(&self, class: &str, base: &str) -> bool {
        if base == "Object" || base == "Instance" {
            return true;
        }
        if class == "LocalScript" {
            return matches!(base, "Script" | "BaseScript" | "LuaSourceContainer");
        }
        if class == "Script" {
            return matches!(base, "BaseScript" | "LuaSourceContainer");
        }
        if class == "ModuleScript" || class == "BaseScript" {
            return base == "LuaSourceContainer";
        }
        false
    }

    fn is_creatable(&self, class: &str) -> bool {
        class != "DataModel" && !SERVICES.contains(&class) && class != "BaseScript"
    }

    fn is_service(&self, class: &str) -> bool {
        SERVICES.contains(&class)
    }

    fn default_name(&self, class: &str) -> String {
        class.to_owned()
    }
}

impl ScriptMetadata for FixtureMetadata {
    fn default_property(&self, class: &str, property: &str) -> Option<Variant> {
        match (class, property) {
            ("Workspace", "SignalBehavior") => Some(Variant::Enum(EnumValue(0))),
            (_, "Disabled") => Some(Variant::Bool(false)),
            (_, "RunContext") => Some(Variant::Enum(EnumValue(0))),
            (_, "Archivable") => Some(Variant::Bool(true)),
            ("Script" | "LocalScript" | "ModuleScript", "Source") => {
                Some(Variant::ProtectedString(ProtectedString(String::new())))
            }
            ("Part", "Size") => Some(Variant::Vector3(Vector3::ZERO)),
            ("Part", "CFrame") => Some(Variant::CFrame(CFrame::IDENTITY)),
            ("StyleRule", "Selector") => Some(Variant::String(String::new())),
            ("StyleRule", "Priority") => Some(Variant::Int32(0)),
            ("StyleLink" | "StyleDerive", "StyleSheet") => Some(Variant::Ref(None)),
            ("StyleDerive", "Priority") => Some(Variant::Int32(0)),
            _ => None,
        }
    }

    fn enum_names(&self) -> Vec<String> {
        [
            "SignalBehavior",
            "RunContext",
            "Material",
            "RenderPriority",
            "Font",
            "AvatarChatServiceFeature",
            "ThumbnailType",
            "ThumbnailSize",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }

    fn enum_items(&self, enumeration: &str) -> Option<Vec<(String, u32)>> {
        let items: &[(&str, u32)] = match enumeration {
            "SignalBehavior" => &[
                ("Default", 0),
                ("Immediate", 1),
                ("Deferred", 2),
                ("AncestryDeferred", 3),
            ],
            "RunContext" => &[("Legacy", 0), ("Server", 1), ("Client", 2), ("Plugin", 3)],
            "Material" => &[("Plastic", 256)],
            "Font" => &[
                ("Legacy", 0),
                ("Gotham", 17),
                ("GothamBold", 19),
                ("SourceSans", 3),
            ],
            "AvatarChatServiceFeature" => &[
                ("None", 0),
                ("UniverseAudio", 1),
                ("UniverseVideo", 2),
                ("PlaceAudio", 4),
                ("PlaceVideo", 8),
                ("UserAudioEligible", 16),
                ("UserAudio", 32),
                ("UserVideoEligible", 64),
                ("UserVideo", 128),
                ("UserBanned", 256),
                ("UserVerifiedForVoice", 512),
            ],
            "ThumbnailType" => &[("HeadShot", 0), ("AvatarBust", 1), ("AvatarThumbnail", 2)],
            "ThumbnailSize" => &[
                ("Size48x48", 0),
                ("Size180x180", 1),
                ("Size420x420", 2),
                ("Size60x60", 3),
                ("Size100x100", 4),
                ("Size150x150", 5),
                ("Size352x352", 6),
            ],
            "RenderPriority" => &[
                ("First", 0),
                ("Input", 100),
                ("Camera", 200),
                ("Character", 300),
                ("Last", 2000),
            ],
            _ => return None,
        };
        Some(
            items
                .iter()
                .map(|(name, value)| ((*name).to_owned(), *value))
                .collect(),
        )
    }

    fn property_spec(&self, class: &str, property: &str) -> Option<rbx_script::PropertySpec> {
        let spec = |ty| rbx_script::PropertySpec {
            readable: true,
            writable: true,
            not_scriptable: false,
            value_type: Some(ty),
        };
        match (class, property) {
            ("StyleRule", "Selector") => Some(spec(rbx_variant::VariantType::String)),
            ("StyleRule", "Priority") => Some(spec(rbx_variant::VariantType::Int32)),
            ("StyleLink" | "StyleDerive", "StyleSheet") => {
                Some(spec(rbx_variant::VariantType::Ref))
            }
            ("StyleDerive", "Priority") => Some(spec(rbx_variant::VariantType::Int32)),
            _ => self
                .default_property(class, property)
                .map(|value| rbx_script::PropertySpec {
                    readable: true,
                    writable: true,
                    not_scriptable: false,
                    value_type: Some(value.ty()),
                }),
        }
    }

    fn property_enum(&self, class: &str, property: &str) -> Option<String> {
        match (class, property) {
            ("Workspace", "SignalBehavior") => Some("SignalBehavior".to_owned()),
            ("Script" | "LocalScript", "RunContext") => Some("RunContext".to_owned()),
            _ => None,
        }
    }

    fn has_event(&self, class: &str, event: &str) -> bool {
        if class == "BindableEvent" && event == "Event" {
            return true;
        }
        if class == "ScriptContext" && event == "Error" {
            return true;
        }
        if class == "LinkingService" && event == "OnLuaUrl" {
            return true;
        }
        class == "RunService"
            && matches!(
                event,
                "PreRender"
                    | "RenderStepped"
                    | "PreAnimation"
                    | "Stepped"
                    | "PreSimulation"
                    | "PostSimulation"
                    | "Heartbeat"
            )
    }
}

/// A context with the fixture metadata.
pub fn context(kind: ScriptContextKind) -> ScriptContext {
    ScriptContext::with_metadata(kind, Rc::new(FixtureMetadata)).expect("context setup")
}

/// Creates a script instance with source.
pub fn make_script(
    context: &mut ScriptContext,
    parent: &Instance,
    name: &str,
    class: &str,
    source: &str,
) -> Instance {
    let instance = context
        .new_instance(class, Some(parent))
        .unwrap_or_else(|error| panic!("create {name}: {error}"));
    context
        .set_property(&instance, "Name", Variant::String(name.to_owned()))
        .unwrap();
    context
        .set_property(&instance, "Source", Variant::String(source.to_owned()))
        .unwrap();
    instance
}

/// A service from the fixture context.
pub fn service(context: &mut ScriptContext, class: &str) -> Instance {
    context
        .get_service(class)
        .unwrap_or_else(|error| panic!("service {class}: {error}"))
        .unwrap_or_else(|| panic!("{class} is not a service"))
}
